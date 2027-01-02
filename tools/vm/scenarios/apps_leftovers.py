"""Applications: what uninstalled applications left, found, held back, moved to the trash, or not read.

Folders planted in `~/snap` and `~/.var/app`: of a snap and of a flatpak
uninstalled after Okapi saw them, of names it never saw, of a snap still
installed (RST-001); three held back for safety (RST-002); one too large to be
checked (RST-003); a package removed but not purged (RST-004). Two go to the
trash and one is restored (RST-005). Then each source made unreadable in
turn (RST-006).
"""

from __future__ import annotations

import shlex

from okapivm import apps, common
from okapivm.bench import Bench
from scenarios import _user_files as files

TAGS = ["apps", "leftovers", "trash"]

SEEN = common.Snap("okapi-vm-seen")
INSTALLED = common.Snap("okapi-vm-installed")
SEEN_FLATPAK = "io.mpv.Mpv"
SETTINGS_LEFT = common.Package("okapi-vm-settings", conffile=True)
SNAPS = "~/snap"
FLATPAKS = "~/.var/app"
SEEN_DATA = f"{SNAPS}/{SEEN.name}"
SEEN_FLATPAK_DATA = f"{FLATPAKS}/{SEEN_FLATPAK}"
UNKNOWN_DATA = f"{SNAPS}/okapi-vm-unknown"
UNKNOWN_FLATPAK_DATA = f"{FLATPAKS}/org.okapi.vm.Unknown"
INSTALLED_DATA = f"{SNAPS}/{INSTALLED.name}"
HUGE = f"{SNAPS}/okapi-vm-huge"
MOUNTED = f"{SNAPS}/okapi-vm-mounted"
FOREIGN = f"{SNAPS}/okapi-vm-foreign"
CLOSED = f"{SNAPS}/okapi-vm-closed"
FILE = "common/data.bin"
DATA_BYTES = 200_000
# One more than `MOST_ENTRIES` of crates/tools/src/print.rs, its folder counted.
HUGE_ENTRIES = 100_000
MOUNT_SOURCE = "/var/tmp/okapi-vm-mounted"
WITHHELD = "not proposed for safety"
UNPROPOSED = ("3 dossiers ne sont pas proposés par sécurité : un montage ou des fichiers d'un autre utilisateur, ou une "
              "lecture impossible. Le détail est dans le journal.")
RESIDUAL = "Réglages système laissés par un paquet {} désinstallé"
RESIDUAL_KEPT = "Okapi n'y touche pas."
SETTINGS_UNREAD = ("Les réglages d'Okapi n'ont pas pu être lus : aucun reste n'est proposé. Le détail est dans le "
                   "journal.")
FOLDERS_UNREAD = ("Les dossiers du système n'ont pas pu être vérifiés : aucun reste n'est proposé. Le détail est dans "
                  "le journal.")
SNAPS_UNREAD = "Les données des snaps n'ont pas pu être vérifiées : aucune n'est proposée. Le détail est dans le journal."
FLATPAKS_UNREAD = ("Les données des flatpaks n'ont pas pu être vérifiées : aucune n'est proposée. Le détail est dans le "
                   "journal.")
FLATPAK_APPS = "/var/lib/flatpak/app"


def run(bench: Bench) -> None:
    plant(bench)
    found(bench)
    to_the_trash(bench)
    unreadable(bench)


