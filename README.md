<p align="center">
  <img src="crates/app/assets/okapi-icon.svg" width="96" alt="Okapi logo">
</p>

<h1 align="center">Okapi</h1>

<p align="center">
  <strong>A native system cleaner and maintenance tool for the Linux desktop, written in Rust.</strong><br>
  No Electron, no cloud, no app running as root.
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/rust-1.99%2B-orange?logo=rust" alt="Rust 1.99 or newer">
  <img src="https://img.shields.io/badge/platform-Linux-informational?logo=linux&logoColor=white" alt="Platform: Linux">
  <a href="https://slint.dev"><img src="https://img.shields.io/badge/made%20with-Slint-2379F4" alt="Made with Slint"></a>
  <img src="https://img.shields.io/badge/status-early%20development-yellow" alt="Status: early development">
</p>

<p align="center">
  <strong>English</strong> · <a href="README.fr.md">Français</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/screenshots/en/home-dark.png">
    <img src="assets/screenshots/en/home.png" width="860" alt="Okapi's home screen: reclaimable space, disks, memory, processor and system widgets">
  </picture>
</p>

> [!WARNING]
> Okapi is in early development (version 0.1.0). It runs on Linux only for now. It is a tool that deletes files, so read what it shows you before you confirm.

## What it does

| | |
|---|---|
| **Cleaner** | Finds what applications leave behind (caches, logs, temporary files, crash reports) for the system, Chromium and Firefox based browsers, dozens of desktop apps and developer tools, games and GPU shader caches. Every group says why it is safe to remove. It can also empty your trashes and the folders you choose, and clean every week by itself if you turn that on. |
| **Dashboard** | A home screen you arrange yourself: reclaimable space, disks, memory, processor, system, updates, largest folders. Widgets move with the mouse or the keyboard. |
| **Disk space** | Shows what takes up space, folder by folder, and opens any of them in your file manager. |
| **Disk history** | Notes the size of your folders once a week, while Okapi is open, and shows which ones fill the disk over the months. It starts only when you ask for it. |
| **Duplicates** | Finds files with identical content (BLAKE3) and moves the copies you pick to the trash. The last copy of a file never leaves. |
| **Large files** | Finds the largest files in your personal folders, with filters by size, type and date, and moves the ones you pick to the trash. |
| **Downloads** | Lists the files and folders left alone in your downloads folder, the oldest first, and moves the ones you pick to the trash. Nothing is picked for you. |
| **Applications** | Lists installed apps (deb, snap, flatpak) with the space each one really takes, uninstalls them, and finds the folders that uninstalled apps left behind. Also removes old kernels, old snap versions, unused flatpak runtimes and packages that are no longer needed. |
| **Updates** | Shows pending apt and snap updates, with security updates flagged, and installs them. |
| **Monitor** | Shows what the processor, the memory and the disks are doing, and which applications use them. |
| **Startup** | Lists the programs started with your session, snaps included, and turns them off or back on without deleting anything. For the services started with the computer, it gives you the command to run. |
| **Disk health** | Shows what each disk reports about its own condition (SMART): wear, errors, hours of use, and whether it is time to back up your data. |
| **Protection** | Shows whether updates are waiting, whether a firewall is on, which programs can be reached from the network and how people sign in to your SSH server. It only reads these settings and never changes them. |
| **Trash** | Lists what your trashes hold, those of your USB keys and other disks included, and puts what you pick back where it was, or in another folder. It never writes over anything. |
| **Activity** | The cleanings, uninstallations and updates Okapi keeps, newest first, with each receipt, and the paths removed when the deletion log is on. The oldest go once the history grows past a size limit. |
| **Command line** | `okapi` scans and cleans from a terminal or a script, with JSON output and meaningful exit codes. |

The interface is available in French and English, in a light and a dark theme, and is designed to be used with the keyboard and a screen reader.

## Screenshots

| Cleaner | Disk space |
|---|---|
| <img src="assets/screenshots/en/cleaner.png" alt="Cleaner results: groups with their size, preselected or left to choose, and an explanation of why each is safe"> | <img src="assets/screenshots/en/disk-usage.png" alt="Disk space: the folders of a directory sorted by size, with a details panel"> |

