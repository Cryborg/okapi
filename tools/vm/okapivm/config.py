"""Where the bench keeps its files, on the host and in the machine, and what it downloads."""

from __future__ import annotations

import os
import re
from dataclasses import dataclass
from pathlib import Path

from .desktop import CINNAMON, GNOME, PLASMA, Desktop

WORKSPACE = Path(__file__).resolve().parents[3]
BENCH = WORKSPACE / "tools" / "vm"
SCENARIOS = BENCH / "scenarios"
GUEST_DRIVER = BENCH / "guest" / "atspi_driver.py"
GUEST_FAKE_BROWSER = BENCH / "guest" / "fake_browser.py"
PROVISION_SOURCE = BENCH / "guest" / "provision.sh"
MINT_INSTALL_SOURCE = BENCH / "guest" / "mint_install.py"
WINDOWS_GUEST = BENCH / "guest" / "windows"
ACCOUNTS_FILE = BENCH / "test-accounts.env"
INSTALL_HELPER_SCRIPT = WORKSPACE / "packaging" / "linux" / "install-helper.sh"
POLICY_SOURCE = WORKSPACE / "packaging" / "linux" / "io.github.cryborg.okapi.policy"
DESKTOP_ENTRY_SOURCE = WORKSPACE / "packaging" / "linux" / "io.github.cryborg.Okapi.desktop"
ICON_SOURCE = WORKSPACE / "crates" / "app" / "assets" / "okapi-icon.svg"

# What a scenario's tag asks of the system: snapd, which Debian leaves out and Mint forbids.
SNAP_TAG = "snap"
# `/boot` on a partition of its own, which can be filled without the system's.
BOOT_PARTITION_TAG = "boot-partition"
# A disk's SMART given to udisks2 from a file: 2.10 reads the real disk all the same.
SMART_SIMULATION_TAG = "smart-simulation"
# The stamps of `/var/lib/apt/periodic`: of each download of APT's lists
# (update-notifier-common), or of its daily run alone.
DOWNLOAD_STAMP = "update-success-stamp"
DAILY_STAMP = "update-stamp"


@dataclass(frozen=True)
class System:
    """A system the bench makes machines of, from its dated cloud image or its live ISO."""

    name: str
    # The directory that publishes the image and its checksums.
    image_url: str
    image_name: str
    sums_name: str
    # hashlib's name of the checksums' algorithm.
    digest: str
    # The file of APT's sources that names the distribution's own repositories.
    apt_sources: str
    desktop: Desktop = GNOME
    # What Okapi calls it, as the source of its packages: `NAME` of its `os-release`, short.
    distribution: str = "Ubuntu"
    # The image is an ISO whose live session installs the system: see `live.py`.
    is_live: bool = False
    # How `uname -r` ends, and the package that brings the newest kernel.
    kernel_flavour: str = "-generic"
    kernel_metapackage: str = "linux-virtual"
    # A database server of its archive, and the service it installs, with its socket if it has one.
    database_package: str = "mysql-server"
    database_units: tuple[str, ...] = ("mysql.service",)
    # Packages with a service that its image or the bench adds to a desktop, here and not on every system.
    bench_packages: frozenset[str] = frozenset()
    # The host's build of Okapi runs there: the host's glibc or a newer one.
    runs_host_build: bool = False
    # The portal that draws the folder chooser itself, by its name on the
    # accessibility bus; without one, the desktop's file manager draws it.
    portal_chooser: str | None = None
    # The stamp that dates APT's lists; without one, the lists date themselves.
    apt_stamp: str | None = DOWNLOAD_STAMP
    # Its PackageKit gives the updates APT holds back.
    gives_held_updates: bool = False
    # Tags of the scenarios it cannot play.
    lacks: frozenset[str] = frozenset()


