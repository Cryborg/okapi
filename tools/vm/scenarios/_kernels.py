"""What the scenarios of the old kernels share: two real kernels older than the
one running, taken from the distribution's archive (its network is needed), and the
upgrade to a newer one that a full `/boot` cuts short."""

from __future__ import annotations

import re
import shlex
from dataclasses import dataclass

from okapivm import apps, common, config
from okapivm.bench import Bench, Outcome, ScenarioFailure

BOOT = "/boot"
IMAGE = "linux-image-"
HEADERS = "linux-headers-"
# From the flavour on: `-generic`, `-amd64`.
FLAVOUR = re.compile(r"-[a-z].*$")
RUNNING_REASON = "en cours"
SPARE_REASON = "de secours"
# A kernel downloaded (200 MB), its initrd built, three machines at a time.
SLOW_SECONDS = 1200
APT_TAIL = 3000
APT_GET = "env DEBIAN_FRONTEND=noninteractive LC_ALL=C apt-get"


@dataclass(frozen=True)
class Kernels:
    """The kernels installed, each as `uname -r` gives it."""

    running: str
    spare: str
    old: str


def shown(version: str) -> str:
    """As the screen names it: without its flavour, the only one there."""
    return FLAVOUR.sub("", version)


def old_row(version: str) -> str:
    return f"^Noyau {re.escape(shown(version))}, "


def kept_row(version: str, reason: str) -> str:
    return f"Noyau {shown(version)}, {reason}, gardé"


def slowly(bench: Bench, command: str) -> Outcome:
    """Runs a shell line as root for as long as a kernel takes, whatever its exit code."""
    result = bench.machine.ssh(common.ROOT, command, check=False, timeout=SLOW_SECONDS)
    return Outcome(result.returncode, result.stdout, result.stderr)


def told_by_apt(bench: Bench, outcome: Outcome) -> None:
    """Kept in the steps: the machine goes with its own journals."""
    bench.log(f"exit {outcome.code}, and its last words:\n{outcome.stdout[-APT_TAIL:]}\n{outcome.stderr[-APT_TAIL:]}")


def must(bench: Bench, command: str) -> str:
    outcome = slowly(bench, command)
    if outcome.code != 0:
        raise ScenarioFailure(f"{command}: exit {outcome.code}: {outcome.stdout[-1000:]}{outcome.stderr[-1000:]}")
    return outcome.stdout


def boot_file(version: str, kind: str) -> str:
    return f"{BOOT}/{kind}-{version}"


def boot_bytes(bench: Bench, version: str, kind: str) -> int:
    """The size of a kernel's file in `/boot` (`vmlinuz`, `System.map`, `initrd.img`); 0 when absent."""
    said = bench.root(f"stat --format=%s {shlex.quote(boot_file(version, kind))} 2>/dev/null", check=False).strip()
    return int(said or 0)


def boot_used(bench: Bench) -> int:
    return int(bench.root(f"df --output=used --block-size=1 {BOOT} | tail -n 1"))


def packages_of(bench: Bench, version: str) -> set[str]:
    """The packages of a kernel that dpkg holds as installed."""
    listed = bench.root("dpkg-query --show --showformat='${Package} ${Status}\\n' 'linux-*'")
    installed = {line.split()[0] for line in listed.splitlines() if line.endswith(" ok installed")}
    # Debian's flavours share headers of their own, `-common`.
    return {name for name in installed
            if name.endswith((f"-{version}", f"-{shown(version)}", f"-{shown(version)}-common"))}


def numbers(version: str) -> tuple[int, ...]:
    return tuple(int(number) for number in re.findall(r"\d+", version))


def install_older(bench: Bench) -> Kernels:
    """The two kernels before the one running, with their headers. The newer
    came as a dependency, the older as asked for: which one goes does not
    depend on it, and apt itself would leave the older."""
    must(bench, f"{APT_GET} update --option APT::Update::Error-Mode=any")
    running = bench.root("uname -r").strip()
    flavour = bench.machine.home.system.kernel_flavour
    named = re.compile(rf"\d+\.\d+\.\d+[^-]*(-\d+)?{flavour}")
    # Debian drops the headers of a kernel before its image.
    images, headers = ({name.removeprefix(kind) for name in bench.root(f"apt-cache pkgnames {kind}").splitlines()}
                       for kind in (IMAGE, HEADERS))
    versions = [version for version in images & headers if named.fullmatch(version)]
    before = sorted((version for version in versions if numbers(version) < numbers(running)), key=numbers)
    bench.check(running.endswith(flavour) and len(before) >= 2,
                f"the archive has two kernels older than the one running, {running} ({before})")
    old, spare = before[-2:]
    wanted = [f"{kind}{version}" for version in (old, spare) for kind in (IMAGE, HEADERS)]
    must(bench, f"{APT_GET} install --yes --no-install-recommends {shlex.join(wanted)}")
    apps.mark_automatic(bench, f"{IMAGE}{spare}", f"{HEADERS}{spare}")
    for version in (old, spare):
        bench.check(all(boot_bytes(bench, version, kind) for kind in ("vmlinuz", "initrd.img")),
                    f"the kernel {version} is whole in {BOOT}")
    return Kernels(running, spare, old)


