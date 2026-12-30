"""Applications: a package comes to need the one being removed while the password is asked; nothing goes.

Fake packages, no network. GNOME's dialog open, a package asked for by the
user and that depends on the orphan is installed: PackageKit, allowed to
remove nothing else, refuses, and the screen says nothing went (OLD-013).
"""

from __future__ import annotations

import shlex

from okapivm import apps, common, config
from okapivm.bench import Bench, ScenarioFailure
from scenarios import _admin
from scenarios._unneeded import ORPHAN, installed, row, tick

TAGS = ["apps", "old-versions", "deb", "invariant", "invariant-1", "invariant-4", "invariant-5"]

DEPENDENT = common.Package("okapi-vm-dependent", application=False, fields=(("Depends", ORPHAN.name),))


def run(bench: Bench) -> None:
    for package in (ORPHAN, DEPENDENT):
        common.build_deb(bench, package)
    common.install_deb(bench, ORPHAN)
    apps.mark_automatic(bench, ORPHAN.name)
    bench.set_elevation(common.Elevation.PASSWORD, config.UNINSTALL_ACTIONS)
    bench.launch_app()
    apps.open_tab(bench, apps.OLD_VERSIONS_TAB, apps.OLD_VERSIONS_SHOWN)
    bench.ui.wait(pattern=row(ORPHAN), role=apps.ROW)
    apps.watch_packagekit(bench)
    tick(bench, ORPHAN)
    apps.ask_retire(bench, apps.RETIRE_ONE)
    told, found = apps.shown(bench, apps.RETIREMENT_TOLD), apps.shown(bench, apps.OLD_VERSIONS_SHOWN)
    bench.ui.click(apps.RETIRE, role=apps.BUTTON)
    bench.shell.wait(role=_admin.PASSWORD_FIELD, timeout=_admin.RIGHTS_TIMEOUT_SECONDS)
    bench.screenshot("mot-de-passe")

    attempt = bench.execute(common.ROOT, shlex.join(["env", "LC_ALL=C", "apt-get", "install", "--yes", DEPENDENT.deb]))
    if attempt.code != 0 and "Could not get lock" in attempt.stderr:
        raise ScenarioFailure("OLD-013 cannot be tried, no fault of Okapi's: PackageKit holds the lock while "
                              f"the password is asked ({attempt.stderr.strip()!r})")
    bench.check(attempt.code == 0, f"{DEPENDENT.name} is installed meanwhile ({attempt.stderr.strip()!r})")

    _admin.type_password(bench)
    apps.wait_shown(bench, apps.RETIREMENT_TOLD, told + 1)
    apps.wait_shown(bench, apps.OLD_VERSIONS_SHOWN, found + 1)
    bench.ui.wait(apps.NOTHING_RETIRED)
    bench.screenshot("rien-retire")
    bench.check(len(apps.removals(bench)) == 1, "OLD-013: the removal was asked, once")
    bench.check(installed(bench, ORPHAN, DEPENDENT) and not apps.uninstalls(bench),
                "OLD-013: both packages stay, and the history says nothing went")
    bench.check(not bench.ui.find(pattern=row(ORPHAN), role=apps.ROW),
                f"OLD-013: needed again, {ORPHAN.name} is no longer offered")
