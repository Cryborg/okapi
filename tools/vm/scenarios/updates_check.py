"""Updates: the search, its list and its moments, a restart awaited, snapd's schedule, the home page's widget.

Ubuntu's repositories set aside: only the bench's suites offer updates. The
widget alone on the home page says « Recherche… » while PackageKit is held,
then « Système et snaps à jour », and opens the page (ACC-018). Then a signed
suite and its `-security` sibling: « Rechercher maintenant » downloads the lists, and
opening the page searches again only past five minutes (MAJ-001); the list puts
the security update first, says the update held back by a missing dependency,
and hides the lines past the first ones (MAJ-002). The lists aged eight days
(MAJ-003), a restart awaited (MAJ-010), snapd's own refreshes (MAJ-012), and
last no PackageKit nor snapd at all (MAJ-004).

MAJ-012 is partial: snapd in the machine never says its next refresh
(`/v2/system-info` has no `refresh.next`), so « Prochain passage » is left to
the tests of `okapi-tools`.
"""

from __future__ import annotations

import shlex
import time

from okapivm import common, config
from okapivm.bench import Bench
from scenarios import _updates as updates

TAGS = ["updates"]

HOME_PAGE = "Accueil"
WIDGET = "Mises à jour"
WIDGET_ROLE = "panel"
UP_TO_DATE = "Système et snaps à jour"
UP_TO_DATE_WITHOUT_SNAPD = "Système à jour"
SEARCHING = "Recherche…"
SEE_UPDATES = "Voir les mises à jour"
PACKAGEKIT_NAME = "org.freedesktop.PackageKit"
SNAPD_UNITS = ("snapd.socket", "snapd.service")
SEARCHED = "updates searched"
REBOOT_REQUIRED = "/run/reboot-required"
REBOOT_PACKAGES = ("okapi-u1", "okapi-u2")

SECURITY = "okapi-sec"
HELD = "okapi-held"
PLAIN = tuple(f"okapi-u{index}" for index in range(1, 7))
NEW_VERSION = "2.0"
# The list shows this many lines first (SYSTEM_LINES_FIRST).
LINES_FIRST = 6
# Okapi reads the list again on opening its page past this age (READ_AGAIN_AFTER).
READ_AGAIN_SECONDS = 6 * 60
DAY_SECONDS = 24 * 3600
OLD_LISTS_SECONDS = 8 * DAY_SECONDS
OLD_LISTS_AFTER_SECONDS = 7 * DAY_SECONDS


def given(bench: Bench) -> dict[str, str]:
    """Each update offered that PackageKit gives, and how its line says it."""
    held = {HELD: "retenue par le système"} if bench.machine.home.system.gives_held_updates else {}
    return {SECURITY: "mise à jour de sécurité", **held, **dict.fromkeys(PLAIN, "mise à jour")}


def item(name: str, kind: str) -> str:
    return f"{name}, {kind}, version {NEW_VERSION}"


def lines(bench: Bench) -> list[str]:
    return [node["name"] for node in bench.ui.find(pattern=f", .*, version {NEW_VERSION}$", role="list-item")]


def open_again(bench: Bench) -> None:
    """The page left for the home page, then opened again."""
    common.open_screen(bench, HOME_PAGE)
    common.open_screen(bench, updates.PAGE)


def wait_widget(bench: Bench, expected: str) -> str:
    """Waits for the widget's description to be `expected`, and gives the last one read."""
    deadline = time.monotonic() + updates.SEARCH_TIMEOUT_SECONDS
    said = ""
    while time.monotonic() < deadline:
        said = bench.ui.node(WIDGET, role=WIDGET_ROLE).get("description", "")
        if said == expected:
            break
        time.sleep(updates.POLL_SECONDS)
    return said


def run(bench: Bench) -> None:
    installed = [common.Package(name) for name in (SECURITY, HELD, *PLAIN)]
    common.write_store(bench, "dashboard.json", {"version": 1, "widgets": [{"kind": "updates", "size": "small"}]})
    updates.prepare(bench, *installed)

    widget(bench)
    updates.offer(bench, common.Package(SECURITY, NEW_VERSION), suite=common.APT_SECURITY_SUITE)
    updates.offer(bench, *(common.Package(name, NEW_VERSION) for name in PLAIN),
                  common.Package(HELD, NEW_VERSION, fields=(("Depends", "okapi-missing"),)))
    search(bench)
    listed(bench)
    old_lists(bench)
    restart(bench)
    if common.has_snapd(bench):
        snaps(bench)
    no_source(bench)


