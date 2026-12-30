use std::os::unix::fs::symlink;

use super::super::kernels::Kept;
use super::*;
use crate::dpkg::database::status_text;

const RUNNING: &str = "7.0.0-48-generic";
const NONE: [&str; 0] = [];

/// A root of its own: three kernels, a package the user asked for with what
/// it needs, and one nothing needs any more.
struct Machine {
    root: tempfile::TempDir,
    packages: Vec<String>,
}

impl Machine {
    fn new() -> Self {
        let mut machine = Self {
            root: tempfile::tempdir().unwrap(),
            packages: Vec::new(),
        };
        machine
            .write(RUNNING_KERNEL, &format!("{RUNNING}\n"))
            .write("/var/lib/dpkg/updates/tmp.i", "")
            .write(dpkg::PROC_LOCKS, "")
            .write("/etc/apt/apt.conf.d/50other", "Other \"value\";\n")
            .install("asked|Depends: library", &["/usr/bin/asked"], false)
            .install("library", &["/usr/lib/library.so"], true)
            .install("orphan|Installed-Size: 4", &["/usr/lib/orphan.so"], true);
        for version in ["7.0.0-42-generic", "7.0.0-44-generic", RUNNING] {
            machine
                .install(
                    &format!("linux-image-{version}"),
                    &[&format!("/boot/vmlinuz-{version}")],
                    true,
                )
                .write(&format!("/boot/vmlinuz-{version}"), "image")
                .write(&format!("/boot/initrd.img-{version}"), "initrd");
        }
        machine
    }

    fn path(&self, path: &str) -> PathBuf {
        self.places().under(path)
    }

    fn write(&mut self, path: &str, content: &str) -> &mut Self {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
        self
    }

    fn remove(&mut self, path: &str) -> &mut Self {
        fs::remove_file(self.path(path)).unwrap();
        self
    }

    /// Installs `package` (as `status_text` takes it) and its `files`,
    /// `brought` as a dependency or not.
    fn install(&mut self, package: &str, files: &[&str], brought: bool) -> &mut Self {
        self.packages.push(package.to_owned());
        let name = package.split('|').next().unwrap();
        let packages: Vec<&str> = self.packages.iter().map(String::as_str).collect();
        let status = status_text(&packages);
        let brought_ones = fs::read_to_string(self.path(database::EXTENDED_STATES))
            .unwrap_or_default()
            + &format!(
                "Package: {name}\nArchitecture: amd64\nAuto-Installed: {}\n\n",
                u8::from(brought)
            );
        self.write("/var/lib/dpkg/status", &status)
            .write(database::EXTENDED_STATES, &brought_ones)
            .write(
                &format!("/var/lib/dpkg/info/{name}.list"),
                &files.join("\n"),
            )
    }

    /// Puts at `path` a link to itself: neither there nor absent.
    fn make_unreadable(&mut self, path: &str) -> &mut Self {
        let path = self.path(path);
        if path.exists() {
            fs::remove_file(&path).unwrap();
        }
        symlink(&path, &path).unwrap();
        self
    }

    fn places(&self) -> DebPlaces {
        let root = self.root.path();
        DebPlaces {
            dpkg: root.join("var/lib/dpkg"),
            extended_states: root.join("var/lib/apt/extended_states"),
            root: root.to_owned(),
        }
    }

    fn read(&self) -> Result<Debs, DebUnread> {
        read(&self.places())
    }

    fn orphans(&self) -> Vec<String> {
        self.read()
            .unwrap()
            .orphans
            .into_iter()
            .map(|orphan| orphan.id.name)
            .collect()
    }
}

#[test]
fn the_orphans_and_the_old_kernels_are_told_together() {
    let debs = Machine::new().read().unwrap();
    assert_eq!(
        debs.orphans,
        [OrphanPackage {
            id: DebId {
                name: "orphan".to_owned(),
                architecture: "amd64".to_owned(),
                version: String::new(),
            },
            bytes: Some(4 * 1024),
            summary: String::new(),
        }]
    );
    let offered: Vec<&str> = debs
        .kernels
        .offered
        .iter()
        .map(|kernel| kernel.shown.as_str())
        .collect();
    assert_eq!(offered, ["7.0.0-42"]);
    assert_eq!(debs.kernels.kept[0].reason, Kept::Running);
    assert_eq!(debs.boot, None, "on the file system of the root");
}

type Breakage = fn(&mut Machine);

