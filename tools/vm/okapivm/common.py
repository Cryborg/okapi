"""What the scenarios share: files planted and looked for, the sidebar's screens,
the last receipt of the history, the CLI run in the machine."""

from __future__ import annotations

import json
import re
import shlex
import time
from collections.abc import Sequence
from dataclasses import dataclass
from typing import Any

from . import config
from .bench import ROOT, Bench, Elevation, Outcome, ScenarioFailure

__all__ = ["FLATPAK_SCOPE", "GNOME_SCOPE", "OWN_SCOPE", "ROOT", "WAITING_PROGRAM", "BusCall", "Elevation", "Files",
           "Outcome", "Package", "Runtime", "Snap", "bind_mount", "build_deb", "build_snap", "bus_calls", "bus_names",
           "check_gone", "check_kept", "cli", "cli_json", "close_fake_browser", "deb_installed", "deb_status", "deb_version",
           "enable_pam_tmpdir", "expand_home", "has_snapd", "helper", "helper_answer", "hide_packagekit", "hold_lock",
           "install_deb", "install_runtime", "install_snap", "install_snap_base", "journal", "journal_text", "last_deletions",
           "last_receipt", "launcher", "mount_disk", "mount_fat", "mount_image", "open_crash_folder", "open_fake_browser", "open_in_scope",
           "open_screen", "pack_snap", "plant", "present", "provide", "publish_apt_repository", "read_store", "scope_running", "scope_unit",
           "set_distribution_sources_aside", "shell_path", "snap_installed", "snapd_get", "stall_apt_downloads", "store_path",
           "traced", "trashed", "unmount", "watch_bus", "write_files", "write_settings", "write_store",
           "write_user_dirs"]

HOME_PREFIX = "~/"
SELECTED = "selected"
JSON_OPTION = "--json"
JSON_LINES = ".jsonl"
HISTORY = "history.jsonl"
# The kind of the history line that holds a cleaning's deletion log.
DELETIONS = "deletions"
SETTINGS = "settings.json"
# `SETTINGS_VERSION` of crates/store/src/settings.rs.
SETTINGS_VERSION = 1
CONFIG_DIRECTORY = "~/.config/okapi"
STATE_DIRECTORY = "~/.local/state/okapi"
# As `okapi-store` names them (crates/store/src/journal.rs).
APP_JOURNAL = "okapi-app.log"
# Longer than any request the helper answers in the machine.
HELPER_INPUT_SECONDS = 600
# As `okapi-store` places them (crates/store/src/lib.rs).
STORE_FILES = {
    SETTINGS: CONFIG_DIRECTORY,
    "dashboard.json": CONFIG_DIRECTORY,
    HISTORY: STATE_DIRECTORY,
    "last-analysis.json": STATE_DIRECTORY,
    "interface.json": STATE_DIRECTORY,
    "selections.json": STATE_DIRECTORY,
    "automatic.json": STATE_DIRECTORY,
    "seen-apps.json": STATE_DIRECTORY,
    "storage-history.json": STATE_DIRECTORY,
}
USER_DIRS_FOLDER = "~/.config"
USER_DIRS = "user-dirs.dirs"
PAM_TMPDIR_PROFILE = "tmpdir"
MOUNT_IMAGES = "/var/tmp/okapi-vm-mounts"
FAT_SIZE_MEGABYTES = 64
FAT_LABEL = "OKAPIVM"
# Above the 109 MiB `mkfs.btrfs` asks for; sparse, so only what is written takes room.
DISK_SIZE_MEGABYTES = 128
PACKAGES = "/var/tmp/okapi-vm-packages"
APT_REPOSITORY = "/srv/okapi-vm-apt"
APT_GNUPG = "/root/.okapi-vm-gnupg"
APT_KEY_NAME = "okapi-vm <okapi-vm@localhost>"
APT_KEYRING = "/etc/apt/keyrings/okapi-vm.gpg"
APT_SUITE = "okapi-vm"
APT_SECURITY_SUITE = f"{APT_SUITE}-security"
APT_SOURCES = "/etc/apt/sources.list.d"
APT_LISTS = "/var/lib/apt/lists"
DISTRIBUTION_SOURCES_ASIDE = "/var/tmp/okapi-vm-distribution.sources"
STALLING_SERVER = "/var/tmp/okapi-vm-stall.py"
STALLING_UNIT = "okapi-vm-stall"
STALLING_PORT = 8099
STALLING_SECONDS = 3600
LOCK_WAIT_SECONDS = 30
STALLING_SERVER_PROGRAM = f"""import functools, http.server, os, sys, time
class Handler(http.server.SimpleHTTPRequestHandler):
    def do_GET(self):
        if not self.path.endswith(".deb"):
            return super().do_GET()
        path = self.translate_path(self.path)
        size = os.path.getsize(path)
        self.send_response(200)
        self.send_header("Content-Length", str(size))
        self.end_headers()
        with open(path, "rb") as deb:
            self.wfile.write(deb.read(size - 1))
        self.wfile.flush()
        time.sleep({STALLING_SECONDS})
http.server.ThreadingHTTPServer(("127.0.0.1", int(sys.argv[2])),
                                functools.partial(Handler, directory=sys.argv[1])).serve_forever()
"""
# A file here is a write dpkg has not finished.
DPKG_PENDING = "/var/lib/dpkg/updates/0000"
PACKAGEKIT = "packagekit.service"
PACKAGEKIT_ACTIVATION = "/usr/share/dbus-1/system-services/org.freedesktop.PackageKit.service"
PACKAGEKIT_ACTIVATION_ASIDE = "/var/tmp/okapi-vm-packagekit.service"
SNAPD_SOCKET = "/run/snapd.socket"
# What a package or a snap of the bench runs: it waits until stopped.
WAITING_PROGRAM = "#!/bin/sh\nexec sleep infinity\n"
FLATPAK_REPOSITORY = "/var/tmp/okapi-vm-flatpak"
FLATPAK_REMOTE = "okapi-vm"
FLATPAK_ARCH = "x86_64"
RUNTIME_BYTES = 3_000_000
SNAP_BASE = "okapi-vm-base"
# What snap-confine mounts the host's over, or creates, in an application's base.
SNAP_BASE_FOLDERS = ("bin", "dev", "etc", "home", "lib", "lib64", "media", "mnt", "opt", "proc", "root", "run",
                     "snap", "srv", "sys", "tmp", "usr", "var")
