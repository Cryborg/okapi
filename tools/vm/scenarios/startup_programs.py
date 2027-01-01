"""Startup: a program of the system turned off no longer starts with the session, and does once back on.

Turned off by a copy in the user's folder, the system's file untouched
(DEM-002), back on by the same copy (DEM-003). Its executable moved while it
is off, the session takes the system's file again: the page says it on, and turns
it off for good (DEM-004). A component asks first (DEM-005); a program
registered by a link stays as it is (DEM-006); a folder that cannot be
written is said (DEM-007).
"""

from __future__ import annotations

import shlex

from okapivm import common, startup
from okapivm.bench import Bench

TAGS = ["startup"]

PROGRAM = "okapi-vm-program"
TITLE = "Veilleur"
COMMENT = "Attend sans rien faire"
MOVED = f"{startup.PROGRAMS}/okapi-vm-program-moved"
COMPONENT = "okapi-vm-component"
COMPONENT_TITLE = "Rouage"
LINKED = "okapi-vm-linked"
LINKED_TITLE = "Raccourci"
LINKED_WORDS = "Raccourci, Inscrit par un lien : Okapi ne le modifie pas"
REFUSED = "n'a pas pu être"
COPY = f"{startup.USER_FOLDER}/{PROGRAM}.desktop"
NOT_PERMITTED = f"{TITLE} n'a pas pu être coupé : vous n'avez pas le droit de modifier son fichier de démarrage."


def run(bench: Bench) -> None:
    startup.install_witness(bench)
    startup.install_program(bench, PROGRAM, TITLE, comment=COMMENT)
    startup.install_program(bench, COMPONENT, COMPONENT_TITLE, hidden=True)
    target = f"~/{LINKED}.desktop"
    link = f"{startup.USER_FOLDER}/{LINKED}.desktop"
    program = f"{startup.PROGRAMS}/{startup.WITNESS}"
    bench.user(f"mkdir -p -- {common.shell_path(startup.USER_FOLDER)} && "
               f"printf %s {shlex.quote(startup.entry(LINKED_TITLE, program))} > {common.shell_path(target)} && "
               f"ln -s -- {common.shell_path(target)} {common.shell_path(link)}")
    given = startup.system_file(bench, PROGRAM)

    startup.new_session(bench)
    bench.check(startup.marked(bench, PROGRAM) and startup.marked(bench, COMPONENT),
                "the session starts the system's program and the component")

    startup.open_page(bench)
    bench.screenshot("liste")
    bench.check(bool(bench.ui.find(f"{TITLE}, {COMMENT}", role=startup.SWITCH)) and startup.is_on(bench, TITLE),
                "DEM-001: the program is listed on, with what its file says of it")
    bench.check(not bench.ui.find(pattern=startup.pattern(COMPONENT_TITLE)),
                "DEM-001: the components are folded")
    startup.turn(bench, TITLE, on=False)
    copy = startup.read(bench, COPY)
    bench.check("Hidden=true" in copy and startup.system_file(bench, PROGRAM) == given,
                f"DEM-002: turned off in the user's copy, the system's file untouched ({copy!r})")
    startup.new_session(bench)
    bench.check(not startup.marked(bench, PROGRAM), "DEM-002: turned off, the session no longer starts it")

    startup.open_page(bench)
    bench.check(not startup.is_on(bench, TITLE), "DEM-002: it is said off after a new launch")
    startup.turn(bench, TITLE, on=True)
    bench.check(startup.read(bench, COPY) == given, "DEM-003: back on, the copy is the system's file again")
    startup.new_session(bench)
    bench.check(startup.marked(bench, PROGRAM), "DEM-003: back on, the session starts it")

    startup.open_page(bench)
    startup.turn(bench, TITLE, on=False)
    bench.root(shlex.join(["mv", f"{startup.PROGRAMS}/{PROGRAM}", MOVED]))
    bench.root(common.write_files({f"{startup.SYSTEM_FOLDER}/{PROGRAM}.desktop":
                                   startup.entry(TITLE, MOVED, comment=COMMENT)}))
    startup.new_session(bench)
    bench.check(startup.marked(bench, PROGRAM), "DEM-004: its program moved, the session passes over the copy that is off")
    startup.open_page(bench)
    bench.check(startup.is_on(bench, TITLE), "DEM-004: the page says it on, as the session sees it")
    startup.turn(bench, TITLE, on=False)
    bench.check(MOVED in startup.read(bench, COPY), "DEM-004: turned off again, the copy follows the system's file")

    startup.open_components(bench)
    startup.reveal(bench, COMPONENT_TITLE)
    bench.ui.click(pattern=startup.pattern(COMPONENT_TITLE), role=startup.SWITCH)
    bench.ui.wait(f"Couper {COMPONENT_TITLE} ?")
    bench.screenshot("confirmation")
    bench.key("Escape")
    bench.ui.wait(f"Couper {COMPONENT_TITLE} ?", gone=True)
    bench.check(startup.is_on(bench, COMPONENT_TITLE), "DEM-005: Escape turns nothing off")
    bench.ui.click(pattern=startup.pattern(COMPONENT_TITLE), role=startup.SWITCH)
    bench.ui.click(startup.TURN_OFF, role="button")
    startup.wait_turned(bench, COMPONENT_TITLE, on=False)

    startup.reveal(bench, LINKED_TITLE)
    linked = bench.ui.node(LINKED_WORDS, role=startup.SWITCH)
    bench.check(not startup.can_turn(bench, LINKED_TITLE), "DEM-006: the switch of a link is greyed")
    before = startup.read(bench, target)
    x, y, width, height = linked["extents"]
    bench.click_at(*bench.ui.center({"extents": [x + width - 2 * height // 3, y, height // 3, height]}))
    bench.check(startup.is_on(bench, LINKED_TITLE) and not bench.ui.find(pattern=REFUSED),
                "DEM-006: a click on it does nothing")
    startup.new_session(bench)
    # Written by a renaming, a file would take the link's place, its target untouched.
    pointed = bench.user(f"readlink -- {common.shell_path(link)}").strip()
    bench.check(pointed.endswith(f"/{LINKED}.desktop") and startup.read(bench, target) == before,
                f"DEM-006: a program registered by a link is left as it is ({pointed!r})")
    bench.check(not startup.marked(bench, PROGRAM) and not startup.marked(bench, COMPONENT),
                "DEM-004, DEM-005: neither starts any more")

    startup.open_page(bench)
    startup.turn(bench, TITLE, on=True)
    folder = common.shell_path(startup.USER_FOLDER)
    bench.user(f"chmod a-w -- {folder}")
    bench.ui.click(pattern=startup.pattern(TITLE), role=startup.SWITCH)
    bench.ui.wait(NOT_PERMITTED)
    bench.screenshot("refus")
    bench.check(startup.is_on(bench, TITLE) and startup.can_turn(bench, TITLE),
                "DEM-007: a folder that cannot be written is said, the switch left on and ready")
    bench.user(f"chmod u+w -- {folder}")