| Applications | Updates |
|---|---|
| <img src="assets/screenshots/en/applications.png" alt="Applications: installed apps with the space taken by the app and its data, and an uninstall button"> | <img src="assets/screenshots/en/updates.png" alt="Updates: pending apt and snap updates, with security updates flagged"> |

| Disk history | Protection |
|---|---|
| <img src="assets/screenshots/en/storage-history.png" alt="Disk history: a curve of the space used over three months, and the folders that grew or shrank the most"> | <img src="assets/screenshots/en/protection.png" alt="Protection: updates, firewall, programs reachable from the network and SSH server, each with its state"> |

## Safe by design

A cleaner is only useful if you can trust it. These rules are enforced in the code and covered by tests:

- **Identifiers, never paths.** The interface and the CLI never send a path to delete. They send identifiers from the last scan, and only the library that produced that scan can turn them back into files.
- **Checked again at the last moment.** The age of every entry, descendants included, is read again right before it is removed. Something that came back into use since the scan stays.
- **Symbolic links are never followed**, neither by the scan nor by the deletion. Cleaning walks down from a known root through file descriptors, so a folder swapped for a link in the meantime leads nowhere.
- **Your important folders can never be a target.** A deletion root is never your home, your configuration folder or any of their parents. This is checked by file identity, not by comparing names.
- **Nothing risky is ticked for you.** Cleanups that slow the next start (performance caches), maintenance operations, trashes, your own folders and old versions are always left unchecked.
- **Your own files go to the trash.** Duplicates, large files, old downloads and application leftovers are moved to the trash, never deleted, after checking that the file is still the one that was analysed. The cleaner removes for good what you tick there, and the confirmation says so.
- **Rules are data.** A cleaning rule can name folders and patterns, never a command, a program or an argument.
- **Okapi never runs as root.** Cleaning system locations goes through a tiny helper started with `pkexec` under a polkit policy. It accepts a closed list of operations and redoes the analysis itself instead of trusting what it is told. Installing updates and uninstalling apps is delegated to PackageKit, snapd and Flatpak's system helper: Okapi never sees a password.
- **Everything stays on your machine.** No account, no cloud, no telemetry. The binaries embed no HTTP client: Okapi only talks to local services (D-Bus, the snapd and Docker sockets).

On the code side, `unsafe` is denied across the whole workspace and Clippy's pedantic lints are the norm.

## Installing