GNOME_SCOPE = "gnome-"
FLATPAK_SCOPE = "flatpak-"
OWN_SCOPE = ""
SCOPE_POLLS = 50
SCOPE_POLL_SECONDS = 0.1
BUS_MONITOR_UNIT = "okapi-vm-bus-monitor"
BUS_RECORD = "/var/tmp/okapi-vm-bus"
# The basic types dbus-monitor prints a value of, one per line.
BUS_SCALARS = {"string", "object", "int16", "uint16", "int32", "uint32", "int64", "uint64", "boolean", "byte",
               "double"}
FAKE_BROWSER_UNIT = "okapi-vm-browser"
FAKE_BROWSER_STUBBORN = "--stubborn"
FAKE_BROWSER_STUBBORN_KILL = "SIGKILL"
FAKE_BROWSER_POLLS = 50
FAKE_BROWSER_POLL_SECONDS = 0.1
# Under the entries that scroll, always in view.
SIDEBAR_FOOT = "À propos"
ABOVE_THE_FOOT = 200
# More notches than the sidebar has room to scroll.
SIDEBAR_STEPS = 10
SCROLL_SECONDS = 0.5
# The sidebar's pages that sit in a group, which may be closed.
SIDEBAR_GROUPS = {
    "Nettoyeur": "Nettoyage",
    "Espace disque": "Nettoyage",
    "Évolution du disque": "Nettoyage",
    "Applications": "Logiciels",
    "Mises à jour": "Logiciels",
    "Moniteur": "Performances",
    "Démarrage": "Performances",
    "Doublons": "Stockage",
    "Gros fichiers": "Stockage",
    "Téléchargements": "Stockage",
    "Santé des disques": "Stockage",
    "Activité": "Historique",
    "Corbeille": "Historique",
}


def shell_path(path: str) -> str:
    """`path` for the shell of its account, a leading `~/` its home, the rest quoted."""
    if path.startswith(HOME_PREFIX):
        return '"$HOME"/' + shlex.quote(path.removeprefix(HOME_PREFIX))
    return shlex.quote(path)


def expand_home(bench: Bench, path: str, account: str | None = None) -> str:
    """`path` with a leading `~/` made the account's home (the administrator's by
    default), as the settings want it: absolute."""
    if not path.startswith(HOME_PREFIX):
        return path
    home = bench.run_as(account or bench.accounts.admin.name, 'printf %s "$HOME"')
    return f"{home}/{path.removeprefix(HOME_PREFIX)}"


@dataclass(frozen=True)
class Files:
    """Files of one account (a name of `bench.accounts`, or `ROOT`), all of one size.
    A path is absolute or starts with `~/`, that account's home."""

    account: str
    paths: Sequence[str]
    size: int = 0


def plant(bench: Bench, *groups: Files, age_seconds: int = 0) -> None:
    """Writes random content in each file, its folders made, as its account; then,
    with `age_seconds`, moves the clock forward: the only way to age a file,
    since its change time cannot be set back."""
    for files in groups:
        lines = [
            f"mkdir -p -- \"$(dirname -- {shell_path(path)})\" && head -c {files.size} /dev/urandom > {shell_path(path)}"
            for path in files.paths
        ]
        bench.run_as(files.account, " && ".join(lines))
        bench.log(f"planted {len(files.paths)} files of {files.size} bytes as {files.account}")
    if age_seconds:
        bench.advance_clock(age_seconds)


def present(bench: Bench, files: Files) -> list[str]:
    """Those of `files` still there, a link that leads nowhere included; a failed
    command fails, it never reads as « gone »."""
    if not files.paths:
        return []
    tests = [f'if [ -e {shell_path(path)} ] || [ -L {shell_path(path)} ]; then printf "%s\\n" {shlex.quote(path)}; fi' for path in files.paths]
    return bench.run_as(files.account, "; ".join(tests)).splitlines()


def check_gone(bench: Bench, *groups: Files) -> None:
    left = [path for files in groups for path in present(bench, files)]
    bench.check(not left, f"the files are gone (left: {left})")


def check_kept(bench: Bench, *groups: Files) -> None:
    expected = [path for files in groups for path in files.paths]
    kept = [path for files in groups for path in present(bench, files)]
    missing = [path for path in expected if path not in kept]
    bench.check(not missing, f"the files are still there (missing: {missing})")


def shown_in_sidebar(bench: Bench, label: str) -> bool:
    """Whether the sidebar has the button `label`, scrolled to it: with every
    group open it is higher than the screen, and has no node for what is out of view."""
    for steps in (0, -SIDEBAR_STEPS, SIDEBAR_STEPS):
        if steps:
            x, y = bench.ui.center(bench.ui.node(SIDEBAR_FOOT, role="button"))
            bench.scroll_at(x, y - ABOVE_THE_FOOT, steps)
            time.sleep(SCROLL_SECONDS)
        if bench.ui.find(label, role="button"):
            return True
    return False


def open_screen(bench: Bench, page: str) -> None:
    """Goes to a page of the sidebar by its name, opening its group if it is closed."""
    group = SIDEBAR_GROUPS.get(page)
    if not shown_in_sidebar(bench, page) and group is not None:
        shown_in_sidebar(bench, group)
        bench.ui.click(group, role="button")
        shown_in_sidebar(bench, page)
    bench.ui.click(page, role="button")
    bench.ui.wait(page, role="button", state=SELECTED)


