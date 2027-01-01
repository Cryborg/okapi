"""Driving the Cleaner page: its categories, an analysis, the administrator's
rights, the boxes of its results, a cleaning confirmed. The names are the
interface's French texts."""

from __future__ import annotations

import time

from . import common
from .bench import Bench, ScenarioFailure

PAGE = "Nettoyeur"
CHECK_BOX = "check-box"
BUTTON = "button"
CHECKED = "checked"
ANALYZE = "Analyser"
RESULTS = "Résultats"
RESULTS_LIST = "Éléments trouvés"
OBTAIN = "Obtenir les droits"
OBTAINED = "Droits obtenus"
CLEAN = "Nettoyer"
CONFIRMATION = "Supprimer définitivement ?"
UNDERSTOOD = "J'ai compris que c'est définitif"
DELETE = "Supprimer définitivement"
DONE = "Nettoyage terminé"
RECORDING = "Enregistrement dans l'historique"
RECORDED = "Fait"
CRASH_REPORTS = "Rapports de plantage"
APT_LOGS = "Journaux d'APT"
APT_CACHE = "Cache des paquets APT"
CORE_DUMPS = "Vidages mémoire"
JOURNAL_LOGS = "Journaux de systemd"
SAFE = "Pourquoi c'est sans risque"
WHAT_GOES = "Ce qui part"
COPY = "Copier"
FOLD = "Replier"
UNFOLD = "Déplier"
CATEGORIES = ["Système", "Navigateurs", "Applications", "Jeux", "Caches GPU", "Mes dossiers"]
# The titles an analysis ends on.
ANALYSIS_ENDS = ["Résultats", "Rien à nettoyer", "Rien n'a été regardé", "L'analyse a échoué"]
SCAN_TIMEOUT_SECONDS = 300
CLEAN_TIMEOUT_SECONDS = 300
LIST_TOP_STEPS = 50
LIST_PAGE_STEPS = 3
LIST_PAGES = 40
# At least as many notches as the tallest row has lines to show.
ROW_STEPS = 4
LIST_SETTLE_SECONDS = 0.5
# A page may show no new line (a tall description): only this many in a row end the list.
LIST_IDLE_PAGES = 3
# What crates/engine/src/scan.rs traces when an analysis ends.
SCAN_FINISHED = "scan finished"


def open_page(bench: Bench) -> None:
    common.open_screen(bench, PAGE)
    bench.ui.wait(ANALYZE, role=BUTTON)


def is_checked(bench: Bench, name: str, *, index: int | None = None) -> bool:
    return CHECKED in bench.ui.node(name, role=CHECK_BOX, index=index)["states"]


def set_checked(bench: Bench, name: str, checked: bool, *, index: int | None = None) -> None:
    """Checks or unchecks a box (a category, a group of the results) unless it already is."""
    if is_checked(bench, name, index=index) != checked:
        bench.ui.click(name, role=CHECK_BOX, index=index)


def choose(bench: Bench, *categories: str) -> None:
    """On the choosing page, `categories` checked and every other card offered unchecked."""
    offered = {node["name"] for node in bench.ui.find(role=CHECK_BOX)}
    for name in CATEGORIES:
        if name in offered:
            set_checked(bench, name, name in categories)


def fold(bench: Bench, name: str, folded: bool = True) -> None:
    """Folds (or unfolds) a category or a browser of the results unless it
    already is: the list shows only the rows on screen."""
    button = f"{FOLD if folded else UNFOLD} {name}"
    if bench.ui.find(button, role=BUTTON):
        bench.ui.click(button, role=BUTTON)
        bench.ui.wait(f"{UNFOLD if folded else FOLD} {name}", role=BUTTON)


def show(bench: Bench, category: str, *browsers: str) -> None:
    """The results of `category` alone unfolded, with those of `browsers`:
    the list holds only the rows on screen."""
    for name in CATEGORIES:
        if name != category:
            fold(bench, name)
    for name in [category, *browsers]:
        fold(bench, name, folded=False)


def analyze(bench: Bench) -> str:
    """Starts the analysis and gives the title it ends on (`ANALYSIS_ENDS`)."""
    bench.ui.click(ANALYZE, role=BUTTON)
    pattern = "^(" + "|".join(ANALYSIS_ENDS) + ")$"
    ended = bench.ui.wait(pattern=pattern, timeout=SCAN_TIMEOUT_SECONDS)
    title = ended[0]["name"]
    bench.log(f"analysis ended: {title}")
    return title


def scan(bench: Bench) -> None:
    """A fresh interface's analysis, until its results show."""
    bench.launch_app()
    open_page(bench)
    title = analyze(bench)
    if title != RESULTS:
        raise ScenarioFailure(f"the analysis ended on « {title} », not « {RESULTS} »")


