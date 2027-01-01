"""Applications: a deb's uninstallation cancelled while the password is asked, or while another installation runs.

Fake packages, no network. Cancelled while the desktop's dialog asks for the
password, the removal stops once the dialog is closed, or once the password is
given; PackageKit, which a cancel sent before polkit's answer kills, still
runs. Cancelled while it waits for dpkg's lock, it ends as cancelled, never as
failed nor too late (APP-011).
"""

from __future__ import annotations

from okapivm import apps, common, config
from okapivm.bench import Bench
from scenarios import _admin

TAGS = ["apps", "packagekit"]

CANCEL = "Annuler la désinstallation"
WAITING = "Une autre installation est en cours : Okapi attend son tour."
TOO_LATE = "Trop tard pour annuler : le système termine."
DPKG_LOCK = "/var/lib/dpkg/lock-frontend"
LOCK_UNIT = "okapi-vm-dpkg-lock"
# Longer than PackageKit waits for it on Ubuntu 24.04 and Debian 13 (10 s).
LOCK_SECONDS = 25
KEPT = common.Package("okapi-vm-kept")
# What crates/tools/src/packages/packagekit.rs traces.
SENT = "cancel asked of PackageKit"
# What GLib writes before it aborts: systemd says the service dead only once its core is dumped.
ABORTED = "Bail out!"


def packagekit(bench: Bench) -> str:
    """The process of PackageKit's service and how many times it was started again."""
    return bench.root("systemctl show packagekit --property=MainPID --property=NRestarts --property=Result")


def start(bench: Bench) -> None:
    apps.ask_uninstall(bench, KEPT.name)
    apps.confirm(bench)


def cancelled(bench: Bench, service: str, sent: int, when: str) -> None:
    """The dialog closed without a word, the package there, the same PackageKit at work."""
    bench.ui.wait(apps.REMOVING.format(KEPT.name), gone=True, timeout=apps.UNINSTALL_TIMEOUT_SECONDS)
    bench.check(not bench.ui.find(apps.FAILED.format(KEPT.name)), f"APP-011: {when}, nothing is said to have failed")
    bench.check(common.deb_installed(bench, KEPT.name) and not apps.uninstalls(bench),
                f"APP-011: {when}, {KEPT.name} stays, and the history says nothing went")
    told = len(common.traced(bench, SENT))
    bench.check(told == sent, f"APP-011: {when}, {told} cancels were sent in all")
    aborted = bench.root(f"journalctl --boot --unit=packagekit --output=cat --grep='{ABORTED}'", check=False)
    now = packagekit(bench)
    bench.check(not aborted.count(ABORTED) and now == service and "MainPID=0" not in now, f"APP-011: {when}, PackageKit still runs ({now.split()})")


def while_the_password_is_asked(bench: Bench) -> str:
    start(bench)
    bench.shell.wait(role=_admin.PASSWORD_FIELD, timeout=_admin.RIGHTS_TIMEOUT_SECONDS)
    service = packagekit(bench)
    bench.ui.click(CANCEL, role=apps.BUTTON)
    bench.screenshot("annulee-pendant-le-mot-de-passe")
    bench.check(not bench.ui.find(TOO_LATE), "APP-011: cancelled while the password is asked, not said too late")
    return service


def run(bench: Bench) -> None:
    common.build_deb(bench, KEPT)
    common.install_deb(bench, KEPT)
    bench.set_elevation(common.Elevation.PASSWORD, config.UNINSTALL_ACTIONS)
    bench.launch_app()
    apps.open_page(bench)

    service = while_the_password_is_asked(bench)
    bench.key("Escape")
    bench.shell.wait(role=_admin.PASSWORD_FIELD, gone=True)
    cancelled(bench, service, 0, "the password's dialog closed")

    service = while_the_password_is_asked(bench)
    _admin.type_password(bench)
    cancelled(bench, service, 1, "the password given")

    bench.set_elevation(common.Elevation.WITHOUT_PASSWORD, config.UNINSTALL_ACTIONS)
    service = packagekit(bench)
    common.hold_lock(bench, DPKG_LOCK, LOCK_UNIT, LOCK_SECONDS)
    start(bench)
    bench.ui.wait(WAITING, timeout=60)
    bench.ui.click(CANCEL, role=apps.BUTTON)
    bench.ui.wait(apps.REMOVING.format(KEPT.name))
    bench.check(not bench.ui.find(TOO_LATE), "APP-011: cancelled while another installation runs, not said too late")
    bench.screenshot("annulee-pendant-le-verrou")
    cancelled(bench, service, 2, "another installation under way")

    apps.uninstall(bench, KEPT.name)
    bench.check(not common.deb_installed(bench, KEPT.name), "APP-011: asked again, the uninstallation goes to its end")
