"""Applications: a package comes to need the one being removed, before or after the removal is asked; nothing goes.

Fake packages, no network. A package asked for by the user and that depends
on the orphan is installed while Okapi's own dialog is open, then while
the desktop's asks for the password, then is still being installed when the
password is given: nothing goes, and the screen says so (OLD-013). Apt's
backend of PackageKit heeds `allow_deps` on Ubuntu 26.04 and Linux Mint 27: elsewhere
Okapi cancels the removal.
"""

from __future__ import annotations

import shlex

from okapivm import apps, common, config
from okapivm.bench import Bench, ScenarioFailure
from scenarios import _admin
from scenarios._unneeded import ORPHAN, installed, row, tick

TAGS = ["apps", "old-versions", "deb", "invariant", "invariant-1", "invariant-4", "invariant-5"]

# Long enough for the password to be typed meanwhile, and for less than PackageKit waits for apt's lock (10 s).
SETTING_UP_SECONDS = 7
DEPENDENT = common.Package("okapi-vm-dependent", application=False, fields=(("Depends", ORPHAN.name),))
SLOW = common.Package("okapi-vm-dependent-slow", application=False, fields=(("Depends", ORPHAN.name),),
                      scripts=(("postinst", f"#!/bin/sh\nsleep {SETTING_UP_SECONDS}\n"),))
SLOW_UNIT = "okapi-vm-slow-install"
# What crates/tools/src/packages/packagekit.rs traces.
CANCELLED = "cancel asked of PackageKit"


def run(bench: Bench) -> None:
    for package in (ORPHAN, DEPENDENT, SLOW):
        common.build_deb(bench, package)
    common.install_deb(bench, ORPHAN)
    apps.mark_automatic(bench, ORPHAN.name)
    bench.set_elevation(common.Elevation.PASSWORD, config.UNINSTALL_ACTIONS)
    bench.launch_app()
    apps.open_tab(bench, apps.OLD_VERSIONS_TAB, apps.OLD_VERSIONS_SHOWN)
    apps.watch_packagekit(bench)
    before_it_is_asked(bench)
    while_the_password_is_asked(bench)
    still_installing(bench)


def ask(bench: Bench) -> None:
    bench.ui.wait(pattern=row(ORPHAN), role=apps.ROW)
    tick(bench, ORPHAN)
    apps.ask_retire(bench, apps.RETIRE_ONE)


def install(bench: Bench, package: common.Package) -> None:
    attempt = bench.execute(common.ROOT, shlex.join(["env", "LC_ALL=C", "apt-get", "install", "--yes", package.deb]))
    if attempt.code != 0 and "Could not get lock" in attempt.stderr:
        raise ScenarioFailure("OLD-013 cannot be tried, no fault of Okapi's: PackageKit holds the lock while "
                              f"the password is asked ({attempt.stderr.strip()!r})")
    bench.check(attempt.code == 0, f"{package.name} is installed meanwhile ({attempt.stderr.strip()!r})")


def uninstall(bench: Bench, package: common.Package) -> None:
    """Gone again, so that nothing needs the orphan any more, and the list says so."""
    bench.root(shlex.join(["dpkg", "--purge", package.name]))
    apps.look_again(bench, apps.OLD_VERSIONS_SHOWN)


def nothing_went(bench: Bench, dependent: common.Package, removals: int, when: str) -> None:
    bench.check(len(apps.removals(bench)) == removals, f"OLD-013: {when}, {removals} removals were asked in all")
    bench.check(installed(bench, ORPHAN, dependent) and not apps.uninstalls(bench),
                f"OLD-013: {when}, both packages stay, and the history says nothing went")
    bench.check(not bench.ui.find(pattern=row(ORPHAN), role=apps.ROW),
                f"OLD-013: {when}, needed again, {ORPHAN.name} is no longer offered")


def before_it_is_asked(bench: Bench) -> None:
    ask(bench)
    install(bench, DEPENDENT)
    found = apps.shown(bench, apps.OLD_VERSIONS_SHOWN)
    bench.ui.click(apps.RETIRE, role=apps.BUTTON)
    bench.ui.wait(apps.NOTHING_RETIRED)
    apps.wait_shown(bench, apps.OLD_VERSIONS_SHOWN, found + 1)
    bench.screenshot("dependant-avant-la-demande")
    nothing_went(bench, DEPENDENT, 0, "installed before the removal is asked")
    uninstall(bench, DEPENDENT)


def while_the_password_is_asked(bench: Bench) -> None:
    ask(bench)
    told, found = apps.shown(bench, apps.RETIREMENT_TOLD), apps.shown(bench, apps.OLD_VERSIONS_SHOWN)
    bench.ui.click(apps.RETIRE, role=apps.BUTTON)
    bench.shell.wait(role=_admin.PASSWORD_FIELD, timeout=_admin.RIGHTS_TIMEOUT_SECONDS)
    bench.screenshot("mot-de-passe")
    install(bench, DEPENDENT)
    _admin.type_password(bench)
    apps.wait_shown(bench, apps.RETIREMENT_TOLD, told + 1)
    apps.wait_shown(bench, apps.OLD_VERSIONS_SHOWN, found + 1)
    bench.ui.wait(apps.NOTHING_RETIRED)
    bench.screenshot("rien-retire")
    nothing_went(bench, DEPENDENT, 1, "installed while the password is asked")
    uninstall(bench, DEPENDENT)


def still_installing(bench: Bench) -> None:
    ask(bench)
    told = apps.shown(bench, apps.RETIREMENT_TOLD)
    bench.ui.click(apps.RETIRE, role=apps.BUTTON)
    bench.shell.wait(role=_admin.PASSWORD_FIELD, timeout=_admin.RIGHTS_TIMEOUT_SECONDS)
    bench.root(shlex.join(["systemd-run", "--quiet", "--property=RemainAfterExit=yes", f"--unit={SLOW_UNIT}",
                           "apt-get", "install", "--yes", SLOW.deb]))
    bench.root(f"timeout 30 sh -c 'until dpkg-query --status {SLOW.name} 2>/dev/null | "
               "grep --quiet half-configured; do sleep 0.1; done'")
    cancelled = len(common.traced(bench, CANCELLED))
    _admin.type_password(bench)
    if "SubState=running" not in bench.root(f"systemctl show {SLOW_UNIT} --property=SubState"):
        raise ScenarioFailure("OLD-013 cannot be tried, no fault of Okapi's: the installation ended before the "
                              "password was given")
    apps.wait_shown(bench, apps.RETIREMENT_TOLD, told + 1)
    bench.ui.wait(apps.NOTHING_RETIRED)
    bench.screenshot("installation-en-cours")
    bench.root(f"timeout 60 sh -c 'until systemctl show {SLOW_UNIT} --property=SubState | "
               "grep --quiet exited; do sleep 0.5; done'")
    told = common.traced(bench, CANCELLED)[cancelled:]
    bench.check(len(apps.removals(bench)) == 2 and [fields.get("by_user") for fields in told] == [False],
                f"OLD-013: still being installed once the password is given, Okapi cancels the removal ({told})")
    bench.check(installed(bench, ORPHAN, SLOW) and not apps.uninstalls(bench),
                "OLD-013: still being installed once the password is given, both packages stay")
