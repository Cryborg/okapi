"""The QEMU machine of a slot: its command line, its QMP socket and SSH into it."""

from __future__ import annotations

import contextlib
import json
import os
import shutil
import signal
import socket
import subprocess
import time
from dataclasses import dataclass
from pathlib import Path

from . import config

MACHINE_NAME = "okapi-vm"
NVME_DEVICE = "nvme-health"
SSH_POLL_SECONDS = 2
SSH_CONNECT_TIMEOUT_SECONDS = 5
# A frozen guest under a live QEMU keeps the TCP session open: without these,
# an SSH command would wait for it forever.
SSH_ALIVE_INTERVAL_SECONDS = 5
SSH_ALIVE_COUNT = 3
SSH_COMMAND_TIMEOUT_SECONDS = 300
SSH_CONTROL_PERSIST_SECONDS = 120
QUIT_TIMEOUT_SECONDS = 30
QUIT_POLL_SECONDS = 0.2
QMP_TIMEOUT_SECONDS = 30
UNPLUG_TIMEOUT_SECONDS = 10
USB_CONTROLLER = "usb"
ABSOLUTE_MAXIMUM = 0x7FFF


def _absolute(axis: str, pixel: int, size: int) -> dict[str, object]:
    """The absolute pointer's place on `axis`, for a pixel of a screen `size` wide or high."""
    return {"type": "abs", "data": {"axis": axis, "value": pixel * ABSOLUTE_MAXIMUM // (size - 1)}}


class MachineError(RuntimeError):
    pass


def fresh_firmware_variables(path: Path, defaults: Path = config.FIRMWARE_VARIABLES) -> None:
    """The UEFI variables a machine starts from, the firmware's own defaults."""
    shutil.copyfile(defaults, path)


def qemu_command(name: str, disk: Path, firmware_variables: Path, ssh_port: int, serial_log: Path,
                 qmp_socket: Path) -> list[str]:
    """UEFI, the main disk first: under SeaBIOS, the 26.04 cloud image stopped at « Booting from Hard Disk »."""
    return [
        "qemu-system-x86_64",
        "-name", name,
        "-machine", "q35,accel=kvm",
        "-cpu", "host",
        "-smp", str(config.PROCESSORS),
        "-m", str(config.MEMORY_MEGABYTES),
        "-drive", f"if=pflash,format=raw,readonly=on,file={config.FIRMWARE_CODE}",
        "-drive", f"if=pflash,format=raw,file={firmware_variables}",
        "-drive", f"file={disk},if=none,id=disk,format=qcow2,discard=unmap",
        # 0 is `-kernel`'s, which boots a live session.
        "-device", "virtio-blk-pci,drive=disk,bootindex=1",
        "-nic", f"user,model=virtio-net-pci,hostfwd=tcp:127.0.0.1:{ssh_port}-:22",
        "-device", f"virtio-vga,xres={config.SCREEN_WIDTH},yres={config.SCREEN_HEIGHT}",
        "-device", "virtio-rng-pci",
        # An absolute pointer: QMP then clicks at a place of the screen.
        "-device", "virtio-tablet-pci",
        # Where a key is plugged in, and pulled out, while the machine runs.
        "-device", f"qemu-xhci,id={USB_CONTROLLER}",
        "-display", "none",
        "-serial", f"file:{serial_log}",
        "-qmp", f"unix:{qmp_socket},server=on,wait=off",
    ]


def seed_drive(seed_directory: Path) -> list[str]:
    """A read-only FAT drive labelled as cloud-init's NoCloud seed: no ISO tool needed."""
    return [
        "-blockdev", f"driver=vvfat,node-name=seed,dir={seed_directory},label=CIDATA,read-only=on",
        "-device", "virtio-blk-pci,drive=seed",
    ]


def health_drives() -> list[str]:
    """A SATA disk and an NVMe one, empty and without a file, whose health QEMU
    makes up: the main disk, virtio, has none to give."""
    size = config.HEALTH_DISK_BYTES
    return [
        "-blockdev", f"driver=null-co,node-name=sata,size={size},read-zeroes=on",
        "-device", f"ide-hd,drive=sata,bus=ide.0,model={config.SATA_MODEL},serial=okapi-vm-sata,rotation_rate=7200",
        "-blockdev", f"driver=null-co,node-name=nvme,size={size},read-zeroes=on",
        "-device", f"nvme,drive=nvme,id={NVME_DEVICE},serial=okapi-vm-nvme",
    ]


def free_port() -> int:
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


def check_kvm() -> None:
    if not os.access("/dev/kvm", os.R_OK | os.W_OK):
        raise MachineError("/dev/kvm cannot be opened: is this account in the kvm group?")


class Qmp:
    """QEMU's machine protocol, one command at a time on its Unix socket."""

    def __init__(self, path: Path) -> None:
        self._socket = socket.socket(socket.AF_UNIX)
        self._socket.settimeout(QMP_TIMEOUT_SECONDS)
        self._socket.connect(str(path))
        self._lines = self._socket.makefile("r", encoding="utf-8")
        self._read()
        self.execute("qmp_capabilities")

    def _read(self) -> dict:
        line = self._lines.readline()
        if not line:
            raise MachineError("QEMU closed its QMP socket")
        return json.loads(line)

    def execute(self, command: str, **arguments: object) -> object:
        message: dict[str, object] = {"execute": command}
        if arguments:
            message["arguments"] = arguments
        self._socket.sendall(json.dumps(message).encode() + b"\n")
        while True:
            answer = self._read()
            if "return" in answer:
                return answer["return"]
            if "error" in answer:
                raise MachineError(f"QMP {command}: {answer['error'].get('desc')}")

    def close(self) -> None:
        self._lines.close()
        self._socket.close()


@dataclass(frozen=True)
class Machine:
    """A slot's machine, known by the files of its directory. The SSH port is
    the slot's own, fixed: two machines starting together never race for one."""

    home: config.Home
    slot: int

    @property
    def name(self) -> str:
        return f"{MACHINE_NAME}-{self.slot}"

    @property
    def directory(self) -> Path:
        return self.home.slot(self.slot) / "machine"

    @property
    def overlay(self) -> Path:
        return self.directory / "overlay.qcow2"

    @property
    def qmp_socket(self) -> Path:
        return self.directory / "qmp.sock"

    @property
    def pid_file(self) -> Path:
        return self.directory / "qemu.pid"

    @property
    def serial_log(self) -> Path:
        return self.directory / "serial.log"

    @property
    def ssh_port(self) -> int:
        return config.SSH_PORT_BASE + self.slot

    @property
    def base(self) -> Path:
        return self.home.base

    @property
    def prepare_command(self) -> str:
        return f"okapi-vm prepare --system {self.home.system.name}"

    def boot_command(self) -> list[str]:
        """QEMU's command line, for the files it leaves in the machine's directory."""
        firmware_variables = self.directory / "firmware-variables.fd"
        fresh_firmware_variables(firmware_variables)
        return [*qemu_command(self.name, self.overlay, firmware_variables, self.ssh_port, self.serial_log,
                              self.qmp_socket), *health_drives()]

    def pid(self) -> int | None:
        """QEMU's process, only if it is still this machine's: after a crash or
        a reboot of the host, the pid file may name someone else's process."""
        try:
            pid = int(self.pid_file.read_text(encoding="utf-8"))
            arguments = Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")
        except FileNotFoundError:
            return None
        if b"-pidfile" not in arguments or str(self.pid_file).encode() not in arguments:
            return None
        return pid

    def start(self) -> None:
        """Boots a throwaway overlay over the base image; nothing it writes reaches the base."""
        check_kvm()
        if not self.base.exists():
            raise MachineError(f"{self.base} is missing: run `{self.prepare_command}` first")
        if self.pid() is not None:
            raise MachineError(f"slot {self.slot} already runs a machine: stop it first")
        self.remove_files()
        self.directory.mkdir(parents=True)
        subprocess.run(
            ["qemu-img", "create", "-q", "-f", "qcow2", "-F", "qcow2", "-b", str(self.base), str(self.overlay)],
            check=True,
        )
        subprocess.run([*self.boot_command(), "-daemonize", "-pidfile", str(self.pid_file)], check=True)

    def qmp(self) -> Qmp:
        return Qmp(self.qmp_socket)

    def _execute(self, command: str, **arguments: object) -> object:
        qmp = self.qmp()
        try:
            return qmp.execute(command, **arguments)
        finally:
            qmp.close()

    def screendump(self, path: Path) -> None:
        self._execute("screendump", filename=str(path), format="png")

    def send_key(self, qcodes: list[str]) -> None:
        """Presses the keys together, then releases them: a keyboard's keys, whatever the guest's layout."""
        self._execute("send-key", keys=[{"type": "qcode", "data": qcode} for qcode in qcodes])

    def _point_at(self, x: int, y: int) -> None:
        """Moves the pointer to a pixel, from the one beside it: GNOME does not
        tell a window it has just maximized under a still pointer where that
        pointer now is, and a click would land where it was before."""
        beside = x - 1 if x else x + 1
        for column in (beside, x):
            self._execute("input-send-event", events=[_absolute("x", column, config.SCREEN_WIDTH),
                                                      _absolute("y", y, config.SCREEN_HEIGHT)])

    def click_at(self, x: int, y: int) -> None:
        """A left click at a pixel of the screen, through the absolute pointer."""
        def button(down: bool) -> dict[str, object]:
            return {"type": "btn", "data": {"down": down, "button": "left"}}

        self._point_at(x, y)
        self._execute("input-send-event", events=[button(True)])
        self._execute("input-send-event", events=[button(False)])

    def scroll_at(self, x: int, y: int, steps: int) -> None:
        """Turns the wheel at a pixel of the screen: `steps` notches down, or up when negative."""
        self._point_at(x, y)
        wheel = "wheel-down" if steps > 0 else "wheel-up"
        for _ in range(abs(steps)):
            for down in (True, False):
                self._execute("input-send-event", events=[{"type": "btn", "data": {"down": down, "button": wheel}}])

    def warn_of_nvme(self, warnings: int) -> None:
        """Sets the critical warning of the NVMe disk, its bits as in the disk's own log."""
        self._execute("qom-set", path=f"/machine/peripheral/{NVME_DEVICE}", property="smart_critical_warning",
                      value=warnings)

    def plug_key(self, name: str, size_bytes: int | None = None) -> str:
        """Plugs a USB key in: a new one of `size_bytes`, or the one of that name pulled out before. Its device."""
        image = self.directory / f"{name}.key"
        if size_bytes is not None:
            with image.open("wb") as key:
                key.truncate(size_bytes)
        self._execute("blockdev-add", driver="raw", **{"node-name": name},
                      file={"driver": "file", "filename": str(image)})
        self._execute("device_add", driver="usb-storage", id=name, bus=f"{USB_CONTROLLER}.0", drive=name, serial=name)
        return f"/dev/disk/by-id/usb-QEMU_QEMU_HARDDISK_{name}-0:0"

    def pull_key(self, name: str) -> None:
        """Pulls a key out at once, as a hand does: what the guest had not written to it is lost."""
        self._execute("device_del", id=name)
        deadline = time.monotonic() + UNPLUG_TIMEOUT_SECONDS
        while True:
            try:
                self._execute("blockdev-del", **{"node-name": name})
                return
            except MachineError:
                # In use as long as the device goes.
                if time.monotonic() > deadline:
                    raise
                time.sleep(QUIT_POLL_SECONDS)

    def _ssh_options(self) -> list[str]:
        return [
            "-i", str(self.home.key),
            "-o", "BatchMode=yes",
            "-o", "IdentitiesOnly=yes",
            "-o", "StrictHostKeyChecking=no",
            "-o", "UserKnownHostsFile=/dev/null",
            "-o", "LogLevel=ERROR",
            "-o", f"ConnectTimeout={SSH_CONNECT_TIMEOUT_SECONDS}",
            "-o", f"ServerAliveInterval={SSH_ALIVE_INTERVAL_SECONDS}",
            "-o", f"ServerAliveCountMax={SSH_ALIVE_COUNT}",
            "-o", "ControlMaster=auto",
            "-o", f"ControlPath={self.directory}/ssh-%r",
            "-o", f"ControlPersist={SSH_CONTROL_PERSIST_SECONDS}",
        ]

    def ssh(self, user: str, command: str, *, check: bool = True,
            timeout: float = SSH_COMMAND_TIMEOUT_SECONDS) -> subprocess.CompletedProcess[str]:
        result = subprocess.run(
            ["ssh", *self._ssh_options(), "-p", str(self.ssh_port), f"{user}@127.0.0.1", "--", command],
            capture_output=True,
            text=True,
            # Some Windows programs write in the DOS code page whatever the console's.
            errors="replace",
            timeout=timeout,
            check=False,
        )
        if check and result.returncode != 0:
            raise MachineError(
                f"`{command}` as {user} ended with {result.returncode}: {result.stderr.strip() or result.stdout.strip()}"
            )
        return result

    def copy_to(self, user: str, sources: list[Path], destination: str) -> None:
        subprocess.run(
            ["scp", "-q", *self._ssh_options(), "-P", str(self.ssh_port), *map(str, sources),
             f"{user}@127.0.0.1:{destination}"],
            check=True,
            timeout=SSH_COMMAND_TIMEOUT_SECONDS,
        )

    def copy_from(self, user: str, source: str, destination: Path) -> None:
        subprocess.run(
            ["scp", "-q", "-r", *self._ssh_options(), "-P", str(self.ssh_port), f"{user}@127.0.0.1:{source}",
             str(destination)],
            capture_output=True,
            text=True,
            check=True,
            timeout=SSH_COMMAND_TIMEOUT_SECONDS,
        )

    def wait_for_ssh(self, timeout: float, user: str = "root") -> None:
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if self.pid() is None:
                raise MachineError(f"QEMU stopped while booting; see {self.serial_log}")
            if self.ssh(user, "exit 0", check=False).returncode == 0:
                return
            time.sleep(SSH_POLL_SECONDS)
        raise MachineError(f"no SSH after {timeout:.0f} s; see {self.serial_log}")

    def destroy(self) -> None:
        """Stops QEMU at once and removes the overlay: the next start is from the base again."""
        pid = self.pid()
        if pid is not None:
            try:
                qmp = self.qmp()
                qmp.execute("quit")
                qmp.close()
            except (OSError, MachineError):
                with contextlib.suppress(ProcessLookupError):
                    os.kill(pid, signal.SIGTERM)
            deadline = time.monotonic() + QUIT_TIMEOUT_SECONDS
            while self.pid() is not None:
                if time.monotonic() > deadline:
                    raise MachineError(f"QEMU {pid} does not stop")
                time.sleep(QUIT_POLL_SECONDS)
        self.remove_files()

    def remove_files(self) -> None:
        if not self.directory.exists():
            return
        # The SSH masters remove their own sockets as QEMU goes.
        for entry in self.directory.iterdir():
            entry.unlink(missing_ok=True)
        self.directory.rmdir()
