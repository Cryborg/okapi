"""« Santé des disques »: each disk under the state udisks2 gives reason for.

The machine has three disks: the main one, virtio, has no health to give; the
SATA and the NVMe ones are fine, then made to fail, the first from readings
udisks2 is told to use, the second by QEMU. The Home page then alerts about
both, and hides one for good once told to. Okapi sends udisks2 its two
readings and nothing else, and keeps out of its journal what names a disk.
"""

from __future__ import annotations

import time

from okapivm import common, config, disk_health
from okapivm.bench import Bench

TAGS = ["disk_health", "smart-simulation", "invariants"]

SENT = {
    ("org.freedesktop.DBus.ObjectManager", "GetManagedObjects"),
    ("org.freedesktop.UDisks2.Drive.Ata", "SmartGetAttributes"),
    ("org.freedesktop.UDisks2.NVMe.Controller", "SmartGetAttributes"),
}
KEPT_TIMEOUT_SECONDS = 20
NAMES_A_DISK = ("okapi-vm-sata", "okapi-vm-nvme", "UDisks2/drives", "eui.", "nqn.")


def check_said(bench: Bench, check: str, model: str, state: str, *words: str) -> None:
    said = disk_health.wait_said(bench, model, state)
    bench.check(all(word in said for word in words), f"{check}: {said!r}")


def check_sent(bench: Bench) -> None:
    """What one opening of the page sends udisks2. Okapi leaves the bus after
    each reading: its calls are those of whoever is gone, or its own process,
    while nothing here asks udisks2."""
    before = len(common.bus_calls(bench, system=True))
    disk_health.reopen(bench)
    disk_health.wait_said(bench, config.NVME_MODEL, disk_health.FAILING)
    others = common.bus_names(bench, system=True) - common.bus_names(bench, common.app_pid(bench), system=True)
    calls = [call for call in common.bus_calls(bench, system=True)[before:] if call.sender not in others]
    sent = {(call.interface, call.member) for call in calls}
    bench.check(sent == SENT, f"SAN-005: udisks2 is sent the two readings and nothing else ({sorted(sent)})")


def hide_an_alert(bench: Bench, failing: str, hidden: str) -> None:
    """Hides the alert about the disk `hidden`, and opens Okapi again: only that about `failing` is back."""
    common.open_screen(bench, "Accueil")
    # The most serious disks alike, in the order of their names.
    bench.ui.wait(disk_health.alert(failing))
    bench.ui.wait(disk_health.alert(hidden))
    bench.screenshot("accueil")
    index = sorted([failing, hidden]).index(hidden)
    bench.ui.click("Masquer", role="button", index=index)
    bench.ui.wait(disk_health.alert(hidden), gone=True)
    # Written apart from the interface, which the bench stops without closing its window.
    deadline = time.monotonic() + KEPT_TIMEOUT_SECONDS
    while common.read_store(bench, "interface.json") is None:
        bench.check(time.monotonic() < deadline, "the alert hidden is kept")
        time.sleep(1)
    bench.stop_app()
    bench.launch_app()
    bench.ui.wait(disk_health.alert(failing))
    bench.check(not bench.ui.find(disk_health.alert(hidden)), f"SAN-007: the alert about {hidden} stays hidden")
    bench.ui.click("Voir", role="button")
    bench.ui.wait(disk_health.PAGE, role="button", state=common.SELECTED)


def run(bench: Bench) -> None:
    sata, nvme = config.SATA_MODEL, config.NVME_MODEL
    disk_health.read_sata_as_a_desktop(bench)
    disk_health.simulate_sata(bench)
    disk_health.warn_of_nvme(bench, 0)
    common.watch_bus(bench, f"destination='{disk_health.UDISKS}'", system=True)
    bench.launch_app()

    common.open_screen(bench, disk_health.PAGE)
    check_said(bench, "SAN-001", nvme, disk_health.FINE)
    check_said(bench, "SAN-001", sata, disk_health.FINE, f"{disk_health.STARTS} allumages")
    check_said(bench, "SAN-002", config.VIRTIO_MODEL, disk_health.UNKNOWN)
    bench.screenshot("sains")

    disk_health.simulate_sata(bench, pending=3)
    disk_health.warn_of_nvme(bench, disk_health.TEMPERATURE)
    disk_health.reopen(bench)
    check_said(bench, "SAN-003", sata, disk_health.WATCH)
    check_said(bench, "SAN-003", nvme, disk_health.WATCH)
    bench.screenshot("a-surveiller")

    disk_health.simulate_sata(bench, healthy=False, reallocated=12)
    disk_health.warn_of_nvme(bench, disk_health.SPARE)
    disk_health.reopen(bench)
    check_said(bench, "SAN-004", sata, disk_health.FAILING, "Sauvegardez vos données")
    check_said(bench, "SAN-004", nvme, disk_health.FAILING, "Sauvegardez vos données")
    bench.screenshot("panne-possible")

    check_sent(bench)

    hide_an_alert(bench, failing=sata, hidden=nvme)

    journal = common.journal_text(bench)
    named = [name for name in NAMES_A_DISK if name in journal]
    bench.check("disk_health" in journal and not named,
                f"SAN-006: the journal tells of the reading and names no serial, object nor identifier ({named})")