def obtain_rights(bench: Bench) -> None:
    """Asks for the administrator's rights from the results, until root's analysis is in."""
    bench.ui.click(OBTAIN, role=BUTTON)
    bench.ui.wait(OBTAINED, timeout=SCAN_TIMEOUT_SECONDS)


def row(bench: Bench, group: str) -> dict:
    """The box of a group of the results, the list scrolled until it shows."""
    return bench.ui.reveal(group, role=CHECK_BOX, within=RESULTS_LIST)


def visible_rows(bench: Bench) -> dict[str, dict]:
    """The boxes of the results on screen, by their name."""
    return {node["name"]: node for node in bench.ui.find(role=CHECK_BOX)}


def to_top(bench: Bench) -> tuple[int, int]:
    """Scrolls the results up until their top stays (one long scroll may not
    reach it), and gives the pixel of the screen where the list is."""
    place = bench.ui.center(bench.ui.node(RESULTS_LIST, role="list-box"))
    shown = visible_rows(bench)
    for _ in range(LIST_PAGES):
        bench.scroll_at(*place, -LIST_TOP_STEPS)
        time.sleep(LIST_SETTLE_SECONDS)
        if (now := visible_rows(bench)).keys() == shown.keys():
            return place
        shown = now
    raise ScenarioFailure(f"the results never reached their top after {LIST_PAGES} pages")


def rows(bench: Bench) -> dict[str, dict]:
    """Every box of the results by its name, the list scrolled from its top to its end."""
    place = to_top(bench)
    seen = visible_rows(bench)
    idle = 0
    for _ in range(LIST_PAGES):
        bench.scroll_at(*place, LIST_PAGE_STEPS)
        time.sleep(LIST_SETTLE_SECONDS)
        shown = visible_rows(bench)
        idle = idle + 1 if shown.keys() <= seen.keys() else 0
        seen.update(shown)
        if idle == LIST_IDLE_PAGES:
            return seen
    raise ScenarioFailure(f"the results never ended after {LIST_PAGES} pages")


def index_for(bench: Bench, label: str, group: str) -> int | None:
    """Which of the buttons `label` on screen is `group`'s, which its description names."""
    return next((index for index, node in enumerate(bench.ui.find(label, role=BUTTON))
                 if node.get("description") == group), None)


def press_for(bench: Bench, label: str, group: str) -> None:
    """Clicks the button `label` of `group`, the list scrolled until it shows:
    `SAFE` and `WHAT_GOES` (every group has both), `COPY` (a maintenance done by hand)."""
    index = index_for(bench, label, group)
    if index is None:
        # The box of a group may show at the list's foot without its buttons, below it.
        row(bench, group)
        place = bench.ui.center(bench.ui.node(RESULTS_LIST, role="list-box"))
        for _ in range(ROW_STEPS):
            bench.scroll_at(*place, 1)
            time.sleep(LIST_SETTLE_SECONDS)
            index = index_for(bench, label, group)
            if index is not None:
                break
    if index is None:
        raise ScenarioFailure(f"no « {label} » for {group}")
    bench.ui.click(label, role=BUTTON, index=index)


def check_groups(bench: Bench, *groups: str) -> None:
    """Checks the boxes of `groups` among the results (those of root are offered unchecked)."""
    for group in groups:
        row(bench, group)
        bench.ui.click(group, role=CHECK_BOX)
        bench.ui.wait(group, role=CHECK_BOX, state=CHECKED)


def confirm(bench: Bench) -> None:
    """« Nettoyer », the confirmation understood, then the deletion asked for."""
    bench.ui.click(CLEAN, role=BUTTON)
    bench.ui.wait(CONFIRMATION)
    bench.ui.click(UNDERSTOOD, role=CHECK_BOX)
    bench.ui.click(DELETE, role=BUTTON)


def clean(bench: Bench, *, recorded: bool = True) -> None:
    """A cleaning of what is checked, confirmed, to its end; `recorded`, to its
    receipt written in the history."""
    confirm(bench)
    bench.ui.wait(DONE, timeout=CLEAN_TIMEOUT_SECONDS)
    if recorded:
        check_recorded(bench)


def recording(bench: Bench) -> str:
    """What the receipt says of its step that writes the history."""
    return bench.ui.node(RECORDING, role="list-item").get("description", "")


def check_recorded(bench: Bench) -> None:
    step = recording(bench)
    if step != RECORDED:
        raise ScenarioFailure(f"« {RECORDING} » says {step!r}, not {RECORDED!r}")


def last_scan(bench: Bench) -> dict:
    """The fields the engine traced at the end of the last analysis
    (`entries`, `bytes`, `issues`...): unlike `last-analysis.json`, written
    for a partial analysis too."""
    finished = common.traced(bench, SCAN_FINISHED)
    if not finished:
        raise ScenarioFailure("no analysis finished in the journal")
    return finished[-1]
