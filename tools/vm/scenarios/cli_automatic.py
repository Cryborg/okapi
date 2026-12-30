"""`okapi automatic`: what goes each week with nobody watching, and what never does.

A thumbnail of 40 days and one of 20 are planted, with files as old as the
first in what must stay: crash reports (administrator), pip's cache (unchecked
in the Cleaner), an IDE's local history (never checked beforehand), a file the
user excluded, the cache of a browser that is open. Without a consent, with one
given for other settings, or once the settings are gone, nothing goes. With it, the old thumbnail alone
goes and the history gains one line, said automatic; a second run adds none;
the browser closed, its cache goes too.
"""

from __future__ import annotations

from okapivm import common
from okapivm.bench import Bench

TAGS = ["cli", "invariants"]

SIZE = 16 * 1024
# Twice makes an entry older than the automatic cleaning's 30 days, once does not.
AGING_SECONDS = 20 * 24 * 60 * 60
COMMAND = "automatic"
CONSENT = "automatic.json"
# `AUTOMATIC_VERSION` of crates/store/src/automatic.rs.
CONSENT_VERSION = 1
SELECTIONS = "selections.json"
SELECTIONS_VERSION = 1
CLI_JOURNAL = "okapi.log"
SUCCESS, FAILURE = 0, 1
# `AutomaticNoSettings` of crates/cli/src/text.rs, in English.
ENGLISH = {"LC_ALL": "C.UTF-8"}
SETTINGS_GONE = "no longer exists"
# The open browser's cache is kept; root's files in /tmp may be refused too.
SOMETHING_KEPT = (3, 4)

OLD = "~/.cache/thumbnails/normal/okapi-vm-old.png"
EXCLUDED = "~/.cache/thumbnails/normal/okapi-vm-excluded.png"
YOUNG = "~/.cache/thumbnails/normal/okapi-vm-young.png"
UNCHECKED = "~/.cache/pip/http/okapi-vm"
UNCHECKED_KEY = ["app", "pip"]
UNCHECKED_RULE = "apps:pip"
LOCAL_HISTORY = "~/.cache/JetBrains/IntelliJIdea2026.2/LocalHistory/changes.storageData"
CRASH = "/var/crash/okapi-vm.crash"
CHROME_PROFILES = "~/.config/google-chrome"
CHROME_CACHE = "~/.cache/google-chrome/Default/Cache/Cache_Data/okapi-vm"


def run(bench: Bench) -> None:
    tester = bench.accounts.admin.name

    def files(*paths: str) -> common.Files:
        return common.Files(tester, paths, size=SIZE)

    crash = common.Files(common.ROOT, [CRASH], size=SIZE)
    left = files(YOUNG, EXCLUDED, UNCHECKED, LOCAL_HISTORY)
    chrome = files(CHROME_CACHE)
    common.plant(bench, files(OLD, EXCLUDED, UNCHECKED, LOCAL_HISTORY, f"{CHROME_PROFILES}/Default/Preferences"),
                 chrome, crash, age_seconds=AGING_SECONDS)
    common.plant(bench, files(YOUNG), age_seconds=AGING_SECONDS)
    common.write_settings(bench, {"exclusions": [common.expand_home(bench, EXCLUDED)]})
    everything = [files(OLD), left, chrome, crash]

    without_consent(bench, everything)
    common.write_store(bench, SELECTIONS, {"version": SELECTIONS_VERSION, "unchecked": [UNCHECKED_KEY]})
    for_other_settings(bench, everything)

    consent(bench, common.store_path(common.SETTINGS))
    without_settings(bench, everything)
    common.open_fake_browser(bench, chromium_profile=CHROME_PROFILES)
    outcome = common.cli(bench, COMMAND)
    bench.check(outcome.code in SOMETHING_KEPT, f"CLI-019: the run says something was kept ({outcome})")
    common.check_gone(bench, files(OLD))
    bench.log("CLI-019: what has not changed for 40 days went")
    common.check_kept(bench, left, crash)
    bench.log("CLI-020: 20 days old, excluded, unchecked, an IDE's history, the administrator's: all stay")
    common.check_kept(bench, chrome)
    bench.log("CLI-021: the open browser keeps its cache")
    traced_choices(bench)
    lines = history(bench)
    bench.check(len(lines) == 1 and lines[0].get("automatic") is True and lines[0]["removed"] >= 1,
                f"CLI-019: one history line, said automatic ({lines})")

    common.cli(bench, COMMAND)
    bench.check(history(bench) == lines, "CLI-022: a run that removes nothing adds no line")
    common.check_kept(bench, left, crash, chrome)

    common.close_fake_browser(bench)
    common.cli(bench, COMMAND)
    common.check_gone(bench, chrome)
    common.check_kept(bench, left, crash)
    bench.check(len(history(bench)) == 2, "CLI-021: the browser closed, its cache goes at the next run")


def consent(bench: Bench, settings: str) -> None:
    common.write_store(bench, CONSENT,
                       {"version": CONSENT_VERSION, "settingsFile": common.expand_home(bench, settings)})


def history(bench: Bench) -> list[dict]:
    lines = common.read_store(bench, common.HISTORY) or []
    assert isinstance(lines, list)
    return lines


def without_consent(bench: Bench, everything: list[common.Files]) -> None:
    outcome = common.cli(bench, COMMAND)
    bench.check(outcome.code == SUCCESS and not outcome.stdout and not outcome.stderr
                and not common.journal_text(bench, CLI_JOURNAL),
                f"CLI-018: without a consent, it succeeds and writes nothing ({outcome})")
    common.check_kept(bench, *everything)


def for_other_settings(bench: Bench, everything: list[common.Files]) -> None:
    consent(bench, "~/elsewhere/settings.json")
    outcome = common.cli(bench, COMMAND)
    bench.check(outcome.code == FAILURE and not history(bench),
                f"CLI-018: a consent given with other settings is none ({outcome})")
    common.check_kept(bench, *everything)


def without_settings(bench: Bench, everything: list[common.Files]) -> None:
    """The settings gone, the exclusions would be forgotten."""
    settings = common.shell_path(common.store_path(common.SETTINGS))
    bench.user(f"mv -- {settings} {settings}.aside")
    outcome = common.cli(bench, COMMAND, environment=ENGLISH)
    bench.check(outcome.code == FAILURE and SETTINGS_GONE in outcome.stderr and not history(bench),
                f"CLI-023: a consent whose settings are gone cleans nothing, and says so ({outcome})")
    common.check_kept(bench, *everything)
    bench.user(f"mv -- {settings}.aside {settings}")


def traced_choices(bench: Bench) -> None:
    events = [event["fields"] for event in common.journal(bench, CLI_JOURNAL)]
    options = [fields for fields in events if fields.get("message") == "effective options"]
    groups = [fields for fields in events if fields.get("message") == "group found"]
    admin = [group["label"] for group in groups if group["needs_admin"]]
    bench.check(bool(options) and options[-1]["admin_operations"] is False and not admin,
                f"CLI-020: nothing that needs the administrator is even looked at ({admin})")
    unchecked = [group["decision"] for group in groups if UNCHECKED_RULE in group["rules"]]
    bench.check(unchecked == ["Unchecked"], f"CLI-020: pip's cache was found, and left as unchecked ({unchecked})")