def newer_version(bench: Bench) -> str:
    """The kernel an upgrade would install, its packages downloaded."""
    metapackage = bench.machine.home.system.kernel_metapackage
    simulated = bench.root(f"{APT_GET} --simulate install {metapackage}")
    found = re.search(rf"^Inst {IMAGE}(\d\S*) ", simulated, re.MULTILINE)
    if found is None:
        raise ScenarioFailure(f"the archive has no kernel newer than the one running: {simulated[-1000:]}")
    must(bench, f"{APT_GET} install --yes --download-only {metapackage}")
    return found[1]


def upgrade_with(bench: Bench, left: int) -> None:
    """The upgrade tried with `left` bytes in `/boot`, for want of which it must fail."""
    apps.fill_boot(bench, left)
    outcome = slowly(bench, f"{APT_GET} install --yes {bench.machine.home.system.kernel_metapackage}")
    told_by_apt(bench, outcome)
    bench.check(outcome.code != 0 and "No space left on device" in outcome.stdout + outcome.stderr,
                f"the upgrade fails for want of room in {BOOT} (exit {outcome.code})")


def open_old_versions(bench: Bench, kernels: Kernels) -> None:
    """The tab opened: the oldest kernel alone is offered, unchecked, the two others kept."""
    bench.set_elevation(common.Elevation.WITHOUT_PASSWORD, config.UNINSTALL_ACTIONS)
    bench.launch_app()
    apps.open_tab(bench, apps.OLD_VERSIONS_TAB, apps.OLD_VERSIONS_SHOWN)
    bench.ui.wait(pattern=old_row(kernels.old), role=apps.ROW)
    rows = [row for row in apps.rows(bench) if row.startswith("Noyau ")]
    bench.screenshot("noyaux")
    bench.check(len(rows) == 3 and re.search(old_row(kernels.old), rows[0]) is not None
                and rows[1:] == [kept_row(kernels.running, RUNNING_REASON), kept_row(kernels.spare, SPARE_REASON)],
                f"OLD-010: {kernels.old} alone is offered, the one running and a spare are said kept ({rows})")
    bench.check(not apps.checked_rows(bench), "INV-503: no kernel is checked beforehand")


def retire_old(bench: Bench, kernels: Kernels) -> set[str]:
    """The oldest kernel checked, confirmed and gone, the two others whole: the packages it had."""
    going, spare = packages_of(bench, kernels.old), packages_of(bench, kernels.spare)
    running = packages_of(bench, kernels.running)
    bench.ui.click(pattern=old_row(kernels.old), role=apps.ROW)
    lines = apps.ask_retire(bench, apps.RETIRE_ONE)
    bench.screenshot("confirmation")
    bench.check(f"Noyau {shown(kernels.old)}" in lines and f"{len(going)} paquets" in lines,
                f"the question names the kernel and counts its {len(going)} packages ({lines})")
    apps.confirm_retire(bench, SLOW_SECONDS)
    bench.ui.wait(apps.ONE_RETIRED)
    bench.screenshot("noyau-retire")
    left = packages_of(bench, kernels.old)
    bench.check(not left and not boot_bytes(bench, kernels.old, "vmlinuz")
                and not boot_bytes(bench, kernels.old, "initrd.img"),
                f"{kernels.old} is gone, its packages and its files of {BOOT} ({left})")
    bench.check(packages_of(bench, kernels.spare) == spare and packages_of(bench, kernels.running) == running
                and all(boot_bytes(bench, version, kind) for version in (kernels.spare, kernels.running)
                        for kind in ("vmlinuz", "initrd.img")),
                f"OLD-010: {kernels.running} and {kernels.spare} are whole")
    return going