def store_path(name: str) -> str:
    """Where Okapi keeps a file of its store, under the account's home."""
    if name not in STORE_FILES:
        raise ScenarioFailure(f"no store file {name!r}: one of {', '.join(STORE_FILES)}")
    return f"{STORE_FILES[name]}/{name}"


def read_store(bench: Bench, name: str, account: str | None = None) -> object | None:
    """A store file read, None when absent; `history.jsonl` as the list of its lines."""
    path = shell_path(store_path(name))
    text = bench.run_as(account or bench.accounts.admin.name, f"if [ -e {path} ]; then cat -- {path}; fi")
    if not text.strip():
        return None
    if name.endswith(JSON_LINES):
        return [json.loads(line) for line in text.splitlines() if line.strip()]
    return json.loads(text)


def write_store(bench: Bench, name: str, value: object, account: str | None = None) -> None:
    """Replaces a store file, as Okapi writes it (whole, then renamed); `history.jsonl` from a list."""
    lines = value if name.endswith(JSON_LINES) and isinstance(value, list) else [value]
    text = "".join(json.dumps(line, ensure_ascii=False) + "\n" for line in lines)
    path = shell_path(store_path(name))
    partial = shell_path(f"{store_path(name)}.okapi-vm")
    bench.run_as(account or bench.accounts.admin.name,
                 f'mkdir -p -- "$(dirname -- {path})" && printf %s {shlex.quote(text)} > {partial} '
                 f"&& mv -- {partial} {path}")
    bench.log(f"wrote {store_path(name)}")


def write_settings(bench: Bench, values: dict, account: str | None = None) -> None:
    """Okapi's settings replaced by `values` (camelCase keys, `minAgeMinutes`...), in the format this Okapi reads."""
    write_store(bench, SETTINGS, {"version": SETTINGS_VERSION, **values}, account)


def last_receipt(bench: Bench, account: str | None = None) -> dict:
    """The newest entry of the account's history (the administrator's by default)."""
    history = read_store(bench, HISTORY, account)
    if not history:
        raise ScenarioFailure(f"{store_path(HISTORY)} holds no receipt")
    assert isinstance(history, list)
    return history[-1]


def last_deletions(bench: Bench, account: str | None = None) -> list[dict]:
    """What the newest cleaning did with each entry (`path`, `result`, `reason`...):
    its deletion log, which `deletionLog` turns on in the settings."""
    history = read_store(bench, HISTORY, account) or []
    assert isinstance(history, list)
    logs = [line for line in history if line.get("kind") == DELETIONS]
    if not logs:
        raise ScenarioFailure(f"{store_path(HISTORY)} holds no deletion log")
    return logs[-1]["entries"]


def journal_text(bench: Bench, binary: str = APP_JOURNAL, account: str | None = None) -> str:
    """A binary's journal (`okapi-app.log`, the helper's traces included, or `okapi.log`); empty when absent."""
    path = shell_path(f"{STATE_DIRECTORY}/{binary}")
    return bench.run_as(account or bench.accounts.admin.name, f"if [ -e {path} ]; then cat -- {path}; fi")


def journal(bench: Bench, binary: str = APP_JOURNAL, account: str | None = None) -> list[dict]:
    """The events of a binary's journal, oldest first."""
    return [json.loads(line) for line in journal_text(bench, binary, account).splitlines() if line.strip()]


def traced(bench: Bench, message: str, since: int = 0) -> list[dict]:
    """The fields of each event of the interface's journal with `message`, its first `since` events left out."""
    return [event["fields"] for event in journal(bench)[since:] if event.get("fields", {}).get("message") == message]


def write_user_dirs(bench: Bench, folders: dict[str, str], account: str | None = None) -> None:
    """Replaces `~/.config/user-dirs.dirs`, the personal folders Okapi offers, read
    when it starts: `{"DOCUMENTS": "$HOME/Documents", "MUSIC": "/media/key"}`."""
    text = "".join(f'XDG_{kind}_DIR="{path}"\n' for kind, path in folders.items())
    bench.run_as(account or bench.accounts.admin.name,
                 f"mkdir -p -- {shell_path(USER_DIRS_FOLDER)} && printf %s {shlex.quote(text)} "
                 f"> {shell_path(f'{USER_DIRS_FOLDER}/{USER_DIRS}')}")
    bench.log(f"personal folders: {', '.join(f'{kind}={path}' for kind, path in folders.items()) or 'none'}")


def trashed(bench: Bench, account: str | None = None) -> dict[str, str]:
    """What the account's trash holds, as `gio trash` lists it: each file's
    original path, and its `trash:///` name to restore it by."""
    listing = bench.run_as(account or bench.accounts.admin.name, "gio trash --list")
    names = dict(line.split("\t", 1) for line in listing.splitlines() if "\t" in line)
    return {unescaped(path): name for name, path in names.items()}


def unescaped(path: str) -> str:
    """`path` as it is: GLib 2.80 (Ubuntu 24.04) writes each byte of an accent `\\xc3`."""
    return re.sub(rb"\\x([0-9a-f]{2})", lambda byte: bytes.fromhex(byte[1].decode()), path.encode()).decode()


def cli(bench: Bench, *arguments: str, account: str | None = None,
        environment: dict[str, str] | None = None) -> Outcome:
    """Runs `okapi` in the machine as `account` (the administrator by default),
    with `environment` added (`HOME`, `TMPDIR`...), whatever its exit code."""
    who = account or bench.accounts.admin.name
    variables = [f"{name}={value}" for name, value in {**bench.okapi_environment(), **(environment or {})}.items()]
    outcome = bench.execute(who, shlex.join(["env", *variables, f"{config.GUEST_BINARIES}/okapi", *arguments]))
    added = f" with {shlex.join(f'{name}={value}' for name, value in environment.items())}" if environment else ""
    bench.log(f"okapi {shlex.join(arguments)} as {who}{added}: exit {outcome.code}")
    return outcome


