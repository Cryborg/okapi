"""« Moniteur »: the program that takes the processor comes first, and leaving stops the readings.

A program keeps one processor busy: it leads the list with its share of the
whole processor, one over the number of processors. The page follows its own
sources, and another page pauses the thread that reads. A program the system
pushed to the swap keeps its memory.
"""

from __future__ import annotations

import re
import shlex

from okapivm import common
from okapivm.bench import Bench

TAGS = ["monitor"]

PAGE = "Moniteur"
READING_SECONDS = 2
BUSY = "okapi-busy"
BUSY_PROGRAM = f"~/{BUSY}"
# The rest of the machine takes its part, and the readings are two seconds apart.
TOLERANCE_PERCENT = 12
SHARE = r"^okapi-busy, processeur (\d+)(?:,(\d))? %, mémoire "
SWAP_FILE = "/okapi-swap"
SWAPPED = "okapi-swapped"
SWAPPED_PROGRAM = f"~/{SWAPPED}"
SWAPPED_MEGABYTES = 100
SWAPPED_MEMORY = r"^okapi-swapped, processeur .*, mémoire (\d+)(?:,\d)? Mo$"
RECLAIMED = "80M"
# Below what is reclaimed: the kernel may take a little of it elsewhere.
MOVED_KIBIBYTES = 60 * 1024
MOVE_TIMEOUT_SECONDS = 30


def share(bench: Bench) -> float:
    name = bench.ui.wait(pattern=SHARE, role="list-item")[0]["name"]
    whole, tenths = re.match(SHARE, name).groups()
    return int(whole) + int(tenths or 0) / 10


def wait_for_status(bench: Bench, field: str, kibibytes: int) -> None:
    """Until `field` of the swapped program's `/proc/<pid>/status` says `kibibytes` or more."""
    told = f"$(awk '/^{field}:/ {{ print $2 }}' /proc/$(pgrep -x {SWAPPED})/status)"
    bench.user(f"for second in $(seq {MOVE_TIMEOUT_SECONDS}); do "
               f'if [ "{told}" -ge {kibibytes} ]; then exit 0; fi; sleep 1; done; echo "{field}: {told}" >&2; exit 1')


def push_to_swap(bench: Bench) -> None:
    """A program that fills its memory, then most of it reclaimed by the kernel."""
    bench.root(f"fallocate -l 512M {SWAP_FILE} && chmod 600 {SWAP_FILE} && mkswap {SWAP_FILE} && swapon {SWAP_FILE}")
    # Named after its link by the kernel.
    bench.user(f"ln -s /usr/bin/python3 {common.shell_path(SWAPPED_PROGRAM)}")
    fill = f"import time; held = b'x' * ({SWAPPED_MEGABYTES} << 20); time.sleep(3600)"
    common.open_in_scope(bench, bench.desktop.scope_unit(SWAPPED), [common.expand_home(bench, SWAPPED_PROGRAM), "-c", fill])
    wait_for_status(bench, "VmRSS", SWAPPED_MEGABYTES * 1024)
    # A limit (`MemoryHigh`) set now would move nothing: the program sleeps, and asks for no more memory.
    group = bench.user(f"sed -n 's/^0:://p' /proc/$(pgrep -x {SWAPPED})/cgroup").strip()
    # The kernel answers EAGAIN when it reclaimed a little less than asked: what moved is measured below.
    bench.user(f"echo {RECLAIMED} > {shlex.quote(f'/sys/fs/cgroup{group}/memory.reclaim')}", check=False)
    wait_for_status(bench, "VmSwap", MOVED_KIBIBYTES)
    bench.log(bench.user(f"grep -E '^Vm(RSS|Swap):' /proc/$(pgrep -x {SWAPPED})/status"))


def run(bench: Bench) -> None:
    # Named after its file: a copy of the shell, looping.
    bench.user(f"cp /bin/dash {common.shell_path(BUSY_PROGRAM)}")
    program = common.expand_home(bench, BUSY_PROGRAM)
    common.open_in_scope(bench, bench.desktop.scope_unit(BUSY), [program, "-c", "while :; do :; done"])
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

    push_to_swap(bench)
    # Two more readings: the page shows the program once moved.
    bench.user("sleep 5")
    bench.ui.click("Mémoire", role="button")
    row = bench.ui.reveal(pattern=SWAPPED_MEMORY, role="list-item", within="Applications")["name"]
    bench.check(int(re.match(SWAPPED_MEMORY, row)[1]) >= SWAPPED_MEGABYTES,
                f"MON-005: a program in the swap keeps its memory ({row!r})")
    bench.screenshot("moniteur-echange")

    paused = len(common.traced(bench, "dashboard sampler paused"))
    common.open_screen(bench, "Activité")
    bench.user("sleep 1")
    bench.check(len(common.traced(bench, "dashboard sampler paused")) == paused + 1,
                "MON-002: leaving the page stops the readings")
    bench.check(bool(common.traced(bench, "monitor shown: its readings alone")), "MON-003: the journal tells of the page")
