"""Applications: a full /boot left a new kernel half configured; removing an old one finishes its installation.

Needs the machine's network, for real kernels. `/boot` has room for the new
kernel's image, not for its initrd: the upgrade fails and leaves it
`half-configured`. The oldest kernel goes all the same, and dpkg, with the room it gave
back, configures the new one (OLD-011).
"""

from __future__ import annotations

from okapivm import common
from okapivm.bench import Bench
from scenarios import _kernels as kernels

TAGS = ["apps", "old-versions", "deb", "network", "kernel", "boot-partition", "invariant", "invariant-5"]


def run(bench: Bench) -> None:
    installed = kernels.install_older(bench)
    newer = kernels.newer_version(bench)
    # The initrd of a kernel installed by this machine: the base image's own is twice as large.
    unpacked = sum(kernels.boot_bytes(bench, installed.old, kind) for kind in ("vmlinuz", "System.map", "config"))
    initrd = kernels.boot_bytes(bench, installed.old, "initrd.img")
    kernels.upgrade_with(bench, unpacked + initrd // 2)
    image = f"{kernels.IMAGE}{newer}"
    status = common.deb_status(bench, image)
    bench.check(status == "install ok half-configured", f"OLD-011: {image} is left half configured ({status!r})")

    kernels.open_old_versions(bench, installed)
    kernels.retire_old(bench, installed)
    status, audit = common.deb_status(bench, image), bench.root("dpkg --audit").strip()
    bench.check(status == "install ok installed" and not audit
                and all(kernels.boot_bytes(bench, newer, kind) for kind in ("vmlinuz", "initrd.img")),
                f"OLD-011: the room given back, {newer} is installed whole and dpkg waits for nothing "
                f"({status!r}, {audit!r})")
