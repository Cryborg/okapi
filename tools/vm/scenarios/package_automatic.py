"""Package: its timer cleans by itself, once agreed to, and goes with it.

Needs `run --deb`. The session opened again, the timer is there without
anyone turning it on; without a consent, its service writes nothing. With
one, given by the switch of the settings, a pass stopped halfway leaves no
failure and a history line that says exactly what went, which the history
screen names; then the timer makes up for a missed week and cleans the rest.
Masked, the timer waits no more; the package removed, none of its files stays
(PKG-005 to PKG-010).
"""

from __future__ import annotations

import shlex
import time

from okapivm import common
from okapivm.bench import Bench, ScenarioFailure

from scenarios import cli_automatic

TAGS = ["package", "cli", "settings"]

UNITS = "/usr/lib/systemd/user"
TIMER = "okapi-automatic.timer"
SERVICE = "okapi-automatic.service"
LINK = f"{UNITS}/timers.target.wants/{TIMER}"
INSTALLED = common.Files(common.ROOT, [f"{UNITS}/{TIMER}", f"{UNITS}/{SERVICE}", LINK])
# The timer's own drop-in and stamp, in the user's home.
DROP_IN = f"~/.config/systemd/user/{TIMER}.d/okapi-vm.conf"
STAMP = f"~/.local/share/systemd/timers/stamp-{TIMER}"
MISSED = "8 days ago"
CATCH_UP_SECONDS = 60
POLL_SECONDS = 1

# `ExecMainCode` of a process that ended by itself (CLD_EXITED): 0 without a pass, 2 when a signal killed it.
EXITED = "1"
INTERRUPTED = "130"
AGING_SECONDS = 40 * 24 * 60 * 60
# Each an entry of its own for the Cleaner, enough of them for a pass to be
# stopped before its end.
MANY = "~/.cache/vlc"
MANY_COUNT = 40_000
STOPPING_SECONDS = 120

SWITCH = "Nettoyage automatique"
AGREE = "Activer"
HISTORY_PAGE = "Activité"
HISTORY_ITEM_PATTERN = r"^Nettoyage automatique, .+ libérés"
CONSENT_SECONDS = 10
MASKED_SECONDS = 10


def systemctl(bench: Bench, *arguments: str, check: bool = True) -> str:
    return bench.user(shlex.join(["systemctl", "--user", *arguments]), check=check).strip()


def ended(bench: Bench) -> dict[str, str]:
    """How the service's last pass ended, as systemd sees it."""
    shown = systemctl(bench, "show", SERVICE, "--property=ActiveState,Result,ExecMainCode,ExecMainStatus")
    return dict(line.split("=", 1) for line in shown.splitlines())


def cleanings(bench: Bench) -> list[dict]:
    """The history's lines, the deletion logs left out."""
    return [line for line in cli_automatic.history(bench) if line.get("kind") != common.DELETIONS]


def left(bench: Bench) -> set[str]:
    return set(bench.user(f"ls -U -- {common.shell_path(MANY)}").split())


def loaded_at_login(bench: Bench) -> None:
    common.check_kept(bench, INSTALLED)
    shown = bench.root(shlex.join(["stat", "--format=%U:%G %a", *INSTALLED.paths[:2]])).splitlines()
    target = bench.root(shlex.join(["readlink", LINK])).strip()
    bench.check(shown == ["root:root 644"] * 2 and target == f"../{TIMER}",
                f"PKG-005: both units are root's, the link relative ({shown}, {target})")
    bench.restart_session(manager=True)
    timers = systemctl(bench, "list-timers", "--no-pager")
    bench.check(TIMER in timers and SERVICE in timers, f"PKG-005: the timer waits, nobody turned it on ({timers})")
    systemctl(bench, "start", SERVICE)
    result = ended(bench)
    state = bench.user(f"ls -A -- {common.shell_path(common.STATE_DIRECTORY)} 2>/dev/null", check=False)
    bench.check(result == {"ActiveState": "inactive", "Result": "success", "ExecMainCode": EXITED,
                           "ExecMainStatus": "0"} and not state and len(left(bench)) == MANY_COUNT,
                f"PKG-005: without a consent, the service succeeds, writes and removes nothing ({result}, {state!r})")


