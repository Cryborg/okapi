"""Package: installed by apt, opened, cleaning by its helper, removed by apt then from Okapi.

Needs `run --deb`. What dpkg says of the files and of their owner, the
launcher GLib accepts, the whole of `cleaner_admin` with the package's own
helper and policy, then the two ways out: neither leaves a file (PKG-001 to
PKG-004).
"""

from __future__ import annotations

import shlex

from okapivm import apps, common, config
from okapivm.bench import GUEST_PACKAGE, Bench

from scenarios import cleaner_admin

TAGS = ["package", "admin", "helper", "packagekit"]

NAME = "okapi"
SHOWN_NAME = "Okapi"
COPYRIGHT = "/usr/share/doc/okapi/copyright"
NOTICES = ("LICENSE", "THIRD_PARTY_NOTICES", "crates/app/THIRD_PARTY_NOTICES", "crates/cli/CRATES_NOTICES", "crates/app/CRATES_NOTICES")
# GNOME and Cinnamon read launchers with GLib, which gives no application
# for an entry whose program it cannot find.
FIND_LAUNCHER = ("import sys; from gi.repository import Gio; "
                 "print(Gio.DesktopAppInfo.new(sys.argv[1]).get_executable())")


def files(bench: Bench) -> list[str]:
    """What the package installed, directories left out."""
    return bench.root(f"dpkg-query --listfiles {NAME} | while read -r path; do "
                      '[ -d "$path" ] || echo "$path"; done').split()


def as_installed(bench: Bench, installed: list[str]) -> None:
    paths = config.helper_paths()
    icon = f"{config.GUEST_ICONS}/{config.DESKTOP_ENTRY_SOURCE.stem}.svg"
    bench.check({paths.helper, paths.policy, icon, f"{config.GUEST_BINARIES}/okapi",
                 f"{config.GUEST_BINARIES}/okapi-app"} <= set(installed),
                f"PKG-001: the package holds the binaries, the helper, its policy and the icon ({installed})")
    named = bench.root(shlex.join(["grep", "--text", "--files-with-matches", "/home/", *installed]), check=False)
    bench.check(named == "", f"PKG-001: no file names a home directory of whoever built it ({named!r})")
    notices = "".join((config.WORKSPACE / notice).read_text(encoding="utf-8") for notice in NOTICES)
    bench.check(bench.root(shlex.join(["cat", COPYRIGHT])) == notices, "PKG-001: every license and notice is there")
    bench.check(bench.root(shlex.join(["dpkg", "--verify", NAME])) == "", "PKG-001: dpkg finds every file as packaged")
    owners = bench.root(shlex.join(["stat", "--format=%U:%G %a", paths.helper, paths.policy,
                                    "/usr/libexec/okapi"])).splitlines()
    bench.check(owners == ["root:root 755", "root:root 644", "root:root 755"],
                f"PKG-001: the helper, its directory and the policy are root's alone ({owners})")
    program = bench.user(shlex.join(["python3", "-c", FIND_LAUNCHER, config.DESKTOP_ENTRY_SOURCE.name])).strip()
    bench.check(program == "okapi-app", f"PKG-001: GLib finds the launcher's program ({program!r})")


def check_removed(bench: Bench, installed: list[str], label: str) -> None:
    left = common.present(bench, common.Files(common.ROOT, [*installed, "/usr/libexec/okapi", "/usr/share/doc/okapi"]))
    bench.check(not common.deb_installed(bench, NAME) and not left, f"{label}: the package is gone, nothing left ({left})")


def removed_by_okapi(bench: Bench, installed: list[str]) -> None:
    """From its own Applications page, started in a scope as the desktop starts it."""
    bench.set_elevation(common.Elevation.WITHOUT_PASSWORD, config.UNINSTALL_ACTIONS)
    scope = bench.desktop.scope_unit(config.DESKTOP_ENTRY_SOURCE.stem)
    common.open_in_scope(bench, scope, [f"{config.GUEST_BINARIES}/okapi-app"], bench.desktop.display)
    bench.ui.wait(role="frame", timeout=60)
    apps.open_page(bench)
    apps.uninstall(bench, SHOWN_NAME)
    bench.screenshot("desinstalle-par-okapi")
    check_removed(bench, installed, "PKG-004")
    bench.check(common.scope_running(bench, scope), "PKG-004: Okapi, still open, was not closed by its own removal")
    line = apps.last_uninstall(bench) or {}
    bench.check(line.get("source") == "deb" and line.get("name") == SHOWN_NAME and line.get("packages") == [NAME],
                f"PKG-004: the history holds the uninstallation ({line})")


def run(bench: Bench) -> None:
    installed = files(bench)
    as_installed(bench, installed)
    bench.log("PKG-002: the cleaning of cleaner_admin, by the package's helper")
    cleaner_admin.run(bench)
    bench.stop_app()

    bench.root(shlex.join(["apt-get", "remove", "--yes", NAME]))
    check_removed(bench, installed, "PKG-003")
    bench.root(shlex.join(["apt-get", "install", "--yes", GUEST_PACKAGE]))
    removed_by_okapi(bench, installed)
