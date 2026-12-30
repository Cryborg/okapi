"""What the scenarios of the packages no longer needed share."""

from __future__ import annotations

import re
from collections.abc import Iterable

from okapivm import apps, common
from okapivm.bench import Bench

ORPHAN = common.Package("okapi-vm-orphan", application=False)


def row(package: common.Package) -> str:
    return f"^{re.escape(package.name)}, "


def tick(bench: Bench, package: common.Package) -> None:
    """Its box, checked or unchecked."""
    bench.ui.click(pattern=row(package), role=apps.ROW)


def names(rows: Iterable[str]) -> set[str]:
    """What each row names first."""
    return {name.split(", ", 1)[0] for name in rows}


def installed(bench: Bench, *packages: common.Package) -> bool:
    return all(common.deb_installed(bench, package.name) for package in packages)
