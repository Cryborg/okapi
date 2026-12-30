"""The Windows 11 machine: its unattended installation, once, and its throwaway starts."""

from __future__ import annotations

import shutil
import string
import subprocess
import time
from dataclasses import dataclass
from pathlib import Path
from xml.sax.saxutils import escape

from . import config
from .machine import Machine, MachineError, Qmp, check_kvm, free_port, fresh_firmware_variables
from .prepare import public_key, run_to_poweroff

MACHINE_NAME = "okapi-vm-windows"
# « Press any key to boot from CD » lasts five seconds, some time after the firmware.
BOOT_KEY_SECONDS = 15
BOOT_KEY_INTERVAL_SECONDS = 1
# A French Windows writes in its old DOS code page otherwise.
UTF8_OUTPUT = "[Console]::OutputEncoding = [Text.Encoding]::UTF8"


def qemu_command(name: str, disk: Path, directory: Path, ssh_port: int, serial_log: Path,
                 qmp_socket: Path) -> list[str]:
    """What Windows 11 demands (Secure Boot, TPM 2.0), and only devices it has
    drivers for: no virtio. Fills `directory` with the firmware's variables and starts the TPM there."""
    firmware_variables = directory / "firmware-variables.fd"
    fresh_firmware_variables(firmware_variables, config.SECURE_FIRMWARE_VARIABLES)
    return [
        "qemu-system-x86_64",
        "-name", name,
        "-machine", "q35,accel=kvm,smm=on",
        "-global", "driver=cfi.pflash01,property=secure,value=on",
        "-cpu", "host",
        "-smp", str(config.PROCESSORS),
        "-m", str(config.WINDOWS_MEMORY_MEGABYTES),
        # Windows takes the hardware clock for local time.
        "-rtc", "base=localtime",
        "-drive", f"if=pflash,format=raw,readonly=on,file={config.SECURE_FIRMWARE_CODE}",
        "-drive", f"if=pflash,format=raw,file={firmware_variables}",
        "-chardev", f"socket,id=tpm,path={start_tpm(directory)}",
        "-tpmdev", "emulator,id=tpm0,chardev=tpm",
        "-device", "tpm-crb,tpmdev=tpm0",
        "-drive", f"file={disk},if=none,id=disk,format=qcow2,discard=unmap",
        "-device", "ide-hd,drive=disk,bus=ide.0,bootindex=0",
        "-nic", f"user,model=e1000e,hostfwd=tcp:127.0.0.1:{ssh_port}-:22",
        "-device", f"VGA,xres={config.SCREEN_WIDTH},yres={config.SCREEN_HEIGHT}",
        "-device", "qemu-xhci",
        # An absolute pointer: QMP then clicks at a place of the screen.
        "-device", "usb-tablet",
        "-display", "none",
        "-serial", f"file:{serial_log}",
        "-qmp", f"unix:{qmp_socket},server=on,wait=off",
    ]


def start_tpm(directory: Path) -> Path:
    """Starts a new TPM, which ends with the QEMU that connects to its socket, returned."""
    control = directory / "tpm.sock"
    subprocess.run(
        ["swtpm", "socket", "--tpm2", "--tpmstate", f"dir={directory}", "--ctrl", f"type=unixio,path={control}",
         "--log", f"file={directory / 'tpm.log'}", "--terminate", "--daemon"],
        check=True,
    )
    return control


def installation_drives(iso: Path, seed: Path) -> list[str]:
    """Windows' DVD, and the answers on a USB stick, where Windows Setup looks for them."""
    return [
        "-drive", f"file={iso},if=none,id=iso,media=cdrom,readonly=on",
        "-device", "ide-cd,drive=iso,bus=ide.1,bootindex=1",
        "-blockdev", f"driver=vvfat,node-name=seed,dir={seed},label=OKAPI-VM,read-only=on",
        "-device", "usb-storage,drive=seed,removable=on",
    ]