# What `okapi` exits with when nothing is to be cleaned (`crates/cli/src/exit.rs`).
NOTHING_FOUND = 5


def cli_json(bench: Bench, *arguments: str, account: str | None = None,
             environment: dict[str, str] | None = None, code: int = 0) -> dict:
    """`okapi --json` with `arguments`, its document read; another exit code than `code` fails."""
    run = cli(bench, JSON_OPTION, *arguments, account=account, environment=environment)
    if run.code != code:
        raise ScenarioFailure(f"okapi exited {run.code}, not {code}: {run.stderr.strip()}")
    return json.loads(run.stdout)


def helper(bench: Bench, request: str | dict, *, account: str = ROOT) -> Outcome:
    """Runs the installed helper as `account` (root by default) on one request
    line, as the interface does: its input held open until it ends, since its
    end cancels the helper. Measured when the coverage is."""
    line = request if isinstance(request, str) else json.dumps(request)
    environment = [f"{name}={value}" for name, value in bench.okapi_environment().items()]
    program = shlex.join(["env", *environment, config.helper_paths().helper])
    # The feeder's `sleep` is ended once the helper is: never left behind.
    feeder = f"printf '%s\\n' {shlex.quote(line)}; exec sleep {HELPER_INPUT_SECONDS} 2>/dev/null"
    outcome = bench.execute(account, f"{program} < <({feeder}); code=$?; kill $! 2>/dev/null; exit $code")
    bench.log(f"helper as {account}: exit {outcome.code}")
    return outcome


def helper_answer(outcome: Outcome) -> dict:
    """The JSON document the helper wrote on its standard output."""
    try:
        return json.loads(outcome.stdout)
    except json.JSONDecodeError as error:
        raise ScenarioFailure(f"the helper wrote no JSON (exit {outcome.code}): {outcome.stdout[:200]!r}") from error


def enable_pam_tmpdir(bench: Bench) -> None:
    """Turns pam_tmpdir on, as Debian installs it, and restarts the session:
    each session's `TMPDIR` is then `/tmp/user/<uid>`."""
    bench.root(shlex.join(["pam-auth-update", "--enable", PAM_TMPDIR_PROFILE]))
    bench.restart_session()


def mount_fat(bench: Bench, mountpoint: str, *, size_megabytes: int = FAT_SIZE_MEGABYTES,
              owner: str | None = None, filesystem: str = "vfat") -> None:
    """A FAT file system (or `exfat`) on a loop device, mounted for `owner` (the administrator by default)."""
    who = owner or bench.accounts.admin.name
    image = image_of(mountpoint)
    bench.root(" && ".join([
        shlex.join(["install", "-d", MOUNT_IMAGES]),
        shlex.join(["truncate", f"--size={size_megabytes}M", image]),
        shlex.join([f"mkfs.{filesystem}", "-n", FAT_LABEL, image]),
        shlex.join(["install", "-d", "--owner", who, "--group", who, mountpoint]),
        f"mount -o loop,uid=$(id -u {shlex.quote(who)}),gid=$(id -g {shlex.quote(who)}) "
        f"{shlex.quote(image)} {shlex.quote(mountpoint)}",
    ]))
    bench.log(f"{filesystem} of {size_megabytes} MB mounted on {mountpoint} for {who}")


def mount_disk(bench: Bench, mountpoint: str, *, filesystem: str = "ext4") -> None:
    """A Linux file system on a loop device, its top the administrator's, as a desktop mounts a disk of theirs."""
    who = bench.accounts.admin.name
    image = image_of(mountpoint)
    bench.root(" && ".join([
        shlex.join(["install", "-d", MOUNT_IMAGES]),
        shlex.join(["truncate", f"--size={DISK_SIZE_MEGABYTES}M", image]),
        shlex.join([f"mkfs.{filesystem}", "-q", image]),
    ]))
    mount_image(bench, mountpoint)
    bench.root(shlex.join(["chown", f"{who}:", mountpoint]))


def mount_image(bench: Bench, mountpoint: str, *options: str, made_for: str | None = None) -> None:
    """The image `mount_disk` made for `made_for` (`mountpoint` by default), unmounted
    since, on `mountpoint`: the same volume back, or another in its place."""
    bench.root(f"{shlex.join(['install', '-d', mountpoint])} && "
               f"{shlex.join(['mount', '-o', ','.join(['loop', *options]), image_of(made_for or mountpoint), mountpoint])}")
    bench.log(f"the disk of {made_for or mountpoint} mounted on {mountpoint} ({', '.join(options) or 'no option'})")


def image_of(mountpoint: str) -> str:
    return f"{MOUNT_IMAGES}/{mountpoint.strip('/').replace('/', '-')}.img"


def bind_mount(bench: Bench, source: str, mountpoint: str, *, fuse: bool = False) -> None:
    """`source` seen again at `mountpoint`, by the kernel (`mount --bind`) or through FUSE (`bindfs`)."""
    command = ["bindfs", source, mountpoint] if fuse else ["mount", "--bind", source, mountpoint]
    bench.root(f"{shlex.join(['install', '-d', mountpoint])} && {shlex.join(command)}")
    bench.log(f"{source} {'bindfs' if fuse else 'bind'}-mounted on {mountpoint}")


def unmount(bench: Bench, mountpoint: str) -> None:
    bench.root(shlex.join(["umount", mountpoint]))
    bench.log(f"{mountpoint} unmounted")


