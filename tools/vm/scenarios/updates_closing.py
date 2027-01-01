"""Updates: the window closed while the system's installs, which ends without it.

The bench's suite offers a new version whose configuration takes a while. The
window closed meanwhile goes at once, Okapi's process stays until the update
ends, writes its one history line, then stops (MAJ-014).
"""

from __future__ import annotations

import time

from okapivm import common
from okapivm.bench import Bench
from scenarios import _updates as updates

TAGS = ["updates", "packagekit"]

PACKAGE = "okapi-slow"
NEW_VERSION = "2.0"
SYSTEM_BUTTON = "^Mettre à jour Système"
CLOSING_HARMLESS = "Fermer Okapi n'arrête pas la mise à jour."
# Longer than GNOME and Cinnamon wait before they say that a window does not answer (5 s).
CONFIGURING_SECONDS = 25
CLOSED_SECONDS = 8
INSTALL_TIMEOUT_SECONDS = 120


def okapi_runs(bench: Bench) -> bool:
    return bool(bench.root("pgrep --exact okapi-app", check=False).strip())


def update_lines(bench: Bench) -> list[dict]:
    return [line for line in common.read_store(bench, "history.jsonl") or [] if line.get("kind") == "update"]


def run(bench: Bench) -> None:
    updates.prepare(bench, common.Package(PACKAGE))
    slow = ("postinst", f"#!/bin/sh\nsleep {CONFIGURING_SECONDS}\n")
    updates.offer(bench, common.Package(PACKAGE, NEW_VERSION, scripts=(slow,)))
    bench.launch_app()
    common.open_screen(bench, updates.PAGE)
    updates.search_now(bench)

    bench.ui.click(pattern=SYSTEM_BUTTON, role="button")
    said = bench.ui.wait(CLOSING_HARMLESS, role="label", timeout=INSTALL_TIMEOUT_SECONDS)
    bench.screenshot("installation")
    bench.key("Alt+F4")
    bench.ui.wait(role="frame", gone=True, timeout=CLOSED_SECONDS)
    time.sleep(CLOSED_SECONDS)
    bench.screenshot("fenetre-fermee")
    shell = bench.shell.tree()
    bench.check(bool(said) and okapi_runs(bench) and "répond" not in shell,
                "MAJ-014: the window is gone, Okapi still runs and the desktop says nothing of it")
    bench.check(common.deb_version(bench, PACKAGE) == NEW_VERSION and not update_lines(bench),
                "MAJ-014: the window was closed before the end: dpkg at work, no history line yet")

    code = bench.app_exit_code(timeout=INSTALL_TIMEOUT_SECONDS)
    status = bench.root(f"dpkg-query --show --showformat='${{Status}} ${{Version}}' {PACKAGE}").strip()
    lines = update_lines(bench)
    bench.check(code == 0 and status == f"install ok installed {NEW_VERSION}",
                f"MAJ-014: the package is installed and Okapi stopped on its own ({status}, code {code})")
    bench.check(len(lines) == 1 and lines[0]["done"] is True
                and [(package["name"], package["version"], package["previousVersion"], package["done"])
                     for package in lines[0]["packages"]] == [(PACKAGE, NEW_VERSION, "1.0", True)],
                f"MAJ-014: one line in the history, its update done ({lines})")
