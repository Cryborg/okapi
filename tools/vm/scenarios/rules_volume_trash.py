"""Rules: the trashes of the mounted volumes, one line each, judged as the home folder's.

Disks mounted where a desktop puts them, each with an entry trashed 32 days
ago. The analysis names one line after each volume, unchecked, and the CLI
empties none (RGL-025); neither a trash another account may have put there
(RGL-028), nor one of a volume mounted read-only or shown again by bindfs
(RGL-029), is offered, while a Btrfs subvolume and a bind mount are (RGL-030).
One cleaning then empties the trashes checked, but keeps the entries of a
volume unmounted (RGL-026) or replaced by another (RGL-027) since the
analysis, and those of a volume chosen as a folder to clean (INV-609). On FAT
and exFAT, refused as folders to clean, a thousand entries each go the same
way, none kept; with the kernel's cache emptied since the analysis, those
whose inode number changed are kept, and go after another one (RGL-031).
"""

from __future__ import annotations

import shlex
from collections import Counter

from okapivm import cleaner, common
from okapivm.bench import Bench

TAGS = ["rules", "trash", "mounts"]

DAY_SECONDS = 24 * 60 * 60
# The rule's 30 days, plus the day of margin a local date of `.trashinfo` asks for.
OLD_ENOUGH_DAYS = 32
SIZE = 4096
TMPFILES_TIMER = "systemd-tmpfiles-clean.timer"
CLI_JOURNAL = "okapi.log"
SYSTEM_JSON = "--system"
CLEAN_JSON = "--clean"
CUSTOM_JSON = "--custom"
# crates/cli/src/exit.rs
NOTHING_FOUND = 5
DESELECT = "Tout désélectionner"
KEPT_AS_REPLACED = "Gardées : remplacées depuis l'analyse"
HOME_TRASH = "Corbeille"
HOME_FILE = "okapi-vm-home.txt"
HOME_ENTRY = f"~/.local/share/Trash/files/{HOME_FILE}"
ENTRY = "photo.jpg"
OLD_FILE = "ancien.bin"
DECOY = "~/okapi-vm-decoy"
BOUND = "~/okapi-vm-bound"
SUBVOLUME = "donnees"

KEY = "KINGSTON"
UNPLUGGED = "PARTIE"
SWAPPED = "ECHANGE"
OTHER_DISK = "AUTRE"
SHARED = "PARTAGE"
PLANTED = "PIEGE"
READ_ONLY = "LECTURE"
MIRROR = "MIROIR"
BTRFS = "SOUSVOLUME"
BIND = "LIE"
CHOSEN = "DISQUE"
FAT = "CLEFAT"
EXFAT = "CLEEXFAT"
FAT_UNCACHED = "CLEFAT2"
EXFAT_UNCACHED = "CLEEXFAT2"
FAT_KEYS = {FAT: "vfat", EXFAT: "exfat", FAT_UNCACHED: "vfat", EXFAT_UNCACHED: "exfat"}
FAT_ENTRIES = 1000
# FAT32, as keys are: smaller, it would be FAT16, whose top holds 512 names.
FAT_MEGABYTES = 1024
# The administrator's folder on a FAT key, chosen to be cleaned.
FAT_FOLDER = f"{FAT}/a-nettoyer"
UNSURE_FILESYSTEM = "UnsureFilesystem"
# Those whose trash is offered as long as nothing is wrong with it.
OFFERED = [KEY, UNPLUGGED, SWAPPED, SHARED, PLANTED, READ_ONLY, BTRFS, BIND, CHOSEN]

# What crates/engine/src/volumes.rs traces, and its reasons.
TRASH_LEFT_ALONE = "trash of a volume left alone"
MOUNT_NOT_LOOKED_AT = "trash of a mount not looked at"
NOT_STICKY = "not sticky"
NOT_OWNED = "belongs to user"
NOT_A_FOLDER = "a link, a mount or no folder"
NOT_WRITABLE = "cannot be removed"
# A FUSE mount names no device: refused for that before its type is looked at.
NOT_A_DISK = "NotADisk"


def top(bench: Bench, volume: str) -> str:
    return f"/run/media/{bench.accounts.admin.name}/{volume}"


