"""Applications: the old revisions of snaps and the flatpak runtimes no application uses, removed by their daemons.

Needs the machine's network: only a revision of the store is ever offered,
never one installed from a file. Two snaps of the store, refreshed: one is
offered, the other, reverted, is not; a local one never is; of three
runtimes, neither the pinned one nor the account's own (OLD-001, 005).
Nothing is checked beforehand and no search comes under checked boxes
(OLD-002). The rights refused (OLD-007), then a revision that changed or went
meanwhile (OLD-004), nothing goes. The room is told as it comes back
(OLD-006), then all go at once, each with its history line (OLD-003), by
the requests of invariant 4 alone (INV-408).
"""

from __future__ import annotations

import re
import shlex

from okapivm import apps, common, config
from okapivm.bench import Bench

TAGS = ["apps", "old-versions", "snap", "flatpak", "network", "invariant", "invariant-4"]

STORE = "https://api.snapcraft.io"
SNAP_FILES = "/var/lib/snapd/snaps"
SNAP_CACHE = "/var/lib/snapd/cache"
SNAPD_DEBUG = "/etc/systemd/system/snapd.service.d/okapi-vm.conf"
GREETER = "hello"
TOOLS = "test-snapd-tools"
# The channel whose revision is older than stable's.
OLDER_CHANNEL = {GREETER: "beta", TOOLS: "edge"}
LOCAL = common.Snap("okapi-vm-local")
UNUSED = common.Runtime("org.okapi.vm.Unused")
PINNED = common.Runtime("org.okapi.vm.Pinned")
OWN = common.Runtime("org.okapi.vm.Own")
HELPER = "org.freedesktop.Flatpak.SystemHelper"
FLATPAK_RUNTIMES = "/var/lib/flatpak/runtime"
RETIRE_CHECKED = "Retirer la sélection"
RETIRE = "Retirer"
TOLD = ("old versions' removal told",)
HELD = "old versions looked for once the user lets go"
CHANGED = "the revision no longer offered"
GONE = "the revision gone already"
OWN_ONLY = "Un environnement installé pour votre compte seulement n'est pas proposé."
NO_WAY_BACK = ("Vous ne pourrez plus revenir à ces versions. Les données de ces versions partent aussi, pour tous les "
               "comptes.")
OTHER_ACCOUNTS = "D'autres comptes de cet ordinateur peuvent en avoir besoin."
AT_ONCE = "Libéré tout de suite : "
BY_SNAPD = "Rendu par snapd dans les 30 jours, ou par la ligne « Cache de Snap » du Nettoyeur : "
ABOUT = "Environnements flatpak : environ "
REFUSED = "Rien n'a été retiré : les droits n'ont pas été donnés."
NOTHING = "Rien n'a été retiré. Le détail est dans le journal."
FLATPAKS_UNREAD = "Les environnements flatpak n'ont pas pu être vérifiés. Le détail est dans le journal."
HISTORY_PAGE = "Historique"


def revisions(bench: Bench, name: str) -> dict[str, bool]:
    """Each revision of the snap, and whether it is the one in use."""
    found = {}
    for line in bench.root(f"snap list --all {shlex.quote(name)} 2>/dev/null", check=False).splitlines()[1:]:
        fields = line.split()
        found[fields[2]] = not re.search("désactivé|disabled", fields[-1])
    return found


def in_use(bench: Bench, name: str) -> str:
    return next(number for number, used in revisions(bench, name).items() if used)


def row_of(revision: str) -> str:
    return f", Révision {revision}( ·|,)"


def runtime_row(runtime: common.Runtime) -> str:
    return f"^{re.escape(runtime.id)}, Branche {re.escape(runtime.branch)}, "


def check_box(bench: Bench, *patterns: str) -> None:
    for pattern in patterns:
        bench.ui.click(pattern=pattern, role=apps.ROW)


def checked(bench: Bench) -> list[str]:
    return [node["name"] for node in bench.ui.find(role=apps.ROW) if "checked" in node["states"]]


def confirm(bench: Bench) -> None:
    """« Retirer » in the dialog, until the end is told and the list read again."""
    told, found = apps.shown(bench, TOLD), apps.shown(bench, apps.OLD_VERSIONS_SHOWN)
    bench.ui.click(RETIRE, role=apps.BUTTON)
    apps.wait_shown(bench, TOLD, told + 1)
    apps.wait_shown(bench, apps.OLD_VERSIONS_SHOWN, found + 1)


