"""Installs Linux Mint on the machine's disk, from Mint's live session.

Run as root by `okapivm/live.py`'s kernel command line, under `python3 -O` as
Mint runs its installer. The engine of that installer does the work, with the
answers its windows would have gathered, so that the system is the one a user
of Mint gets. Then come the second account, the bench's key and the unit that
provisions the system on its first boot.
"""

from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

INSTALLER = "/usr/lib/live-installer"
sys.path.insert(0, INSTALLER)

import partitioning
from installer import InstallerEngine, Setup

ANSWERS = Path(__file__).with_name("answers.json")
DISK = "/dev/vda"
TARGET = Path("/target")
NETWORK_TIMEOUT_SECONDS = 60
UNIT = "etc/systemd/system/okapi-vm-provision.service"
WANTED = "etc/systemd/system/multi-user.target.wants/okapi-vm-provision.service"


def run(*command: str, text: str | None = None) -> None:
    subprocess.run(command, check=True, input=text, encoding="utf-8")


def setup(answers: dict) -> Setup:
    """The answers a user gives, the rest left as the installer proposes it."""
    chosen = Setup()
    chosen.is_mint = True
    chosen.oem_config = False
    chosen.language = answers["language"]
    chosen.timezone = answers["timezone"]
    chosen.keyboard_model = "pc105"
    chosen.keyboard_layout = answers["keyboard"]
    chosen.keyboard_variant = ""
    chosen.real_name = chosen.username = answers["admin"]["name"]
    chosen.password1 = chosen.password2 = answers["admin"]["password"]
    chosen.hostname = answers["hostname"]
    chosen.autologin = True
    chosen.disk = chosen.diskname = chosen.grub_device = DISK
    chosen.gptonefi = partitioning.is_efi_supported()
    return chosen


def failed(message: str) -> None:
    raise RuntimeError(message)


def install(answers: dict) -> str:
    """Runs Mint's installer and gives the partition of the system installed."""
    engine = InstallerEngine(setup(answers))
    # What its partitioning reads the choices from, set by its window.
    partitioning.installer = engine
    engine.set_progress_hook(lambda _percentage, _pulse, _done, _message: None)
    engine.set_error_hook(failed)
    engine.start_installation()
    engine.finish_installation()
    return engine.auto_root_partition


def write(path: str, content: str, mode: int = 0o644) -> None:
    target = TARGET / path.lstrip("/")
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(content, encoding="utf-8")
    target.chmod(mode)


def authorize(account: str, home: str, key: str) -> None:
    write(f"{home}/.ssh/authorized_keys", f"{key}\n", mode=0o600)
    run("chroot", str(TARGET), "chown", "--recursive", f"{account}:", f"{home}/.ssh")
    (TARGET / home.lstrip("/") / ".ssh").chmod(0o700)


def prepare_first_boot(answers: dict) -> None:
    other = answers["other"]
    run("chroot", str(TARGET), "useradd", "--create-home", "--shell", "/bin/bash", other["name"])
    run("chroot", str(TARGET), "chpasswd", text=f"{other['name']}:{other['password']}\n")
    authorize("root", "/root", answers["key"])
    for account in (answers["admin"], other):
        authorize(account["name"], f"/home/{account['name']}", answers["key"])
    for file in answers["files"]:
        write(file["path"], file["content"], int(file.get("permissions", "0644"), 8))
    # Before the display manager: the session opens on a system already provisioned.
    write(UNIT, f"""[Unit]
Description=Provisioning of Okapi's bench
Wants=network-online.target
After=network-online.target
Before=display-manager.service
SuccessAction=poweroff
FailureAction=poweroff

[Service]
Type=oneshot
Environment=HOME=/root
ExecStart={" ".join(answers["provision"])}
ExecStartPost=/usr/bin/rm /{UNIT} /{WANTED}
StandardOutput=file:/dev/ttyS0
StandardError=inherit
""")
    (TARGET / WANTED).symlink_to(f"/{UNIT}")


def main() -> None:
    answers = json.loads(ANSWERS.read_text(encoding="utf-8"))
    # The installer completes the language's packages from the network.
    run("systemctl", "start", "NetworkManager.service")
    run("nm-online", "--quiet", f"--timeout={NETWORK_TIMEOUT_SECONDS}")
    root = install(answers)
    run("mount", root, str(TARGET))
    prepare_first_boot(answers)
    run("umount", str(TARGET))
    print(answers["marker"], flush=True)


main()
