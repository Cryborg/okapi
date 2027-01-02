"""Download of a system's image and its provisioning, once, into the base image."""

from __future__ import annotations

import dataclasses
import hashlib
import json
import shutil
import subprocess
import time
from collections.abc import Callable
from pathlib import Path

from . import config, live
from .machine import (
    MACHINE_NAME,
    MachineError,
    check_kvm,
    free_port,
    fresh_firmware_variables,
    qemu_command,
    seed_drive,
)

PROVISION_TIMEOUT_SECONDS = 90 * 60
PROGRESS_SECONDS = 30
HASH_CHUNK = 1 << 20
GUEST_PROVISION_SCRIPT = "/usr/local/sbin/okapi-vm-provision"
LANGUAGE = "fr_FR"
LOCALE = f"{LANGUAGE}.UTF-8"
TIMEZONE = "Europe/Paris"
KEYBOARD = "fr"

DCONF_PROFILE = """user-db:user
system-db:local
"""

# Accessibility on, so that AccessKit exposes Okapi's tree on AT-SPI; no
# blank screen, lock, notification banner (« updates available »), window of
# the update manager nor of Nemo on each disk mounted, which would hide
# Okapi's from the captures and take its clicks.
DCONF_DEFAULTS = """[org/gnome/desktop/interface]
toolkit-accessibility=true

[org/gnome/desktop/notifications]
show-banners=false

[com/ubuntu/update-notifier]
no-show-notifications=true

[org/gnome/desktop/session]
idle-delay=uint32 0

[org/gnome/desktop/screensaver]
lock-enabled=false

[org/cinnamon/desktop/interface]
toolkit-accessibility=true

[org/cinnamon/desktop/media-handling]
automount-open=false

[org/cinnamon/desktop/notifications]
display-notifications=false

[org/cinnamon/desktop/session]
idle-delay=uint32 0

[org/cinnamon/desktop/screensaver]
lock-enabled=false

[org/cinnamon/settings-daemon/plugins/power]
sleep-display-ac=0

[com/linuxmint/updates]
refresh-schedule-enabled=false
"""

# gnome-settings-daemon turns this key off when told that an accessibility
# setting changed while all are off, and dconf tells it so, wrongly, when any
# key is written while it starts.
DCONF_LOCKS = """/org/gnome/desktop/interface/toolkit-accessibility
/org/cinnamon/desktop/interface/toolkit-accessibility
"""


def fetch(home: config.Home) -> None:
    """Downloads the image and its checksums, and keeps the image only if they agree."""
    if home.image.exists():
        print(f"{home.image} is already there, checked when it was downloaded.")
        return
    home.root.mkdir(parents=True, exist_ok=True)
    partial = home.image.with_name(home.image.name + ".partial")
    subprocess.run(
        ["curl", "--fail", "--location", "--output", str(home.image_sums),
         f"{home.system.image_url}/{home.system.sums_name}"],
        check=True,
    )
    subprocess.run(
        ["curl", "--fail", "--location", "--continue-at", "-", "--output", str(partial),
         f"{home.system.image_url}/{home.image.name}"],
        check=True,
    )
    expected = expected_digest(home)
    actual = digest(partial, home.system.digest)
    if actual != expected:
        partial.unlink()
        raise MachineError(f"{home.image.name}: {home.system.digest} {actual}, {home.image_sums} says {expected}")
    partial.rename(home.image)
    print(f"{home.image} downloaded and checked.")


def expected_digest(home: config.Home) -> str:
    for line in home.image_sums.read_text(encoding="utf-8").splitlines():
        value, _, name = line.partition(" ")
        if name.lstrip(" *") == home.image.name:
            return value
    raise MachineError(f"{home.image_sums} has no line for {home.image.name}")


def digest(path: Path, algorithm: str) -> str:
    hashed = hashlib.new(algorithm)
    with path.open("rb") as file:
        while chunk := file.read(HASH_CHUNK):
            hashed.update(chunk)
    return hashed.hexdigest()


def public_key(home: config.Home) -> str:
    if not home.key.exists():
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "okapi-vm", "-f", str(home.key)], check=True)
    return home.key.with_suffix(".pub").read_text(encoding="utf-8").strip()


def guest_files() -> list[dict[str, str]]:
    """The files written in the system before it is provisioned, as cloud-init names their fields."""
    return [
        {"path": "/etc/dconf/profile/user", "content": DCONF_PROFILE},
        {"path": "/etc/dconf/db/local.d/00-okapi-vm", "content": DCONF_DEFAULTS},
        {"path": "/etc/dconf/db/local.d/locks/00-okapi-vm", "content": DCONF_LOCKS},
        {
            "path": GUEST_PROVISION_SCRIPT,
            "permissions": "0755",
            "content": config.PROVISION_SOURCE.read_text(encoding="utf-8"),
        },
    ]


def provision_command(accounts: config.Accounts, desktop: str) -> list[str]:
    return [GUEST_PROVISION_SCRIPT, desktop, accounts.admin.name, accounts.other.name, config.PROVISIONED_MARKER,
            LOCALE]


def live_answers(accounts: config.Accounts, key: str, desktop: str) -> dict[str, object]:
    """What `guest/mint_install.py` asks."""
    return {
        "language": LANGUAGE,
        "timezone": TIMEZONE,
        "keyboard": KEYBOARD,
        "hostname": MACHINE_NAME,
        "admin": dataclasses.asdict(accounts.admin),
        "other": dataclasses.asdict(accounts.other),
        "key": key,
        "files": guest_files(),
        "provision": provision_command(accounts, desktop),
        "marker": config.PROVISIONED_MARKER,
    }


