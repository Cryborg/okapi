"""Applications: the packages no longer needed, offered as apt tells them but fewer, and removed through PackageKit.

Fake packages, no network. Those apt would remove but the computer may need
are not offered: a firmware, a kernel's metapackage, an application, one
another suggests, one a pattern keeps (OLD-008). Nothing is checked
beforehand. What goes with a package is named before the yes, and all goes
in one transaction (OLD-009, INV-409); « Annuler » and the rights refused
leave all. While apt works, nothing is asked (OLD-015). A pattern apt's
settings hold unreadable, none is offered. A package whose last script fails
is never said removed (OLD-014).
"""

from __future__ import annotations

import shlex

from okapivm import apps, common, config
from okapivm.bench import Bench
from scenarios._unneeded import ORPHAN, installed, names, row, tick

TAGS = ["apps", "old-versions", "deb", "invariant", "invariant-1", "invariant-4", "invariant-5"]

ABOVE = common.Package("okapi-vm-above", application=False, fields=(("Depends", ORPHAN.name),))
LOCKED = common.Package("okapi-vm-locked", application=False)
BROKEN = common.Package("okapi-vm-broken", application=False, scripts=(("postrm", "#!/bin/sh\nexit 1\n"),))
OFFERED = (ORPHAN, ABOVE, LOCKED, BROKEN)
FIRMWARE = common.Package("okapi-vm-firmware", application=False,
                          files=(("/usr/lib/firmware/okapi-vm/firmware.bin", "okapi-vm\n"),))
KERNELS = common.Package("linux-okapi-vm-generic", application=False, fields=(("Section", "kernel"),))
LAUNCHED = common.Package("okapi-vm-launched")
PATTERN = common.Package("okapi-vm-pattern", application=False)
SUGGESTED = common.Package("okapi-vm-suggested", application=False)
# Asked for by the user, it suggests the one above.
ASKER = common.Package("okapi-vm-asker", application=False, fields=(("Suggests", SUGGESTED.name),))
# What apt would remove, and Okapi does not offer.
MORE_CAREFUL = (FIRMWARE, KERNELS, LAUNCHED)
KEPT = (*MORE_CAREFUL, PATTERN, SUGGESTED)
UNUSED = common.Runtime("org.okapi.vm.Unused")

SETTINGS = "/etc/apt/apt.conf.d"
# As `pg_updateaptconfig` writes them.
KEEPING = f"""// DO NOT EDIT!
APT
{{
  NeverAutoRemove
  {{
    "^{PATTERN.name}$";
  }};
}};
"""
INVALID_SETTINGS = f"{SETTINGS}/99okapi-vm-invalid"
INVALID = 'APT::NeverAutoRemove { "okapi-vm-("; };\n'
APT_LOCK = "/var/cache/apt/archives/lock"
LOCK_UNIT = "okapi-vm-apt-lock"
LOCK_SECONDS = 3600

CHECK_ALL = "Tout cocher : Paquets devenus inutiles"
RETIRE_TWO = "Retirer 2 éléments ?"
GOES_WITH = "En dépend"
BUSY = "Une autre installation est en cours. Réessayez dans un moment."
UNREAD = "Les paquets devenus inutiles n'ont pas pu être cherchés. Le détail est dans le journal."
INTERRUPTED = "Le retrait s'est interrompu : la liste relue montre ce qui reste. Le détail est dans le journal."
HISTORY_PAGE = "Activité"


def run(bench: Bench) -> None:
    prepare(bench)
    bench.launch_app()
    apps.open_tab(bench, apps.OLD_VERSIONS_TAB, apps.OLD_VERSIONS_SHOWN)
    offered(bench)
    apps.watch_packagekit(bench)
    dismissed(bench)
    refused(bench)
    removed(bench)
    apt_at_work(bench)
    pattern_invalid(bench)
    script_failed(bench)
    history_shown(bench)


