"""Driving the Applications page: its list read, filtered, searched and
sorted, a row's detail, an uninstallation asked, confirmed and its end; its
tabs of leftovers and of old versions. The names are the interface's French
texts."""

from __future__ import annotations

import re
import shlex
import time

from . import common
from .bench import Bench, ScenarioFailure

PAGE = "Applications"
BUTTON = "button"
LABEL = "label"
ROW = "list-item"
FILTER = "toggle-button"
LIST = "Applications installées"
TAB = "page-tab"
# Each tab's name ends with what it would free.
LEFTOVERS_TAB = "^Restes d'applis désinstallées"
OLD_VERSIONS_TAB = "^Anciennes versions"
LEFTOVERS = "Données laissées dans votre dossier personnel"
TO_THE_TRASH = "Mettre à la corbeille"
REFRESH = "Actualiser"
READ = re.compile(r"^Applis : (\d+), lues (à l'instant|il y a (\d+) min)$")
READ_PATTERN = r"^Applis : \d+, lues "
ALL = "Toutes"
SNAP = "Snap"
FLATPAK = "Flatpak"
CLOSE_DETAIL = "Fermer le détail"
UNINSTALL = "Désinstaller"
CLOSE_AND_UNINSTALL = "Fermer et désinstaller"
FORCE = "Forcer la fermeture"
CANCEL = "Annuler"
CLOSE = "Fermer"
RETRY = "Réessayer"
SYSTEM = "Système et composants"
WHAT_IS_IT = "C'est quoi ?"
CLEAR_SEARCH = "Effacer la recherche"
SORTED_UP = ", trié par ordre croissant"
SORTED_DOWN = ", trié par ordre décroissant"
# Each the title of the uninstallation's dialog at one of its steps.
CONFIRMING = "Désinstaller {} ?"
REFUSED = "{} ne peut pas être désinstallée"
REMOVING = "Désinstallation de {}…"
CLOSING = "Fermeture de {}…"
NOT_CLOSED = "{} ne s'est pas fermée"
ALREADY_GONE = "{} est déjà désinstallée"
FAILED = "{} n'a pas été désinstallée"
DONE = "{} désinstallée"
# What crates/app/src/apps.rs traces once a reading ends.
READ_TO_END = "applications read to their end"
# What crates/store/src/seen_apps.rs traces once the applications seen are written, just after a reading.
SEEN_KEPT = "applications seen kept"
# What crates/app/src/apps/{leftovers,old_versions}.rs trace once a tab shows what was found.
LEFTOVERS_SHOWN = ("leftovers shown", "no leftover shown")
OLD_VERSIONS_SHOWN = ("old versions shown",)
# What crates/app/src/apps/old_versions.rs traces once the end of a removal is told.
RETIREMENT_TOLD = ("old versions' removal told",)
RETIRE_CHECKED = "Retirer la sélection"
RETIRE = "Retirer"
RETIRE_ONE = "Retirer un élément ?"
ONE_RETIRED = "Un élément retiré."
RIGHTS_REFUSED = "Rien n'a été retiré : les droits n'ont pas été donnés."
NOTHING_RETIRED = "Rien n'a été retiré. Le détail est dans le journal."
PACKAGEKIT_TRANSACTION = "org.freedesktop.PackageKit.Transaction"
REMOVE_PACKAGES = "RemovePackages"
# PackageKit's flags of a transaction (crates/tools/src/packages/packagekit.rs).
FOR_REAL = "0"
SIMULATED = "4"
BOOT_FILLER = "/boot/okapi-vm-filler"
# What ext4 keeps from everyone, root too (at most 4096 clusters), and `statfs` counts as free.
EXT4_KEPT_BYTES = 16 * 1024 * 1024
LEFTOVER_MOVED = "leftover moved to the trash"
LEFTOVER_KEPT = "leftover kept"
TRASHED = "trashed"
UNINSTALL_KIND = "uninstall"
READ_TIMEOUT_SECONDS = 180
UNINSTALL_TIMEOUT_SECONDS = 180
POLL_SECONDS = 0.5


def open_page(bench: Bench) -> None:
    """The page shown and its first reading ended."""
    common.open_screen(bench, PAGE)
    bench.ui.wait(pattern=READ_PATTERN, role=LABEL, timeout=READ_TIMEOUT_SECONDS)
    wait_read(bench, 1)


def readings(bench: Bench) -> int:
    return len(common.traced(bench, READ_TO_END))


def wait_traced(bench: Bench, message: str, count: int = 1) -> None:
    """Waits for the interface's journal to tell `message` `count` times."""
    deadline = time.monotonic() + READ_TIMEOUT_SECONDS
    while len(common.traced(bench, message)) < count:
        if time.monotonic() > deadline:
            raise ScenarioFailure(f"« {message} » not traced {count} times in {READ_TIMEOUT_SECONDS} s")
        time.sleep(POLL_SECONDS)


def wait_read(bench: Bench, count: int) -> None:
    """Waits for the interface's journal to tell `count` readings ended."""
    wait_traced(bench, READ_TO_END, count)