def user_id(bench: Bench) -> str:
    return bench.user("id -u").strip()


def own_trash(bench: Bench, volume: str) -> str:
    return f"{top(bench, volume)}/.Trash-{user_id(bench)}"


def shared_trash(bench: Bench) -> str:
    return f"{top(bench, SHARED)}/.Trash/{user_id(bench)}"


def line(volume: str) -> str:
    return f"{HOME_TRASH} ({volume})"


def entry_files(bench: Bench, trash: str) -> common.Files:
    """The entry of the trash `trash`, and its information."""
    return common.Files(bench.accounts.admin.name, [f"{trash}/files/{ENTRY}", f"{trash}/info/{ENTRY}.trashinfo"])


def trash_by_gio(bench: Bench, path: str) -> None:
    common.plant(bench, common.Files(bench.accounts.admin.name, [path], SIZE))
    bench.user(f"gio trash -- {common.shell_path(path)}")


def write_trash(bench: Bench, trash: str) -> None:
    """A trash with its entry written by hand: GLib makes none on a subvolume nor on a bind mount."""
    files = entry_files(bench, trash)
    common.plant(bench, common.Files(files.account, files.paths, SIZE))
    bench.user(f"printf '[Trash Info]\\nPath={ENTRY}\\nDeletionDate=%s\\n' \"$(date +%Y-%m-%dT%H:%M:%S)\" "
               f"> {common.shell_path(files.paths[1])}")


def fill_fat(bench: Bench, volume: str) -> None:
    """A FAT key whose trash holds `FAT_ENTRIES` files, put there by GLib."""
    mountpoint = top(bench, volume)
    common.mount_fat(bench, mountpoint, size_megabytes=FAT_MEGABYTES, filesystem=FAT_KEYS[volume])
    names = f"photo-{{1..{FAT_ENTRIES}}}.jpg"
    script = f"for name in {names}; do echo $name > $name; done; gio trash -- {names}"
    bench.user(f"cd -- {shlex.quote(mountpoint)} && bash -c {shlex.quote(script)}")
    bench.log(f"{FAT_ENTRIES} files trashed on {volume}")


def prepare(bench: Bench) -> None:
    bench.root(shlex.join(["systemctl", "stop", TMPFILES_TIMER]))
    trash_by_gio(bench, f"~/{HOME_FILE}")
    for volume in (KEY, UNPLUGGED, SWAPPED, OTHER_DISK, SHARED, PLANTED, READ_ONLY, CHOSEN):
        common.mount_disk(bench, top(bench, volume))
    bench.root(shlex.join(["install", "-d", "--mode=1777", f"{top(bench, SHARED)}/.Trash"]))
    # Another disk is filled otherwise: two filled alike may give a folder the same inode.
    bench.user(shlex.join(["mkdir", *(f"{top(bench, OTHER_DISK)}/dossier-{number}" for number in range(20))]))
    for volume in (KEY, UNPLUGGED, SWAPPED, OTHER_DISK, SHARED, PLANTED, READ_ONLY, CHOSEN):
        trash_by_gio(bench, f"{top(bench, volume)}/{ENTRY}")
    common.unmount(bench, top(bench, OTHER_DISK))
    common.plant(bench, common.Files(bench.accounts.admin.name, [f"{top(bench, CHOSEN)}/{OLD_FILE}"], SIZE))
    common.bind_mount(bench, top(bench, KEY), top(bench, MIRROR), fuse=True)

    common.provide(bench, "mkfs.btrfs", "btrfs-progs")
    common.mount_disk(bench, top(bench, BTRFS), filesystem="btrfs")
    bench.user(shlex.join(["btrfs", "subvolume", "create", f"{top(bench, BTRFS)}/{SUBVOLUME}"]))
    common.unmount(bench, top(bench, BTRFS))
    common.mount_image(bench, top(bench, BTRFS), f"subvol={SUBVOLUME}")
    bench.user(f"mkdir -- {common.shell_path(BOUND)}")
    common.bind_mount(bench, common.expand_home(bench, BOUND), top(bench, BIND))
    for trash in (own_trash(bench, BTRFS), own_trash(bench, BIND), DECOY):
        write_trash(bench, trash)
    for volume in FAT_KEYS:
        fill_fat(bench, volume)
    bench.user(shlex.join(["mkdir", top(bench, FAT_FOLDER)]))
    bench.advance_clock(OLD_ENOUGH_DAYS * DAY_SECONDS)


