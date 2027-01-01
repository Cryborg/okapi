"""« Protection », the SSH server's card: its written settings, as sshd itself reads them.

A file the administrator alone reads, then settings open to everyone, a
password let in then refused. At each step the values Okapi noted are those
`sshd -T` gives, which the bench runs and Okapi never does. The server is never
restarted: the bench comes through it, and the card tells of what is written.
"""

from __future__ import annotations

import shlex

from okapivm import common, startup
from okapivm.bench import Bench
from scenarios import _updates as updates

TAGS = ["protection", "invariants"]

PAGE = "Protection"
FOLDER = "/etc/ssh/sshd_config.d"
# First in the order sshd reads them.
PLANTED = f"{FOLDER}/00-okapi-vm.conf"
ASK_SSHD = "sudo sshd -T"
# What `sshd -T` calls the same setting before OpenSSH 10.1.
FORMER_NAMES = {"without-password": "prohibit-password"}
TO_THE_END = 20
SETTING = "setting of the SSH server"
# What Okapi reads, as `sshd -T` writes the defaults it need not note.
DEFAULTS = {
    "passwordauthentication": "yes",
    "kbdinteractiveauthentication": "yes",
    "usepam": "no",
    "permitrootlogin": "prohibit-password",
    "permitemptypasswords": "no",
    "authenticationmethods": "any",
}
CARD = "^Serveur SSH, "
REFUSED = f"{CARD}inconnu, Seul l'administrateur peut lire ses réglages$"
ROOT = (f"{CARD}à regarder, Connexion de root par mot de passe autorisée, "
        f"PermitRootLogin yes, dans {PLANTED}, ligne 2$")
KEY_ONLY = f"{CARD}bon, Connexion par clé seulement$"


def plant(bench: Bench, mode: str, *lines: str) -> None:
    text = "".join(f"{line}\n" for line in lines)
    bench.root(f"printf %s {shlex.quote(text)} > {PLANTED} && chmod {mode} {PLANTED}")


def said(bench: Bench, expected: str, since: int) -> dict[str, str]:
    """Waits for the card to say `expected`; the settings Okapi noted after its
    first `since` traces, as `sshd -T` writes them."""
    # Busy until the updates are read too, the button takes no click; it says so by a wheel alone.
    updates.wait_event(bench, since, updates.SYSTEM_READ)
    bench.ui.reveal(pattern=expected, within=PAGE)
    # Whole in the captures: it is the last card.
    bench.scroll_at(*bench.ui.center(bench.ui.node(PAGE, role="list-box")), TO_THE_END)
    noted = (event["setting"].split(" ", 1) for event in common.traced(bench, SETTING, since))
    return {name.lower(): value for name, value in noted}


def read_again(bench: Bench, expected: str) -> dict[str, str]:
    since = len(common.journal(bench))
    bench.ui.click("Vérifier à nouveau", role="button")
    return said(bench, expected, since)


def check_as_sshd(bench: Bench, noted: dict[str, str]) -> None:
    given = dict(line.split(" ", 1) for line in bench.root("sshd -T").splitlines() if " " in line)
    given = {name: FORMER_NAMES.get(given[name], given[name]) for name in DEFAULTS}
    bench.check(DEFAULTS | noted == given, f"PRO-008: the settings are sshd's own ({noted}, sshd: {given})")


def run(bench: Bench) -> None:
    plant(bench, "600", "PasswordAuthentication yes")
    bench.launch_app()
    common.open_screen(bench, PAGE)
    noted = said(bench, REFUSED, since=0)
    bench.check(not noted, "PRO-007: nothing is said of settings not read whole")
    bench.screenshot("reglages-refuses")
    bench.ui.click("Copier", role="button", index=-1)
    copied = startup.clipboard(bench)
    bench.check(copied == ASK_SSHD, f"PRO-007: the command that reads them is copied ({copied!r})")

    bench.root(f"chmod a+r {FOLDER}/*")
    plant(bench, "644", "PasswordAuthentication yes", "PermitRootLogin yes")
    check_as_sshd(bench, read_again(bench, ROOT))
    bench.screenshot("root-par-mot-de-passe")

    plant(bench, "644", "PasswordAuthentication no", "KbdInteractiveAuthentication no")
    check_as_sshd(bench, read_again(bench, KEY_ONLY))
    bench.screenshot("cle-seulement")