def widget(bench: Bench) -> None:
    """ACC-018."""
    bench.root(f"busctl call {PACKAGEKIT_NAME} /org/freedesktop/PackageKit org.freedesktop.DBus.Peer Ping")
    bench.root(shlex.join(["systemctl", "kill", "--signal=SIGSTOP", common.PACKAGEKIT]))
    bench.log("PackageKit stopped where it stands: the search waits on it")
    mark = len(common.journal(bench))
    bench.launch_app()
    searching = bench.ui.wait(SEARCHING, role="label")
    bench.screenshot("widget-recherche")
    bench.root(shlex.join(["systemctl", "kill", "--signal=SIGCONT", common.PACKAGEKIT]))
    up_to_date = UP_TO_DATE if common.has_snapd(bench) else UP_TO_DATE_WITHOUT_SNAPD
    said = wait_widget(bench, up_to_date)
    read = updates.wait_event(bench, mark, updates.SYSTEM_READ)
    bench.screenshot("widget-a-jour")
    bench.check(bool(searching), "ACC-018: the widget says « Recherche… » while the search runs")
    bench.check(said == up_to_date and read.get("updates") == 0,
                f"ACC-018: the widget says « {up_to_date} », and PackageKit offered nothing ({said!r}, {read})")
    bench.ui.click(SEE_UPDATES, role="button")
    shown = bench.ui.wait(updates.PAGE, role="button", state=common.SELECTED)
    bench.check(bool(shown) and bool(bench.ui.find(updates.SEARCH_NOW, role="button")),
                "ACC-018: « Voir les mises à jour » opens the updates page")


def downloaded_at(bench: Bench) -> int:
    """When the lists were last downloaded, which their own date does not say where APT leaves no stamp."""
    if bench.machine.home.system.apt_stamp:
        return updates.lists_date(bench)
    return min(updates.release_dates(bench, "Z"))


def search(bench: Bench) -> None:
    """MAJ-001."""
    before = downloaded_at(bench)
    bench.advance_clock(60)
    read = updates.search_now(bench, pattern=r"^\d+ mises à jour, dont 1 de sécurité, recherché à l'instant$")
    bench.screenshot("recherche")
    after = downloaded_at(bench)
    bench.check(read.get("refresh") == "Done"
                and (after > before or bench.machine.home.system.apt_stamp == config.DAILY_STAMP),
                f"MAJ-001: « Rechercher maintenant » downloads the lists again ({read}, {before} → {after})")
    dated = updates.lists_date(bench)
    bench.check(updates.read_date(read) == dated, f"MAJ-001: the lists are dated as the system says ({read}, {dated})")
    bench.check(read.get("updates") == len(given(bench)) and read.get("security") == 1
                and read.get("blocked") == int(HELD in given(bench)),
                f"MAJ-001: the search finds the {len(given(bench))} updates of the suites ({read})")

    mark = len(common.journal(bench))
    open_again(bench)
    bench.ui.wait(updates.SEARCH_NOW, role="button")
    bench.check(not common.traced(bench, SEARCHED, mark),
                "MAJ-001: the page opened again within five minutes reads no list")
    bench.advance_clock(READ_AGAIN_SECONDS)
    mark = len(common.journal(bench))
    open_again(bench)
    read = updates.wait_event(bench, mark, updates.SYSTEM_READ)
    bench.check(read.get("refresh") == "NotAsked" and read.get("updates") == len(given(bench)),
                f"MAJ-001: past five minutes, opening the page searches again, lists not downloaded ({read})")