def refresh(bench: Bench) -> None:
    """« Actualiser », until the new reading ends."""
    done = readings(bench)
    bench.ui.click(REFRESH, role=BUTTON)
    wait_read(bench, done + 1)


def header(bench: Bench) -> re.Match[str]:
    """« Applis : {}, lues … » read: its count is group 1."""
    text = bench.ui.node(pattern=READ_PATTERN, role=LABEL)["name"]
    if not (match := READ.match(text)):
        raise ScenarioFailure(f"the header reads {text!r}")
    return match


def rows(bench: Bench) -> list[str]:
    """The names of the rows drawn, in their order (a row: « name, source, size… »)."""
    return [node["name"] for node in bench.ui.find(role=ROW)]


def row_pattern(name: str, source: str | None = None) -> str:
    return f"^{re.escape(name)}, {re.escape(source) if source else '[^,]+'}, "


def show_only(bench: Bench, name: str, source: str = ALL) -> None:
    """Only the rows of `source` whose name or package holds `name`: the list
    draws only its rows in view."""
    choose_source(bench, source)
    search(bench, name)


def debs(bench: Bench) -> str:
    """How Okapi names the source of the debs: the distribution."""
    return bench.machine.home.system.distribution


def choose_source(bench: Bench, source: str) -> None:
    if "pressed" not in bench.ui.node(source, role=FILTER)["states"]:
        bench.ui.click(source, role=FILTER)


def search(bench: Bench, text: str) -> None:
    bench.ui.set_text(role="entry", text=text)


def open_detail(bench: Bench, name: str, source: str = ALL, query: str | None = None) -> None:
    """The detail of the row named `name`, searched for first by `query` (its
    name by default; its package's when the keyboard cannot type its name)."""
    show_only(bench, query or name, source)
    bench.ui.click(pattern=row_pattern(name), role=ROW)
    bench.ui.wait(CLOSE_DETAIL, role=BUTTON)


def labels(bench: Bench) -> list[str]:
    return [node["name"] for node in bench.ui.find(role=LABEL)]


def ask_uninstall(bench: Bench, name: str, source: str = ALL, *, query: str | None = None,
                  step: str = CONFIRMING) -> None:
    """Its detail opened, « Désinstaller », until the dialog's title is `step`."""
    open_detail(bench, name, source, query)
    bench.ui.click(UNINSTALL, role=BUTTON)
    wait_step(bench, name, step)


def wait_step(bench: Bench, name: str, step: str, timeout: float = UNINSTALL_TIMEOUT_SECONDS) -> None:
    """Until the uninstallation's dialog is at `step`."""
    wait_dialog(bench, step.format(name), timeout)


def wait_dialog(bench: Bench, title: str, timeout: float = UNINSTALL_TIMEOUT_SECONDS) -> list[str]:
    """Until the dialog's title is `title` and its lines, which come after it, no longer change: every line shown."""
    bench.ui.wait(title, timeout=timeout)
    deadline = time.monotonic() + timeout
    read = labels(bench)
    while read != (read := labels(bench)):
        if time.monotonic() > deadline:
            raise ScenarioFailure(f"the dialog's lines still change after {timeout:.0f} s")
    bench.log(f"the dialog reads {title!r}")
    return read


def confirm(bench: Bench, button: str = UNINSTALL) -> None:
    """The dialog's own button: the last of that name, the detail's being behind it."""
    bench.ui.click(button, role=BUTTON, index=len(bench.ui.find(button, role=BUTTON)) - 1)


def uninstall(bench: Bench, name: str, source: str = ALL, *, query: str | None = None,
              button: str = UNINSTALL) -> None:
    """Asked, confirmed, until the notification says it is done."""
    ask_uninstall(bench, name, source, query=query)
    confirm(bench, button)
    wait_done(bench, name)


def wait_done(bench: Bench, name: str) -> str:
    """The notification of the end, read."""
    return bench.ui.wait(pattern=f"^{re.escape(DONE.format(name))}", timeout=UNINSTALL_TIMEOUT_SECONDS)[0]["name"]


def last_uninstall(bench: Bench) -> dict | None:
    """The newest `uninstall` line of the history."""
    lines = uninstalls(bench)
    return lines[-1] if lines else None


def uninstalls(bench: Bench) -> list[dict]:
    """The `uninstall` lines of the history, oldest first."""
    history = common.read_store(bench, common.HISTORY) or []
    assert isinstance(history, list)
    return [line for line in history if line.get("kind") == UNINSTALL_KIND]


def shown(bench: Bench, messages: tuple[str, ...]) -> int:
    """How many times a tab showed what was found, `messages` tracing it."""
    return sum(1 for event in common.journal(bench) if event.get("fields", {}).get("message") in messages)


def wait_shown(bench: Bench, messages: tuple[str, ...], count: int, timeout: float = READ_TIMEOUT_SECONDS) -> None:
    deadline = time.monotonic() + timeout
    while shown(bench, messages) < count:
        if time.monotonic() > deadline:
            raise ScenarioFailure(f"{messages[0]!r} not traced {count} times in {timeout:.0f} s")
        time.sleep(POLL_SECONDS)