def prepare(bench: Bench) -> None:
    packages = (*OFFERED, *KEPT, ASKER)
    for package in packages:
        common.build_deb(bench, package)
    bench.root(common.write_files({f"{SETTINGS}/02okapi-vm-keep": KEEPING}))
    common.install_deb(bench, *packages)
    apps.mark_automatic(bench, *(package.name for package in (*OFFERED, *KEPT)))
    common.install_runtime(bench, UNUSED)


def offered(bench: Bench) -> None:
    bench.ui.wait(pattern=row(ORPHAN), role=apps.ROW)
    by_apt = apps.simulated_autoremove(bench)
    rows = apps.rows(bench)
    bench.screenshot("paquets-inutiles")
    bench.check(names(rows) == {*(package.name for package in OFFERED), UNUSED.id},
                f"OLD-008: what nothing needs is offered, alone ({rows})")
    bench.check({package.name for package in (*OFFERED, *MORE_CAREFUL)} <= by_apt and PATTERN.name not in by_apt,
                f"OLD-008: apt would remove all that is offered, and more ({sorted(by_apt)})")
    bench.check(not apps.checked_rows(bench), "INV-503: no package is checked beforehand")
    bench.ui.click(CHECK_ALL, role="check-box")
    checked = names(apps.checked_rows(bench))
    bench.check(checked == {package.name for package in OFFERED},
                f"OLD-008: « Tout cocher » checks the packages, not the runtime ({checked})")
    bench.ui.click(CHECK_ALL, role="check-box")
    bench.check(not apps.checked_rows(bench), "OLD-008: « Tout cocher » again unchecks them")


def ask(bench: Bench) -> list[str]:
    return apps.ask_retire(bench, RETIRE_TWO)


def dismissed(bench: Bench) -> None:
    tick(bench, ORPHAN)
    lines = ask(bench)
    bench.screenshot("confirmation")
    bench.check({ORPHAN.name, ABOVE.name, GOES_WITH} <= set(lines),
                f"OLD-009: {ABOVE.name}, not checked, is named as going with {ORPHAN.name} ({lines})")
    apps.dismiss(bench, RETIRE_TWO)
    bench.check(bool(apps.removals(bench, apps.SIMULATED)) and not apps.removals(bench)
                and names(apps.checked_rows(bench)) == {ORPHAN.name},
                "OLD-009: « Annuler » asks for no removal, and leaves the box checked")


def refused(bench: Bench) -> None:
    bench.set_elevation(common.Elevation.REFUSED, config.UNINSTALL_ACTIONS)
    ask(bench)
    apps.confirm_retire(bench)
    bench.ui.wait(apps.RIGHTS_REFUSED)
    bench.screenshot("droits-refuses")
    bench.check(len(apps.removals(bench)) == 1, "OLD-009: the removal was asked, once")
    bench.check(installed(bench, *OFFERED) and not apps.checked_rows(bench) and not apps.uninstalls(bench),
                "OLD-009: the rights refused, the screen says so, all stays, nothing is left checked nor recorded")
    bench.set_elevation(common.Elevation.WITHOUT_PASSWORD, config.UNINSTALL_ACTIONS)


