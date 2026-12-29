"""Applications: the copies snapd keeps of the data of a snap uninstalled, forgotten or kept.

Local snaps removed without `--purge`: snapd keeps a copy of each. One is
forgotten, for good; one made by hand is never proposed (RST-007). Then what
keeps one, or finds it gone: the rights refused, its snap installed again,
snapd's own forgetting in the meantime (RST-008).
"""

from __future__ import annotations

import shlex

from okapivm import apps, common, config
from okapivm.bench import Bench

TAGS = ["apps", "leftovers", "snap"]

FORGOTTEN = common.Snap("okapi-vm-forgotten")
REFUSED = common.Snap("okapi-vm-refused")
BACK = common.Snap("okapi-vm-back")
ERASED = common.Snap("okapi-vm-erased")
BY_HAND = common.Snap("okapi-vm-by-hand")
REMOVED = (FORGOTTEN, REFUSED, BACK, ERASED)
COPY = r"^Copie automatique de (\S+), faite aujourd'hui à "
FORGET = "Oublier"
FORGET_TOLD = "forgets the copy"
TIMEOUT_SECONDS = 120


def saved(bench: Bench) -> list[str]:
    """The snaps `snap saved` lists a copy of."""
    listing = bench.root("snap saved 2>/dev/null", check=False).splitlines()[1:]
    return sorted(line.split()[1] for line in listing)


def copy_label(snap: common.Snap) -> str:
    return f"Oublier la copie de {snap.name}"


def copies(bench: Bench) -> list[str]:
    return [label.split(",")[0].rsplit(" ", 1)[1] for label in apps.labels(bench)
            if label.startswith("Copie automatique de ")]


def ask(bench: Bench, snap: common.Snap) -> None:
    bench.ui.click(copy_label(snap), role="button")
    bench.ui.wait(f"{copy_label(snap)} ?")


def forget(bench: Bench, snap: common.Snap, said: str) -> str:
    """« Oublier », confirmed, until the banner that starts with `said`."""
    ask(bench, snap)
    done = apps.shown(bench, apps.LEFTOVERS_SHOWN)
    bench.ui.click(FORGET, role="button")
    banner = bench.ui.wait(pattern=f"^{said}", timeout=TIMEOUT_SECONDS)[0]["name"]
    apps.wait_shown(bench, apps.LEFTOVERS_SHOWN, done + 1)
    return banner


def run(bench: Bench) -> None:
    for snap in (*REMOVED, BY_HAND):
        common.build_snap(bench, snap)
        common.install_snap(bench, snap)
        common.plant(bench, common.Files(bench.accounts.admin.name, [f"~/snap/{snap.name}/common/data.bin"],
                                         size=100_000))
    bench.root(shlex.join(["snap", "save", BY_HAND.name]))
    for snap in REMOVED:
        bench.root(shlex.join(["snap", "remove", snap.name]))
    bench.root(shlex.join(["snap", "remove", "--purge", BY_HAND.name]))
    everyone = sorted(snap.name for snap in (*REMOVED, BY_HAND))
    bench.check(saved(bench) == everyone, f"snapd holds a copy of each snap's data ({saved(bench)})")

    bench.launch_app()
    apps.open_tab(bench, apps.LEFTOVERS_TAB, apps.LEFTOVERS_SHOWN)
    bench.screenshot("copies")
    shown = copies(bench)
    bench.check(sorted(shown) == sorted(snap.name for snap in REMOVED) and bench.ui.find(pattern=COPY),
                f"RST-007: snapd's own copies are listed with their date, not the one made by hand ({shown})")

    bench.set_elevation(common.Elevation.REFUSED, config.UNINSTALL_ACTIONS)
    banner = forget(bench, REFUSED, f"La copie de {REFUSED.name} est gardée")
    bench.check(banner.endswith("les droits n'ont pas été donnés.") and REFUSED.name in saved(bench),
                f"RST-008: the rights refused, the copy is kept ({banner!r})")

    bench.set_elevation(common.Elevation.WITHOUT_PASSWORD, config.UNINSTALL_ACTIONS)
    ask(bench, FORGOTTEN)
    texts = apps.labels(bench)
    bench.check(any(text.endswith("snapd l'efface pour tous les comptes : c'est définitif.") for text in texts),
                "RST-007: the confirmation says it is for every account and for good")
    bench.screenshot("confirmation")
    bench.ui.click(apps.CANCEL, role="button")
    bench.ui.wait(f"{copy_label(FORGOTTEN)} ?", gone=True)
    bench.check(FORGOTTEN.name in saved(bench), "RST-007: « Annuler » forgets nothing")
    banner = forget(bench, FORGOTTEN, f"Copie de {FORGOTTEN.name} oubliée : ")
    bench.screenshot("oubliee")
    bench.check(FORGOTTEN.name not in saved(bench) and FORGOTTEN.name not in copies(bench),
                f"RST-007: the copy is forgotten by snapd and leaves the list ({banner!r})")

    common.install_snap(bench, BACK)
    banner = forget(bench, BACK, f"{BACK.name} est de nouveau installé")
    bench.check(banner.endswith("sa copie est gardée.") and BACK.name in saved(bench),
                f"RST-008: its snap installed again, the copy is kept ({banner!r})")
    bench.check(BACK.name not in copies(bench), "RST-008: the copy of a snap installed is no longer listed")

    sets = [line.split()[0] for line in bench.root("snap saved").splitlines()[1:] if line.split()[1] == ERASED.name]
    bench.root(shlex.join(["snap", "forget", *sets]))
    banner = forget(bench, ERASED, f"La copie de {ERASED.name} n'est plus là")
    bench.check(ERASED.name not in copies(bench), f"RST-008: a copy snapd erased already is said gone ({banner!r})")

    asked = [event["span"]["snap"] for event in common.journal(bench)
             if event["fields"].get("message", "").endswith(FORGET_TOLD)]
    bench.check(asked == [FORGOTTEN.name] and saved(bench) == sorted([REFUSED.name, BACK.name, BY_HAND.name]),
                f"RST-008: snapd was made to forget one copy only ({asked}, left: {saved(bench)})")