def launcher(name: str, program: str, *, hidden: bool = False) -> str:
    """A `.desktop` launcher of `program`, listed in the menu unless `hidden`."""
    return (f"[Desktop Entry]\nType=Application\nName={name}\nExec={program}\n"
            + ("NoDisplay=true\n" if hidden else ""))


def write_files(files: dict[str, str], executables: Sequence[str] = ()) -> str:
    """The root shell lines that write each of `files` (its folders made), `executables` made so."""
    writes = [f"install -D --mode=0644 /dev/stdin {shlex.quote(path)} <<'EOF'\n{text}EOF"
              for path, text in files.items()]
    return "\n".join([*writes, *(shlex.join(["chmod", "0755", path]) for path in executables)])


@dataclass(frozen=True)
class Package:
    """A Debian package made in the machine: `program` as `/usr/bin/<name>`, a
    launcher of it if `application`, a hidden launcher for each of
    `hidden_launchers` (as Chromium has a second one), `fields` added to its
    control file (`Depends`, `Section`, `Priority`, `Protected`...) and its
    maintainer `scripts` by name (`prerm`, `postinst`...), and `files` more, by
    their path once installed. With a `payload` of
    bytes, it carries that much random data, uncompressed: the `.deb` weighs it
    to download and to unpack. Its `Installed-Size` is measured, as
    `dpkg-gencontrol` does. With a `conffile`, its settings in `/etc`, dpkg
    keeps them when it is removed, not purged."""

    name: str
    version: str = "1.0"
    application: bool = True
    program: str = WAITING_PROGRAM
    hidden_launchers: tuple[str, ...] = ()
    fields: tuple[tuple[str, str], ...] = ()
    scripts: tuple[tuple[str, str], ...] = ()
    files: tuple[tuple[str, str], ...] = ()
    payload: int = 0
    conffile: bool = False

    @property
    def deb(self) -> str:
        return f"{PACKAGES}/{self.name}_{self.version}_all.deb"

    @property
    def settings(self) -> str:
        """Where its conffile is, if it has one."""
        return f"/etc/{self.name}.conf"

    @property
    def executable(self) -> str:
        return f"/usr/bin/{self.name}"


def build_deb(bench: Bench, package: Package) -> str:
    """Builds `package` in the machine and gives the `.deb`'s path there."""
    root = f"{PACKAGES}/{package.name}_{package.version}"
    control = (f"Package: {package.name}\nVersion: {package.version}\nArchitecture: all\n"
               f"Maintainer: okapi-vm <okapi-vm@localhost>\n"
               + "".join(f"{name}: {value}\n" for name, value in package.fields)
               + f"Description: {package.name}, made by the test bench\n")
    files = {
        f"{root}/DEBIAN/control": control,
        f"{root}{package.executable}": package.program,
        **{f"{root}{path}": text for path, text in package.files},
    }
    if package.application:
        files[f"{root}/usr/share/applications/{package.name}.desktop"] = launcher(package.name, package.executable)
    for name in package.hidden_launchers:
        files[f"{root}/usr/share/applications/{name}.desktop"] = launcher(name, package.executable, hidden=True)
    if package.conffile:
        files[f"{root}{package.settings}"] = f"# {package.name}\n"
        files[f"{root}/DEBIAN/conffiles"] = f"{package.settings}\n"
    scripts = {f"{root}/DEBIAN/{name}": text for name, text in package.scripts}
    data = f"{root}/usr/share/{package.name}"
    measure = f"du --summarize --block-size=1K --exclude=DEBIAN {shlex.quote(root)} | cut -f1"
    bench.root("\n".join([
        f"rm -rf -- {shlex.quote(root)}",
        write_files({**files, **scripts}, [f"{root}{package.executable}", *scripts]),
        *([shlex.join(["install", "-d", data]),
           f"head --bytes={package.payload} /dev/urandom > {shlex.quote(f'{data}/payload')}"] if package.payload else []),
        f"printf 'Installed-Size: %s\\n' \"$({measure})\" >> {shlex.quote(f'{root}/DEBIAN/control')}",
        shlex.join(["dpkg-deb", "--root-owner-group", *(["-Znone"] if package.payload else []),
                    "--build", root, package.deb]),
    ]))
    bench.log(f"built {package.deb}")
    return package.deb


def install_deb(bench: Bench, *packages: Package) -> None:
    """Installs `packages`, built already, in one APT transaction: one may depend on another."""
    bench.root(shlex.join(["apt-get", "install", "--yes", "--no-install-recommends",
                           *(package.deb for package in packages)]))
    bench.log(f"installed {', '.join(f'{package.name} {package.version}' for package in packages)}")


def deb_status(bench: Bench, name: str) -> str:
    """What dpkg says of `name` (`install ok installed`, `install ok half-configured`...), empty when it does not know it."""
    return bench.root(f"dpkg-query --show --showformat='${{Status}}' {shlex.quote(name)} 2>/dev/null", check=False)


def provide(bench: Bench, command: str, package: str) -> None:
    """The program `command`, from the archive's `package` where the system came without it."""
    bench.root(f"command -v {shlex.quote(command)} > /dev/null || {{ apt-get update && DEBIAN_FRONTEND=noninteractive "
               f"apt-get install --yes --no-install-recommends {shlex.quote(package)} && apt-get clean; }}")


def open_crash_folder(bench: Bench) -> None:
    """`/var/crash` open to every account, as Apport makes it: Debian has neither."""
    bench.root("[ -d /var/crash ] || install -d --mode=1777 /var/crash")


def deb_installed(bench: Bench, name: str) -> bool:
    """Whether dpkg holds `name` as installed (a package removed but for its configuration is not)."""
    return deb_status(bench, name).endswith(" installed")