def removed(bench: Bench) -> None:
    before = len(apps.removals(bench))
    tick(bench, ORPHAN)
    ask(bench)
    apps.confirm_retire(bench)
    bench.ui.wait(apps.ONE_RETIRED)
    bench.screenshot("retires")
    bench.check(not installed(bench, ORPHAN) and not installed(bench, ABOVE)
                and installed(bench, LOCKED, BROKEN, *KEPT, ASKER),
                "OLD-009: both are gone, every other package stays")
    told = common.traced(bench, "the removal's transaction ended")[-1]["taken"]
    bench.check(all(f"{package.name};" in told for package in (ORPHAN, ABOVE)),
                f"OLD-009: PackageKit names what it removes ({told})")
    asked = apps.removals(bench)[before:]
    bench.check(len(asked) == 1 and asked[0].arguments[-2:] == ("false", "false")
                and {argument.split(";", 1)[0] for argument in asked[0].arguments[1:-2]} == {ORPHAN.name, ABOVE.name},
                f"INV-409: one removal is asked, of both by name, nothing else allowed ({asked})")
    every = [call.arguments for call in apps.asked_of_packagekit(bench) if call.member == apps.REMOVE_PACKAGES]
    bench.check({arguments[0] for arguments in every} == {apps.SIMULATED, apps.FOR_REAL}
                and all(call.arguments[-2:] == ("true", "false") for call in apps.removals(bench, apps.SIMULATED)),
                f"INV-409: every removal is a simulation or the real one ({every})")
    # Those of others are told by the names still on the bus: Okapi leaves it after each request.
    others = common.bus_names(bench, system=True) - common.bus_names(bench, common.app_pid(bench), system=True)
    members = {call.member for call in apps.asked_of_packagekit(bench) if call.sender not in others}
    bench.check(members == {"SetHints", "Resolve", apps.REMOVE_PACKAGES},
                f"INV-409: PackageKit is asked for names and removals, nothing else ({members})")
    lines = apps.uninstalls(bench)
    bench.check(len(lines) == 1 and lines[0].get("part") == "unneededPackage" and lines[0].get("source") == "deb"
                and set(lines[0]["packages"]) == {ORPHAN.name, ABOVE.name},
                f"OLD-009: one line of the history names both ({lines})")
    bench.check(not apps.checked_rows(bench), "INV-503: nothing is checked after a removal")


def apt_at_work(bench: Bench) -> None:
    tick(bench, LOCKED)
    before = len(apps.asked_of_packagekit(bench))
    common.hold_lock(bench, APT_LOCK, LOCK_UNIT, LOCK_SECONDS)
    apps.ask_retire(bench, BUSY)
    bench.screenshot("apt-au-travail")
    apps.dismiss(bench, BUSY, apps.CLOSE)
    bench.root(shlex.join(["systemctl", "stop", LOCK_UNIT]))
    bench.check(len(apps.asked_of_packagekit(bench)) == before and installed(bench, LOCKED),
                "OLD-015: apt at work without writing, PackageKit is asked nothing")
    # Unchecked: a box holds the next search back.
    tick(bench, LOCKED)


def pattern_invalid(bench: Bench) -> None:
    bench.root(common.write_files({INVALID_SETTINGS: INVALID}))
    apps.look_again(bench, apps.OLD_VERSIONS_SHOWN)
    bench.ui.wait(UNREAD)
    bench.screenshot("motif-invalide")
    offered_now = names(apps.rows(bench))
    bench.root(shlex.join(["rm", "--", INVALID_SETTINGS]))
    bench.check(offered_now == {UNUSED.id},
                f"OLD-008: a pattern unreadable, no package is offered and the screen says so ({offered_now})")
    apps.look_again(bench, apps.OLD_VERSIONS_SHOWN)
    bench.ui.wait(UNREAD, gone=True)


def script_failed(bench: Bench) -> None:
    recorded = apps.uninstalls(bench)
    tick(bench, BROKEN)
    apps.ask_retire(bench, apps.RETIRE_ONE)
    apps.confirm_retire(bench)
    bench.ui.wait(INTERRUPTED)
    bench.screenshot("script-en-echec")
    status = common.deb_status(bench, BROKEN.name)
    bench.check(status.endswith(" half-installed") and apps.uninstalls(bench) == recorded,
                f"OLD-014: {BROKEN.name} is neither installed nor gone, and never said removed ({status!r})")


def history_shown(bench: Bench) -> None:
    common.open_screen(bench, HISTORY_PAGE)
    bench.ui.wait(pattern="Paquets inutiles retirés")
    bench.screenshot("historique")
