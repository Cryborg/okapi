"""Orca says the line the keyboard reaches in the long lists, on a second visit too.

Duplicates, Large files, Downloads, Applications, its leftovers and its old
versions, Disk history, Disk usage, Monitor, Activity: enough lines for each
list to scroll. Down, Up, End, Home, then Space in the first three: after each
key, Orca's own journal holds the words of the line reached. Each screen is
left and opened again: its lines come back as new ones, which Orca must not
hold for dead. The choices of a filter's menu are said too (CLV-010). In the
monitor, without End, the line of the keyboard keeps its words until a key is
pressed, and Orca does not say it again by itself (CLV-011).
"""

from __future__ import annotations

import re
import shlex
import time
from collections.abc import Callable
from dataclasses import dataclass

from okapivm import apps, common
from okapivm.bench import Bench, ScenarioFailure
from scenarios import _user_files as files
from scenarios import monitor, storage_history

TAGS = ["keyboard", "orca", "duplicates", "large-files", "downloads", "apps", "leftovers", "old-versions",
        "storage-history", "disk-usage", "monitor", "history"]

ORCA_UNIT = "okapi-vm-orca"
ORCA_LOG = "/home/tester/orca.log"
SPEECH = re.compile(r"SPEECH OUTPUT: '(.*)'")
SPEECH_TIMEOUT_SECONDS = 20
POLL_SECONDS = 0.5
# What Orca says of a box, checked or not, once it changes.
BOX_CHANGED = re.compile(r"coché")

GROUPS = 12
LARGE_FILES = 27
# Above the smallest duplicate and the smallest large file; each size its own,
# so that the order of the lists is known.
SMALLEST_COPY_MEBIBYTES = 2
SMALLEST_LARGE_MEBIBYTES = 55
DOWN = 8
UP = 3
# More than Tab has stops in a window.
TAB_STOPS = 60
KIND = "Type"
LINE_ROLES = ("check-box", "list-item")

DOWNLOADS = "Téléchargements"
DOWNLOADED = 27
SMALLEST_DOWNLOAD_KIBIBYTES = 100
# Past the month the screen shows first.
DOWNLOADS_AGE_SECONDS = 40 * 24 * 3600
# Beside the applications of the base image.
PACKAGES = [common.Package(f"okapi-vm-app-{rank:02}") for rank in range(12)]
INSTALLED_TAB = "Installées"
UNNEEDED = [common.Package(f"okapi-vm-unneeded-{rank:02}", application=False) for rank in range(20)]
OLD_VERSIONS = "Anciennes versions"
UNNEEDED_ROW = "^okapi-vm-unneeded-"
LEFTOVER_FOLDERS = [f"~/snap/okapi-vm-gone-{rank:02}" for rank in range(20)]
# Each lost its own size, so that the order of the list is known; the analysis
# of the home folder, which finds none of them, leaves their lines.
SHRUNK_FOLDERS = 20
WHOLE_DISK_ROW = "^Disque entier, "
SMALLEST_SHRUNK_MEGABYTES = 500
SHRUNK_STEP_MEGABYTES = 100
SHRUNK_TO_MEGABYTES = 200
MEGABYTE = 1_000_000
# The folder of the large files: as many lines, each a fair share of it.
LARGE_FOLDER = "^Vidéos, "
LARGE_FILE = "^long-"
ACTIVITY = "Activité"
OPERATIONS = 27
HOUR_SECONDS = 3600
BURSTS = "okapi-bursts"
# Of one process, at work then at rest: its figures change from one reading to the next.
BURSTS_CODE = """import time
while True:
    end = time.monotonic() + 1.3
    while time.monotonic() < end:
        pass
    time.sleep(1)
"""
# Among the busiest: the desktop and Orca may come before it.
BUSIEST = 10
# Several readings, and well after the lines would be sorted again.
QUIET_SECONDS = 10
KEYS_PRESSED = 5


