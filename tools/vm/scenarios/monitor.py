"""« Moniteur »: the program that takes the processor comes first, and leaving stops the readings.

A program keeps one processor busy: it leads the list with its share of the
whole processor, one over the number of processors. The page follows its own
sources, and another page pauses the thread that reads.
"""

from __future__ import annotations

import re

from okapivm import common
from okapivm.bench import Bench

TAGS = ["monitor"]

PAGE = "Moniteur"
BUSY = "okapi-busy"
BUSY_PROGRAM = f"~/{BUSY}"
# The rest of the machine takes its part, and the readings are two seconds apart.
TOLERANCE_PERCENT = 12
SHARE = r"^okapi-busy, processeur (\d+)(?:,(\d))? %, mémoire "


def share(bench: Bench) -> float:
    name = bench.ui.wait(pattern=SHARE, role="list-item")[0]["name"]
    whole, tenths = re.match(SHARE, name).groups()
    return int(whole) + int(tenths or 0) / 10


def run(bench: Bench) -> None:
    # Named after its file: a copy of the shell, looping.
    bench.user(f"cp /bin/dash {common.shell_path(BUSY_PROGRAM)}")
    program = common.expand_home(bench, BUSY_PROGRAM)
    common.open_in_scope(bench, common.scope_unit(BUSY), [program, "-c", "while :; do :; done"])
    processors = int(bench.user("nproc"))
    bench.launch_app()

    common.open_screen(bench, PAGE)
    bench.ui.wait(pattern=SHARE, role="list-item")
    # One more reading: the first counts all the program ran since it started.
    bench.user("sleep 3")
    expected = 100 / processors
    measured = share(bench)
    bench.check(abs(measured - expected) <= TOLERANCE_PERCENT,
                f"MON-001: one processor of {processors} is {expected:.0f} %, said {measured} %")
    first = bench.ui.find(role="list-item")[0]["name"]
    bench.check(first.startswith(f"{BUSY}, "), f"MON-001: it leads the list ({first!r})")
    for card in ("Processeur", "Mémoire", "Disques"):
        said = bench.ui.node(card, role="panel")["description"]
        bench.check(said not in ("", "Lecture en cours", "Indisponible"), f"MON-004: {card} is read ({said!r})")
    bench.screenshot("moniteur")

    paused = len(common.traced(bench, "dashboard sampler paused"))
    common.open_screen(bench, "Historique")
    bench.user("sleep 1")
    bench.check(len(common.traced(bench, "dashboard sampler paused")) == paused + 1,
                "MON-002: leaving the page stops the readings")
    bench.check(bool(common.traced(bench, "monitor shown: its readings alone")), "MON-003: the journal tells of the page")