def asked_of_snapd(bench: Bench) -> list[str]:
    """The changes the administrator account asked of snapd, as its debug journal
    tells them: Okapi's alone, the scenario's own being root's."""
    user = bench.user("id -u").strip()
    lines = bench.root("journalctl --unit=snapd --output=cat").splitlines()
    return [match[1] for line in lines if (match := re.search(rf";uid={user};.*; POST (\S+) ", line))]


def look(bench: Bench) -> list[str]:
    apps.look_again(bench, apps.OLD_VERSIONS_SHOWN)
    return apps.rows(bench)


def run(bench: Bench) -> None:
    online = bench.execute(common.ROOT, f"curl --silent --head --max-time 20 {STORE}").code == 0
    bench.check(online, f"the old revisions need the store: the machine reaches {STORE}")
    old = prepare(bench)
    bench.launch_app()
    apps.open_tab(bench, apps.OLD_VERSIONS_TAB, apps.OLD_VERSIONS_SHOWN)
    offered(bench, old)
    boxes(bench, old)
    refused(bench, old)
    meanwhile(bench, old)
    removed(bench, old)
    unread(bench)


def prepare(bench: Bench) -> dict[str, str]:
    """The snaps and runtimes installed; gives each store snap's older revision."""
    bench.root("\n".join([
        common.write_files({SNAPD_DEBUG: "[Service]\nEnvironment=SNAPD_DEBUG=1\n"}),
        "systemctl daemon-reload && systemctl restart snapd",
    ]))
    old = {}
    for name, channel in OLDER_CHANNEL.items():
        bench.root(shlex.join(["snap", "install", name, f"--{channel}"]))
        old[name] = in_use(bench, name)
        bench.root(shlex.join(["snap", "refresh", name, "--stable"]))
    bench.root(shlex.join(["snap", "revert", TOOLS]))
    common.build_snap(bench, LOCAL)
    common.install_snap(bench, LOCAL)
    common.install_snap(bench, LOCAL)
    common.install_runtime(bench, UNUSED)
    common.install_runtime(bench, PINNED, pinned=True)
    common.install_runtime(bench, OWN, user=True)
    bench.log(f"{GREETER}: {revisions(bench, GREETER)}, {TOOLS}: {revisions(bench, TOOLS)}, "
              f"{LOCAL.name}: {revisions(bench, LOCAL.name)}")
    return old


def offered(bench: Bench, old: dict[str, str]) -> None:
    rows = apps.rows(bench)
    bench.screenshot("anciennes-versions")
    bench.check(len(rows) == 2 and re.search(row_of(old[GREETER]), rows[0]) is not None
                and re.search(runtime_row(UNUSED), rows[1]) is not None,
                f"OLD-001: the older revision and the unused runtime are offered, alone ({rows})")
    newer = next(number for number, used in revisions(bench, TOOLS).items() if not used)
    bench.check(int(newer) > int(old[TOOLS]) == int(in_use(bench, TOOLS)),
                f"OLD-001: {TOOLS} was reverted: its newer revision {newer} is not offered")
    bench.check(len(revisions(bench, LOCAL.name)) == 2, "OLD-001: a snap installed twice from a file is not offered")
    bench.check(" · version actuelle depuis aujourd'hui, " in rows[0],
                f"OLD-001: the revision in use is said to be today's ({rows[0]!r})")
    bench.log("OLD-001 partial: no snap of a kernel nor of a gadget installs on this system")
    bench.check(OWN_ONLY in apps.labels(bench), "OLD-005: the account's own runtime is counted, not offered")
    bench.check(PINNED.reference in bench.root("flatpak pin"), "OLD-005: the pinned runtime is not offered")
    bench.check(not checked(bench), "OLD-002: nothing is checked beforehand")


