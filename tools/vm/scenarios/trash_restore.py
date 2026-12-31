"""Trash: what the trashes hold, put back where it was; nothing written over; a key pulled out right after.

Files and folders trashed by GLib in the home folder, on an ext4 disk, on a
FAT key and on an exFAT one, listed together and restored from the screen
(CRB-001, 002), the kernel's cache emptied before it: on FAT an entry then has
another inode number. Then what must stay does, with its reason: a name taken
since (CRB-003), a folder replaced by a file (CRB-004), a volume unmounted
since the reading (CRB-005), an entry put by hand in `files/` (CRB-006). That
entry then goes into a folder chosen in the desktop's window, once the window
closed for nothing, a folder of another disk and one where its name is taken
have left it in the trash (CRB-009, 010). Last,
a FAT key and an exFAT one pulled out of the machine as soon as the screen
says « restauré », the kernel's own writing back held off, then plugged in
again: each file is whole, at one place only (CRB-007). A file moved by hand
at the same moment, never synced, tells that the pulling does lose what waits.
"""

from __future__ import annotations

import re
import shlex
import time
from dataclasses import dataclass

from okapivm import common, config
from okapivm.bench import Bench, Ui
from scenarios import _user_files as files

TAGS = ["trash", "mounts"]

PAGE = "Corbeille"
LIST = "Corbeille"
RESTORE = "Restaurer"
REFRESH = "Actualiser"
RESTORE_INTO = "Restaurer dans…"
# The desktop's folder chooser: Files draws it for the portal, which draws its own on Ubuntu 24.04.
FILES_CHOOSER = "nautilus"
PORTAL_CHOOSER = "xdg-desktop-portal-gnome"
CHOOSE = r"^(Sélectionner|Ouvrir|Choisir)$"
BACK = "En arrière"
CHOOSER_TIMEOUT_SECONDS = 30
# crates/app/src/folder_chooser.rs
CHOSEN = "folder chosen"
CLOSED = "folder chooser closed by the user"
EMPTY = "La corbeille est vide"
SIZE = 300_000
KEY_MEGABYTES = 256
RESTORE_TIMEOUT_SECONDS = 60
POLL_SECONDS = 0.5
PLUG_TIMEOUT_SECONDS = 20
# crates/tools/src/trash_bin/reading.rs
READ = "trashes read"
TRASH = "~/.local/share/Trash"

DISK = "DISQUE"
FAT = "CLEFAT"
EXFAT = "CLEEXFAT"
KEYS = {"okapi-vm-fat": "vfat", "okapi-vm-exfat": "exfat"}
# Long enough for the kernel to write nothing back by itself during the scenario.
HELD_OFF = ["vm.dirty_writeback_centisecs=0", "vm.dirty_expire_centisecs=360000"]


@dataclass(frozen=True)
class Entry:
    """A file that was trashed: where it was, and its content."""

    path: str
    digest: str

    @property
    def name(self) -> str:
        return self.path.rsplit("/", 1)[-1]


def top(bench: Bench, volume: str) -> str:
    return f"/run/media/{bench.accounts.admin.name}/{volume}"


def held_files(bench: Bench, mountpoint: str) -> str:
    """Where the trash of a volume holds its entries."""
    return f"{mountpoint}/.Trash-{bench.user('id -u').strip()}/files"


def trash(bench: Bench, path: str) -> None:
    """Trashed by GLib, a second after the one before: a date of `.trashinfo` holds no less."""
    bench.user(f"sleep 1; gio trash -- {common.shell_path(path)}")


def trash_file(bench: Bench, path: str) -> Entry:
    common.plant(bench, common.Files(bench.accounts.admin.name, [path], SIZE))
    entry = Entry(path, files.checksum(bench, path))
    trash(bench, path)
    return entry


def line(name: str) -> str:
    return f"^{re.escape(name)}, "


def check_box(bench: Bench, name: str) -> None:
    bench.ui.reveal(pattern=line(name), role="check-box", within=LIST)
    bench.ui.click(pattern=line(name), role="check-box")


def restore(bench: Bench, said: str) -> None:
    bench.ui.click(RESTORE, role="button")
    bench.ui.wait(said, timeout=RESTORE_TIMEOUT_SECONDS)


def read_again(bench: Bench) -> None:
    before = len(common.traced(bench, READ))
    bench.ui.click(REFRESH, role="button")
    deadline = time.monotonic() + RESTORE_TIMEOUT_SECONDS
    while len(common.traced(bench, READ)) == before:
        bench.check(time.monotonic() < deadline, "the trashes are read again")
        time.sleep(POLL_SECONDS)


