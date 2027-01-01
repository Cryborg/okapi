"""Startup: a service added to the system is listed with the command that turns it, and that command holds.

None of the system's own is listed; a database server is once installed, with its package
and its memory (DEM-010). Its command copied and run in a terminal, the line
says it off as the window comes back; the machine restarted, then the package
installed again, it stays off (DEM-011). The other command turns it back on,
and it runs after a restart (DEM-012). Docker, which its socket would start,
is turned with it (DEM-013).
"""

from __future__ import annotations

import shlex
import time

from okapivm import common, startup
from okapivm.bench import Bench, ScenarioFailure

TAGS = ["startup", "network"]

DOCKER_TITLE = "Docker Application Container Engine"
DOCKER_UNITS = ("docker.service", "docker.socket")
# What the bench's image adds to the system (`guest/provision.sh`), with what it
# brings, and the SSH server of the cloud image, which no desktop comes with;
# what one system alone has more is its `bench_packages`.
BENCH_PACKAGES = {"auditd", "containerd", "docker.io", "nfs-kernel-server", "openssh-server", "rpcbind"}
APT = "DEBIAN_FRONTEND=noninteractive apt-get install --yes"
STATE_SECONDS = 60


def package_of(line: str) -> str:
    return line.split(", ")[1]


def owner(bench: Bench, unit: str) -> str:
    """The package that holds `unit`: on Ubuntu 24.04, not the one asked for but the one it brings."""
    return bench.root(f"dpkg-query --search '*/systemd/system/{unit}'").split(":")[0]


def state(bench: Bench, question: str, unit: str) -> str:
    return bench.root(shlex.join(["systemctl", question, unit]), check=False).strip()


def wait_active(bench: Bench, unit: str, what: str) -> None:
    deadline = time.monotonic() + STATE_SECONDS
    while (found := state(bench, "is-active", unit)) != "active":
        if time.monotonic() > deadline:
            raise ScenarioFailure(f"{what} ({unit}: {found})")
        time.sleep(startup.POLL_SECONDS)


def open_page(bench: Bench) -> None:
    bench.launch_app()
    # After a restart, Debian's GNOME shows its overview once it answers already.
    bench.desktop.opened(bench)
    common.open_screen(bench, startup.PAGE)
    bench.ui.wait(startup.SERVICES, role="list-box")


def run_in_terminal(bench: Bench, command: str) -> None:
    """A terminal over Okapi's window while `command` runs, then closed."""
    bench.user(shlex.join(["systemd-run", "--user", "--quiet",
                           *(f"--setenv={name}={value}" for name, value in bench.desktop.display.items()),
                           "gnome-terminal", "--wait"]))
    time.sleep(startup.SETTLE_SECONDS)
    bench.screenshot("terminal")
    bench.root(command)
    bench.user(shlex.join(["pkill", "--full", "gnome-terminal-server"]))


def turn(bench: Bench, title: str, units: tuple[str, ...], verb: str, said: str) -> None:
    """The command copied from the line and run; the line then says `said`."""
    command = startup.copied_command(bench, title)
    bench.check(command == f"sudo systemctl {verb} {' '.join(units)}", f"the line gives the command ({command!r})")
    run_in_terminal(bench, command)
    deadline = time.monotonic() + STATE_SECONDS
    while not any(line.startswith(f"{title}, ") and line.endswith(said) for line in startup.services(bench)):
        if time.monotonic() > deadline:
            raise ScenarioFailure(f"the line never said {said}: {startup.services(bench)}")
        time.sleep(startup.POLL_SECONDS)


def run(bench: Bench) -> None:
    system = bench.machine.home.system
    package, units = system.database_package, system.database_units
    unit = units[0]
    open_page(bench)
    before = startup.services(bench)
    bench.screenshot("avant")
    bench.check({package_of(line) for line in before} <= BENCH_PACKAGES | system.bench_packages,
                f"DEM-010: none of the system's own services is listed ({before})")
    bench.stop_app()

    bench.root(f"apt-get update && {APT} {package}")
    common.provide(bench, "gnome-terminal", "gnome-terminal")
    title = bench.root(shlex.join(["systemctl", "show", "--property=Description", "--value", unit])).strip()
    holder = owner(bench, unit)
    open_page(bench)
    bench.screenshot("base-de-donnees")
    lines = [line for line in startup.services(bench) if line.startswith(f"{title}, ")]
    bench.check(len(lines) == 1 and package_of(lines[0]) == holder and "Mo en mémoire" in lines[0]
                and lines[0].endswith("activé"),
                f"DEM-010: {title} is listed with its package and its memory ({lines})")

    turn(bench, title, units, "disable", "coupé")
    turn(bench, DOCKER_TITLE, DOCKER_UNITS, "disable", "coupé")
    bench.screenshot("coupe")
    startup.reboot(bench)
    bench.check(state(bench, "is-active", unit) == "inactive",
                "DEM-011: turned off, it does not run after a restart")
    bench.check(all(state(bench, "is-active", docker_unit) == "inactive" for docker_unit in DOCKER_UNITS),
                "DEM-013: turned off, neither Docker nor its socket runs after a restart")
    bench.root(f"{APT} --reinstall {holder}")
    bench.check(state(bench, "is-enabled", unit) == "disabled", "DEM-011: its package installed again, it stays off")

    open_page(bench)
    turn(bench, title, units, "enable", "activé")
    turn(bench, DOCKER_TITLE, DOCKER_UNITS, "enable", "activé")
    startup.reboot(bench)
    wait_active(bench, unit, "DEM-012: turned back on, it does not run after a restart")
    for docker_unit in DOCKER_UNITS:
        wait_active(bench, docker_unit, "DEM-013: turned back on, it does not run after a restart")