def boxes(bench: Bench, old: dict[str, str]) -> None:
    """The question asked and dismissed, then a search held while a box is checked."""
    check_box(bench, row_of(old[GREETER]), runtime_row(UNUSED))
    bench.ui.click(RETIRE_CHECKED, role=apps.BUTTON)
    bench.ui.wait("Retirer 2 éléments ?")
    texts = apps.labels(bench)
    bench.screenshot("confirmation")
    bench.check(NO_WAY_BACK in texts and OTHER_ACCOUNTS in texts,
                "OLD-003: the confirmation says there is no way back, and that other accounts may need a runtime")
    bench.check(any(text.startswith(BY_SNAPD) for text in texts) and any(text.startswith(ABOUT) for text in texts)
                and not any(text.startswith(AT_ONCE) for text in texts),
                "OLD-006: a revision snapd's cache shares comes back later, a runtime's room is told about")
    bench.ui.click(apps.CANCEL, role=apps.BUTTON)
    bench.ui.wait("Retirer 2 éléments ?", gone=True)
    bench.check(len(checked(bench)) == 2 and not asked_of_snapd(bench), "OLD-003: « Annuler » asks nothing")

    held, found = apps.shown(bench, (HELD,)), apps.shown(bench, apps.OLD_VERSIONS_SHOWN)
    apps.refresh(bench)
    bench.check(apps.shown(bench, (HELD,)) == held + 1 and apps.shown(bench, apps.OLD_VERSIONS_SHOWN) == found
                and len(checked(bench)) == 2,
                "OLD-002: a new search waits while boxes are checked, and leaves them so")
    check_box(bench, row_of(old[GREETER]), runtime_row(UNUSED))
    apps.wait_shown(bench, apps.OLD_VERSIONS_SHOWN, found + 1)
    bench.check(not checked(bench), "OLD-002: the search comes once the boxes are let go")


def refused(bench: Bench, old: dict[str, str]) -> None:
    bench.set_elevation(common.Elevation.REFUSED, config.UNINSTALL_ACTIONS)
    check_box(bench, row_of(old[GREETER]))
    bench.ui.click(RETIRE_CHECKED, role=apps.BUTTON)
    bench.ui.wait("Retirer un élément ?")
    confirm(bench)
    bench.ui.wait(REFUSED)
    bench.screenshot("droits-refuses")
    bench.check(old[GREETER] in revisions(bench, GREETER) and not checked(bench),
                "OLD-007: the rights refused, the screen says so, the revision stays, nothing is left checked")
    # What proves that this reading sees a request, hence that « nothing asked » below means it.
    asked = asked_of_snapd(bench)
    bench.check(asked == [f"/v2/snaps/{GREETER}"], f"INV-408: snapd's journal tells the one request refused ({asked})")
    bench.set_elevation(common.Elevation.WITHOUT_PASSWORD, config.UNINSTALL_ACTIONS)


def meanwhile(bench: Bench, old: dict[str, str]) -> None:
    """OLD-004: the revision in use again, then gone, between the search and the yes; and a snap disabled."""
    current = in_use(bench, GREETER)
    before = asked_of_snapd(bench)
    check_box(bench, row_of(old[GREETER]))
    bench.ui.click(RETIRE_CHECKED, role=apps.BUTTON)
    bench.ui.wait("Retirer un élément ?")
    bench.root(shlex.join(["snap", "revert", GREETER]))
    confirm(bench)
    bench.ui.wait(NOTHING)
    traced = [message for message in messages(bench) if message.startswith(CHANGED)]
    bench.check(revisions(bench, GREETER) == {old[GREETER]: True, current: False} and len(traced) == 1
                and asked_of_snapd(bench) == before,
                "OLD-004: a revision in use again is kept, and nothing is asked of snapd")

    bench.root(shlex.join(["snap", "revert", GREETER, f"--revision={current}"]))
    look(bench)
    check_box(bench, row_of(old[GREETER]))
    bench.ui.click(RETIRE_CHECKED, role=apps.BUTTON)
    bench.ui.wait("Retirer un élément ?")
    bench.root(shlex.join(["snap", "remove", GREETER, f"--revision={old[GREETER]}"]))
    confirm(bench)
    bench.check(messages(bench).count(GONE) == 1 and asked_of_snapd(bench) == before
                and not any(re.search(row_of(old[GREETER]), row) for row in apps.rows(bench)),
                "OLD-004: a revision gone meanwhile leaves the list, and nothing is asked of snapd")

    for channel in (OLDER_CHANNEL[GREETER], "stable"):
        bench.root(shlex.join(["snap", "refresh", GREETER, f"--{channel}"]))
    bench.root(shlex.join(["snap", "disable", GREETER]))
    rows = look(bench)
    bench.check(len(revisions(bench, GREETER)) == 2 and not any("Révision" in row for row in rows),
                f"OLD-001: no revision of a disabled snap is offered ({rows})")
    bench.root(shlex.join(["snap", "enable", GREETER]))


def messages(bench: Bench) -> list[str]:
    return [event["fields"].get("message", "") for event in common.journal(bench)]


