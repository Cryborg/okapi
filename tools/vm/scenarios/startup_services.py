"""Startup: a service added to Ubuntu is listed with the command that turns it, and that command holds.

None of Ubuntu's own is listed; MySQL is once installed, with its package
and its memory (DEM-010). Its command copied and run in a terminal, the line
says it off as the window comes back; the machine restarted, then the package
installed again, it stays off (DEM-011). The other command turns it back on,
and it runs after a restart (DEM-012).
"""

from __future__ import annotations

import shlex
import time

from okapivm import common, startup
from okapivm.bench import WAYLAND_DISPLAY, Bench, ScenarioFailure

TAGS = ["startup", "network"]

PACKAGE = "mysql-server"
UNIT = "mysql.service"
TITLE = "MySQL Community Server"
# What the bench's image adds to Ubuntu (`guest/provision.sh`), with what it brings.
BENCH_PACKAGES = {"auditd", "containerd", "docker.io", "nfs-common", "nfs-kernel-server"}
APT = "DEBIAN_FRONTEND=noninteractive apt-get install --yes"
TERMINAL = "okapi-vm-terminal"
STATE_SECONDS = 60


def package_of(line: str) -> str:
    return line.split(", ")[1]


def state(bench: Bench, question: str) -> str:
    return bench.root(shlex.join(["systemctl", question, UNIT]), check=False).strip()


def wait_state(bench: Bench, question: str, expected: str, what: str) -> None:
    deadline = time.monotonic() + STATE_SECONDS
    while (found := state(bench, question)) != expected:
        if time.monotonic() > deadline:
            raise ScenarioFailure(f"{what} ({question}: {found})")
        time.sleep(startup.POLL_SECONDS)


def open_page(bench: Bench) -> None:
    bench.launch_app()
    common.open_screen(bench, startup.PAGE)
    bench.ui.wait(pattern=startup.COMPONENTS)


def run_in_terminal(bench: Bench, command: str) -> None:
    """A terminal over Okapi's window while `command` runs, then closed."""
    bench.user(shlex.join(["systemd-run", "--user", "--quiet", f"--unit={TERMINAL}",
                           f"--setenv=WAYLAND_DISPLAY={WAYLAND_DISPLAY}", "gnome-terminal", "--wait"]))
    time.sleep(startup.SETTLE_SECONDS)
    bench.screenshot("terminal")
    bench.root(command)
    bench.user(shlex.join(["pkill", "--full", "gnome-terminal-server"]))


def turn(bench: Bench, verb: str, said: str) -> None:
    """The command copied from the line and run; the line then says `said`."""
    command = startup.copied_command(bench, TITLE)
    bench.check(command == f"sudo systemctl {verb} {UNIT}", f"the line gives the command ({command!r})")
    run_in_terminal(bench, command)
    deadline = time.monotonic() + STATE_SECONDS
    while not any(line.startswith(TITLE) and line.endswith(said) for line in startup.services(bench)):
        if time.monotonic() > deadline:
            raise ScenarioFailure(f"the line never said {said}: {startup.services(bench)}")
        time.sleep(startup.POLL_SECONDS)


def run(bench: Bench) -> None:
    open_page(bench)
    before = startup.services(bench)
    bench.screenshot("avant")
    bench.check({package_of(line) for line in before} <= BENCH_PACKAGES,
                f"DEM-010: none of Ubuntu's own services is listed ({before})")
    bench.stop_app()

    bench.root(f"apt-get update && {APT} {PACKAGE}")
    open_page(bench)
    bench.screenshot("mysql")
    lines = [line for line in startup.services(bench) if line.startswith(f"{TITLE}, ")]
    bench.check(len(lines) == 1 and package_of(lines[0]) == PACKAGE and "Mo en mémoire" in lines[0]
                and lines[0].endswith("activé"),
                f"DEM-010: MySQL is listed with its package and its memory ({lines})")

    turn(bench, "disable", "coupé")
    bench.screenshot("coupe")
    startup.reboot(bench)
    bench.check(state(bench, "is-active") == "inactive", "DEM-011: turned off, it does not run after a restart")
    bench.root(f"{APT} --reinstall {PACKAGE}")
    bench.check(state(bench, "is-enabled") == "disabled", "DEM-011: its package installed again, it stays off")

    open_page(bench)
    turn(bench, "enable", "activé")
    startup.reboot(bench)
    wait_state(bench, "is-active", "active", "DEM-012: turned back on, it does not run after a restart")