class Orca:
    """The screen reader, and what it said since the last key."""

    def __init__(self, bench: Bench) -> None:
        self.bench = bench
        self.mark = 0
        bench.user(shlex.join([
            "systemd-run", "--user", "--quiet", f"--unit={ORCA_UNIT}",
            *(f"--setenv={name}={value}" for name, value in bench.desktop.display.items()),
            # On a terminal Orca writes its journal line by line; in a file, by blocks that come late.
            "script", "--quiet", "--flush", "--command", "orca --replace --debug-file=/dev/tty", ORCA_LOG,
        ]))
        self.wait_said(re.compile("."), "Orca speaks")

    def key(self, key: str) -> None:
        self.forget()
        self.bench.key(key)

    def forget(self) -> None:
        self.mark = int(self.bench.user(f"stat --format=%s -- {ORCA_LOG}"))

    def said(self) -> list[str]:
        # Orca makes its file once it runs.
        log = self.bench.user(f"tail --bytes=+{self.mark + 1} -- {ORCA_LOG}", check=False)
        return SPEECH.findall(log)

    def wait_said(self, words: re.Pattern[str], message: str) -> None:
        deadline = time.monotonic() + SPEECH_TIMEOUT_SECONDS
        said = self.said()
        while not any(words.search(speech) for speech in said):
            if time.monotonic() > deadline:
                raise ScenarioFailure(f"{message}: not said, Orca said {said}")
            time.sleep(POLL_SECONDS)
            said = self.said()
        self.bench.log(f"ok: {message}")


@dataclass(frozen=True)
class Screen:
    """A list to walk: how to show it, the first time and once left, whether its lines are
    boxes, and whether its end stays the same."""

    name: str
    first: Callable[[Bench], None]
    again: Callable[[Bench], None]
    boxes: bool = False
    steady: bool = True


def current(bench: Bench, roles: tuple[str, ...] = LINE_ROLES) -> str | None:
    """The words of the line that has the focus, in the list of the screen."""
    focused = [node["name"] for node in bench.ui.find(state="focused") if node["role"] in roles]
    return focused[0] if focused else None


def reach_list(bench: Bench, *, boxes: bool) -> None:
    """Tab until a line has the focus; none needed where the list takes it by itself."""
    # The box that checks them all, above the leftovers, is no line.
    roles = LINE_ROLES if boxes else ("list-item",)
    for _ in range(TAB_STOPS):
        # A screen just shown gives it a moment later.
        time.sleep(POLL_SECONDS)
        if current(bench, roles) is not None:
            return
        bench.key("Tab")
    raise ScenarioFailure(f"no line reached in {TAB_STOPS} Tab")


def move(bench: Bench, orca: Orca, key: str, where: str) -> str:
    """Presses `key`, which leads to another line: Orca says that one."""
    before = current(bench)
    orca.key(key)
    deadline = time.monotonic() + SPEECH_TIMEOUT_SECONDS
    while (reached := current(bench)) in (before, None):
        if time.monotonic() > deadline:
            raise ScenarioFailure(f"{where}: {key} left the keyboard on {before!r}")
        time.sleep(POLL_SECONDS)
    orca.wait_said(re.compile(re.escape(reached)), f"CLV-010: {where}, {key}: {reached!r}")
    return reached


def walk(bench: Bench, orca: Orca, where: str, *, boxes: bool, steady: bool) -> None:
    reach_list(bench, boxes=boxes)
    end = ["End", "Up"] if steady else []
    for key in ["Down"] * DOWN + ["Up"] * UP + end + ["Home", "Down", "Down"]:
        move(bench, orca, key, where)
    if not boxes:
        return
    # The third line of each list is a box that can change: of two copies, the first is kept.
    for _ in range(2):
        orca.key("Space")
        orca.wait_said(BOX_CHANGED, f"CLV-010: {where}, Space")