def check_back(bench: Bench, identifier: str, entry: Entry) -> None:
    bench.check(files.checksum(bench, entry.path) == entry.digest, f"{identifier}: {entry.path} is back, whole")


def exists(bench: Bench, path: str) -> bool:
    return bool(common.present(bench, common.Files(bench.accounts.admin.name, [path])))


def goes_back(bench: Bench) -> None:
    """CRB-001 and CRB-002."""
    common.mount_disk(bench, top(bench, DISK))
    common.mount_fat(bench, top(bench, FAT))
    common.mount_fat(bench, top(bench, EXFAT), filesystem="exfat")
    entries = [
        trash_file(bench, path)
        for path in (
            "~/Documents/lettre.txt",
            f"{top(bench, DISK)}/Films/film.mp4",
            f"{top(bench, FAT)}/Photos/plage.jpg",
            f"{top(bench, EXFAT)}/Photos/montagne.jpg",
        )
    ]
    folders = {}
    for folder in ("~/Musique/album", f"{top(bench, FAT)}/vacances"):
        inside = f"{folder}/a/b.bin"
        common.plant(bench, common.Files(bench.accounts.admin.name, [inside], SIZE))
        folders[folder] = Entry(inside, files.checksum(bench, inside))
        trash(bench, folder)
    # Its folder is gone too: it is made again.
    bench.user("rmdir ~/Musique ~/Documents")
    bench.check(len(common.trashed(bench)) == len(entries) + len(folders), "gio lists what was trashed")

    bench.launch_app()
    common.open_screen(bench, PAGE)
    count = len(entries) + len(folders)
    bench.ui.wait(f"{count} éléments")
    bench.screenshot("liste")
    shown = [node["name"] for node in bench.ui.find(pattern=r", non coché$", role="check-box")]
    names = [name.split(",")[0] for name in shown]
    expected = ["vacances", "album", "montagne.jpg", "plage.jpg", "film.mp4", "lettre.txt"]
    bench.check(names == expected, f"CRB-001: the last deleted first, from every disk ({names})")
    places = [top(bench, FAT), "~/Musique", f"{top(bench, EXFAT)}/Photos", f"{top(bench, FAT)}/Photos",
              f"{top(bench, DISK)}/Films", "~/Documents"]
    told = [f", de {place}, " in name for name, place in zip(shown, places, strict=True)]
    bench.check(all(told), f"CRB-001: each with the folder it was in ({shown})")

    held = [f"{held_files(bench, top(bench, volume))}/{name}" for volume, name in
            ((FAT, "plage.jpg"), (EXFAT, "montagne.jpg"))]
    numbers = "stat -c %i " + shlex.join(held)
    before = bench.user(numbers).split()
    bench.root("sync && echo 3 > /proc/sys/vm/drop_caches")
    after = bench.user(numbers).split()
    bench.check(all(old != new for old, new in zip(before, after, strict=True)),
                f"CRB-002: on FAT and exFAT, the kernel forgot the inode numbers ({before}, then {after})")
    for name in expected:
        check_box(bench, name)
    restore(bench, f"{count} éléments restaurés")
    bench.screenshot("restaures")
    bench.check(bool(bench.ui.find(EMPTY)), "CRB-002: nothing is left on the screen")
    for entry in [*entries, *folders.values()]:
        check_back(bench, "CRB-002", entry)
    bench.check(not common.trashed(bench), "CRB-002: gio lists nothing any more")