def plant(bench: Bench) -> None:
    """The applications seen by Okapi while installed, then gone; the folders left."""
    snaps = (SEEN, INSTALLED) if common.has_snapd(bench) else ()
    for snap in snaps:
        common.build_snap(bench, snap)
        common.install_snap(bench, snap)
    common.build_deb(bench, SETTINGS_LEFT)
    common.install_deb(bench, SETTINGS_LEFT)
    bench.launch_app()
    apps.open_page(bench)
    apps.wait_traced(bench, apps.SEEN_KEPT)
    bench.stop_app()
    bench.root(" && ".join([
        *([shlex.join(["snap", "remove", "--purge", SEEN.name])] if snaps else []),
        shlex.join(["flatpak", "uninstall", "--system", "--noninteractive", SEEN_FLATPAK]),
        shlex.join(["dpkg", "--remove", SETTINGS_LEFT.name]),
    ]))
    account = bench.accounts.admin.name
    common.plant(bench, common.Files(account, [f"{folder}/{FILE}" for folder in (
        *((SEEN_DATA, INSTALLED_DATA) if snaps else ()),
        SEEN_FLATPAK_DATA, UNKNOWN_DATA, UNKNOWN_FLATPAK_DATA, MOUNTED, FOREIGN, CLOSED,
    )], size=DATA_BYTES))
    bench.user(f"mkdir -p {HUGE}/common && cd {HUGE}/common && seq {HUGE_ENTRIES} | xargs touch "
               f"&& mkdir {MOUNTED}/inside && chmod 000 {CLOSED}/common")
    home = common.expand_home(bench, "~/")
    bench.root(f"install -d --owner={account} {MOUNT_SOURCE}")
    common.bind_mount(bench, MOUNT_SOURCE, f"{home}{MOUNTED.removeprefix('~/')}/inside")
    bench.root(f"chown {bench.accounts.other.name}: {shlex.quote(home + FOREIGN.removeprefix('~/') + '/' + FILE)}")
    bench.log("the leftovers are planted")


def found(bench: Bench) -> None:
    bench.launch_app()
    apps.open_tab(bench, apps.LEFTOVERS_TAB, apps.LEFTOVERS_SHOWN)
    bench.screenshot("restes")
    left = [
        ("a flatpak uninstalled", SEEN_FLATPAK_DATA, "(flatpak désinstallé)"),
        ("a snap never seen", UNKNOWN_DATA, "(aucun snap de ce nom)"),
        ("a flatpak never seen", UNKNOWN_FLATPAK_DATA, "(aucun flatpak de ce nom)"),
    ]
    if common.has_snapd(bench):
        left.append(("a snap uninstalled", SEEN_DATA, "(snap désinstallé)"))
    for entry, path, said in left:
        row = apps.leftover(bench, path)
        bench.check(said in row["name"] and "checked" not in row["states"],
                    f"RST-001: {entry} leaves a folder proposed, unchecked ({row['name']!r})")
    proposed = [fields["path"] for fields in common.traced(bench, "leftover proposed")]
    home = common.expand_home(bench, "~/")
    bench.check(sorted(proposed) == sorted(home + path.removeprefix("~/") for path in (HUGE, *(path for _, path, _ in left))),
                f"RST-001: nothing else is proposed, no folder of a snap installed ({proposed})")

    withheld = {fields["path"].rsplit("/", 1)[1]: fields["reason"] for fields in common.traced(bench, WITHHELD)}
    expected = {path.rsplit("/", 1)[1]: reason
                for path, reason in ((MOUNTED, "Mount"), (FOREIGN, "Foreign"), (CLOSED, "Io("))}
    bench.check(withheld.keys() == expected.keys()
                and all(withheld[name].startswith(reason) for name, reason in expected.items()),
                f"RST-002: a mount, another account's file and an unreadable folder are held back ({withheld})")
    bench.check(UNPROPOSED in apps.labels(bench), "RST-002: the screen says three folders are not proposed")

    huge = apps.leftover(bench, HUGE)
    bench.check(huge["name"].endswith("trop de fichiers pour être vérifié") and "checkable" not in huge["states"],
                f"RST-003: a folder of {HUGE_ENTRIES + 1} entries is shown, without a box ({huge['name']!r})")

    texts = apps.labels(bench)
    bench.check(RESIDUAL.format(apps.debs(bench)) in texts and RESIDUAL_KEPT in texts,
                f"RST-004: the settings of the package removed are said, kept ({[text for text in texts if text]})")