def lines(bench: Bench, *options: str) -> dict[str, list[str]]:
    """The entries the CLI's analysis offers on each volume, by its name."""
    document = common.cli_json(bench, SYSTEM_JSON, *options)
    return {group["volume"].rsplit("/", 1)[1]: [entry["path"] for entry in group["entries"]]
            for group in document["groups"] if "volume" in group}


def refusals(bench: Bench, message: str, place: str, reason: str) -> dict[str, str]:
    """Why the CLI's last analysis left a trash alone, by its path (the journal quotes it)."""
    events = [event["fields"] for event in common.journal(bench, CLI_JOURNAL)]
    return {fields[place].strip('"'): fields[reason] for fields in events if fields.get("message") == message}


def check_left_alone(bench: Bench, offered: dict[str, list[str]], volume: str, trash: str, reason: str,
                     identifier: str) -> None:
    said = refusals(bench, TRASH_LEFT_ALONE, "files", "reason").get(f"{trash}/files", "")
    bench.check(volume not in offered and reason in said,
                f"{identifier}: no line for {volume}, its trash left alone for « {said} »")


def by_the_cli(bench: Bench) -> None:
    offered = lines(bench, CLEAN_JSON)
    trashes = {volume: shared_trash(bench) if volume == SHARED else own_trash(bench, volume) for volume in OFFERED}
    on_fat = {volume: len(offered.pop(volume, [])) for volume in FAT_KEYS}
    bench.log(f"offered by volume: {offered}")
    bench.check(set(on_fat.values()) == {FAT_ENTRIES},
                f"RGL-031: every entry of the FAT and exFAT keys is offered ({on_fat})")
    bench.check(offered == {volume: [f"{trash}/files/{ENTRY}"] for volume, trash in trashes.items()},
                f"RGL-025, RGL-028, RGL-030: one line for each of {', '.join(OFFERED)}, with its entry")
    common.check_kept(bench, *(entry_files(bench, trash) for trash in trashes.values()))
    bench.log("ok: RGL-025: the CLI's cleaning emptied none of them")
    said = refusals(bench, MOUNT_NOT_LOOKED_AT, "mount_point", "refusal").get(top(bench, MIRROR))
    bench.check(said == NOT_A_DISK, f"RGL-029: the volume shown again by bindfs is not looked at ({said})")

    bench.root(shlex.join(["chmod", "-t", f"{top(bench, SHARED)}/.Trash"]))
    planted = own_trash(bench, PLANTED)
    # Open to all: refused for its owner, not because it could not be read.
    bench.root(f"{shlex.join(['chown', bench.accounts.other.name, planted])} "
               f"&& {shlex.join(['chmod', '755', planted])}")
    bench.root(shlex.join(["mount", "-o", "remount,ro", top(bench, READ_ONLY)]))
    offered = lines(bench)
    bench.check(set(offered) == {*OFFERED, *FAT_KEYS} - {SHARED, PLANTED, READ_ONLY},
                f"RGL-028, RGL-029: the lines of the three volumes changed are gone, the others stay ({set(offered)})")
    bench.check(all(len(offered[volume]) == FAT_ENTRIES for volume in FAT_KEYS),
                "RGL-031: the CLI's cleaning emptied no FAT nor exFAT key")
    check_left_alone(bench, offered, SHARED, shared_trash(bench), NOT_STICKY, "RGL-028")
    check_left_alone(bench, offered, PLANTED, planted, NOT_OWNED, "RGL-028")
    check_left_alone(bench, offered, READ_ONLY, own_trash(bench, READ_ONLY), NOT_WRITABLE, "RGL-029")

    bench.root(f"{shlex.join(['mv', planted, f'{planted}-aside'])} "
               f"&& {shlex.join(['ln', '-s', common.expand_home(bench, DECOY), planted])}")
    check_left_alone(bench, lines(bench), PLANTED, planted, NOT_A_FOLDER, "RGL-028")


