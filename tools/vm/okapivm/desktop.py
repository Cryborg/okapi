"""What changes with the desktop a machine shows, on the host's side; what the
machine itself needs of it is in `guest/provision.sh`."""

from __future__ import annotations

import json
import shlex
from abc import ABC, abstractmethod
from typing import TYPE_CHECKING, ClassVar

if TYPE_CHECKING:
    from .bench import Bench, Ui


def escaped(launcher_id: str) -> str:
    """A launcher's identifier as systemd's convention writes it in a unit's name."""
    return launcher_id.replace("-", "\\x2d")


class Desktop(ABC):
    """A desktop, as the bench starts it, waits for it and reads its dialogs."""

    # As `guest/provision.sh` knows it, and as the logs say it.
    name: ClassVar[str]
    # Its systemd unit.
    display_manager: ClassVar[str]
    # The application whose name on the accessibility bus says that the desktop is up.
    shell: ClassVar[str]
    # The one that asks polkit's password.
    password_dialog: ClassVar[str]
    # The variables that lead a program started outside the session to its screen.
    display: ClassVar[dict[str, str]]
    # The command that prints the clipboard.
    paste: ClassVar[tuple[str, ...]]
    # Its file manager: the name of its process, and its own on the accessibility bus.
    file_manager: ClassVar[str]
    # What the names of its GSettings schemas start with (`<it>.media-handling`).
    settings: ClassVar[str]

    def opened(self, bench: Bench) -> None:
        """What a session just opened still needs for a scenario to click in it."""

    @abstractmethod
    def origin(self, ui: Ui, screen: tuple[int, int]) -> tuple[int, int]:
        """The pixel of the screen, of size `screen`, where the content of
        `ui`'s window starts: AT-SPI places a node in its window, whose own
        place Wayland keeps to itself."""

    @abstractmethod
    def scope_unit(self, launcher_id: str, number: int = 1) -> str:
        """The name of the scope it puts an application in, `number` its process."""


class WaylandDesktop(Desktop):
    """Plasma has GNOME's file manager, settings and scopes here, not its own
    (Dolphin, KConfig, services): no scenario that uses them was played there."""

    display: ClassVar[dict[str, str]] = {"WAYLAND_DISPLAY": "wayland-0"}
    paste = ("wl-paste", "--no-newline")
    file_manager = "nautilus"
    settings = "org.gnome.desktop"

    def scope_unit(self, launcher_id: str, number: int = 1) -> str:
        return f"app-gnome-{escaped(launcher_id)}-{number}.scope"


class Gnome(WaylandDesktop):
    name = "GNOME"
    display_manager = "gdm"
    shell = "gnome-shell"
    password_dialog = "gnome-shell"

    def opened(self, bench: Bench) -> None:
        # Debian's GNOME opens a session on its overview, where a window is a thumbnail no click reaches.
        bench.user(shlex.join(["busctl", "--user", "set-property", "org.gnome.Shell", "/org/gnome/Shell",
                               "org.gnome.Shell", "OverviewActive", "b", "false"]))

    def origin(self, ui: Ui, screen: tuple[int, int]) -> tuple[int, int]:
        """GNOME Shell's nodes are placed on the screen; an application's window
        is taken as maximized, its content then ending at the screen's bottom
        right corner."""
        if ui.application == self.shell:
            return 0, 0
        _, _, width, height = ui.window()["extents"]
        return screen[0] - width, screen[1] - height


class Plasma(WaylandDesktop):
    name = "Plasma"
    display_manager = "sddm"
    shell = "plasmashell"
    password_dialog = "polkit-kde-authentication-agent-1"

    def origin(self, ui: Ui, screen: tuple[int, int]) -> tuple[int, int]:
        """KWin tells where a window is, title bar included: its content ends at
        the window's bottom right corner."""
        window = ui.window()
        _, _, width, height = window["extents"]
        place = self._place(ui.bench, window["name"])
        return place["x"] + place["width"] - width, place["y"] + place["height"] - height

    @staticmethod
    def _place(bench: Bench, title: str) -> dict[str, int]:
        """The frame of the window titled `title`, found as KRunner finds it."""
        def asked(*call: str) -> list:
            answer = bench.user(shlex.join(["busctl", "--user", "--json=short", "call", "org.kde.KWin", *call]))
            return json.loads(answer)["data"]

        matches = asked("/WindowsRunner", "org.kde.krunner1", "Match", "s", title)[0]
        # An action, then the window: `0_{5c5a...}`.
        window = next(identifier.partition("_")[2] for identifier, shown, *_ in matches if shown == title)
        found = asked("/KWin", "org.kde.KWin", "getWindowInfo", "s", window)[0]
        return {key: round(found[key]["data"]) for key in ("x", "y", "width", "height")}


class Cinnamon(Desktop):
    """On X11, Mint's default session."""

    name = "Cinnamon"
    display_manager = "lightdm"
    shell = "cinnamon"
    password_dialog = "cinnamon"
    display: ClassVar[dict[str, str]] = {"DISPLAY": ":0"}
    paste = ("xclip", "-selection", "clipboard", "-out")
    file_manager = "nemo"
    settings = "org.cinnamon.desktop"

    def scope_unit(self, launcher_id: str, number: int = 1) -> str:
        """cinnamon-desktop (`gnome_start_systemd_scope`) leaves the identifier's dashes as they are."""
        return f"app-cinnamon-{launcher_id}-{number}.scope"

    def origin(self, ui: Ui, screen: tuple[int, int]) -> tuple[int, int]:
        """Cinnamon's own nodes are placed on the screen; X11 tells an
        application where its window is, and AT-SPI says it."""
        if ui.application == self.shell:
            return 0, 0
        window = ui.window()
        return (window["on_screen"][0] - window["extents"][0], window["on_screen"][1] - window["extents"][1])


GNOME = Gnome()
PLASMA = Plasma()
CINNAMON = Cinnamon()