def write_seed(home: config.Home, seed: Path) -> None:
    accounts = config.read_accounts()
    answers = string.Template((config.WINDOWS_GUEST / "autounattend.xml").read_text(encoding="utf-8"))
    values = {
        "ADMIN_USER": accounts.admin.name,
        "ADMIN_PASSWORD": accounts.admin.password,
        "OTHER_USER": accounts.other.name,
        "OTHER_PASSWORD": accounts.other.password,
        "MARKER": config.PROVISIONED_MARKER,
    }
    seed.mkdir()
    (seed / "autounattend.xml").write_text(
        answers.substitute({name: escape(value) for name, value in values.items()}), encoding="utf-8"
    )
    shutil.copyfile(config.WINDOWS_GUEST / "provision.ps1", seed / "provision.ps1")
    (seed / "authorized_keys").write_text(public_key(home) + "\n", encoding="utf-8")


def press_boot_key(qmp_socket: Path) -> None:
    """Answers « Press any key to boot from CD », which nothing announces."""
    deadline = time.monotonic() + BOOT_KEY_SECONDS
    while not qmp_socket.exists():
        if time.monotonic() > deadline:
            raise MachineError("QEMU did not open its QMP socket")
        time.sleep(BOOT_KEY_INTERVAL_SECONDS)
    qmp = Qmp(qmp_socket)
    try:
        while time.monotonic() < deadline:
            qmp.execute("send-key", keys=[{"type": "qcode", "data": "spc"}])
            time.sleep(BOOT_KEY_INTERVAL_SECONDS)
    finally:
        qmp.close()


def prepare(home: config.Home, iso: Path, *, force: bool) -> None:
    """Installs Windows from Microsoft's ISO into the base image, without anyone at the keyboard."""
    check_kvm()
    if not iso.is_file():
        raise MachineError(f"{iso} is missing")
    base = home.windows_base
    if base.exists() and not force:
        print(f"{base} is already there; `windows prepare --force` builds it again.")
        return
    base.parent.mkdir(parents=True, exist_ok=True)
    partial = base.with_name(base.name + ".partial")
    subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", str(partial), config.WINDOWS_DISK_SIZE], check=True)
    serial_log = home.root / "prepare-windows-serial.log"
    # Thrown away whatever happens: its answers hold the test passwords.
    work = home.root / "prepare-windows"
    shutil.rmtree(work, ignore_errors=True)
    work.mkdir()
    try:
        write_seed(home, work / "seed")
        qmp_socket = work / "qmp.sock"
        command = [*qemu_command(MACHINE_NAME, partial, work, free_port(), serial_log, qmp_socket),
                   *installation_drives(iso.resolve(), work / "seed")]
        run_to_poweroff(command, serial_log, at_start=lambda: press_boot_key(qmp_socket))
    finally:
        shutil.rmtree(work)
    partial.rename(base)
    base.chmod(0o444)
    print(f"{base} is ready.")


@dataclass(frozen=True)
class WindowsMachine(Machine):
    """The one Windows machine, in a slot of its own beside Ubuntu's."""

    slot: int = config.WINDOWS_SLOT

    @property
    def base(self) -> Path:
        return self.home.windows_base

    @property
    def prepare_command(self) -> str:
        return "okapi-vm windows prepare --iso <file>"

    def boot_command(self) -> list[str]:
        return qemu_command(MACHINE_NAME, self.overlay, self.directory, self.ssh_port, self.serial_log,
                            self.qmp_socket)

    def wait_until_ready(self) -> None:
        self.wait_for_ssh(config.WINDOWS_BOOT_TIMEOUT_SECONDS, config.read_accounts().admin.name)

    def powershell(self, command: str) -> subprocess.CompletedProcess[str]:
        """Runs `command` as the administrator, with its full rights: UAC does not filter an SSH session."""
        return self.ssh(config.read_accounts().admin.name, f"{UTF8_OUTPUT}; {command}", check=False)