#[test]
fn a_source_not_read_whole_offers_nothing() {
    let breakages: [(&str, Breakage); 6] = [
        ("status", |machine| {
            machine.make_unreadable("/var/lib/dpkg/status");
        }),
        ("a paragraph", |machine| {
            let status = fs::read_to_string(machine.path("/var/lib/dpkg/status")).unwrap();
            machine.write(
                "/var/lib/dpkg/status",
                &format!("{status}\nStatus: install ok installed\n"),
            );
        }),
        ("a list", |machine| {
            machine.make_unreadable("/var/lib/dpkg/info/asked.list");
        }),
        ("extended states", |machine| {
            machine.make_unreadable(database::EXTENDED_STATES);
        }),
        ("a file of apt", |machine| {
            machine.make_unreadable("/etc/apt/apt.conf.d/50other");
        }),
        ("a pattern", |machine| {
            machine.write("/etc/apt/apt.conf", "APT::NeverAutoRemove:: \"a(\";");
        }),
    ];
    for (source, broken) in breakages {
        let mut machine = Machine::new();
        broken(&mut machine);
        assert!(
            matches!(machine.read(), Err(DebUnread::Failed(_))),
            "{source}"
        );
    }

    let mut machine = Machine::new();
    machine.make_unreadable(RUNNING_KERNEL);
    let debs = machine.read().unwrap();
    assert!(debs.orphans.is_empty() && debs.kernels.offered.is_empty());
}

#[test]
fn without_apt_s_states_every_package_was_asked_for() {
    let mut machine = Machine::new();
    machine.remove(database::EXTENDED_STATES);
    assert_eq!(machine.orphans(), NONE);
}

#[test]
fn a_dpkg_at_work_is_told_from_one_cut_short() {
    let mut machine = Machine::new();
    machine
        .write("/var/lib/dpkg/updates/0001", "")
        .write("/var/lib/dpkg/lock", "");
    assert_eq!(machine.read(), Err(DebUnread::Interrupted));
    let inode = fs::metadata(machine.path("/var/lib/dpkg/lock"))
        .unwrap()
        .ino();
    machine.write(
        dpkg::PROC_LOCKS,
        &format!("1: POSIX  ADVISORY  WRITE 4242 00:2a:{inode} 0 EOF\n"),
    );
    assert_eq!(machine.read(), Err(DebUnread::Busy));
    machine.remove(dpkg::PROC_LOCKS);
    assert!(matches!(machine.read(), Err(DebUnread::Failed(_))));

    let none = DebPlaces {
        dpkg: machine.path("/none"),
        ..machine.places()
    };
    assert_eq!(read(&none), Err(DebUnread::Absent));
}

#[test]
fn a_package_of_the_menu_or_of_apt_s_patterns_stays() {
    let mut machine = Machine::new();
    machine
        .install("app", &["/usr/share/applications/app.desktop"], true)
        .install("server-16", &["/usr/lib/server"], true)
        .write(
            "/etc/apt/apt.conf.d/02server",
            "APT::NeverAutoRemove { \"^server.*-16\"; };",
        );
    assert_eq!(machine.orphans(), ["orphan"]);
}

#[test]
fn a_package_of_a_kernel_there_or_asked_for_half_way_stays() {
    // Neither has a file that serves the start.
    let headers = format!("linux-headers-{RUNNING}");
    let mut machine = Machine::new();
    machine
        .install(&headers, &["/usr/src/headers/Makefile"], true)
        .install("wanted", &["/usr/lib/wanted.so"], true)
        .install(
            "half|Status: install ok half-configured|Depends: wanted",
            &["/usr/bin/half"],
            true,
        );
    assert_eq!(machine.orphans(), ["orphan"]);
}

#[test]
fn the_firmware_a_kept_kernel_loads_stays_though_nothing_asks_for_it() {
    // `apt autoremove` takes it, though the module of the kernel running
    // still loads it.
    for folder in ["/lib/firmware", "/usr/lib/firmware"] {
        let mut machine = Machine::new();
        machine.install(
            "nvidia-firmware-595-595.112.07",
            &[
                "/.",
                folder,
                &format!("{folder}/nvidia/595.112.07/gsp_ga10x.bin"),
            ],
            true,
        );
        assert_eq!(machine.orphans(), ["orphan"], "{folder}");
    }
}

#[test]
fn what_builds_the_initrd_or_a_module_or_starts_the_kernels_stays() {
    for file in [
        "/usr/share/initramfs-tools/hooks/cryptroot",
        "/usr/lib/dracut/modules.d/90crypt/module-setup.sh",
        "/usr/lib/grub/x86_64-efi-signed/grubx64.efi.signed",
        "/usr/lib/shim/shimx64.efi.signed",
        "/usr/src/v4l2loopback-0.15/dkms.conf",
        "/boot/memtest86+x64.efi",
        "/lib/modules/7.0.0-42-generic/updates/module.ko",
    ] {
        let mut machine = Machine::new();
        machine.install("starts", &[file], true);
        assert_eq!(machine.orphans(), ["orphan"], "{file}");
    }
    for file in [
        "/usr/src/linux-headers-7.0.0-30/scripts/dkms.conf",
        "/lib/modules/7.0.0-30-generic/build",
        "/usr/share/doc/lib/firmware/README",
        "/lib/firmware",
    ] {
        let mut machine = Machine::new();
        machine.install("spare", &[file], true);
        assert_eq!(machine.orphans(), ["orphan", "spare"], "{file}");
    }
}

#[test]
fn a_boot_of_its_own_tells_its_space() {
    // `/proc` is never on the file system of the root.
    let space = own_space(Path::new("/proc"), Path::new("/"));
    assert!(space.is_some());
    assert_eq!(own_space(Path::new("/none"), Path::new("/")), None);
}
