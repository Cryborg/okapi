"""The installation of Linux Mint from its live ISO, without anyone at the
keyboard: Mint publishes no cloud image. Its live session is booted without its
desktop, straight to `guest/mint_install.py`, which runs Mint's own installer."""

from __future__ import annotations

import json
import shutil
import subprocess
from pathlib import Path

from . import config
from .machine import MachineError

KERNEL = "vmlinuz"
INITRD = "initrd.lz"
# Run by systemd-run-generator in place of the desktop, as root.
INSTALL_COMMAND = (
    "/bin/sh -c 'mount -o ro -m /dev/disk/by-label/CIDATA /run/okapi-vm"
    " && exec python3 -O /run/okapi-vm/install.py >/dev/ttyS0 2>&1'"
)
KERNEL_COMMAND_LINE = (
    "boot=casper noprompt console=ttyS0 systemd.run_success_action=poweroff systemd.run_failure_action=poweroff"
    f' systemd.run="{INSTALL_COMMAND}"'
)


def write_seed(seed: Path, answers: dict[str, object]) -> None:
    """What the live session reads: the installation's script and its answers."""
    seed.mkdir()
    shutil.copyfile(config.MINT_INSTALL_SOURCE, seed / "install.py")
    (seed / "answers.json").write_text(json.dumps(answers), encoding="utf-8")


def boot_arguments(iso: Path, work: Path) -> list[str]:
    """Boots the live session by its kernel, taken out of the ISO into `work`:
    the ISO's own boot menu leaves no place for a command."""
    subprocess.run(["7z", "e", "-y", "-bso0", "-bsp0", f"-o{work}", str(iso), f"casper/{KERNEL}", f"casper/{INITRD}"],
                   check=True)
    for name in (KERNEL, INITRD):
        if not (work / name).is_file():
            raise MachineError(f"{iso} has no casper/{name}")
    return [
        "-drive", f"file={iso},if=none,id=iso,media=cdrom,readonly=on",
        "-device", "ide-cd,drive=iso,bus=ide.1",
        "-kernel", str(work / KERNEL),
        "-initrd", str(work / INITRD),
        "-append", KERNEL_COMMAND_LINE,
    ]
