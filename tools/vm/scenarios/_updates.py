"""What the updates scenarios share: the page, its search, the packages a
local APT suite offers, and what the journal says of the updates read."""

from __future__ import annotations

import time

from okapivm import common, config
from okapivm.bench import Bench

PAGE = "Mises à jour"
SEARCH_NOW = "Rechercher maintenant"
CLOSE = "Fermer"
JUST_SEARCHED = "echerché à l'instant$"
SYSTEM_READ = "system updates read"
APT_STAMPS = "/var/lib/apt/periodic"
SEARCH_TIMEOUT_SECONDS = 120
POLL_SECONDS = 0.5


def apt_stamp(bench: Bench) -> str:
    """The file whose date is that of APT's lists."""
    name = "update-success-stamp" if bench.machine.home.system.stamps_each_download else "update-stamp"
    return f"{APT_STAMPS}/{name}"


def prepare(bench: Bench, *installed: common.Package) -> None:
    """Ubuntu's repositories out of the way, `installed` built and installed,
    and the updates asked of PackageKit and snapd granted without a password."""
    common.set_distribution_sources_aside(bench)
    # Without a source, `apt-get update` leaves the image's date on the lists:
    # past a week, Okapi no longer says that all is up to date.
    bench.root(f"apt-get update && touch {apt_stamp(bench)}")
    for package in installed:
        common.build_deb(bench, package)
    if installed:
        common.install_deb(bench, *installed)
    bench.set_elevation(common.Elevation.WITHOUT_PASSWORD, config.UPDATE_ACTIONS)


def offer(bench: Bench, *packages: common.Package, suite: str = common.APT_SUITE, signed: bool = True) -> None:
    for package in packages:
        common.build_deb(bench, package)
    common.publish_apt_repository(bench, *packages, suite=suite, signed=signed)


def search_now(bench: Bench, pattern: str = JUST_SEARCHED) -> dict:
    """« Rechercher maintenant », then the page's summary and the trace of the
    system's updates read with it."""
    mark = len(common.journal(bench))
    bench.ui.click(SEARCH_NOW, role="button")
    bench.ui.wait(pattern=pattern, timeout=SEARCH_TIMEOUT_SECONDS)
    return wait_event(bench, mark, SYSTEM_READ)


def wait_event(bench: Bench, mark: int, message: str, timeout: float = SEARCH_TIMEOUT_SECONDS) -> dict:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        found = common.traced(bench, message, mark)
        if found:
            return found[-1]
        time.sleep(POLL_SECONDS)
    bench.check(False, f"the journal says « {message} » within {timeout} s")
    return {}


def close(bench: Bench) -> None:
    """The end of an installation closed, back to the page."""
    bench.ui.click(CLOSE, role="button")
    bench.ui.wait(SEARCH_NOW, role="button")
