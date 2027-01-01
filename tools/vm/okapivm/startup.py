"""Driving the Startup page: its list read, a program turned off or on, and
what the session really started. A program of the bench writes a line in its
account's home each time it starts; the witness, never turned, tells when the
session has started its own. The names are the interface's French texts."""

from __future__ import annotations

import shlex
import time

from . import common
from .bench import ROOT, SSH_READY_TIMEOUT_SECONDS, WAYLAND_DISPLAY, Bench, ScenarioFailure

PAGE = "Démarrage"
# How AT-SPI names a switch, and says it on.
SWITCH = "toggle-button"
CHECKED = "pressed"
ENABLED = "enabled"
COMPONENTS = "^Composants du système, "
TURN_OFF = "Couper"
COPY = "Copier"
SERVICES = "Lancés avec l'ordinateur"
SESSION_PROGRAMS = "Programmes"
# A service's line, its state last.
SERVICE = ", (activé|coupé)$"
SYSTEM_FOLDER = "/etc/xdg/autostart"
USER_FOLDER = "~/.config/autostart"
PROGRAMS = "/usr/local/bin"
MARKS = ".okapi-vm-started"
WITNESS = "okapi-vm-witness"
STARTED_SECONDS = 60
# After the witness: the session starts all of its own at once.
SETTLE_SECONDS = 10
POLL_SECONDS = 1


def marking_program(name: str) -> str:
    """A program that says it started, then waits."""
    return f'#!/bin/sh\necho started >> "$HOME/{MARKS}-{name}"\nexec sleep infinity\n'


def entry(title: str, program: str, *, comment: str = "", hidden: bool = False) -> str:
    return common.launcher(title, program, hidden=hidden) + (f"Comment={comment}\n" if comment else "")


def install_program(bench: Bench, name: str, title: str, *, comment: str = "", hidden: bool = False) -> None:
    """A program of the system started with the session, `name` its file and its command."""
    program = f"{PROGRAMS}/{name}"
    bench.root(common.write_files({program: marking_program(name),
                                   f"{SYSTEM_FOLDER}/{name}.desktop": entry(title, program, comment=comment,
                                                                            hidden=hidden)}, [program]))


def install_witness(bench: Bench) -> None:
    install_program(bench, WITNESS, "Temoin")


def marked(bench: Bench, name: str) -> bool:
    return bool(common.present(bench, common.Files(bench.accounts.admin.name, [f"~/{MARKS}-{name}"])))


def new_session(bench: Bench) -> None:
    """The session closed and opened again, until it has started its programs."""
    bench.stop_app()
    bench.user(f'rm -f -- "$HOME"/{MARKS}-*')
    # The user's systemd outlives the session here, held by the bench's own
    # connection: after a true logout it would read the files anew.
    bench.user("systemctl --user daemon-reload")
    bench.restart_session()
    deadline = time.monotonic() + STARTED_SECONDS
    while not marked(bench, WITNESS):
        if time.monotonic() > deadline:
            raise ScenarioFailure(f"the session did not start the witness within {STARTED_SECONDS} s")
        time.sleep(POLL_SECONDS)
    time.sleep(SETTLE_SECONDS)


def open_page(bench: Bench) -> None:
    bench.launch_app()
    common.open_screen(bench, PAGE)
    bench.ui.wait(pattern="^Temoin, ", role=SWITCH)


def pattern(title: str) -> str:
    return f"^{title}, "


def is_on(bench: Bench, title: str) -> bool:
    return CHECKED in bench.ui.node(pattern=pattern(title), role=SWITCH)["states"]


def can_turn(bench: Bench, title: str) -> bool:
    return ENABLED in bench.ui.node(pattern=pattern(title), role=SWITCH)["states"]


def turn(bench: Bench, title: str, *, on: bool) -> None:
    """The switch pressed, until it says `on`."""
    bench.ui.click(pattern=pattern(title), role=SWITCH)
    wait_turned(bench, title, on=on)


def wait_turned(bench: Bench, title: str, *, on: bool) -> None:
    deadline = time.monotonic() + STARTED_SECONDS
    while is_on(bench, title) != on:
        if time.monotonic() > deadline:
            raise ScenarioFailure(f"{title} never turned {'on' if on else 'off'}")
        time.sleep(POLL_SECONDS)


def scrolled_list(bench: Bench) -> str:
    """A list of the page to scroll it by: a system whose services Okapi does not tell has the session's alone."""
    return SERVICES if bench.ui.find(SERVICES, role="list-box") else SESSION_PROGRAMS


def open_components(bench: Bench) -> None:
    bench.ui.reveal(pattern=COMPONENTS, role="button", within=scrolled_list(bench))
    bench.ui.click(pattern=COMPONENTS, role="button")


def reveal(bench: Bench, title: str) -> dict:
    """The switch of `title`, the page scrolled until it shows: the services
    of the machine push the components below the window."""
    return bench.ui.reveal(pattern=pattern(title), role=SWITCH, within=scrolled_list(bench))


def read(bench: Bench, path: str, account: str | None = None) -> str:
    """A file's text, empty when absent."""
    quoted = common.shell_path(path)
    return bench.run_as(account or bench.accounts.admin.name, f"if [ -e {quoted} ]; then cat -- {quoted}; fi")


def system_file(bench: Bench, name: str) -> str:
    return bench.run_as(ROOT, shlex.join(["cat", f"{SYSTEM_FOLDER}/{name}.desktop"]))


def services(bench: Bench) -> list[str]:
    """The lines of « Lancés avec l'ordinateur », as the screen reader says them."""
    return [node["name"] for node in bench.ui.find(pattern=SERVICE)]


def copied_command(bench: Bench, title: str) -> str:
    """The command of the service `title`, taken by its button."""
    titles = [line.split(", ", 1)[0] for line in services(bench)]
    bench.ui.click(COPY, role="button", index=titles.index(title))
    return clipboard(bench)


def clipboard(bench: Bench) -> str:
    return bench.user(shlex.join(["env", f"WAYLAND_DISPLAY={WAYLAND_DISPLAY}", "wl-paste", "--no-newline"]),
                      check=False).strip()


def reboot(bench: Bench) -> None:
    """Restarts the machine, until GNOME is up again."""
    read_boot = "cat /proc/sys/kernel/random/boot_id"
    before = bench.root(read_boot)
    # The connection may end before its answer.
    bench.root("systemctl reboot", check=False)
    deadline = time.monotonic() + SSH_READY_TIMEOUT_SECONDS
    while bench.root(read_boot, check=False) in ("", before):
        if time.monotonic() > deadline:
            raise ScenarioFailure(f"the machine did not restart within {SSH_READY_TIMEOUT_SECONDS} s")
        time.sleep(POLL_SECONDS)
    bench.log("the machine restarted")
    bench.wait_for_desktop()