def deb_version(bench: Bench, name: str) -> str:
    """The version dpkg holds of `name`, empty when it does not know it."""
    return bench.root(f"dpkg-query --show --showformat='${{Version}}' {shlex.quote(name)} 2>/dev/null", check=False)


def hold_lock(bench: Bench, path: str, unit: str, seconds: int) -> None:
    """The lock file `path` held for `seconds` by the service `unit`, as apt and
    dpkg take it, by fcntl: they do not see the lock of flock(1)."""
    hold = (f"import fcntl, time; lock = open({path!r}, 'w'); fcntl.lockf(lock, fcntl.LOCK_EX); "
            f"time.sleep({seconds})")
    bench.root(shlex.join(["systemd-run", "--quiet", f"--unit={unit}", "python3", "-I", "-c", hold]))
    held = f'until inode=$(stat --format=%i {path}) && grep --quiet ":$inode " /proc/locks; do sleep 0.1; done'
    bench.root(shlex.join(["timeout", str(LOCK_WAIT_SECONDS), "sh", "-c", held]))


def hide_packagekit(bench: Bench) -> None:
    """PackageKit stopped, and the bus no longer able to start it."""
    bench.root("\n".join([
        "set -e",
        shlex.join(["mv", PACKAGEKIT_ACTIVATION, PACKAGEKIT_ACTIVATION_ASIDE]),
        shlex.join(["systemctl", "stop", PACKAGEKIT]),
        "busctl call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus ReloadConfig",
    ]))
    bench.log("no PackageKit to activate")


@dataclass(frozen=True)
class Snap:
    """A strictly confined snap made in the machine, without the store: `program`
    as its command, with a launcher if `application`. Its base is the bench's
    own, empty, installed with it: the machine has no network for a real one."""

    name: str
    version: str = "1.0"
    application: bool = True
    program: str = WAITING_PROGRAM

    @property
    def file(self) -> str:
        return f"{PACKAGES}/{self.name}_{self.version}_all.snap"


def has_snapd(bench: Bench) -> bool:
    """Whether the machine's system comes with snapd: a scenario leaves out its parts on snaps without it."""
    return config.SNAP_TAG not in bench.machine.home.system.lacks


def pack_snap(bench: Bench, name: str, version: str, snap_yaml: str, files: dict[str, str], *,
              executables: Sequence[str] = (), folders: Sequence[str] = ()) -> str:
    """`snap pack` of a tree of `files` and empty `folders` (paths inside the snap) under its `meta/snap.yaml`."""
    root = f"{PACKAGES}/snap-{name}_{version}"
    inside = {f"{root}/meta/snap.yaml": snap_yaml, **{f"{root}/{path}": text for path, text in files.items()}}
    bench.root("\n".join([
        f"rm -rf -- {shlex.quote(root)}",
        write_files(inside, [f"{root}/{path}" for path in executables]),
        *(shlex.join(["install", "-d", f"{root}/{folder}"]) for folder in folders),
        shlex.join(["snap", "pack", root, PACKAGES]),
    ]))
    return f"{PACKAGES}/{name}_{version}_all.snap"


def install_snap_base(bench: Bench) -> None:
    """The bench's base snap, an empty tree with the folders snap-confine mounts over."""
    if bench.root(shlex.join(["snap", "list", SNAP_BASE]), check=False).strip():
        return
    base = pack_snap(bench, SNAP_BASE, "1",
                     f"name: {SNAP_BASE}\nversion: '1'\ntype: base\nsummary: base\ndescription: test bench base\n",
                     {}, folders=SNAP_BASE_FOLDERS)
    bench.root(shlex.join(["snap", "install", "--dangerous", base]))
    bench.log(f"installed the base snap {SNAP_BASE}")


def build_snap(bench: Bench, snap: Snap) -> str:
    """Packs `snap` in the machine and gives the `.snap`'s path there."""
    apps = (f"apps:\n  {snap.name}:\n    command: bin/{snap.name}\n    plugs: [desktop]\n"
            if snap.application else "")
    snap_yaml = (f"name: {snap.name}\nversion: '{snap.version}'\nbase: {SNAP_BASE}\nsummary: {snap.name}\n"
                 f"description: {snap.name}, made by the test bench\nconfinement: strict\n{apps}")
    files = {f"bin/{snap.name}": snap.program}
    if snap.application:
        files[f"meta/gui/{snap.name}.desktop"] = launcher(snap.name, snap.name)
    built = pack_snap(bench, snap.name, snap.version, snap_yaml, files, executables=[f"bin/{snap.name}"])
    bench.log(f"built {built}")
    return built


def install_snap(bench: Bench, snap: Snap) -> None:
    """Installs `snap`, built already, unsigned: each install is a new local revision (`x1`, `x2`...)."""
    install_snap_base(bench)
    bench.root(shlex.join(["snap", "install", "--dangerous", snap.file]))
    bench.log(f"installed the snap {snap.name} {snap.version}")


def snap_installed(bench: Bench, name: str) -> bool:
    return bench.execute(ROOT, shlex.join(["snap", "list", name])).code == 0


@dataclass(frozen=True)
class Runtime:
    """A flatpak runtime made in the machine, without Flathub, that no application uses."""

    id: str
    branch: str = "1.0"

    @property
    def reference(self) -> str:
        return f"runtime/{self.id}/{FLATPAK_ARCH}/{self.branch}"