def to_the_trash(bench: Bench) -> None:
    going = (UNKNOWN_DATA, UNKNOWN_FLATPAK_DATA)
    home = common.expand_home(bench, "~/")
    digests = {path: files.checksum(bench, f"{path}/{FILE}") for path in going}
    apps.check_leftovers(bench, *going)
    bench.ui.click(apps.TO_THE_TRASH, role="button")
    bench.ui.wait("Mettre 2 dossiers à la corbeille ?")
    texts = apps.labels(bench)
    bench.check(any(text.endswith("Vous pourrez les restaurer depuis la corbeille.") for text in texts),
                "RST-005: the confirmation says both can be restored")
    bench.screenshot("confirmation")
    bench.ui.click(apps.CANCEL, role="button")
    bench.ui.wait("Mettre 2 dossiers à la corbeille ?", gone=True)
    files.check_kept_whole(bench, "RST-005", f"{UNKNOWN_DATA}/{FILE}", digests[UNKNOWN_DATA])

    outcomes = apps.trash_leftovers(bench)
    bench.screenshot("recu")
    absolute = {path: home + path.removeprefix("~/") for path in going}
    bench.check(outcomes == dict.fromkeys(absolute.values(), apps.TRASHED),
                f"RST-005: both went to the trash ({outcomes})")
    receipt = [text for text in apps.labels(bench) if text.startswith("2 dossiers mis à la corbeille : ")]
    bench.check(bool(receipt), f"RST-005: the screen says so ({receipt})")
    trash = common.trashed(bench)
    bench.check(set(absolute.values()) <= trash.keys(), f"RST-005: the trash lists both folders ({sorted(trash)})")
    bench.user(shlex.join(["gio", "trash", "--restore", trash[absolute[UNKNOWN_DATA]]]))
    bench.check(files.checksum(bench, f"{UNKNOWN_DATA}/{FILE}") == digests[UNKNOWN_DATA],
                "RST-005: the folder restored holds its file unchanged")
    bench.check(bench.execute(common.ROOT, f"[ -f {SETTINGS_LEFT.settings} ]").code == 0,
                f"RST-004: {SETTINGS_LEFT.settings} is still there")


def unreadable(bench: Bench) -> None:
    settings = common.shell_path(common.store_path(common.SETTINGS))
    bench.user(f'mkdir -p -- "$(dirname -- {settings})" && printf "{{" > {settings}')
    nothing_proposed(bench, "Okapi's settings", SETTINGS_UNREAD)
    bench.user(f"rm -- {settings}")
    nothing_proposed(bench, "the session's folders", FOLDERS_UNREAD, environment={"TMPDIR": "relative"})

    if common.has_snapd(bench):
        snaps_unread(bench)
    else:
        bench.launch_app()
        apps.open_tab(bench, apps.LEFTOVERS_TAB, apps.LEFTOVERS_SHOWN)

    bench.root(f"chmod 000 {FLATPAK_APPS}")
    apps.look_again(bench, apps.LEFTOVERS_SHOWN)
    texts = apps.labels(bench)
    rows = apps.rows(bench)
    bench.screenshot("flatpaks-non-lus")
    bench.root(f"chmod 755 {FLATPAK_APPS}")
    bench.check(FLATPAKS_UNREAD in texts and SNAPS_UNREAD not in texts
                and rows and all(SNAPS in row for row in rows),
                f"RST-006: flatpak's folder unreadable, no flatpak's folder is proposed, the snaps' are ({rows})")


def snaps_unread(bench: Bench) -> None:
    bench.root("systemctl stop snapd.socket snapd.service")
    bench.launch_app()
    apps.open_tab(bench, apps.LEFTOVERS_TAB, apps.LEFTOVERS_SHOWN)
    texts = apps.labels(bench)
    rows = apps.rows(bench)
    bench.screenshot("snaps-non-lus")
    bench.check(SNAPS_UNREAD in texts and FLATPAKS_UNREAD not in texts
                and rows and all(FLATPAKS in row for row in rows),
                f"RST-006: snapd stopped, no snap's folder is proposed, the flatpaks' are ({rows})")
    bench.root("systemctl start snapd.socket snapd.service")


def nothing_proposed(bench: Bench, source: str, said: str, environment: dict[str, str] | None = None) -> None:
    done = apps.shown(bench, apps.LEFTOVERS_SHOWN)
    bench.launch_app(environment)
    apps.open_page(bench)
    apps.wait_shown(bench, apps.LEFTOVERS_SHOWN, done + 1)
    bench.ui.click(pattern=apps.LEFTOVERS_TAB, role=apps.TAB)
    bench.ui.wait(said)
    rows = apps.rows(bench)
    bench.screenshot(f"non-lu-{source.split()[-1]}")
    bench.check(not rows, f"RST-006: {source} unreadable, nothing is proposed and the screen says why ({rows})")
