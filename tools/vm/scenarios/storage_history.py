"""Disk history: nothing kept before the user starts it, a folder read again is no reading, stopping erases all.

A first reading asked from the screen writes the file, which nothing wrote
before, not even a whole analysis of the home folder (EVO-001). A file laid
down beforehand shows its list: the disk, then what grew, then what shrank
(EVO-002). A folder analyzed again on its own in the disk usage screen leaves
that file as it is, to the byte (EVO-003). Stopping asks, then erases it
(EVO-004).
"""

from __future__ import annotations

import time

from okapivm import common
from okapivm.bench import Bench

TAGS = ["storage-history"]

PAGE = "Évolution du disque"
DISK_USAGE = "Espace disque"
FILE = "storage-history.json"
START = "Commencer le suivi"
READ = "Relever maintenant"
ANALYZE = "Analyser"
READ_AGAIN = "Réanalyser ce dossier"
FOLDER = "okapi-vm-suivi"
READING_TIMEOUT_SECONDS = 180
POLL_SECONDS = 0.5
SECONDS_PER_DAY = 86_400
DAYS_BEFORE = 40
# crates/app/src/disk_usage.rs
ANALYZED = "disk usage ended"
# crates/tools/src/disk_usage/scan.rs
ANALYZED_AGAIN = "folder replaced as read again"
# crates/app/src/storage_history.rs
READING_ENDED = "storage reading ended"

GIGABYTE = 1_000_000_000
TOTAL = 100 * GIGABYTE
GREW = "Films"
SHRANK = "Archives"


def wait_traced(bench: Bench, message: str, before: int, what: str) -> None:
    deadline = time.monotonic() + READING_TIMEOUT_SECONDS
    while len(common.traced(bench, message)) == before:
        bench.check(time.monotonic() < deadline, what)
        time.sleep(POLL_SECONDS)


def content(bench: Bench) -> str:
    """The file as its bytes are, told by its checksum; empty without a file."""
    path = common.shell_path(common.store_path(FILE))
    return bench.user(f"if [ -e {path} ]; then sha256sum -- {path}; fi").strip()


def analyze_home(bench: Bench) -> None:
    common.open_screen(bench, DISK_USAGE)
    before = len(common.traced(bench, ANALYZED))
    bench.ui.click(ANALYZE, role="button")
    wait_traced(bench, ANALYZED, before, "the home folder is analyzed")


def starts(bench: Bench) -> None:
    """EVO-001."""
    analyze_home(bench)
    bench.check(content(bench) == "", "EVO-001: an analysis writes nothing before the user starts")
    common.open_screen(bench, PAGE)
    bench.check(content(bench) == "", "EVO-001: the screen shown writes nothing either")
    bench.ui.click(START, role="button")
    bench.ui.wait(READ, role="button", timeout=READING_TIMEOUT_SECONDS)
    kept = common.read_store(bench, FILE)
    bench.check(len(kept["readings"]) == 1, "EVO-001: one reading is kept")


def reading(day: int, used: int) -> dict:
    return {
        "day": day,
        "total": TOTAL,
        "used": used * GIGABYTE,
        "available": TOTAL - used * GIGABYTE,
        "home": 30 * GIGABYTE,
        "addsUp": True,
    }


def lists(bench: Bench) -> None:
    """EVO-002."""
    today = int(bench.user("date +%s")) // SECONDS_PER_DAY
    common.write_store(bench, FILE, {
        "version": 1,
        "readings": [reading(today - DAYS_BEFORE, 50), reading(today, 58)],
        "folders": {
            SHRANK: [9 * GIGABYTE, 5 * GIGABYTE],
            GREW: [2 * GIGABYTE, 12 * GIGABYTE],
        },
    })
    bench.launch_app()
    common.open_screen(bench, PAGE)
    for said in (
        r"^Disque entier, plus 8 Go .*, 58 Go",
        rf"^{GREW}, plus 10 Go .*, 12 Go",
        rf"^{SHRANK}, moins 4 Go .*, 5 Go",
    ):
        bench.ui.wait(pattern=said, role="list-item")
        bench.log(f"EVO-002: {said}")


def reads_a_folder_again(bench: Bench) -> None:
    """EVO-003."""
    # The largest of its folder, so its line stands apart from « Autres ».
    bench.user(f"mkdir -p ~/{FOLDER} && head -c 300M /dev/urandom > ~/{FOLDER}/data")
    ended = len(common.traced(bench, READING_ENDED))
    analyze_home(bench)
    wait_traced(bench, READING_ENDED, ended, "the whole analysis is a reading")
    before = content(bench)
    bench.ui.click(pattern=rf"^{FOLDER}\b", role="list-item")
    again = len(common.traced(bench, ANALYZED_AGAIN))
    bench.ui.click(READ_AGAIN, role="button")
    wait_traced(bench, ANALYZED_AGAIN, again, "the folder is analyzed again")
    bench.check(content(bench) == before, "EVO-003: a folder analyzed again leaves the file as it is")


def stops(bench: Bench) -> None:
    """EVO-004."""
    common.open_screen(bench, PAGE)
    bench.ui.click("Plus d'actions", role="button")
    bench.ui.click("Arrêter le suivi…")
    bench.ui.click("Annuler", role="button")
    bench.check(content(bench) != "", "EVO-004: cancelled, the readings stay")
    bench.ui.click("Plus d'actions", role="button")
    bench.ui.click("Arrêter le suivi…")
    bench.ui.click("Arrêter et effacer", role="button")
    bench.ui.wait(START, role="button")
    bench.check(content(bench) == "", "EVO-004: the file is gone")


def run(bench: Bench) -> None:
    starts(bench)
    lists(bench)
    reads_a_folder_again(bench)
    stops(bench)