def figures_kept_until_a_key(bench: Bench, orca: Orca) -> None:
    """CLV-011, in the monitor's list."""
    # Two keys at least, for Orca to be done with what came before.
    move(bench, orca, "Down", monitor.PAGE)
    line = move(bench, orca, "Home", monitor.PAGE)
    for _ in range(BUSIEST):
        if line.startswith(f"{BURSTS},"):
            break
        line = move(bench, orca, "Down", monitor.PAGE)
    bench.check(line.startswith(f"{BURSTS},"), f"{BURSTS} is among the busiest")
    orca.forget()
    time.sleep(QUIET_SECONDS)
    said = [speech for speech in orca.said() if BURSTS in speech]
    bench.check(not said and current(bench) == line, f"CLV-011: untouched, the line keeps its words, unsaid ({said})")
    # Not waited for in Orca's journal: from its version 50, it does not say a name so close to the last.
    now = line
    for _ in range(KEYS_PRESSED):
        # Nothing to unfold: it only takes the figures of now.
        orca.key("Enter")
        time.sleep(monitor.READING_SECONDS)
        now = current(bench) or ""
        if now != line:
            break
    bench.check(now != line and now.startswith(f"{BURSTS},"), f"CLV-011: a key takes the figures of now ({now!r})")


def filter_menu(bench: Bench, orca: Orca) -> None:
    """The choices of a filter, which do not say their index: followed by their place."""
    orca.forget()
    bench.ui.click(KIND, role="combo-box")
    bench.ui.wait(KIND, role="list-box")
    choices = [node["name"] for node in bench.ui.find(role="list-item")]
    orca.wait_said(re.compile(re.escape(choices[0])), f"CLV-010: filter opened: {choices[0]!r}")
    for key, place in (("Down", 1), ("Down", 2), ("Up", 1), ("End", -1), ("Home", 0)):
        orca.key(key)
        orca.wait_said(re.compile(re.escape(choices[place])), f"CLV-010: filter, {key}: {choices[place]!r}")
    bench.key("Escape")
    bench.ui.wait(KIND, role="list-box", gone=True)


def plant(bench: Bench) -> None:
    for group in range(GROUPS):
        name = f"double-{group:02}.bin"
        files.random_file(bench, f"{files.HOME}/Documents/{name}",
                          (SMALLEST_COPY_MEBIBYTES + GROUPS - group) * files.MEBIBYTE,
                          f"{files.HOME}/Images/{name}")
    bench.user(" && ".join(
        f"fallocate -l {(SMALLEST_LARGE_MEBIBYTES + LARGE_FILES - rank) * files.MEBIBYTE} -- "
        f"{common.shell_path(f'{files.HOME}/Vidéos/long-{rank:02}.iso')}" for rank in range(LARGE_FILES)))
    bench.log(f"{GROUPS} groups of two copies, {LARGE_FILES} large files")
    # Each size its own: no duplicates among them.
    bench.user(" && ".join(
        f"fallocate -l {(SMALLEST_DOWNLOAD_KIBIBYTES + rank) * 1024} -- "
        f"{common.shell_path(f'{files.HOME}/{DOWNLOADS}/download-{rank:02}.pdf')}" for rank in range(DOWNLOADED)))
    for package in (*PACKAGES, *UNNEEDED):
        common.build_deb(bench, package)
    common.install_deb(bench, *PACKAGES, *UNNEEDED)
    apps.mark_automatic(bench, *(package.name for package in UNNEEDED))
    common.plant(bench, common.Files(bench.accounts.admin.name, [f"{folder}/data.bin" for folder in LEFTOVER_FOLDERS],
                                     size=1024), age_seconds=DOWNLOADS_AGE_SECONDS)
    now = int(bench.user("date +%s"))
    common.write_store(bench, common.HISTORY, [
        {"version": 1, "kind": apps.UNINSTALL_KIND, "time": now - (OPERATIONS - rank) * HOUR_SECONDS, "source": "deb",
         "name": f"Appli {rank:02}", "packages": [f"appli-{rank:02}"], "freedBytes": 1_000_000, "dataRemoved": False}
        for rank in range(OPERATIONS)])
    today = now // storage_history.SECONDS_PER_DAY
    common.write_store(bench, storage_history.FILE, {
        "version": 1,
        "readings": [storage_history.reading(today - storage_history.DAYS_BEFORE, 58),
                     storage_history.reading(today, 50)],
        "folders": {
            f"suivi-{rank:02}": [(SMALLEST_SHRUNK_MEGABYTES + rank * SHRUNK_STEP_MEGABYTES) * MEGABYTE,
                                 SHRUNK_TO_MEGABYTES * MEGABYTE]
            for rank in range(SHRUNK_FOLDERS)},
    })


