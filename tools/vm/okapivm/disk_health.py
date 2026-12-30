"""Driving the disk health page, and making the machine's disks fail. The names
are the interface's French texts; a disk's card is read whole, on one label."""

from __future__ import annotations

import shlex
import struct

from . import common, config
from .bench import Bench

PAGE = "Santé des disques"
CARD = "list-item"
FAILING = "panne possible"
WATCH = "à surveiller"
UNKNOWN = "inconnu"
FINE = "rien à signaler"

UDISKS = "org.freedesktop.UDisks2"
DRIVES = "/org/freedesktop/UDisks2/drives/"
NVME = f"{UDISKS}.NVMe.Controller"
# The bits of an NVMe disk's critical warning.
SPARE = 1 << 0
TEMPERATURE = 1 << 1

SATA_DEVICE = "/dev/sda"
BLOB = "/var/tmp/okapi-vm-smart.blob"
SECTOR = 512
# Where ATA's IDENTIFY says SMART is supported, then enabled.
IDENTIFY_SUPPORTED, IDENTIFY_ENABLED = 164, 170
ATTRIBUTES_START = 2
ATTRIBUTE = struct.Struct("<BHBB6sx")
REALLOCATED, POWER_CYCLES, PENDING = 5, 12, 197
STARTS = 1250
PREFAIL_ONLINE = 0b11
THRESHOLD = 10


def card(model: str, state: str) -> str:
    # After the names of the volumes on it, when it has some.
    return f"(^|, ){model}, .*{state}\\."


def alert(model: str) -> str:
    """What the Home page says of a disk about to fail."""
    return f"Un disque risque de tomber en panne : {model}. Sauvegardez vos données."


def wait_said(bench: Bench, model: str, state: str) -> str:
    """Waits for the card of the disk `model` to say `state`; the whole card."""
    return bench.ui.wait(pattern=card(model, state), role=CARD)[0]["name"]


def smart_blob(*, healthy: bool, reallocated: int, pending: int) -> bytes:
    """What libatasmart keeps of a disk: its identity, its own verdict, its attributes and their thresholds."""
    identify = bytearray(SECTOR)
    identify[IDENTIFY_SUPPORTED] = identify[IDENTIFY_ENABLED] = 1
    data, thresholds = bytearray(SECTOR), bytearray(SECTOR)
    for index, (identifier, count) in enumerate(((REALLOCATED, reallocated), (POWER_CYCLES, STARTS), (PENDING, pending))):
        offset = ATTRIBUTES_START + index * ATTRIBUTE.size
        ATTRIBUTE.pack_into(data, offset, identifier, PREFAIL_ONLINE, 100, 100, count.to_bytes(6, "little"))
        thresholds[offset], thresholds[offset + 1] = identifier, THRESHOLD
    chunks = ((b"IDFY", identify), (b"SMST", struct.pack(">I", healthy)), (b"SMDT", data), (b"SMTH", thresholds))
    return b"".join(tag + struct.pack(">I", len(chunk)) + bytes(chunk) for tag, chunk in chunks)


def read_sata_as_a_desktop(bench: Bench) -> None:
    """The base is a server's image, whose sg3-utils-udev, absent from a
    desktop, keeps udev from telling that a SATA disk has SMART."""
    bench.root("ln -s /dev/null /etc/udev/rules.d/55-scsi-sg3_id.rules && udevadm control --reload")
    bench.root(shlex.join(["udevadm", "trigger", "--settle", SATA_DEVICE]))
    bench.root(shlex.join(["systemctl", "restart", "udisks2"]))


def simulate_sata(bench: Bench, *, healthy: bool = True, reallocated: int = 0, pending: int = 0) -> None:
    """Has udisks2 read the SATA disk's health from a file made here."""
    blob = smart_blob(healthy=healthy, reallocated=reallocated, pending=pending)
    bench.root(f"printf %s {blob.hex()} | xxd -r -p > {BLOB}")
    bench.root(shlex.join(["udisksctl", "smart-simulate", "--block-device", SATA_DEVICE, "--file", BLOB,
                           "--no-user-interaction"]))


def warn_of_nvme(bench: Bench, warnings: int) -> None:
    """Has the NVMe disk give `warnings`, and udisks2 read it now rather than within ten minutes."""
    bench.machine.warn_of_nvme(warnings)
    drive = next(path for path in bench.root(shlex.join(["busctl", "tree", "--list", UDISKS])).split()
                 if path.startswith(f"{DRIVES}QEMU_NVMe"))
    bench.root(shlex.join(["busctl", "call", UDISKS, drive, NVME, "SmartUpdate", "a{sv}", "0"]))


def reopen(bench: Bench) -> None:
    """The page left and opened again, which reads the disks anew."""
    common.open_screen(bench, "Activité")
    common.open_screen(bench, PAGE)
