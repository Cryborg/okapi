"""« Protection »: what the network reaches, the firewall, and nothing run nor changed.

The machine listens for SSH; a program of the user listens for the network and
another for this computer alone. ufw is off, then turned on by the commands the
page shows, in its order. The system's systemd is asked for the state of the
units the page names, and nothing else (invariant 4).
"""

from __future__ import annotations

from okapivm import common, startup
from okapivm.bench import Bench

TAGS = ["protection", "invariants"]

PAGE = "Protection"
SYSTEMD = "org.freedesktop.systemd1"
SENT = {("org.freedesktop.systemd1.Manager", "ListUnitsByNames")}
NETWORK_PORT, LOCAL_PORT = 8000, 8001
ADVICE = ["sudo ufw allow ssh", "sudo ufw enable"]
OFF = "^Pare-feu, à regarder, ufw désactivé, "
ON = "^Pare-feu, bon, ufw actif$"


def listen(bench: Bench, address: str, port: int) -> None:
    unit = bench.desktop.scope_unit("okapi-vm-server", number=port)
    common.open_in_scope(bench, unit, ["python3", "-m", "http.server", "--bind", address, str(port)])


def check_again(bench: Bench) -> None:
    bench.ui.click("Vérifier à nouveau", role="button")


def check_sent(bench: Bench) -> None:
    """What one reading sends the system's systemd. Okapi leaves the bus after
    it: its calls are those of whoever is gone, or its own process."""
    before = len(common.bus_calls(bench, system=True))
    common.open_screen(bench, "Activité")
    common.open_screen(bench, PAGE)
    bench.ui.wait("Vérifier à nouveau", role="button", state="enabled")
    others = common.bus_names(bench, system=True) - common.bus_names(bench, common.app_pid(bench), system=True)
    calls = [call for call in common.bus_calls(bench, system=True)[before:] if call.sender not in others]
    sent = {(call.interface, call.member) for call in calls}
    bench.check(sent == SENT, f"PRO-005: systemd is asked for the units' state and nothing else ({sorted(sent)})")


def run(bench: Bench) -> None:
    common.provide(bench, "ufw", "ufw")
    # Debian starts it at the next boot only.
    bench.root("systemctl start ufw.service")
    listen(bench, "0.0.0.0", NETWORK_PORT)
    listen(bench, "127.0.0.1", LOCAL_PORT)
    common.watch_bus(bench, f"destination='{SYSTEMD}'", system=True)
    bench.launch_app()

    common.open_screen(bench, PAGE)
    bench.ui.wait(pattern=OFF)
    ssh = bench.ui.wait(pattern=r", port 22, joignable depuis le réseau, ssh$", role="list-item")[0]["name"]
    bench.log(f"PRO-001: {ssh!r}")
    bench.ui.wait(pattern=rf"^python3.*, port {NETWORK_PORT}, joignable depuis le réseau", role="list-item")
    local = rf"^python3.*, port {LOCAL_PORT}, réservé à cet ordinateur"
    bench.check(not bench.ui.find(pattern=local, role="list-item"), "PRO-002: what is local stays folded")
    doubt = "Le pare-feu en bloque peut-être une partie"
    bench.check(not bench.ui.find(pattern=doubt), "PRO-004: nothing is said to be blocked while ufw is off")
    bench.screenshot("ufw-desactive")

    copied = []
    for index in range(len(ADVICE)):
        bench.ui.click("Copier", role="button", index=index)
        copied.append(startup.clipboard(bench))
    bench.check(copied == ADVICE, f"PRO-003: SSH is let in before ufw is turned on ({copied})")
    status = bench.root("LC_ALL=C ufw status")
    bench.check("inactive" in status, f"PRO-003: the commands are only copied ({status.strip()!r})")

    check_sent(bench)

    # As the user would, in the page's order: the bench itself comes by SSH.
    bench.root("ufw allow ssh && ufw --force enable")
    check_again(bench)
    bench.ui.wait(pattern=ON)
    bench.ui.wait(pattern=doubt)
    bench.screenshot("ufw-actif")

    bench.ui.click(pattern="^Réservés à cet ordinateur : ", role="button")
    bench.ui.reveal(pattern=local, role="list-item", within=PAGE)
    bench.screenshot("reserves")

    bench.check(bool(common.traced(bench, "protection read")), "PRO-006: the journal tells of the reading")