def user_data(accounts: config.Accounts, key: str, desktop: str) -> str:
    """cloud-init's configuration, as JSON (which YAML reads): no quoting to get wrong."""
    def account(entry: config.Account, groups: list[str]) -> dict[str, object]:
        return {
            "name": entry.name,
            "groups": groups,
            "shell": "/bin/bash",
            "ssh_authorized_keys": [key],
        }

    configuration = {
        "hostname": MACHINE_NAME,
        "locale": LOCALE,
        "timezone": TIMEZONE,
        "keyboard": {"layout": KEYBOARD},
        "disable_root": False,
        "ssh_authorized_keys": [key],
        "ssh_pwauth": False,
        "users": [account(accounts.admin, ["sudo"]), account(accounts.other, [])],
        "chpasswd": {
            "expire": False,
            "users": [
                {"name": entry.name, "password": entry.password, "type": "text"}
                for entry in (accounts.admin, accounts.other)
            ],
        },
        "write_files": guest_files(),
        "runcmd": [provision_command(accounts, desktop)],
        "power_state": {"mode": "poweroff", "condition": True},
    }
    return "#cloud-config\n" + json.dumps(configuration, indent=2) + "\n"


def prepare(home: config.Home, *, force: bool) -> None:
    """Provisions the base image from the system's image; every run then starts from it."""
    check_kvm()
    if not home.image.exists():
        raise MachineError(f"{home.image} is missing: run `okapi-vm fetch --system {home.system.name}` first")
    if home.base.exists() and not force:
        print(f"{home.base} is already there; `prepare --force --system {home.system.name}` builds it again.")
        return
    partial = home.base.with_name(home.base.name + ".partial")
    partial.unlink(missing_ok=True)
    # Thrown away whatever happens: its seed holds the test passwords.
    work = home.root / f"prepare-{home.system.name}"
    shutil.rmtree(work, ignore_errors=True)
    work.mkdir()
    try:
        if home.system.is_live:
            provision_from_live(home, partial, work)
        else:
            provision_from_cloud(home, partial, work)
    finally:
        shutil.rmtree(work)
    partial.rename(home.base)
    home.base.chmod(0o444)
    print(f"{home.base} is ready.")


def boot_to_poweroff(home: config.Home, disk: Path, work: Path, stage: str, *more: str) -> None:
    """Boots the machine of `disk`, with `more` of QEMU's arguments, until it says it succeeded and powers itself off."""
    serial_log = home.root / f"{stage}-{home.system.name}-serial.log"
    firmware_variables = work / "firmware-variables.fd"
    fresh_firmware_variables(firmware_variables)
    command = qemu_command(MACHINE_NAME, disk, firmware_variables, free_port(), serial_log, work / "qmp.sock")
    run_to_poweroff([*command, *more], serial_log)


def provision_from_live(home: config.Home, disk: Path, work: Path) -> None:
    """Installs the system on an empty `disk` from its live session, then boots it once, to provision itself."""
    subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", str(disk), config.BASE_DISK_SIZE], check=True)
    seed = work / "seed"
    live.write_seed(seed, live_answers(config.read_accounts(), public_key(home), home.system.desktop.name))
    boot_to_poweroff(home, disk, work, "install", *live.boot_arguments(home.image, work), *seed_drive(seed))
    boot_to_poweroff(home, disk, work, "prepare")


def provision_from_cloud(home: config.Home, disk: Path, work: Path) -> None:
    """Boots a copy of the cloud image once with cloud-init's seed."""
    subprocess.run(["qemu-img", "convert", "-O", "qcow2", str(home.image), str(disk)], check=True)
    subprocess.run(["qemu-img", "resize", "-q", str(disk), config.BASE_DISK_SIZE], check=True)
    seed = work / "seed"
    seed.mkdir()
    (seed / "user-data").write_text(
        user_data(config.read_accounts(), public_key(home), home.system.desktop.name), encoding="utf-8",
    )
    (seed / "meta-data").write_text(
        json.dumps({"instance-id": f"okapi-vm-{int(time.time())}", "local-hostname": MACHINE_NAME}) + "\n",
        encoding="utf-8",
    )
    boot_to_poweroff(home, disk, work, "prepare", *seed_drive(seed))


def run_to_poweroff(command: list[str], serial_log: Path, at_start: Callable[[], None] = lambda: None) -> None:
    """Runs a machine that provisions itself then powers off, and checks its console says it succeeded."""
    print(f"Provisioning; console in {serial_log}", flush=True)
    started = time.monotonic()
    with subprocess.Popen(command) as qemu:
        try:
            at_start()
        except BaseException:
            qemu.kill()
            raise
        while qemu.poll() is None:
            elapsed = time.monotonic() - started
            if elapsed > PROVISION_TIMEOUT_SECONDS:
                qemu.kill()
                raise MachineError(f"provisioning still running after {elapsed:.0f} s; see {serial_log}")
            time.sleep(PROGRESS_SECONDS)
            print(f"  {time.monotonic() - started:.0f} s", flush=True)
    console = serial_log.read_text(encoding="utf-8", errors="replace").splitlines()
    # A whole line: the script's own trace (`set -x`) names the marker too.
    if qemu.returncode != 0 or config.PROVISIONED_MARKER not in (line.strip() for line in console):
        raise MachineError(f"provisioning failed (QEMU {qemu.returncode}); see {serial_log}")