def stays(bench: Bench) -> None:
    """CRB-003 to CRB-006."""
    taken = trash_file(bench, "~/Documents/pris.txt")
    replaced = trash_file(bench, "~/remplace/dedans.txt")
    away = trash_file(bench, f"{top(bench, DISK)}/parti.bin")
    bench.user(f"echo pose > {common.shell_path(f'{TRASH}/files/a-la-main.txt')}")
    bench.user("echo autre > ~/Documents/pris.txt && rmdir ~/remplace && echo fichier > ~/remplace")
    read_again(bench)
    bench.ui.wait("4 éléments")
    unknown = bench.ui.node(pattern=line("a-la-main.txt"), role="check-box")
    bench.check("emplacement d'origine inconnu, ne peut pas être coché" in unknown["name"],
                f"CRB-006: an entry without information says so ({unknown['name']!r})")
    for entry in (taken, replaced, away):
        check_box(bench, entry.name)
    common.unmount(bench, top(bench, DISK))
    restore(bench, "Rien n'a été restauré")
    bench.screenshot("restes")
    for identifier, entry, reason in (
        ("CRB-003", taken, "un élément porte déjà ce nom à cet endroit"),
        ("CRB-004", replaced, "son dossier d'origine a été remplacé"),
        ("CRB-005", away, "introuvable"),
    ):
        said = bench.ui.node(pattern=line(entry.name), role="check-box")["name"]
        bench.check(reason in said and said.endswith("non coché"), f"{identifier}: it stays and says why ({said!r})")
    bench.check(bench.user("cat ~/Documents/pris.txt ~/remplace") == "autre\nfichier\n",
                "CRB-003, CRB-004: nothing was written over")
    common.mount_image(bench, top(bench, DISK))
    in_trash = common.trashed(bench)
    bench.check(all(common.expand_home(bench, entry.path) in in_trash for entry in (taken, replaced, away)),
                f"CRB-003 to CRB-005: all three are still in their trash ({sorted(in_trash)})")

    # The reason gone, the same line goes back.
    bench.user("rm ~/Documents/pris.txt")
    read_again(bench)
    check_box(bench, taken.name)
    restore(bench, "1 élément restauré")
    check_back(bench, "CRB-003", taken)


def ask_folder(bench: Bench, name: str) -> Ui:
    """« Restaurer dans… » pressed for the entry `name`: the chooser, open."""
    bench.click_at(*bench.ui.center(bench.ui.reveal(pattern=line(name), role="check-box", within=LIST)))
    bench.ui.click(RESTORE_INTO, role="button")
    chooser = Ui(bench, FILES_CHOOSER if bench.machine.home.ubuntu == config.HOST_UBUNTU else PORTAL_CHOOSER)
    chooser.wait(pattern=CHOOSE, role="button", timeout=CHOOSER_TIMEOUT_SECONDS)
    return chooser


def wait_traced(bench: Bench, message: str, before: int) -> None:
    deadline = time.monotonic() + CHOOSER_TIMEOUT_SECONDS
    while len(common.traced(bench, message)) == before:
        bench.check(time.monotonic() < deadline, f"the chooser answers: {message}")
        time.sleep(POLL_SECONDS)


def restore_into(bench: Bench, name: str, folder: str, said: str) -> None:
    """The entry `name` asked for in `folder`, its path typed in the chooser."""
    before = len(common.traced(bench, CHOSEN))
    chooser = ask_folder(bench, name)
    bench.key("Ctrl+l")
    bench.key("Ctrl+a")
    bench.type_text(common.expand_home(bench, folder))
    if chooser.application == PORTAL_CHOOSER:
        # It completes the path by itself with the only file of the folder.
        bench.key("Delete")
    bench.key("Enter")
    # The portal's own chooser takes the folder typed at once.
    if chooser.application == FILES_CHOOSER:
        # Until it gets there, the chooser would give the folder it opened on.
        chooser.wait(BACK, role="button", state="sensitive", timeout=CHOOSER_TIMEOUT_SECONDS)
        bench.screenshot("selecteur")
        chooser.click(pattern=CHOOSE, role="button")
    wait_traced(bench, CHOSEN, before)
    bench.check(common.traced(bench, CHOSEN)[-1]["folder"] == common.expand_home(bench, folder),
                f"the folder typed is the one chosen ({folder})")
    bench.ui.wait(said, timeout=RESTORE_TIMEOUT_SECONDS)


def goes_elsewhere(bench: Bench) -> None:
    """CRB-009 and CRB-010."""
    name = "a-la-main.txt"
    bench.user("mkdir ~/Retour ~/Occupe && echo autre > ~/Occupe/a-la-main.txt")
    read_again(bench)

    closed = len(common.traced(bench, CLOSED))
    ask_folder(bench, name)
    bench.key("Escape")
    wait_traced(bench, CLOSED, closed)
    # Traced before the screen hears it.
    bench.ui.wait(RESTORE_INTO, role="button", state="enabled")
    bench.check(not bench.ui.find("Rien n'a été restauré"), "CRB-009: the chooser closed, nothing is said")

    for folder, reason in ((top(bench, DISK), "ce dossier est sur un autre disque"),
                           ("~/Occupe", "un élément porte déjà ce nom à cet endroit")):
        restore_into(bench, name, folder, "Rien n'a été restauré")
        said = bench.ui.node(pattern=line(name), role="check-box")["name"]
        bench.check(reason in said, f"CRB-010: it stays and says why ({said!r})")
        read_again(bench)
    bench.check(bench.user(f"cat ~/Occupe/{name} {common.shell_path(f'{TRASH}/files/{name}')}") == "autre\npose\n",
                "CRB-010: nothing was written over, the entry is still in the trash")
    bench.check(not exists(bench, f"{top(bench, DISK)}/{name}"), "CRB-010: nothing was copied to the other disk")

    restore_into(bench, name, "~/Retour", "1 élément restauré")
    bench.screenshot("restaure-dans")
    bench.check(bench.user(f"cat ~/Retour/{name}") == "pose\n" and not exists(bench, f"{TRASH}/files/{name}"),
                "CRB-009: the entry without information is in the folder chosen, and there only")