SYSTEMS = {
    system.name: system
    for system in (
        System(
            name="ubuntu-26.04",
            image_url="https://cloud-images.ubuntu.com/releases/resolute/release-20261108",
            image_name="ubuntu-26.04-server-cloudimg-amd64.img",
            sums_name="SHA256SUMS",
            digest="sha256",
            apt_sources="ubuntu.sources",
            runs_host_build=True,
            gives_held_updates=True,
        ),
        System(
            name="kubuntu-26.04",
            image_url="https://cloud-images.ubuntu.com/releases/resolute/release-20261108",
            image_name="ubuntu-26.04-server-cloudimg-amd64.img",
            sums_name="SHA256SUMS",
            digest="sha256",
            apt_sources="ubuntu.sources",
            desktop=PLASMA,
            runs_host_build=True,
            gives_held_updates=True,
        ),
        System(
            name="ubuntu-24.04",
            image_url="https://cloud-images.ubuntu.com/releases/noble/release-20261213",
            image_name="ubuntu-24.04-server-cloudimg-amd64.img",
            sums_name="SHA256SUMS",
            digest="sha256",
            apt_sources="ubuntu.sources",
            portal_chooser="xdg-desktop-portal-gnome",
            lacks=frozenset({SMART_SIMULATION_TAG}),
        ),
        # `generic`, not `genericcloud`: the kernel of a desktop, `linux-image-amd64`.
        System(
            name="debian-13",
            image_url="https://cloud.debian.org/images/cloud/trixie/20261217-2695",
            image_name="debian-13-generic-amd64-20261217-2695.qcow2",
            sums_name="SHA512SUMS",
            digest="sha512",
            apt_sources="debian.sources",
            kernel_flavour="-amd64",
            kernel_metapackage="linux-image-amd64",
            distribution="Debian",
            database_package="mariadb-server",
            database_units=("mariadb.service", "mariadb.socket"),
            bench_packages=frozenset({"cloud-init", "nfs-common", "unattended-upgrades"}),
            apt_stamp=DAILY_STAMP,
            lacks=frozenset({SNAP_TAG, BOOT_PARTITION_TAG, SMART_SIMULATION_TAG}),
        ),
        System(
            name="mint-27",
            image_url="https://mirrors.edge.kernel.org/linuxmint/stable/27",
            image_name="linuxmint-27-cinnamon-64bit.iso",
            sums_name="sha256sum.txt",
            digest="sha256",
            apt_sources="official-package-repositories.sources",
            desktop=CINNAMON,
            distribution="Linux Mint",
            is_live=True,
            kernel_metapackage="linux-generic",
            runs_host_build=True,
            portal_chooser="xdg-desktop-portal-gtk",
            apt_stamp=None,
            # Ubuntu 26.04's own PackageKit, rebuilt.
            gives_held_updates=True,
            lacks=frozenset({SNAP_TAG, BOOT_PARTITION_TAG}),
        ),
    )
}
# The host's own.
HOST_SYSTEM = SYSTEMS["ubuntu-26.04"]

FIRMWARE_CODE = Path("/usr/share/OVMF/OVMF_CODE_4M.fd")
FIRMWARE_VARIABLES = Path("/usr/share/OVMF/OVMF_VARS_4M.fd")
# Secure Boot, with Microsoft's keys: Windows 11 demands it.
SECURE_FIRMWARE_CODE = Path("/usr/share/OVMF/OVMF_CODE_4M.ms.fd")
SECURE_FIRMWARE_VARIABLES = Path("/usr/share/OVMF/OVMF_VARS_4M.ms.fd")

BASE_DISK_SIZE = "40G"
# Each slot runs its own machine: three at 4 GB leave the 30 GB host room for
# cargo builds alongside.
SLOTS = range(1, 4)
# Windows' own, outside those the scenarios share.
WINDOWS_SLOT = 0
SLOT_VARIABLE = "OKAPI_VM_SLOT"
SSH_PORT_BASE = 52200
MEMORY_MEGABYTES = 4096
PROCESSORS = 4
WINDOWS_MEMORY_MEGABYTES = 6144
# The least Windows 11 accepts; the file only grows as it fills.
WINDOWS_DISK_SIZE = "64G"
WINDOWS_BOOT_TIMEOUT_SECONDS = 300
# The disks that have a health to give, beside the main one.
HEALTH_DISK_BYTES = 1_000_000_000
SATA_MODEL = "OKAPI-VM-SATA"
# The names udisks2 and QEMU give the other two.
VIRTIO_MODEL = "VirtIO Disk"
NVME_MODEL = "QEMU NVMe Ctrl"
SCREEN_WIDTH = 1280
SCREEN_HEIGHT = 800

# Each the binary of the package of the same name; the interface first.
OKAPI_BINARIES = ("okapi-app", "okapi", "okapi-helper")