def look_again(bench: Bench, messages: tuple[str, ...]) -> None:
    """« Actualiser », until the tab that `messages` trace shows what the new search found."""
    done = shown(bench, messages)
    refresh(bench)
    wait_shown(bench, messages, done + 1)


def open_tab(bench: Bench, tab: str, messages: tuple[str, ...]) -> None:
    """The page opened on `tab`, its first search ended."""
    open_page(bench)
    wait_shown(bench, messages, 1)
    bench.ui.click(pattern=tab, role=TAB)


def checked_rows(bench: Bench) -> list[str]:
    return [node["name"] for node in bench.ui.find(role=ROW) if "checked" in node["states"]]


def ask_retire(bench: Bench, title: str) -> list[str]:
    """« Retirer la sélection », until what is checked was looked at and the dialog's title is `title`: its lines."""
    bench.ui.click(RETIRE_CHECKED, role=BUTTON)
    return wait_dialog(bench, title)


def confirm_retire(bench: Bench, timeout: float = READ_TIMEOUT_SECONDS) -> None:
    """« Retirer » in the dialog, until the end is told and the list read again."""
    told, found = shown(bench, RETIREMENT_TOLD), shown(bench, OLD_VERSIONS_SHOWN)
    bench.ui.click(RETIRE, role=BUTTON)
    wait_shown(bench, RETIREMENT_TOLD, told + 1, timeout)
    wait_shown(bench, OLD_VERSIONS_SHOWN, found + 1)


def dismiss(bench: Bench, title: str, button: str = CANCEL) -> None:
    """The dialog `title` closed by `button`."""
    bench.ui.click(button, role=BUTTON)
    bench.ui.wait(title, gone=True)


def watch_packagekit(bench: Bench) -> None:
    """Records what is asked of PackageKit's transactions, for `asked_of_packagekit`."""
    common.watch_bus(bench, f"interface='{PACKAGEKIT_TRANSACTION}'", system=True)


def asked_of_packagekit(bench: Bench) -> list[common.BusCall]:
    return [call for call in common.bus_calls(bench, system=True) if call.interface == PACKAGEKIT_TRANSACTION]


def removals(bench: Bench, flags: str = FOR_REAL) -> list[common.BusCall]:
    """The removals asked of PackageKit, for real or `SIMULATED`."""
    return [call for call in asked_of_packagekit(bench) if call.member == REMOVE_PACKAGES and call.arguments[0] == flags]


def mark_automatic(bench: Bench, *names: str) -> None:
    """`names` said to have come as dependencies: nothing asking for them, apt would remove them."""
    bench.root(shlex.join(["apt-mark", "auto", *names]))
    bench.log(f"brought as dependencies: {', '.join(names)}")


def simulated_autoremove(bench: Bench) -> set[str]:
    """The packages `apt autoremove` would remove now."""
    said = bench.root("LC_ALL=C apt-get --simulate autoremove")
    return {line.split()[1] for line in said.splitlines() if line.startswith("Remv ")}


def fill_boot(bench: Bench, left: int) -> None:
    """A file in `/boot` that leaves `left` bytes for root to write."""
    blocks, block = bench.root("sync && stat --file-system --format='%f %S' /boot").split()
    size = int(blocks) * int(block) - EXT4_KEPT_BYTES - left
    bench.root(shlex.join(["fallocate", f"--length={size}", BOOT_FILLER]))
    bench.log(f"/boot filled by {size} bytes: {left} left to write")


def leftover_row(path: str) -> str:
    """The pattern of the leftover at `path` (`~/snap/<name>`)."""
    return f"^Données de .*, {re.escape(path)}, "


def leftover(bench: Bench, path: str) -> dict:
    """Its row, the list scrolled to it: only those in view are drawn."""
    return bench.ui.reveal(pattern=leftover_row(path), role=ROW, within=LEFTOVERS)


def check_leftovers(bench: Bench, *paths: str) -> None:
    for path in paths:
        leftover(bench, path)
        bench.ui.click(pattern=leftover_row(path), role=ROW)
        if "checked" not in leftover(bench, path)["states"]:
            raise ScenarioFailure(f"{path} is not checked by a click")


def trash_leftovers(bench: Bench) -> dict[str, str]:
    """Moves what is checked to the trash, confirmed, until its end is told and
    the list read again: what became of each path, `TRASHED` or why it stayed."""
    mark = len(common.journal(bench))
    done = shown(bench, LEFTOVERS_SHOWN)
    bench.ui.click(TO_THE_TRASH, role=BUTTON)
    bench.ui.wait(pattern=r"^Mettre .*à la corbeille \?$")
    confirm(bench, TO_THE_TRASH)
    wait_shown(bench, LEFTOVERS_SHOWN, done + 1)
    outcomes = {}
    for event in common.journal(bench)[mark:]:
        fields = event["fields"]
        if fields.get("message") == LEFTOVER_MOVED:
            outcomes[fields["path"]] = TRASHED
        elif fields.get("message", "").startswith(LEFTOVER_KEPT):
            outcomes[fields["path"]] = fields["reason"]
    return outcomes