def install_runtime(bench: Bench, runtime: Runtime, *, user: bool = False, pinned: bool = False) -> None:
    """Builds `runtime` and installs it for the system, or for the administrator
    account alone (`user`). flatpak pins a runtime installed by its name, which
    keeps it from being unused: the pin is taken off unless `pinned`."""
    root = f"{FLATPAK_REPOSITORY}/{runtime.id}-{runtime.branch}"
    itself = f"{runtime.id}/{FLATPAK_ARCH}/{runtime.branch}"
    bench.root("\n".join([
        shlex.join(["install", "-d", f"{root}/files", f"{root}/usr"]),
        write_files({f"{root}/metadata": f"[Runtime]\nname={runtime.id}\nruntime={itself}\nsdk={itself}\n"}),
        f"head --bytes={RUNTIME_BYTES} /dev/urandom > {shlex.quote(f'{root}/usr/data')}",
        shlex.join(["flatpak", "build-export", "--runtime", f"{FLATPAK_REPOSITORY}/repo", root, runtime.branch]),
    ]))
    scope = "--user" if user else "--system"
    commands = [
        ["flatpak", "remote-add", scope, "--if-not-exists", "--no-gpg-verify", FLATPAK_REMOTE,
         f"{FLATPAK_REPOSITORY}/repo"],
        ["flatpak", "install", scope, "--noninteractive", FLATPAK_REMOTE, runtime.reference],
        *([] if pinned else [["flatpak", "pin", scope, "--remove", runtime.reference]]),
    ]
    run = bench.user if user else bench.root
    run(" && ".join(shlex.join(command) for command in commands))
    bench.log(f"installed {runtime.reference} ({scope}{', pinned' if pinned else ''})")


def snapd_get(bench: Bench, path: str) -> Any:
    """The `result` snapd answers to a GET of its API (`/v2/...`)."""
    request = shlex.join(["curl", "--silent", "--unix-socket", SNAPD_SOCKET, f"http://localhost{path}"])
    return json.loads(bench.root(request))["result"]


def publish_apt_repository(bench: Bench, *packages: Package, suite: str = APT_SUITE, signed: bool = True) -> None:
    """A suite of a local APT repository holding `packages` alone (built
    already), which APT and PackageKit then offer as updates or installs: a
    suite published again holds its new packages only. Signed by a key of the
    machine that APT trusts; not `signed`, APT reads it as insecure and its
    packages are untrusted. A suite named `<x>-security` gives security updates."""
    folder = f"{APT_REPOSITORY}/{suite}"
    signing = [
        f"export GNUPGHOME={shlex.quote(APT_GNUPG)}",
        f"if [ ! -d {shlex.quote(APT_GNUPG)} ]; then install -d --mode=0700 {shlex.quote(APT_GNUPG)}; "
        f"gpg --batch --pinentry-mode loopback --passphrase '' --quick-generate-key {shlex.quote(APT_KEY_NAME)} default sign never; fi",
        "gpg --batch --clearsign --output InRelease Release",
        f"gpg --batch --yes --export --output {shlex.quote(APT_KEYRING)} {shlex.quote(APT_KEY_NAME)}",
    ] if signed else []
    trust = f"signed-by={APT_KEYRING}" if signed else "allow-insecure=yes"
    bench.root("\n".join([
        "set -e",
        f"rm -rf -- {shlex.quote(folder)}",
        # APT refuses a suite it knows signed that no longer is.
        f"rm -f -- {APT_LISTS}/{folder.replace('/', '_')}_*",
        shlex.join(["install", "-d", folder]),
        shlex.join(["cp", *(package.deb for package in packages), folder]),
        f"cd {shlex.quote(folder)}",
        "dpkg-scanpackages --multiversion . /dev/null > Packages",
        shlex.join(["apt-ftparchive", "-o", f"APT::FTPArchive::Release::Suite={suite}", "release", "."]) + " > Release",
        *signing,
        f"echo {shlex.quote(f'deb [{trust}] copy:{folder} ./')} > {shlex.quote(apt_source(suite))}",
        "apt-get update",
    ]))
    bench.log(f"APT suite {suite} ({'signed' if signed else 'unsigned'}): "
              f"{', '.join(f'{p.name} {p.version}' for p in packages)}")


def apt_source(suite: str) -> str:
    return f"{APT_SOURCES}/okapi-vm-{suite}.list"


def set_distribution_sources_aside(bench: Bench) -> None:
    """The distribution's own repositories out of APT's sources (lists dropped
    at the next `apt-get update`): only the bench's suites offer updates."""
    sources = f"{APT_SOURCES}/{bench.machine.home.system.apt_sources}"
    bench.root(shlex.join(["mv", sources, DISTRIBUTION_SOURCES_ASIDE]))
    bench.log("the distribution's repositories set aside")


def stall_apt_downloads(bench: Bench) -> None:
    """The bench's suite, published already, served over HTTP by a server that sends
    each `.deb` but its last byte and then waits: a download that hangs, for as
    long as the test needs. Publishing the suite again serves it as before."""
    address = f"http://127.0.0.1:{STALLING_PORT}"
    bench.root("\n".join([
        "set -e",
        write_files({STALLING_SERVER: STALLING_SERVER_PROGRAM}),
        shlex.join(["systemd-run", "--quiet", f"--unit={STALLING_UNIT}", "python3", "-I", STALLING_SERVER,
                    APT_REPOSITORY, str(STALLING_PORT)]),
        f"until curl --silent --output /dev/null {address}/; do sleep 0.1; done",
        f"echo {shlex.quote(f'deb [signed-by={APT_KEYRING}] {address}/{APT_SUITE} ./')} > {shlex.quote(apt_source(APT_SUITE))}",
        "apt-get update",
    ]))
    bench.log(f"APT suite {APT_SUITE} served at {address}, its downloads hang")