Okapi is only published at [github.com/Cryborg/okapi](https://github.com/Cryborg/okapi). If you found it anywhere else, it does not come from us.

The package runs on Ubuntu 24.04 and 26.04 (amd64). Download the `.deb` file from the [releases page](https://github.com/Cryborg/okapi/releases), then run this command in the folder where you saved it:

```bash
sudo apt install ./okapi_0.1.0_amd64.deb
```

It brings the interface, the command line, the administrator's helper and the launcher. Okapi does not update itself yet: to get a new version, download its package and install it the same way.

The package also installs a timer for the weekly automatic cleaning, which deletes nothing until you turn it on in Okapi. If you do not want this timer, run `systemctl --user mask okapi-automatic.timer`.

If you built Okapi from source before and ran `install-helper.sh` or `install-desktop-entry.sh`, undo that before installing the package. In the folder of the sources, run `packaging/linux/uninstall-helper.sh`, then delete the launcher and the icon they left in your home, which would hide the package's: `~/.local/share/applications/io.github.cryborg.Okapi.desktop` and `~/.local/share/icons/hicolor/scalable/apps/io.github.cryborg.Okapi.svg`.

### Optional: checking where the package comes from

GitHub builds each package from this repository and records it in a public attestation. To check that GitHub built your file from this repository, use [GitHub's command line](https://cli.github.com), version 2.67 or newer (Ubuntu's own is older), signed in to a GitHub account:

```bash
gh attestation verify okapi_0.1.0_amd64.deb -R Cryborg/okapi
```

## Building from source

### Requirements

- Linux. Okapi is developed and tested on Ubuntu with GNOME under Wayland. Other distributions are untested so far.
- Rust 1.99 or newer.
- A C toolchain, `pkg-config` and the fontconfig development files. On Ubuntu:

```bash
sudo apt install build-essential pkg-config libfontconfig-dev
```

The Applications and Updates screens rely on PackageKit and snapd when they are present. Everything else works without them.

### Build and run

```bash
git clone https://github.com/Cryborg/okapi.git
```

```bash
cd okapi
```

```bash
cargo run --release -p okapi-app
```

### Build the Debian package

The package is built in a container, so it needs [podman](https://podman.io) instead of the tools above, and about 12 GB of memory:

```bash
sudo apt install podman
```

```bash
packaging/linux/build-deb.sh
```

```bash
sudo apt install ./target/deb/okapi_0.1.0_amd64.deb
```

The two scripts below are only for running Okapi without the package.

### Optional: cleaning system locations

Some groups (the APT package cache, crash reports...) belong to the administrator. To unlock them, install the helper and its polkit policy. Run the script as yourself: it builds the helper, then asks `sudo` for two file copies only.

```bash
packaging/linux/install-helper.sh
```

`packaging/linux/uninstall-helper.sh` removes both files.

### Optional: launcher and icon

This adds Okapi to your applications menu, for your user only. The launcher points at the optimized build in `target/release`.

```bash
packaging/linux/install-desktop-entry.sh
```

## Command line

The package installs the `okapi` command. From the sources, build it once, then run `./target/release/okapi` instead of `okapi`:

```bash
cargo build --release -p okapi
```

Scan and show what could be removed, without touching anything:

```bash
okapi
```

Clean the preselected groups (never the cache resets, never what needs the administrator):

```bash
okapi --clean
```

Scan only browsers and apps, as JSON, for a script:

```bash
okapi --json --browsers --apps
```

`okapi --help` lists every option: categories (`--system`, `--browsers`, `--apps`, `--gaming`, `--gpu`, and `--custom` for your own folders), `--exclude`, `--min-age`, `--verbose`, `--quiet`, and the exit codes.

Okapi reads its settings from `~/.config/okapi/settings.json` and keeps its history and logs under `~/.local/state/okapi/`.

## Project layout

A Cargo workspace where the interface and the CLI are thin shells over the libraries:

| Crate | Role |
|---|---|
| `okapi-rules` | Cleaning rules as data: types, variables, validation, translated texts. |
| `okapi-platform` | Operating system traits (paths, elevation, trash...), one module per OS. |
| `okapi-engine` | Scan, safe cleaning, receipts, progress and cancellation. |
| `okapi-store` | Settings, dashboard layout, history, logs, with atomic writes. |
| `okapi-tools` | One module per tool: disk usage, duplicates, large files, downloads, applications, updates, startup, monitoring, disk health, protection. |
| `okapi-helper` | The privileged binary started through `pkexec`, with its closed list of operations. |
| `okapi` | The command line. |
| `okapi-app` | The desktop interface, built with [Slint](https://slint.dev). |

## Roadmap

Ideas being worked on, in no promised order:

- An apt repository, so that Okapi updates along with the rest of the system
- Windows, then macOS

## Contributing

Bug reports and ideas are welcome in the [issues](https://github.com/Cryborg/okapi/issues), in English or in French. If Okapi offered to remove something it should have kept, that is the most valuable report you can make.

Before opening a pull request:

```bash
cargo test --workspace
```

```bash
cargo clippy --workspace --all-targets -- -D warnings
```

```bash
cargo fmt --all --check
```

Code and identifiers are in English. Interface texts are written in French first, then translated to English.

## Credits

Okapi is inspired by [Kudu](https://github.com/adventdevinc/kudu) (MIT), whose cleaning rules it reuses and adapts. See [THIRD_PARTY_NOTICES](THIRD_PARTY_NOTICES) for the details. Okapi is an independent project and is not affiliated with Kudu.

The interface is made with [Slint](https://slint.dev).

## License

[MIT](LICENSE)