def stopped_halfway(bench: Bench) -> None:
    before = left(bench)
    folder = common.shell_path(MANY)
    bench.user(f"systemctl --user start --no-block {SERVICE} && timeout {STOPPING_SECONDS} sh -c "
               + shlex.quote(f'until [ "$(ls -U -- {folder} | wc -l)" -lt {len(before)} ]; do :; done')
               + f" && systemctl --user stop {SERVICE}")
    after = left(bench)
    gone = before - after
    result = ended(bench)
    bench.check(bool(gone) and bool(after), f"PKG-006: the pass was stopped halfway ({len(gone)} gone, {len(after)} left)")
    bench.check(result == {"ActiveState": "inactive", "Result": "success", "ExecMainCode": EXITED,
                           "ExecMainStatus": INTERRUPTED},
                f"PKG-006: stopped, the service is no failure ({result})")
    lines = cleanings(bench)
    bench.check(len(lines) == 1 and lines[0].get("automatic") is True and lines[0]["removed"] >= len(gone),
                f"PKG-006: one history line, said automatic ({lines})")
    prefix = f"{common.expand_home(bench, MANY)}/"
    said = {entry["path"].removeprefix(prefix) for entry in common.last_deletions(bench)
            if entry["path"].startswith(prefix) and entry["result"] == "removed"}
    bench.check(said == gone, f"PKG-006: the history says exactly what went ({len(said)} said, {len(gone)} gone)")


def turned_on(bench: Bench) -> None:
    bench.launch_app()
    common.open_screen(bench, "Réglages")
    bench.ui.click(SWITCH, role="toggle-button")
    bench.ui.click(AGREE, role="button")
    wanted = common.expand_home(bench, common.store_path(common.SETTINGS))
    deadline = time.monotonic() + CONSENT_SECONDS
    while (given := common.read_store(bench, cli_automatic.CONSENT)) is None:
        if time.monotonic() > deadline:
            raise ScenarioFailure(f"PKG-010: no consent {CONSENT_SECONDS} s after « {AGREE} »")
        time.sleep(POLL_SECONDS)
    bench.check(given.get("settingsFile") == wanted, f"PKG-010: the switch gives the consent ({given})")
    bench.screenshot("reglage-allume")
    bench.stop_app()


def named_in_history(bench: Bench) -> None:
    bench.launch_app()
    common.open_screen(bench, HISTORY_PAGE)
    items = bench.ui.wait(pattern=HISTORY_ITEM_PATTERN, role="list-item")
    bench.screenshot("historique")
    bench.check(len(items) == 1, f"PKG-010: the history names the pass ({[item['name'] for item in items]})")
    bench.stop_app()


def missed_week(bench: Bench) -> None:
    drop_in = common.shell_path(DROP_IN)
    bench.user(f'mkdir -p -- "$(dirname -- {drop_in})" && printf "[Timer]\\nRandomizedDelaySec=0\\n" > {drop_in}')
    bench.user(f"touch --no-create --date={shlex.quote(MISSED)} -- {common.shell_path(STAMP)} "
               f"&& stat -- {common.shell_path(STAMP)}")
    systemctl(bench, "daemon-reload")
    systemctl(bench, "start", TIMER)
    deadline = time.monotonic() + CATCH_UP_SECONDS
    while len(lines := cleanings(bench)) < 2:
        if time.monotonic() > deadline:
            raise ScenarioFailure(f"PKG-007: no pass {CATCH_UP_SECONDS} s after the timer started ({ended(bench)})")
        time.sleep(POLL_SECONDS)
    bench.check(len(lines) == 2 and lines[1].get("automatic") is True and not left(bench),
                f"PKG-007: the timer made up for the week missed: the rest went ({lines[1]})")


def masked(bench: Bench) -> None:
    systemctl(bench, "mask", TIMER)
    # systemd calls a timer masked while it waited failed, until the session ends.
    deadline = time.monotonic() + MASKED_SECONDS
    while (state := systemctl(bench, "is-active", TIMER, check=False)) == "active" and time.monotonic() < deadline:
        time.sleep(POLL_SECONDS)
    bench.check(state == "failed", f"PKG-008: masked, the timer stops waiting ({state})")
    bench.restart_session(manager=True)
    states = [systemctl(bench, query, TIMER, check=False) for query in ("is-enabled", "is-active")]
    bench.check(states == ["masked", "inactive"], f"PKG-008: nor does it wait in the next session ({states})")


def run(bench: Bench) -> None:
    folder = common.shell_path(MANY)
    bench.user(f"mkdir -p -- {folder} && cd -- {folder} && seq --format=okapi-vm-%.0f {MANY_COUNT} | xargs touch --")
    bench.advance_clock(AGING_SECONDS)
    loaded_at_login(bench)

    # Else it could catch up on the weeks the clock skipped, amid the next pass.
    systemctl(bench, "stop", TIMER)
    common.write_settings(bench, {"deletionLog": True})
    turned_on(bench)
    stopped_halfway(bench)
    named_in_history(bench)
    missed_week(bench)
    masked(bench)

    bench.root("apt-get remove --yes okapi")
    remaining = common.present(bench, INSTALLED)
    bench.check(not remaining, f"PKG-009: the package removed, its units and their link are gone ({remaining})")
