"""Applications: an old kernel removed through PackageKit, for real, and the machine starts again.

Needs the machine's network: two real kernels older than the one running,
from the distribution's archive. The oldest alone is offered, though it came as asked
for and apt would leave it; the one running and a spare stay (OLD-010).
Removed, its packages and its files of `/boot` are gone, the others whole, the
history has its line, and the machine restarts on a kernel kept.
"""

from __future__ import annotations

from okapivm import apps, common, config, startup
from okapivm.bench import Bench
from scenarios import _kernels as kernels

TAGS = ["apps", "old-versions", "deb", "network", "kernel", "invariant", "invariant-5"]

GAUGE = "^/boot : .+ sur .+$"
HISTORY_PAGE = "Activité"


def run(bench: Bench) -> None:
    installed = kernels.install_older(bench)
    left_by_apt = apps.simulated_autoremove(bench)
    bench.check(f"{kernels.IMAGE}{installed.old}" not in left_by_apt,
                f"OLD-010: apt itself leaves {installed.old}, which came as asked for")
    kernels.open_old_versions(bench, installed)
    if config.BOOT_PARTITION_TAG not in bench.machine.home.system.lacks:
        bench.log(f"the gauge reads {bench.ui.node(pattern=GAUGE, role=apps.LABEL)['name']!r}")
    others = [row for row in apps.rows(bench) if not row.startswith("Noyau ")]
    bench.check(not any(kernels.shown(installed.spare) in row for row in others),
                f"OLD-010: no package of the spare is offered as no longer needed ({others})")

    used = kernels.boot_used(bench)
    gone = kernels.retire_old(bench, installed)
    freed = used - kernels.boot_used(bench)
    bench.check(freed > 0, f"OLD-010: /boot has {freed} bytes less")
    line = apps.last_uninstall(bench) or {}
    bench.check(line.get("part") == "oldKernel" and line.get("source") == "deb"
                and line.get("name") == kernels.shown(installed.old) and set(line.get("packages", [])) == gone,
                f"OLD-010: the history holds the kernel and its packages ({line})")
    common.open_screen(bench, HISTORY_PAGE)
    bench.ui.wait(pattern="Ancien noyau retiré")
    bench.screenshot("historique")

    # The journal the bench keeps starts with the reboot.
    bench.log(f"what dpkg said:\n{bench.root('tail --lines=40 /var/log/apt/term.log')}")
    bench.stop_app()
    startup.reboot(bench)
    running = bench.root("uname -r").strip()
    bench.check(running in (installed.running, installed.spare),
                f"OLD-010: the machine started again, on a kernel kept ({running})")
