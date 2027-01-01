"""Applications: a full /boot left a new kernel not unpacked; nothing may go, and the command shown repairs it.

Needs the machine's network, for real kernels. `/boot` has no room for the
new kernel's image: the upgrade leaves the packages that need it unpacked
alone. PackageKit would have to install to remove: Okapi asks for no
removal, and shows a command. Run as shown, it removes the kernel checked and finishes the
installation; the tab then refuses nothing (OLD-012).
"""

from __future__ import annotations

import re

from okapivm import apps, common
from okapivm.bench import Bench
from scenarios import _kernels as kernels

TAGS = ["apps", "old-versions", "deb", "network", "kernel", "boot-partition", "invariant", "invariant-4", "invariant-5"]

UNFINISHED = "Une installation est restée inachevée."
EXPLAINED = "Lancez cette commande dans un terminal. Elle retire les noyaux cochés, puis termine l'installation :"
COMMAND_FIELD = "Commande à copier"
COMMAND = re.compile(r"sudo dpkg --remove ((?:[a-z0-9][a-z0-9+.-]* )+)&& sudo apt --fix-broken install")


def run(bench: Bench) -> None:
    installed = kernels.install_older(bench)
    newer = kernels.newer_version(bench)
    smallest = min(kernels.boot_bytes(bench, installed.old, kind) for kind in ("vmlinuz", "System.map"))
    kernels.upgrade_with(bench, smallest * 3 // 4)
    metapackage = bench.machine.home.system.kernel_metapackage
    status = common.deb_status(bench, metapackage)
    bench.check(status == "install ok unpacked" and not common.deb_installed(bench, f"{kernels.IMAGE}{newer}"),
                f"OLD-012: {newer} is not unpacked, {metapackage} waits for it ({status!r})")

    kernels.open_old_versions(bench, installed)
    apps.watch_packagekit(bench)
    command = refused(bench, installed)
    repaired(bench, installed, newer, command)


def refused(bench: Bench, installed: kernels.Kernels) -> str:
    """The refusal, and the command it shows."""
    packages = kernels.packages_of(bench, installed.old)
    bench.ui.click(pattern=kernels.old_row(installed.old), role=apps.ROW)
    lines = apps.ask_retire(bench, UNFINISHED)
    command = bench.ui.node(COMMAND_FIELD).get("text", "")
    bench.screenshot("installation-inachevee")
    shown = COMMAND.fullmatch(command)
    bench.check(shown is not None and set(shown[1].split()) == packages and EXPLAINED in lines,
                f"OLD-012: the command shown removes the packages of {installed.old} alone, then repairs ({command!r})")
    bench.check(not bench.ui.find(apps.RETIRE, role=apps.BUTTON), "OLD-012: no « Retirer » is offered")
    apps.dismiss(bench, UNFINISHED, apps.CLOSE)
    bench.check(bool(apps.removals(bench, apps.SIMULATED)) and not apps.removals(bench)
                and kernels.packages_of(bench, installed.old) == packages,
                "OLD-012: the removal was simulated, never asked, and nothing went")
    return command


def repaired(bench: Bench, installed: kernels.Kernels, newer: str, command: str) -> None:
    # Unchecked: a box holds the next search back.
    bench.ui.click(pattern=kernels.old_row(installed.old), role=apps.ROW)
    as_root = command.replace("sudo ", "").replace("&& apt ", "&& apt --yes ")
    outcome = kernels.slowly(bench, f"export DEBIAN_FRONTEND=noninteractive; {as_root}")
    bench.check(outcome.code == 0, f"OLD-012: the command shown ends well (exit {outcome.code}, {outcome.stderr[-500:]!r})")
    bench.check(common.deb_installed(bench, f"{kernels.IMAGE}{newer}")
                and bool(kernels.boot_bytes(bench, newer, "initrd.img"))
                and not kernels.packages_of(bench, installed.old),
                f"OLD-012: {newer} is installed whole, {installed.old} is gone")
    apps.look_again(bench, apps.OLD_VERSIONS_SHOWN)
    # The new kernel is whole: the spare is one too many, and may go.
    bench.ui.click(pattern=kernels.old_row(installed.spare), role=apps.ROW)
    apps.ask_retire(bench, apps.RETIRE_ONE)
    bench.screenshot("reparee")
    apps.dismiss(bench, apps.RETIRE_ONE)
    bench.log("OLD-012: read again, the tab refuses nothing")
