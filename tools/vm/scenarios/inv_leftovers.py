"""Invariant 7, leftovers: a folder goes to the trash only if its application is still gone and nothing in it changed.

Between the search and the move: a snap is installed again (INV-711), a file
deep inside is written with its date set back, a folder is replaced by its
copy (INV-713), exclusions are added on a folder, inside it, by name, and
above another (INV-714); a control goes. Then the folder that holds them
becomes a link (INV-713), and snapd stops answering (INV-712).
"""

from __future__ import annotations

from okapivm import apps, common
from okapivm.bench import Bench
from scenarios import _user_files as files

TAGS = ["apps", "leftovers", "invariant", "invariant-7", "trash"]

SNAPS = f"{files.HOME}/snap"
FLATPAKS = f"{files.HOME}/.var/app"
FLATPAKS_MOVED = f"{files.HOME}/.var/app-moved"
FILE = "common/deep/er/data.bin"
AGAIN = common.Snap("okapi-vm-again")
WRITTEN = "okapi-vm-written"
REPLACED = "okapi-vm-replaced"
EXCLUDED = "okapi-vm-excluded"
EXCLUDED_BELOW = "okapi-vm-below"
EXCLUDED_BY_NAME = "okapi-vm-name"
NAMED = "common/deep/keep.okapi"
NAME_PATTERN = "*.okapi"
CONTROL = "okapi-vm-control"
UNREAD = "okapi-vm-unread"
UNDER_EXCLUSION = "org.okapi.vm.Above"
INSTALLED_AGAIN = {f"{SNAPS}/{AGAIN.name}": ("Installed", "INV-711 (its snap installed again)")}
KEPT = {
    f"{SNAPS}/{WRITTEN}": ("Changed", "INV-713 (a file written deep inside, its date set back)"),
    f"{SNAPS}/{REPLACED}": ("Changed", "INV-713 (replaced by its copy)"),
    f"{SNAPS}/{EXCLUDED}": ("Excluded", "INV-714 (excluded itself)"),
    f"{SNAPS}/{EXCLUDED_BELOW}": ("Excluded", "INV-714 (a folder inside excluded)"),
    f"{SNAPS}/{EXCLUDED_BY_NAME}": ("Excluded", "INV-714 (a file inside excluded by its name)"),
    f"{FLATPAKS}/{UNDER_EXCLUSION}": ("Excluded", "INV-714 (the folder holding it excluded)"),
}


def shown(path: str) -> str:
    return files.shown(path)


def move(bench: Bench, *paths: str) -> dict[str, str]:
    outcomes = apps.trash_leftovers(bench)
    bench.check(outcomes.keys() == set(paths), f"each folder asked for is answered ({outcomes})")
    return outcomes


def check_kept(bench: Bench, entry: str, path: str, digest: str, outcome: str, reason: str) -> None:
    bench.check(outcome == reason, f"{entry}: kept, {reason} (journal: {outcome})")
    files.check_kept_whole(bench, entry, f"{path}/{FILE}", digest)
    bench.check(path not in common.trashed(bench), f"{entry}: the folder is not in the trash")


def run(bench: Bench) -> None:
    with_snapd = common.has_snapd(bench)
    kept = {**INSTALLED_AGAIN, **KEPT} if with_snapd else KEPT
    if with_snapd:
        common.build_snap(bench, AGAIN)
    folders = [*kept, f"{SNAPS}/{CONTROL}", f"{SNAPS}/{UNREAD}"]
    common.plant(bench, common.Files(bench.accounts.admin.name, [
        *(f"{folder}/{FILE}" for folder in folders), f"{SNAPS}/{EXCLUDED_BY_NAME}/{NAMED}",
    ], size=50_000))
    bench.launch_app()
    apps.open_tab(bench, apps.LEFTOVERS_TAB, apps.LEFTOVERS_SHOWN)

    asked = [*kept, f"{SNAPS}/{CONTROL}"]
    apps.check_leftovers(bench, *(shown(path) for path in asked))
    bench.screenshot("restes-coches")
    written = f"{SNAPS}/{WRITTEN}/{FILE}"
    bench.user(" && ".join([
        f"touch -r {written} {files.HOME}/date",
        f"printf x | dd of={written} bs=1 seek=100 conv=notrunc status=none",
        f"touch -r {files.HOME}/date {written}",
        f"mv {SNAPS}/{REPLACED} {files.HOME}/original && cp -a {files.HOME}/original {SNAPS}/{REPLACED}",
    ]))
    if with_snapd:
        common.install_snap(bench, AGAIN)
    common.write_settings(bench, {"exclusions": [
        f"{SNAPS}/{EXCLUDED}", f"{SNAPS}/{EXCLUDED_BELOW}/common/deep", NAME_PATTERN, FLATPAKS,
    ]})
    digests = {path: files.checksum(bench, f"{path}/{FILE}") for path in asked}
    outcomes = move(bench, *asked)
    bench.screenshot("recu")
    for path, (reason, entry) in kept.items():
        check_kept(bench, entry, path, digests[path], outcomes[path], reason)
    bench.check(outcomes[f"{SNAPS}/{CONTROL}"] == apps.TRASHED and f"{SNAPS}/{CONTROL}" in common.trashed(bench),
                "INV-713: the control, untouched, went to the trash")
    receipt = [label for label in apps.labels(bench) if label.startswith("Mis à la corbeille : 1 (")]
    bench.check(any(f"Laissés en place : {len(kept)}." in label for label in receipt),
                f"INV-713: the screen says one went and {len(kept)} stayed ({receipt})")

    common.write_settings(bench, {})
    apps.look_again(bench, apps.LEFTOVERS_SHOWN)
    linked(bench)
    if with_snapd:
        source_unread(bench)


def linked(bench: Bench) -> None:
    path = f"{FLATPAKS}/{UNDER_EXCLUSION}"
    digest = files.checksum(bench, f"{path}/{FILE}")
    apps.check_leftovers(bench, shown(path))
    bench.user(f"mv {FLATPAKS} {FLATPAKS_MOVED} && ln -s {FLATPAKS_MOVED} {FLATPAKS}")
    outcome = move(bench, path)[path]
    check_kept(bench, "INV-713 (the folder holding it became a link)", path, digest, outcome, "Changed")
    apps.look_again(bench, apps.LEFTOVERS_SHOWN)
    rows = apps.rows(bench)
    bench.check(not any(UNDER_EXCLUSION in row for row in rows),
                f"INV-713: through the link, a new search proposes nothing ({rows})")


def source_unread(bench: Bench) -> None:
    path = f"{SNAPS}/{UNREAD}"
    digest = files.checksum(bench, f"{path}/{FILE}")
    apps.check_leftovers(bench, shown(path))
    bench.root("systemctl stop snapd.socket snapd.service")
    outcome = move(bench, path)[path]
    check_kept(bench, "INV-712 (snapd no longer answers)", path, digest, outcome, "SourceUnread")