def open_fake_browser(bench: Bench, *, firefox_profile: str | None = None,
                      chromium_profile: str | None = None, stubborn: bool = False) -> None:
    """A process of the administrator account that holds a browser's profile as
    open: Firefox's `.parentlock` (its name on Linux) locked (`/proc/locks`), Chromium's
    `SingletonLock` naming it; `stubborn`, it ignores SIGTERM.
    `close_fake_browser` ends it, stubborn or not."""
    profiles = [f"firefox={firefox_profile}"] if firefox_profile else []
    profiles += [f"chromium={chromium_profile}"] if chromium_profile else []
    unit = ["systemd-run", "--user", "--quiet", f"--unit={FAKE_BROWSER_UNIT}", "--collect"]
    if stubborn:
        unit.append(f"--property=KillSignal={FAKE_BROWSER_STUBBORN_KILL}")
        profiles.insert(0, FAKE_BROWSER_STUBBORN)
    bench.user(shlex.join([*unit, "python3", "-I", config.GUEST_FAKE_BROWSER_PATH, *profiles]))
    # SingletonLock points at no file: `-e` would follow it and find nothing.
    held = [f"[ {test} {shell_path(path + marker)} ]" for path, marker, test in
            ((firefox_profile, "/.parentlock", "-e"), (chromium_profile, "/SingletonLock", "-L")) if path]
    bench.user(f"for attempt in $(seq {FAKE_BROWSER_POLLS}); do if {' && '.join(held)}; then exit 0; fi; "
               f"sleep {FAKE_BROWSER_POLL_SECONDS}; done; exit 1")
    bench.log(f"fake browser holds {', '.join(profiles)}")


def close_fake_browser(bench: Bench) -> None:
    bench.user(shlex.join(["systemctl", "--user", "stop", FAKE_BROWSER_UNIT]))
    bench.log("fake browser closed")


def scope_unit(launcher_id: str, *, kind: str = GNOME_SCOPE, number: int = 1) -> str:
    """The name of a scope as an application's launch gives it: `app-gnome-<id>-<n>.scope`
    by GNOME (`GNOME_SCOPE`), `app-flatpak-<id>-<n>.scope` by flatpak (`FLATPAK_SCOPE`),
    `app-<id>-<n>.scope` by an application itself (`OWN_SCOPE`, Chromium's second one)."""
    escaped = launcher_id.replace("-", "\\x2d")
    return f"app-{kind}{escaped}-{number}.scope"


def open_in_scope(bench: Bench, unit: str, command: Sequence[str],
                  environment: dict[str, str] | None = None) -> None:
    """Runs `command` in a scope of the administrator's systemd named `unit`, as
    GNOME starts an application, left running after this returns."""
    line = shlex.join(["systemd-run", "--user", "--scope", "--quiet", f"--unit={unit}",
                       *(f"--setenv={name}={value}" for name, value in (environment or {}).items()), *command])
    bench.user(f"setsid --fork {line} </dev/null >/dev/null 2>&1")
    bench.user(f"for attempt in $(seq {SCOPE_POLLS}); do if {scope_test(unit)}; then exit 0; fi; "
               f"sleep {SCOPE_POLL_SECONDS}; done; exit 1")
    bench.log(f"{shlex.join(command)} runs in {unit}")


def scope_test(unit: str) -> str:
    return f"systemctl --user --quiet is-active {shlex.quote(unit)}"


def scope_running(bench: Bench, unit: str) -> bool:
    return bench.execute(bench.accounts.admin.name, scope_test(unit)).code == 0


@dataclass(frozen=True)
class BusCall:
    """A method call seen on a bus: who sent it, to what, and its arguments'
    plain values in order, containers flattened."""

    sender: str
    interface: str
    member: str
    arguments: tuple[str, ...]


def watch_bus(bench: Bench, match: str, *, system: bool = False) -> None:
    """Starts recording the method calls of a bus (the administrator's session
    one, or the system's) that `match` keeps (`"destination='org.freedesktop.systemd1'"`)."""
    account, scope = (ROOT, []) if system else (bench.accounts.admin.name, ["--user"])
    bench.run_as(account, shlex.join([
        "systemd-run", *scope, "--quiet", f"--unit={BUS_MONITOR_UNIT}",
        f"--property=StandardOutput=truncate:{bus_record(system)}",
        "dbus-monitor", "--system" if system else "--session", f"type='method_call',{match}",
    ]))
    bench.log(f"watching the {'system' if system else 'session'} bus: {match}")


def bus_record(system: bool) -> str:
    return f"{BUS_RECORD}-{'system' if system else 'session'}.txt"


def bus_calls(bench: Bench, *, system: bool = False) -> list[BusCall]:
    """The method calls `watch_bus` recorded so far, oldest first."""
    text = bench.run_as(ROOT if system else bench.accounts.admin.name, shlex.join(["cat", bus_record(system)]))
    calls: list[BusCall] = []
    header: dict[str, str] | None = None
    arguments: list[str] = []
    for line in [*text.splitlines(), ""]:
        if line.startswith(" ") and header is not None:
            kind, _, value = line.strip().partition(" ")
            if kind in BUS_SCALARS:
                arguments.append(value.strip('"') if kind == "string" else value)
            continue
        if header is not None:
            calls.append(BusCall(header.get("sender", ""), header.get("interface", ""), header.get("member", ""),
                                 tuple(arguments)))
            header = None
        if line.startswith("method call "):
            header = dict(word.rstrip(";").split("=", 1) for word in line.split() if "=" in word)
            arguments = []
    return calls


def app_pid(bench: Bench) -> int:
    """The process of the interface `launch_app` started."""
    return int(bench.user(shlex.join(["systemctl", "--user", "show", config.APP_UNIT, "--property=MainPID",
                                      "--value"])).strip())


def bus_names(bench: Bench, pid: int | None = None, *, system: bool = False) -> set[str]:
    """The unique names a process holds on a bus now, or every process."""
    account, scope = (ROOT, "--system") if system else (bench.accounts.admin.name, "--user")
    listing = bench.run_as(account, shlex.join(["busctl", scope, "list", "--unique", "--no-legend"]))
    return {words[0] for words in (line.split() for line in listing.splitlines())
            if len(words) > 1 and (pid is None or words[1] == str(pid))}