def plug_in(bench: Bench, name: str, size_bytes: int | None = None) -> str:
    """The key plugged in, once the machine has seen it. Its device."""
    device = bench.machine.plug_key(name, size_bytes)
    bench.root(f"timeout {PLUG_TIMEOUT_SECONDS} sh -c 'until [ -b {device} ]; do sleep 0.2; done'")
    return device


def mount_key(bench: Bench, device: str, mountpoint: str) -> None:
    who = shlex.quote(bench.accounts.admin.name)
    bench.root(f"install -d {shlex.quote(mountpoint)} && "
               f"mount -o uid=$(id -u {who}),gid=$(id -g {who}) {shlex.quote(device)} {shlex.quote(mountpoint)}")


def pulled_out(bench: Bench, name: str, filesystem: str) -> None:
    """CRB-007."""
    mountpoint = top(bench, name)
    device = plug_in(bench, name, KEY_MEGABYTES * 1024 * 1024)
    bench.root(f"mkfs.{filesystem} {device}")
    mount_key(bench, device, mountpoint)
    # Two entries of 32 bytes each: with « . » and « .. », 14 of the 16 of a
    # sector of FAT, and the name of the next file lies across two.
    # Under a folder nothing else syncs.
    bench.user(f"mkdir -p {shlex.quote(f'{mountpoint}/Vacances/Voyage')} && touch {shlex.quote(mountpoint)}/Vacances/Voyage/remplit-{{1..6}}")
    synced = trash_file(bench, f"{mountpoint}/Vacances/Voyage/ancienne-{filesystem}.jpg")
    left = trash_file(bench, f"{mountpoint}/temoin-{filesystem}.bin")
    bench.root("sync")
    fresh = trash_file(bench, f"{mountpoint}/Photos/recente-{filesystem}.jpg")
    read_again(bench)
    for entry in (synced, fresh):
        check_box(bench, entry.name)
    held = held_files(bench, mountpoint)
    # Made again by the restoration, its folder must be on the key too.
    bench.user(f"rmdir {shlex.quote(f'{mountpoint}/Photos')}")
    restore(bench, "2 éléments restaurés")
    # Never synced: what the pulling loses.
    bench.user(f"mv -- {shlex.quote(f'{held}/{left.name}')} {shlex.quote(left.path)}")
    bench.machine.pull_key(name)
    bench.log(f"{name} pulled out")
    bench.root(f"umount -l {shlex.quote(mountpoint)}")
    # Its name outlives it a moment: plugged in again, the key would be taken for there.
    bench.root(f"timeout {PLUG_TIMEOUT_SECONDS} sh -c 'while [ -e {device} ]; do sleep 0.2; done'")

    mount_key(bench, plug_in(bench, name), mountpoint)
    bench.log(bench.user(f"cd {shlex.quote(mountpoint)} && find . -type f -printf '%p %s\\n' | sort"))
    bench.check(not exists(bench, left.path) and exists(bench, f"{held}/{left.name}"),
                f"CRB-007: on {filesystem}, what was not synced is lost: the pulling is one")
    for entry in (synced, fresh):
        check_back(bench, f"CRB-007 ({filesystem})", entry)
        bench.check(not exists(bench, f"{held}/{entry.name}"),
                    f"CRB-007: on {filesystem}, {entry.name} is at one place only")
    check = f"umount {shlex.quote(mountpoint)} && fsck.{filesystem} -n {device}"
    outcome = bench.execute(common.ROOT, check)
    bench.log(f"fsck.{filesystem} after the pulling: exit {outcome.code}\n{outcome.stdout}{outcome.stderr}")


def run(bench: Bench) -> None:
    # The desktop would mount the keys by itself, elsewhere.
    bench.user("gsettings set org.gnome.desktop.media-handling automount false")
    goes_back(bench)
    stays(bench)
    goes_elsewhere(bench)
    bench.root(shlex.join(["sysctl", "--write", *HELD_OFF]))
    for name, filesystem in KEYS.items():
        pulled_out(bench, name, filesystem)