def open_downloads(bench: Bench) -> None:
    common.open_screen(bench, DOWNLOADS)
    bench.ui.wait(pattern="^download-", role="check-box")


def open_applications(bench: Bench) -> None:
    """Back from the leftovers: a click on the tab already shown changes nothing, which the driver refuses."""
    apps.open_page(bench)
    bench.ui.click(INSTALLED_TAB, role=apps.TAB)


def open_leftovers(bench: Bench) -> None:
    apps.open_tab(bench, apps.LEFTOVERS_TAB, apps.LEFTOVERS_SHOWN)


def open_old_versions(bench: Bench) -> None:
    apps.open_tab(bench, apps.OLD_VERSIONS_TAB, apps.OLD_VERSIONS_SHOWN)
    bench.ui.wait(pattern=UNNEEDED_ROW, role="list-item")


def open_history(bench: Bench) -> None:
    common.open_screen(bench, storage_history.PAGE)
    # Always first: real folders may push the planted ones out of view.
    bench.ui.wait(pattern=WHOLE_DISK_ROW, role="list-item")


def analyze_disk(bench: Bench) -> None:
    storage_history.analyze_home(bench)
    bench.ui.wait(pattern=LARGE_FOLDER, role="list-item")
    bench.ui.click(pattern=LARGE_FOLDER, role="list-item")
    bench.ui.wait(pattern=LARGE_FILE, role="list-item")


def open_disk(bench: Bench) -> None:
    common.open_screen(bench, storage_history.DISK_USAGE)
    bench.ui.wait(pattern=LARGE_FILE, role="list-item")


def open_monitor(bench: Bench) -> None:
    common.open_screen(bench, monitor.PAGE)
    bench.ui.wait(pattern=rf"^{BURSTS}, ", role="list-item")


def open_activity(bench: Bench) -> None:
    common.open_screen(bench, ACTIVITY)


SCREENS = (
    *(Screen(name, lambda bench, name=name: files.search(bench, name),
             lambda bench, name=name: common.open_screen(bench, name), boxes=True)
      for name in (files.DUPLICATES, files.LARGE_FILES)),
    Screen(DOWNLOADS, open_downloads, open_downloads, boxes=True),
    Screen(apps.PAGE, apps.open_page, open_applications),
    Screen(apps.LEFTOVERS, open_leftovers, open_leftovers),
    Screen(OLD_VERSIONS, open_old_versions, open_old_versions),
    Screen(storage_history.PAGE, open_history, open_history),
    Screen(storage_history.DISK_USAGE, analyze_disk, open_disk),
    # Programs that last a moment, the bench's own among them, come and go at its end.
    Screen(monitor.PAGE, open_monitor, open_monitor, steady=False),
    Screen(ACTIVITY, open_activity, open_activity),
)


def run(bench: Bench) -> None:
    plant(bench)
    # Named after its link by the kernel.
    bench.user(f"ln -s /usr/bin/python3 {common.shell_path(f'~/{BURSTS}')}")
    common.open_in_scope(bench, bench.desktop.scope_unit(BURSTS), [common.expand_home(bench, f"~/{BURSTS}"), "-c", BURSTS_CODE])
    orca = Orca(bench)
    bench.launch_app()
    for screen in SCREENS:
        screen.first(bench)
        walk(bench, orca, screen.name, boxes=screen.boxes, steady=screen.steady)
    for screen in SCREENS:
        screen.again(bench)
        walk(bench, orca, f"{screen.name}, back", boxes=screen.boxes, steady=screen.steady)
    open_monitor(bench)
    reach_list(bench, boxes=False)
    figures_kept_until_a_key(bench, orca)
    common.open_screen(bench, files.LARGE_FILES)
    filter_menu(bench, orca)
    bench.screenshot("orca")