def listed(bench: Bench) -> None:
    """MAJ-002."""
    fold = bench.ui.node(pattern="^Système .*, (replié|déplié)$", role="button")
    if fold["name"].endswith("replié"):
        bench.ui.click(fold["name"], role="button")
    expected = {item(name, kind) for name, kind in given(bench).items()}
    others = len(expected) - LINES_FIRST
    more = f"Afficher les {others} autres" if others > 1 else "Afficher l'autre"
    bench.ui.wait(more, role="button")
    first = lines(bench)
    bench.screenshot("liste")
    bench.check(len(first) == LINES_FIRST and first[0] == item(SECURITY, "mise à jour de sécurité"),
                f"MAJ-002: {LINES_FIRST} lines first, the security update on top ({first})")
    bench.ui.click(more, role="button")
    bench.ui.wait(more, role="button", gone=True)
    every = lines(bench)
    bench.screenshot("liste-entiere")
    bench.check(set(every) == expected and len(every) == len(expected),
                f"MAJ-002: « {more} » shows every line, the held one said held if given ({every})")
    simulated = bench.root("apt-get --simulate dist-upgrade")
    bench.check(f"Inst {HELD} " not in simulated and f"Inst {SECURITY} " in simulated,
                f"MAJ-002: APT holds {HELD} back and installs {SECURITY}")


def old_lists(bench: Bench) -> None:
    """MAJ-003."""
    bench.advance_clock(OLD_LISTS_SECONDS)
    mark = len(common.journal(bench))
    open_again(bench)
    read = updates.wait_event(bench, mark, updates.SYSTEM_READ)
    badge = bench.ui.wait(pattern="^Liste du ", role="label")
    bench.screenshot("listes-anciennes")
    age = int(bench.root("date +%s")) - updates.lists_date(bench)
    bench.check(bool(badge) and read.get("refresh") == "NotAsked" and age > OLD_LISTS_AFTER_SECONDS,
                f"MAJ-003: lists {age // DAY_SECONDS} days old are said of their date "
                f"({[node['name'] for node in badge]}), not downloaded at opening")


def restart(bench: Bench) -> None:
    """MAJ-010."""
    bench.root("\n".join([f"touch {REBOOT_REQUIRED}",
                          f"printf '%s\\n' {shlex.join(REBOOT_PACKAGES)} > {REBOOT_REQUIRED}.pkgs"]))
    bench.advance_clock(READ_AGAIN_SECONDS)
    open_again(bench)
    said = [bench.ui.wait("Redémarrage attendu", timeout=updates.SEARCH_TIMEOUT_SECONDS),
            bench.ui.wait("Un redémarrage termine des mises à jour déjà installées.", role="label"),
            bench.ui.wait(f"{len(REBOOT_PACKAGES)} paquets", role="button")]
    bench.screenshot("redemarrage")
    bench.check(all(said), "MAJ-010: /run/reboot-required gives « Redémarrage attendu » and the packages it names")
    bench.root(f"rm -f -- {REBOOT_REQUIRED} {REBOOT_REQUIRED}.pkgs")


def snaps(bench: Bench) -> None:
    """MAJ-012, partial."""
    said = bench.ui.wait("Les applis snap se mettent à jour seules.", role="label")
    schedule = common.snapd_get(bench, "/v2/system-info").get("refresh", {})
    bench.check(bool(said) and "next" not in schedule,
                f"MAJ-012 (partial): snapd says no next refresh, the page says snaps refresh alone ({schedule})")


def no_source(bench: Bench) -> None:
    """MAJ-004."""
    common.hide_packagekit(bench)
    if common.has_snapd(bench):
        bench.root(shlex.join(["systemctl", "stop", *SNAPD_UNITS]))
        bench.log("snapd stopped")
    bench.advance_clock(READ_AGAIN_SECONDS)
    mark = len(common.journal(bench))
    open_again(bench)
    said = bench.ui.wait("Okapi ne trouve pas de gestionnaire de mises à jour sur ce système.",
                         timeout=updates.SEARCH_TIMEOUT_SECONDS)
    bench.screenshot("aucune-source")
    absent = [event["message"] for event in (common.traced(bench, "no PackageKit on this system", mark)
                                             + common.traced(bench, "no snapd on this system", mark))]
    activatable = bench.root("busctl list --activatable --no-legend")
    bench.check(bool(said) and len(absent) == 2 and PACKAGEKIT_NAME not in activatable,
                f"MAJ-004: neither PackageKit nor snapd found, and the page says so ({absent})")