def refused_as_a_folder(bench: Bench) -> None:
    common.write_settings(bench, {"deletionLog": True, "customFolders": [top(bench, FAT_FOLDER)]})
    issues = [issue["detail"] for issue in common.cli_json(bench, CUSTOM_JSON, code=NOTHING_FOUND)["issues"]]
    bench.check(any(UNSURE_FILESYSTEM in issue and top(bench, FAT_FOLDER) in issue for issue in issues),
                f"RGL-031: a folder of a FAT key is still refused as a folder to clean ({issues})")


def left_on_fat(bench: Bench, volume: str) -> Counter[str]:
    """What the newest cleaning said of the entries of a FAT key, checked against what is still there."""
    trash = own_trash(bench, volume)
    said = Counter(item.get("reason", item["result"]) for item in common.last_deletions(bench)
                   if item.get("path", "").startswith(f"{trash}/files/"))
    left = {kind: int(bench.user(f"ls -A -- {shlex.quote(f'{trash}/{kind}')} | wc -l")) for kind in ("files", "info")}
    bench.log(f"MEASURE {volume} ({FAT_KEYS[volume]}): {dict(said)}, left on the key: {left}")
    kept = said.total() - said["removed"]
    bench.check(left == {"files": kept, "info": kept}, f"RGL-031: {volume} holds what the receipt kept, no more")
    return said


def inodes(bench: Bench, volume: str) -> dict[str, str]:
    """The inode number of each entry of a key's trash, and of the folder that holds them (`.`)."""
    listed = bench.user(f"cd -- {shlex.quote(f'{own_trash(bench, volume)}/files')} && stat --format='%n %i' -- . *")
    return dict(line.split() for line in listed.splitlines())


def renumbered_without_the_cache(bench: Bench, keys: tuple[str, ...]) -> dict[str, int]:
    """Empties the kernel's cache, and how many entries of each key come back under another number."""
    before = {volume: inodes(bench, volume) for volume in keys}
    # 3 and not 2: an inode whose pages are still cached stays.
    bench.root("sync && echo 3 > /proc/sys/vm/drop_caches")
    renumbered = {}
    for volume in keys:
        after = inodes(bench, volume)
        changed = {name for name, number in before[volume].items() if after[name] != number}
        bench.log(f"MEASURE {volume}: {len(changed - {'.'})} entries renumbered, their folder too: {'.' in changed}")
        renumbered[volume] = FAT_ENTRIES if "." in changed else len(changed)
    return renumbered


def empty_fat(bench: Bench, *keys: str, drop_cache: bool) -> dict[str, int]:
    """An analysis then a cleaning of `keys`, the kernel's cache emptied in between or not: the entries of
    each that the cleaning no longer recognizes."""
    bench.launch_app()
    cleaner.open_page(bench)
    cleaner.choose(bench, "Système")
    bench.check(cleaner.analyze(bench) == cleaner.RESULTS, "the analysis has results")
    bench.ui.click(DESELECT, role=cleaner.BUTTON)
    cleaner.check_groups(bench, *(line(volume) for volume in keys))
    replaced = renumbered_without_the_cache(bench, keys) if drop_cache else dict.fromkeys(keys, 0)
    cleaner.clean(bench)
    return replaced


def without_the_cache(bench: Bench) -> None:
    keys = (FAT_UNCACHED, EXFAT_UNCACHED)
    replaced = empty_fat(bench, *keys, drop_cache=True)
    bench.check(all(replaced.values()), f"the kernel gave other numbers to entries of both keys ({replaced})")
    for volume in keys:
        said = left_on_fat(bench, volume)
        bench.check(said == Counter(removed=FAT_ENTRIES - replaced[volume], replaced=replaced[volume]),
                    f"RGL-031: the entries of {volume} renumbered are kept as replaced, no other ({dict(said)})")
    empty_fat(bench, *keys, drop_cache=False)
    again = {volume: left_on_fat(bench, volume) for volume in keys}
    bench.check(all(again[volume] == Counter(removed=replaced[volume]) for volume in keys),
                f"RGL-031: another analysis empties what was kept ({again})")


