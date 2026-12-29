"""Duplicates: a folder always kept keeps the other copies and never loses one, seen elsewhere by a bind mount too.

Two folders always kept: Archives, in the home folder, and one on a FAT disk,
whose line says why no search starts. That one taken out, the search marks the
copy of Archives and checks the others; the folder of Archives bind-mounted in
Documents never offers its files as copies of their own. Then the real move.
"""

from __future__ import annotations

from okapivm import common
from okapivm.bench import Bench
from scenarios import _user_files as files

TAGS = ["duplicates", "invariant", "invariant-7", "trash"]

SIZE = 2_000_000
NAME = "photo.bin"
ARCHIVES = f"{files.HOME}/Archives"
KEPT = f"{ARCHIVES}/2025/{NAME}"
SEEN_ELSEWHERE = f"{files.HOME}/Documents/2025"
ASKED = [f"{files.HOME}/Documents/{NAME}", f"{files.HOME}/Téléchargements/{NAME}"]
STICK = "/media/tester/STICK"
UNSURE = "STICK, Okapi ne peut pas vérifier les copies sur ce disque."
FOUND = r" en double dans "


def run(bench: Bench) -> None:
    files.random_file(bench, KEPT, SIZE, *ASKED)
    digest = files.checksum(bench, KEPT)
    common.bind_mount(bench, f"{ARCHIVES}/2025", SEEN_ELSEWHERE)
    common.mount_fat(bench, STICK)
    common.write_settings(bench, {"referenceFolders": [ARCHIVES, STICK]})

    bench.launch_app()
    refused(bench)
    marked(bench)
    moved(bench, digest)


def refused(bench: Bench) -> None:
    """DBL-014."""
    common.open_screen(bench, files.DUPLICATES)
    files.choose_folders(bench, "Documents", "Téléchargements")
    bench.ui.click("Rechercher", role="button")
    bench.check(bool(bench.ui.wait(UNSURE, role="list-item")), f"DBL-014: the line says « {UNSURE} »")
    bench.screenshot("depart-refuse")
    bench.check(bool(bench.ui.find("Où chercher ?")), "DBL-014: no search started")
    bench.ui.click("Retirer STICK des dossiers à toujours garder", role="button")
    bench.ui.wait("Archives, ~/Archives", role="list-item")
    settings = common.read_store(bench, common.SETTINGS)
    bench.check(settings["referenceFolders"] == [ARCHIVES], "DBL-014: taken out of the settings")
    bench.screenshot("depart")


def marked(bench: Bench) -> None:
    """DBL-015, INV-719."""
    bench.ui.click("Rechercher", role="button")
    bench.ui.wait(pattern=FOUND, role="label", timeout=files.SEARCH_TIMEOUT_SECONDS)
    kept = files.copy_box(bench, NAME, KEPT)
    bench.screenshot("resultat")
    bench.check(not files.checked(kept) and not files.enabled(kept), "DBL-015: the copy always kept cannot be checked")
    for path in ASKED:
        bench.check(files.checked(files.copy_box(bench, NAME, path)), f"DBL-015: {path} is checked beforehand")
    elsewhere = bench.ui.find(pattern=files.copy_row(f"{SEEN_ELSEWHERE}/{NAME}"), role="check-box")
    bench.check(not elsewhere, "INV-719: the bind mount offers no copy of its own")


def moved(bench: Bench, digest: str) -> None:
    """INV-719."""
    mark = files.trash_checked(bench)
    bench.screenshot("recu")
    done = files.outcomes(bench, mark)
    bench.check(done == dict.fromkeys(ASKED, files.TRASHED), f"INV-719: only the copies asked for moved ({done})")
    for path in ASKED:
        files.check_trashed(bench, "INV-719", path, digest)
    for path in (KEPT, f"{SEEN_ELSEWHERE}/{NAME}"):
        files.check_kept_whole(bench, "INV-719", path, digest)
