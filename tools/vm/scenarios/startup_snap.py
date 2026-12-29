"""Startup: a snap that starts with the session, turned off, back on, and still off once updated.

Needs the machine's network, for a base that has a shell. The snap declares
its file, kept in its own folder of its revision; snapd starts it (DEM-008).
Updated while off, its new revision takes the choice along (DEM-009).
"""

from __future__ import annotations

import shlex

from okapivm import common, startup
from okapivm.bench import Bench

TAGS = ["startup", "snap", "network"]

BASE = "core24"
NAME = "okapi-vm-starter"
TITLE = "Lanceur"
FILE = f"{NAME}.desktop"
MARK = f"~/snap/{NAME}/common/started"
PROGRAM = '#!/bin/sh\necho started >> "$SNAP_USER_COMMON/started"\nexec sleep infinity\n'
FOLDER = f"~/snap/{NAME}/current/.config/autostart"


def install(bench: Bench, version: str) -> None:
    """The snap at `version`, its base a real one: the bench's has no shell."""
    snap_yaml = (f"name: {NAME}\nversion: '{version}'\nbase: {BASE}\nsummary: {NAME}\n"
                 f"description: {NAME}, made by the test bench\nconfinement: strict\n"
                 f"apps:\n  {NAME}:\n    command: bin/{NAME}\n    autostart: {FILE}\n")
    built = common.pack_snap(bench, NAME, version, snap_yaml, {f"bin/{NAME}": PROGRAM}, executables=[f"bin/{NAME}"])
    bench.root(shlex.join(["snap", "install", "--dangerous", built]))


def started(bench: Bench) -> bool:
    return bool(common.present(bench, common.Files(bench.accounts.admin.name, [MARK])))


def new_session(bench: Bench) -> bool:
    """Whether snapd started the snap with a new session."""
    bench.user(f"rm -f -- {common.shell_path(MARK)}")
    startup.new_session(bench)
    return started(bench)


def run(bench: Bench) -> None:
    startup.install_witness(bench)
    bench.root(shlex.join(["snap", "install", BASE]))
    install(bench, "1.0")
    # Its first run makes its folders, as a user's does.
    bench.user(f"timeout 20 snap run {NAME}", check=False)
    bench.check(started(bench), "the snap runs")
    path = common.shell_path(f"{FOLDER}/{FILE}")
    bench.user(f"mkdir -p -- {common.shell_path(FOLDER)} && "
               f"printf %s {shlex.quote(startup.entry(TITLE, NAME, comment='Un snap'))} > {path}")
    bench.check(new_session(bench), "snapd starts the snap with the session")

    startup.open_page(bench)
    bench.screenshot("snap")
    bench.check(startup.is_on(bench, TITLE), "DEM-008: the snap's program is listed, on")
    startup.turn(bench, TITLE, on=False)
    bench.check(not new_session(bench), "DEM-008: turned off, snapd no longer starts it")
    startup.open_page(bench)
    startup.turn(bench, TITLE, on=True)
    bench.check(new_session(bench), "DEM-008: back on, snapd starts it")

    startup.open_page(bench)
    startup.turn(bench, TITLE, on=False)
    bench.stop_app()
    # snapd updates no snap that runs.
    bench.user(f"systemctl --user stop 'snap.{NAME}.*'")
    install(bench, "2.0")
    bench.check(not new_session(bench), "DEM-009: updated while off, it still does not start")
    startup.open_page(bench)
    bench.check(not startup.is_on(bench, TITLE), "DEM-009: and is still said off")
    startup.turn(bench, TITLE, on=True)
    bench.check(new_session(bench), "DEM-009: back on, the new version starts")