def by_the_interface(bench: Bench) -> None:
    common.write_settings(bench, {"deletionLog": True, "customFolders": [top(bench, CHOSEN)]})
    bench.launch_app()
    cleaner.open_page(bench)
    cleaner.choose(bench, "Système", "Mes dossiers")
    bench.check(cleaner.analyze(bench) == cleaner.RESULTS, "the analysis has results")
    rows = {name: node["states"] for name, node in cleaner.rows(bench).items() if name.startswith(HOME_TRASH)}
    shown = {line(volume) for volume in (KEY, UNPLUGGED, SWAPPED, BTRFS, BIND, CHOSEN, *FAT_KEYS)}
    bench.check(set(rows) == {HOME_TRASH, *shown} and not any(cleaner.CHECKED in states for states in rows.values()),
                f"RGL-025: one line named after each volume, none checked beforehand ({rows})")
    cleaner.to_top(bench)
    bench.ui.click(DESELECT, role=cleaner.BUTTON)
    cleaner.check_groups(bench, *(line(volume) for volume in (KEY, UNPLUGGED, SWAPPED, BTRFS, BIND, FAT, EXFAT)),
                         top(bench, CHOSEN))
    bench.screenshot("corbeilles-des-volumes")

    swapped = top(bench, SWAPPED)
    common.unmount(bench, top(bench, UNPLUGGED))
    common.unmount(bench, swapped)
    common.mount_image(bench, swapped, made_for=top(bench, OTHER_DISK))
    cleaner.clean(bench)
    bench.screenshot("recu")
    done = {item["path"]: item for item in common.last_deletions(bench)}
    bench.log(f"deletion log: { {path: item for path, item in done.items() if '/photo-' not in path} }")
    kept_line = bench.ui.find(f"{cleaner.UNFOLD} {KEPT_AS_REPLACED}", role=cleaner.BUTTON)

    def outcome(volume: str) -> dict:
        return done.get(f"{own_trash(bench, volume)}/files/{ENTRY}", {})

    common.check_gone(bench, *(entry_files(bench, own_trash(bench, volume)) for volume in (KEY, BTRFS, BIND)))
    common.check_kept(bench, common.Files(bench.accounts.admin.name, [HOME_ENTRY]))
    bench.check(outcome(KEY).get("result") == "removed",
                f"RGL-025: the entry goes with its information, the home folder's trash untouched ({outcome(KEY)})")
    bench.check(all(outcome(volume).get("result") == "removed" for volume in (BTRFS, BIND)),
                f"RGL-030: those of a Btrfs subvolume and of a bind mount too ({outcome(BTRFS)}, {outcome(BIND)})")

    for volume in (FAT, EXFAT):
        said = left_on_fat(bench, volume)
        bench.check(said == {"removed": FAT_ENTRIES},
                    f"RGL-031: the {FAT_ENTRIES} entries of {volume} all go, none kept by mistake ({dict(said)})")

    common.mount_image(bench, top(bench, UNPLUGGED))
    common.check_kept(bench, entry_files(bench, own_trash(bench, UNPLUGGED)))
    bench.check(outcome(UNPLUGGED).get("reason") == "replaced" and bool(kept_line),
                f"RGL-026: the entry of the volume unmounted is kept, and said so ({outcome(UNPLUGGED)}, {kept_line})")

    common.check_kept(bench, entry_files(bench, own_trash(bench, SWAPPED)))
    common.unmount(bench, swapped)
    common.mount_image(bench, swapped)
    common.check_kept(bench, entry_files(bench, own_trash(bench, SWAPPED)))
    bench.check(outcome(SWAPPED).get("reason") == "replaced",
                f"RGL-027: nothing goes from the volume in its place, nor from the one analyzed ({outcome(SWAPPED)})")

    common.check_gone(bench, common.Files(bench.accounts.admin.name, [f"{top(bench, CHOSEN)}/{OLD_FILE}"]))
    common.check_kept(bench, entry_files(bench, own_trash(bench, CHOSEN)))
    bench.check(not outcome(CHOSEN),
                "INV-609: the volume chosen as a folder to clean is emptied of its old file, never of its trash")


def run(bench: Bench) -> None:
    prepare(bench)
    by_the_cli(bench)
    by_the_interface(bench)
    refused_as_a_folder(bench)
    without_the_cache(bench)
