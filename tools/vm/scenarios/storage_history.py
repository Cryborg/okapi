"""Disk history: nothing kept before the user starts it, a folder read again is no reading, one a week at launch.

A first reading asked from the screen writes the file, which nothing wrote
before, not even a whole analysis of the home folder (EVO-001). A file laid
down beforehand shows its list: the disk, then what grew, then what shrank
(EVO-002). A folder analyzed again on its own in the disk usage screen leaves
that file as it is, to the byte (EVO-003). Stopping asks, then erases it
(EVO-004). Nothing followed, a launch reads nothing (EVO-007); followed again,
it reads nothing six days after the last reading (EVO-006), and takes one a day
later (EVO-005), its time only noted, the disk cache dropped (EVO-008). On the home
page, the widget says the largest folders of the last reading and its date, and
leads to the disk usage screen (ACC-020).
"""

from __future__ import annotations

import re
import time

from okapivm import common
from okapivm.bench import Bench

TAGS = ["storage-history"]

PAGE = "Évolution du disque"
DISK_USAGE = "Espace disque"
HOME_PAGE = "Accueil"
WIDGET = "Plus gros dossiers"
SEE_DISK_USAGE = "Voir l'espace disque"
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
READING_STARTED = "storage reading started"
READING_ENDED = "storage reading ended"
DECIDED = "weekly reading decided"
NOT_FOLLOWED = "no weekly reading without readings to follow"
WEEKLY_THREADS = 2
# crates/store/src/storage_history.rs
READING_INTERVAL_DAYS = 7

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
    bench.launch_app()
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


def shows_the_largest(bench: Bench) -> None:
    """ACC-020, over the file of EVO-002."""
    common.open_screen(bench, HOME_PAGE)
    said = bench.ui.node(WIDGET, role="panel").get("description", "")
    bench.screenshot("widget-dossiers")
    day = int(bench.user("date --utc +%-d"))
    bench.check(
        re.match(rf"{'1er' if day == 1 else day} \w+ : {GREW} 12 Go, {SHRANK} 5 Go$", said) is not None,
        f"ACC-020: the widget says the largest folders and the day of the reading ({said!r})",
    )
    bench.ui.click(SEE_DISK_USAGE, role="button")
    bench.check(
        bool(bench.ui.wait(DISK_USAGE, role="button", state=common.SELECTED)),
        "ACC-020: its button opens the disk usage screen",
    )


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


def launch(bench: Bench, decision: str) -> None:
    before = len(common.traced(bench, decision))
    bench.launch_app()
    wait_traced(bench, decision, before, f"the launch traces: {decision}")


def launches_unfollowed(bench: Bench) -> None:
    """EVO-007."""
    started = len(common.traced(bench, READING_STARTED))
    launch(bench, NOT_FOLLOWED)
    bench.check(len(common.traced(bench, READING_STARTED)) == started, "EVO-007: nothing is read")
    bench.check(content(bench) == "", "EVO-007: nothing is written")


def launches_before_a_week(bench: Bench) -> None:
    """EVO-006."""
    common.open_screen(bench, PAGE)
    bench.ui.click(START, role="button")
    bench.ui.wait(READ, role="button", timeout=READING_TIMEOUT_SECONDS)
    before = content(bench)
    started = len(common.traced(bench, READING_STARTED))
    bench.advance_clock((READING_INTERVAL_DAYS - 1) * SECONDS_PER_DAY)
    launch(bench, DECIDED)
    bench.check(not common.traced(bench, DECIDED)[-1]["due"], "EVO-006: no reading is due after six days")
    bench.check(len(common.traced(bench, READING_STARTED)) == started, "EVO-006: nothing is read")
    bench.check(content(bench) == before, "EVO-006: the file stays as it is")


def launches_after_a_week(bench: Bench) -> None:
    """EVO-005, EVO-008."""
    bench.stop_app()
    bench.advance_clock(SECONDS_PER_DAY)
    bench.root("sync; echo 3 > /proc/sys/vm/drop_caches")
    ended = len(common.traced(bench, READING_ENDED))
    launch(bench, DECIDED)
    wait_traced(bench, READING_ENDED, ended, "the launch takes a reading")
    end = [event for event in common.journal(bench) if event["fields"].get("message") == READING_ENDED][-1]
    span = end["span"]
    bench.check(
        (span["trigger"], span["threads"]) == ("Launch", WEEKLY_THREADS),
        "EVO-005: the launch takes the reading, on two threads",
    )
    bench.check(len(common.read_store(bench, FILE)["readings"]) == 2, "EVO-005: two readings are kept")
    bench.log(f"EVO-008: disk cache dropped, the reading takes {end['fields']['elapsed']}")


def run(bench: Bench) -> None:
    common.write_store(bench, "dashboard.json", {"version": 1, "widgets": [{"kind": "folders", "size": "small"}]})
    starts(bench)
    lists(bench)
    shows_the_largest(bench)
    reads_a_folder_again(bench)
    stops(bench)
    launches_unfollowed(bench)
    launches_before_a_week(bench)
    launches_after_a_week(bench)