def removed(bench: Bench, old: dict[str, str]) -> None:
    newest = next(number for number, used in revisions(bench, TOOLS).items() if not used)
    bench.root(shlex.join(["snap", "revert", TOOLS, f"--revision={newest}"]))
    greeter, tools = (f"{SNAP_FILES}/{name}_{old[name]}.snap" for name in (GREETER, TOOLS))
    another = f"{SNAP_FILES}/okapi-vm-another-link"
    bench.root(f"find {SNAP_CACHE} -samefile {greeter} -delete && ln {tools} {another}")
    rows = look(bench)
    bench.screenshot("place-rendue")
    shared = next(row for row in rows if re.search(row_of(old[TOOLS]), row))
    bench.check(shared.endswith(", partagée"), f"OLD-006: a file another snap shares is said shared ({shared!r})")
    bench.root(f"rm -- {another}")
    look(bench)

    asked = asked_of_snapd(bench)
    common.watch_bus(bench, f"interface='{HELPER}'", system=True)
    check_box(bench, row_of(old[GREETER]), row_of(old[TOOLS]), runtime_row(UNUSED))
    bench.ui.click(RETIRE_CHECKED, role=apps.BUTTON)
    bench.ui.wait("Retirer 3 éléments ?")
    texts = apps.labels(bench)
    bench.screenshot("confirmation-trois")
    bench.check(all(any(text.startswith(start) for text in texts) for start in (AT_ONCE, BY_SNAPD, ABOUT)),
                f"OLD-006: what comes back at once, later, and about is told apart ({texts})")
    confirm(bench)
    bench.ui.wait("3 éléments retirés.")
    bench.screenshot("retires")
    bench.check(all(list(revisions(bench, name).values()) == [True] for name in old)
                and UNUSED.id not in bench.root("flatpak list --system --runtime --columns=application"),
                "OLD-003: both revisions and the runtime are gone, the revisions in use stay")
    bench.check(PINNED.id in bench.root("flatpak list --system --runtime --columns=application")
                and OWN.id in bench.user("flatpak list --user --runtime --columns=application"),
                "OLD-005: the pinned runtime and the account's own stay")
    bench.check(not checked(bench) and not apps.rows(bench), "OLD-002: nothing is left checked, nor to remove")

    new = asked_of_snapd(bench)[len(asked):]
    bench.check(new == [f"/v2/snaps/{name}" for name in sorted(old)],
                f"INV-408: snapd is asked once for each revision, nothing else ({new})")
    calls = [call for call in common.bus_calls(bench, system=True) if call.interface == HELPER]
    members = [call.member for call in calls]
    bench.check(members == ["Uninstall", "PruneLocalRepo"]
                and any(UNUSED.reference in argument for argument in calls[0].arguments),
                f"INV-408: flatpak's helper is asked to uninstall the runtime, then to prune, nothing else ({members})")

    history = common.read_store(bench, common.HISTORY) or []
    assert isinstance(history, list)
    parts = [(line.get("part"), line["packages"][0]) for line in history if line.get("kind") == apps.UNINSTALL_KIND]
    bench.check(sorted(parts) == sorted([*(("oldVersion", f"{name} {old[name]}") for name in old),
                                         ("unusedRuntime", UNUSED.reference)]),
                f"OLD-003: each has its history line, and nothing kept has one ({parts})")
    common.open_screen(bench, HISTORY_PAGE)
    said = bench.ui.wait(pattern="Ancienne version retirée")
    bench.screenshot("historique")
    bench.check(bool(said), "OLD-003: the history shows « Ancienne version retirée »")
    common.open_screen(bench, apps.PAGE)


def unread(bench: Bench) -> None:
    """OLD-005: a part of flatpak's installation not read, no runtime is offered at all."""
    common.install_runtime(bench, UNUSED)
    folder = f"{FLATPAK_RUNTIMES}/{PINNED.id}"
    bench.root(f"chmod 000 {folder}")
    rows = look(bench)
    bench.ui.wait(FLATPAKS_UNREAD)
    bench.screenshot("flatpaks-non-verifies")
    bench.root(f"chmod 755 {folder}")
    bench.check(not rows, f"OLD-005: one runtime unreadable, none is offered and the screen says so ({rows})")
    rows = look(bench)
    bench.check(len(rows) == 1 and re.search(runtime_row(UNUSED), rows[0]) is not None,
                f"OLD-005: read again whole, the unused runtime is offered ({rows})")
