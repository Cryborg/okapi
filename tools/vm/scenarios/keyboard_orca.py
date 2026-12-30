"""Orca says the line the keyboard reaches in Duplicates and Large files, on a second visit too.

Enough files for both lists to scroll, more than one screen each. Down, Up,
End, Home, then Space on a box: after each key, Orca's own journal holds the
words of the line reached. Each screen is left and opened again: its lines
come back as new ones, which Orca must not hold for dead. The choices of a
filter's menu are said too (CLV-010).
"""

from __future__ import annotations

import re
import shlex
import time

from okapivm import common
from okapivm.bench import WAYLAND_DISPLAY, Bench, ScenarioFailure
from scenarios import _user_files as files

TAGS = ["keyboard", "orca", "duplicates", "large-files"]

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
KIND = "Type"
LINE_ROLES = ("check-box", "list-item")


class Orca:
    """The screen reader, and what it said since the last key."""

    def __init__(self, bench: Bench) -> None:
        self.bench = bench
        self.mark = 0
        bench.user(shlex.join([
            "systemd-run", "--user", "--quiet", f"--unit={ORCA_UNIT}", f"--setenv=WAYLAND_DISPLAY={WAYLAND_DISPLAY}",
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


def current(bench: Bench) -> str | None:
    """The words of the line chosen in the list of the screen."""
    chosen = [node["name"] for node in bench.ui.find(state="selected") if node["role"] in LINE_ROLES]
    if len(chosen) > 1:
        raise ScenarioFailure(f"several lines chosen: {chosen}")
    return chosen[0] if chosen else None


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


def walk(bench: Bench, orca: Orca, where: str) -> None:
    for key in ["Down"] * DOWN + ["Up"] * UP + ["End", "Up", "Home", "Down", "Down"]:
        move(bench, orca, key, where)
    # The third line of each list is a box that can change: of two copies, the first is kept.
    for _ in range(2):
        orca.key("Space")
        orca.wait_said(BOX_CHANGED, f"CLV-010: {where}, Space")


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


def run(bench: Bench) -> None:
    plant(bench)
    orca = Orca(bench)
    bench.launch_app()
    for screen in (files.DUPLICATES, files.LARGE_FILES):
        files.search(bench, screen)
        walk(bench, orca, screen)
    for screen in (files.DUPLICATES, files.LARGE_FILES):
        common.open_screen(bench, screen)
        walk(bench, orca, f"{screen}, back")
    filter_menu(bench, orca)
    bench.screenshot("orca")