GUEST_DRIVER_PATH = "/usr/local/lib/okapi-vm/atspi_driver.py"
GUEST_FAKE_BROWSER_PATH = "/usr/local/lib/okapi-vm/fake_browser.py"
GUEST_BINARIES = "/usr/bin"
GUEST_APPLICATIONS = "/usr/share/applications"
GUEST_ICONS = "/usr/share/icons/hicolor/scalable/apps"
GUEST_POLKIT_RULE = "/etc/polkit-1/rules.d/49-okapi-vm.rules"
POLKIT_ACTION = "io.github.cryborg.okapi.clean"
# What uninstalling an application asks polkit for: PackageKit's removal,
# snapd's, and flatpak's system helper (its repository pruned after).
UNINSTALL_ACTIONS = (
    "org.freedesktop.packagekit.package-remove",
    "io.snapcraft.snapd.manage",
    "org.freedesktop.Flatpak.app-uninstall",
    "org.freedesktop.Flatpak.runtime-uninstall",
    "org.freedesktop.Flatpak.modify-repo",
)
UPDATE_ACTIONS = ("org.freedesktop.packagekit.system-update", "io.snapcraft.snapd.manage")
APP_UNIT = "okapi-app"
PROVISIONED_MARKER = "OKAPI-VM-PROVISIONED"


def bench_home() -> Path:
    if explicit := os.environ.get("OKAPI_VM_HOME"):
        return Path(explicit)
    cache = os.environ.get("XDG_CACHE_HOME") or str(Path.home() / ".cache")
    return Path(cache) / "okapi-vm"


@dataclass(frozen=True)
class Home:
    """The bench's directory outside the repository: image and base of each
    system, here `system`'s, and key, shared by every slot, each slot's
    machine, the runs, the coverage gathered."""

    root: Path
    system: System = HOST_SYSTEM

    @property
    def image(self) -> Path:
        return self.root / self.system.image_name

    @property
    def image_sums(self) -> Path:
        return self.root / f"{self.system.sums_name}-{self.system.name}"

    @property
    def base(self) -> Path:
        return self.root / f"base-{self.system.name}.qcow2"

    @property
    def windows_base(self) -> Path:
        return self.root / "windows" / "base.qcow2"

    @property
    def key(self) -> Path:
        return self.root / "id_ed25519"

    def slot(self, number: int) -> Path:
        return self.root / "slots" / str(number)

    @property
    def runs(self) -> Path:
        return self.root / "runs"

    @property
    def coverage(self) -> Path:
        return self.root / "coverage"


@dataclass(frozen=True)
class Account:
    name: str
    password: str


@dataclass(frozen=True)
class Accounts:
    """The machine's two human accounts: an administrator (the one logged in) and another."""

    admin: Account
    other: Account


def read_accounts() -> Accounts:
    values = dict(
        line.split("=", 1)
        for line in ACCOUNTS_FILE.read_text(encoding="utf-8").splitlines()
        if line and not line.startswith("#")
    )
    return Accounts(
        admin=Account(values["OKAPI_VM_ADMIN_USER"], values["OKAPI_VM_ADMIN_PASSWORD"]),
        other=Account(values["OKAPI_VM_OTHER_USER"], values["OKAPI_VM_OTHER_PASSWORD"]),
    )


CLEANER_SOURCE = WORKSPACE / "crates" / "app" / "src" / "cleaner.rs"
SECOND_CLICK_PATTERN = r"^const SECOND_CLICK: Duration = Duration::from_millis\((\d+)\);$"
CLICK_MARGIN_SECONDS = 0.2


def click_settle_seconds() -> float:
    """How long the driver lets a node stand before clicking it: the interface
    ignores a click that follows a change of screen by less than `SECOND_CLICK`
    (the second click of a double click), and a human never clicks that fast."""
    found = re.search(SECOND_CLICK_PATTERN, CLEANER_SOURCE.read_text(encoding="utf-8"), re.MULTILINE)
    if found is None:
        raise RuntimeError(f"{CLEANER_SOURCE} names no SECOND_CLICK in milliseconds")
    return int(found.group(1)) / 1000 + CLICK_MARGIN_SECONDS


@dataclass(frozen=True)
class HelperPaths:
    helper: str
    policy: str


def helper_paths() -> HelperPaths:
    """The helper's and the policy's installed paths, as `install-helper.sh` names them."""
    script = INSTALL_HELPER_SCRIPT.read_text(encoding="utf-8")

    def value(name: str) -> str:
        found = re.search(rf"^readonly {name}=(\S+)$", script, re.MULTILINE)
        if found is None:
            raise RuntimeError(f"{INSTALL_HELPER_SCRIPT} names no {name}")
        return found.group(1)

    return HelperPaths(helper=value("HELPER"), policy=value("POLICY"))
