"""Updates: a security fix copied to `-updates`, as Ubuntu does, is still counted and shown as one.

Ubuntu copies its fixes from `-security` to `-updates`, which APT lists first,
and PackageKit tells an update's kind from the first archive of its version
alone: here it calls no update a security one. Okapi says so all the same of
the version copied, and of a newer one that hides a fix not installed yet;
never of a plain update, nor of one whose fix is installed already (MAJ-002).
The list of `-security` unreadable, the updates are still all said, their
kinds PackageKit's alone, and the journal says what could not be read.
"""

from __future__ import annotations

from okapivm import common
from okapivm.bench import Bench
from scenarios import _updates as updates

TAGS = ["updates"]

# Its source sorts before the security suite's: APT lists it first, as Ubuntu's.
UPDATES_SUITE = "okapi-updates"
OLD, FIX, LATER = "1.0", "2.0", "2.1"
COPIED = "okapi-copied"
HIDDEN = "okapi-hidden"
FIXED = "okapi-fixed"
PLAIN = "okapi-plain"
INSTALLED = {COPIED: OLD, HIDDEN: OLD, FIXED: FIX, PLAIN: OLD}
IN_UPDATES = {COPIED: FIX, HIDDEN: LATER, FIXED: LATER, PLAIN: FIX}
IN_SECURITY = (COPIED, HIDDEN, FIXED)
SECURITY = {COPIED, HIDDEN}
SECURITY_LIST = f"{common.APT_LISTS}/*{common.APT_SECURITY_SUITE}_*Packages"
LIST_UNREADABLE = "security list not read"


def item(name: str) -> str:
    kind = "mise à jour de sécurité" if name in SECURITY else "mise à jour"
    return f"{name}, {kind}, version {IN_UPDATES[name]}"


def run(bench: Bench) -> None:
    updates.prepare(bench, *(common.Package(name, version) for name, version in INSTALLED.items()))
    updates.offer(bench, *(common.Package(name, version) for name, version in IN_UPDATES.items()), suite=UPDATES_SUITE)
    updates.offer(bench, *(common.Package(name, FIX) for name in IN_SECURITY), suite=common.APT_SECURITY_SUITE)
    policy = bench.root(f"apt-cache policy {COPIED}")
    bench.log(f"APT: {policy}")
    bench.check(policy.index(UPDATES_SUITE) < policy.index(common.APT_SECURITY_SUITE),
                f"APT lists {UPDATES_SUITE} before {common.APT_SECURITY_SUITE}")
    bench.log(f"PackageKit: {bench.root('pkgcli --json list-updates')}")

    bench.launch_app()
    common.open_screen(bench, updates.PAGE)
    read = updates.search_now(bench)
    bench.screenshot("securite")
    said = [node["name"] for node in bench.ui.find(pattern=updates.JUST_SEARCHED)]
    bench.check(read.get("updates") == len(IN_UPDATES) and read.get("security") == len(SECURITY),
                f"MAJ-002: {len(SECURITY)} of the {len(IN_UPDATES)} updates are security ones ({read}, {said})")
    bench.check(any(f"dont {len(SECURITY)} de sécurité" in name for name in said),
                f"MAJ-002: the page says « dont {len(SECURITY)} de sécurité » ({said})")
    fold = bench.ui.node(pattern="^Système .*, (replié|déplié)$", role="button")
    if fold["name"].endswith("replié"):
        bench.ui.click(fold["name"], role="button")
    bench.ui.wait(item(PLAIN), role="list-item")
    shown = {node["name"] for node in bench.ui.find(pattern="^okapi-", role="list-item")}
    bench.screenshot("liste")
    bench.check(shown == {item(name) for name in IN_UPDATES}, f"MAJ-002: each update shows its kind ({shown})")

    unreadable(bench)


def unreadable(bench: Bench) -> None:
    bench.root(f"chmod 000 {SECURITY_LIST}")
    bench.advance_clock(6 * 60)
    mark = len(common.journal(bench))
    common.open_screen(bench, "Accueil")
    common.open_screen(bench, updates.PAGE)
    read = updates.wait_event(bench, mark, updates.SYSTEM_READ)
    traced = common.traced(bench, LIST_UNREADABLE, mark)
    bench.check(read.get("updates") == len(IN_UPDATES) and read.get("security") == 0 and bool(traced),
                f"MAJ-002: the security list unreadable, the kinds are PackageKit's alone and the journal says why ({read}, {traced})")
