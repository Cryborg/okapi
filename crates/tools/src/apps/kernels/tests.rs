use super::*;
use crate::dpkg::database::{parse_status, status_text};

/// A sandbox's `/boot`, and the packages dpkg says installed.
struct Machine {
    boot: tempfile::TempDir,
    packages: Vec<String>,
}

impl Machine {
    /// With these kernels whole, each of an image, modules and headers.
    fn with(versions: &[&str]) -> Self {
        let mut machine = Self {
            boot: tempfile::tempdir().unwrap(),
            packages: Vec::new(),
        };
        for version in versions {
            machine
                .package(&format!(
                    "linux-image-{version}|Depends: linux-modules-{version}|Installed-Size: 2"
                ))
                .companions(version)
                .file(&format!("vmlinuz-{version}"), "image")
                .file(&format!("initrd.img-{version}"), "initrd");
        }
        machine
    }

    fn package(&mut self, package: &str) -> &mut Self {
        self.packages.push(package.to_owned());
        self
    }

    /// All the packages of a kernel but its image.
    fn companions(&mut self, version: &str) -> &mut Self {
        let base = base(version);
        let shared = format!("linux-headers-{base}");
        self.package(&format!("linux-modules-{version}|Installed-Size: 3"))
            .package(&format!("linux-headers-{version}|Depends: {shared}"));
        if base != version && !self.packages.contains(&shared) {
            self.package(&shared);
        }
        self
    }

    fn file(&mut self, name: &str, content: &str) -> &mut Self {
        fs::write(self.boot.path().join(name), content).unwrap();
        self
    }

    fn without(&mut self, name: &str) -> &mut Self {
        fs::remove_file(self.boot.path().join(name)).unwrap();
        self
    }

    /// The image of `version` in the state `state`, nothing of it in `/boot`
    /// but its `vmlinuz`.
    fn half(&mut self, version: &str, state: &str) -> &mut Self {
        self.package(&format!(
            "linux-image-{version}|Status: install ok {state}|Depends: linux-modules-{version}"
        ))
        .companions(version)
        .file(&format!("vmlinuz-{version}"), "image")
    }

    fn kernels(&self, running: Option<&str>) -> Kernels {
        let packages: Vec<&str> = self.packages.iter().map(String::as_str).collect();
        kernels(
            &parse_status(&status_text(&packages)),
            running,
            self.boot.path(),
        )
    }
}

const NONE: [&str; 0] = [];

fn offered(kernels: &Kernels) -> Vec<&str> {
    kernels
        .offered
        .iter()
        .map(|kernel| kernel.shown.as_str())
        .collect()
}

fn kept(kernels: &Kernels) -> Vec<(&str, Kept)> {
    kernels
        .kept
        .iter()
        .map(|kernel| (kernel.shown.as_str(), kernel.reason.clone()))
        .collect()
}

fn names(packages: &[DebId]) -> Vec<&str> {
    packages
        .iter()
        .map(|package| package.name.as_str())
        .collect()
}

#[test]
fn the_running_and_the_newest_stay_and_one_more_complete() {
    let machine = Machine::with(&[
        "7.0.0-9-generic",
        "7.0.0-10-generic",
        "7.0.0-44-generic",
        "7.0.0-48-generic",
    ]);
    let newest_running = machine.kernels(Some("7.0.0-48-generic"));
    assert_eq!(
        kept(&newest_running),
        [("7.0.0-48", Kept::Running), ("7.0.0-44", Kept::Fallback)]
    );
    // The oldest first, by number.
    assert_eq!(offered(&newest_running), ["7.0.0-9", "7.0.0-10"]);
    let oldest = &newest_running.offered[0];
    assert_eq!(oldest.version, "7.0.0-9-generic");
    assert_eq!(
        names(&oldest.packages),
        [
            "linux-image-7.0.0-9-generic",
            "linux-modules-7.0.0-9-generic",
            "linux-headers-7.0.0-9-generic",
            "linux-headers-7.0.0-9",
        ]
    );
    assert_eq!(oldest.bytes, 5 * 1024 + "initrd".len() as u64);

    let restart_awaited = machine.kernels(Some("7.0.0-44-generic"));
    assert_eq!(
        kept(&restart_awaited),
        [("7.0.0-48", Kept::Newest), ("7.0.0-44", Kept::Running)]
    );
    assert_eq!(offered(&restart_awaited), ["7.0.0-9", "7.0.0-10"]);
}

type Breakage = fn(&mut Machine);

#[test]
fn a_kernel_that_cannot_start_is_no_fallback() {
    let versions = [
        "7.0.0-38-generic",
        "7.0.0-42-generic",
        "7.0.0-44-generic",
        "7.0.0-48-generic",
    ];
    // Without its image, nothing says it is the kernel its name tells.
    let breakages: [(Breakage, &[&str]); 3] = [
        (
            |machine| {
                machine.without("initrd.img-7.0.0-44-generic");
            },
            &["7.0.0-38", "7.0.0-44"],
        ),
        (
            |machine| {
                machine.file("initrd.img-7.0.0-44-generic", "");
            },
            &["7.0.0-38", "7.0.0-44"],
        ),
        (
            |machine| {
                machine.without("vmlinuz-7.0.0-44-generic");
            },
            &["7.0.0-38"],
        ),
    ];
    for (broken, old) in breakages {
        let mut machine = Machine::with(&versions);
        broken(&mut machine);
        let kernels = machine.kernels(Some("7.0.0-48-generic"));
        assert_eq!(
            kept(&kernels),
            [("7.0.0-48", Kept::Running), ("7.0.0-42", Kept::Fallback)]
        );
        assert_eq!(offered(&kernels), old);
    }
}

#[test]
fn a_newest_kernel_that_cannot_start_leaves_two_that_can() {
    let mut machine = Machine::with(&[
        "7.0.0-38-generic",
        "7.0.0-42-generic",
        "7.0.0-44-generic",
        "7.0.0-48-generic",
    ]);
    machine.without("initrd.img-7.0.0-48-generic");
    let kernels = machine.kernels(Some("7.0.0-44-generic"));
    assert_eq!(
        kept(&kernels),
        [
            ("7.0.0-48", Kept::Newest),
            ("7.0.0-44", Kept::Running),
            ("7.0.0-42", Kept::Fallback)
        ]
    );
    assert_eq!(offered(&kernels), ["7.0.0-38"]);
}

#[test]
fn a_kernel_removed_counts_for_nothing_whatever_it_left() {
    // Its settings stay for dpkg (`rc`), its files may in `/boot`.
    let mut machine = Machine::with(&["7.0.0-42-generic", "7.0.0-48-generic"]);
    machine
        .package("linux-image-7.0.0-44-generic|Status: deinstall ok config-files")
        .file("vmlinuz-7.0.0-44-generic", "image")
        .file("initrd.img-7.0.0-44-generic", "initrd");
    let kernels = machine.kernels(Some("7.0.0-48-generic"));
    assert_eq!(
        kept(&kernels),
        [("7.0.0-48", Kept::Running), ("7.0.0-42", Kept::Fallback)]
    );
    assert!(!kernels.versions.contains("7.0.0-44-generic"));
}

#[test]
fn a_kernel_half_installed_is_neither_counted_nor_offered_and_keeps_its_packages() {
    // What a full `/boot` leaves: configured half way, or not unpacked.
    for state in ["half-configured", "unpacked"] {
        let mut machine =
            Machine::with(&["7.0.0-38-generic", "7.0.0-42-generic", "7.0.0-43-generic"]);
        machine.half("7.0.0-56-generic", state);
        let kernels = machine.kernels(Some("7.0.0-43-generic"));
        assert_eq!(
            kept(&kernels),
            [("7.0.0-43", Kept::Running), ("7.0.0-42", Kept::Fallback)],
            "{state}"
        );
        assert_eq!(offered(&kernels), ["7.0.0-38"], "{state}");
        for package in ["linux-modules-7.0.0-56-generic", "linux-headers-7.0.0-56"] {
            assert!(kernels.reserved.contains(package), "{state} {package}");
        }
    }
}

#[test]
fn the_running_kernel_half_installed_keeps_two_others_and_its_packages() {
    let mut machine = Machine::with(&["7.0.0-38-generic", "7.0.0-42-generic", "7.0.0-43-generic"]);
    machine.half("7.0.0-56-generic", "half-configured");
    let kernels = machine.kernels(Some("7.0.0-56-generic"));
    assert_eq!(
        kept(&kernels),
        [("7.0.0-43", Kept::Newest), ("7.0.0-42", Kept::Fallback)]
    );
    assert_eq!(offered(&kernels), ["7.0.0-38"]);
    assert!(kernels.reserved.contains("linux-modules-7.0.0-56-generic"));
}

#[test]
fn one_kernel_that_can_start_offers_none() {
    let mut machine = Machine::with(&["7.0.0-42-generic", "7.0.0-44-generic", "7.0.0-48-generic"]);
    machine
        .without("initrd.img-7.0.0-42-generic")
        .without("initrd.img-7.0.0-44-generic");
    assert_eq!(offered(&machine.kernels(Some("7.0.0-48-generic"))), NONE);
}

#[test]
fn a_running_kernel_dpkg_does_not_know_keeps_two_complete_and_its_own_packages() {
    let mut machine = Machine::with(&["7.0.0-42-generic", "7.0.0-44-generic", "7.0.0-48-generic"]);
    machine.companions("7.0.0-50-generic");
    let kernels = machine.kernels(Some("7.0.0-50-generic"));
    assert_eq!(
        kept(&kernels),
        [("7.0.0-48", Kept::Newest), ("7.0.0-44", Kept::Fallback)]
    );
    assert_eq!(offered(&kernels), ["7.0.0-42"]);
    for package in [
        "linux-modules-7.0.0-50-generic",
        "linux-headers-7.0.0-50-generic",
        "linux-headers-7.0.0-50",
    ] {
        assert!(kernels.reserved.contains(package), "{package}");
    }
}

#[test]
fn without_the_running_version_none_is_offered() {
    let machine = Machine::with(&["7.0.0-42-generic", "7.0.0-44-generic", "7.0.0-48-generic"]);
    assert_eq!(offered(&machine.kernels(None)), NONE);
}

#[test]
fn two_flavours_keep_their_common_packages_and_show_their_whole_name() {
    let machine = Machine::with(&[
        "7.0.0-42-generic",
        "7.0.0-42-lowlatency",
        "7.0.0-44-generic",
        "7.0.0-48-generic",
    ]);
    let kernels = machine.kernels(Some("7.0.0-48-generic"));
    assert_eq!(
        offered(&kernels),
        ["7.0.0-42-generic", "7.0.0-42-lowlatency"]
    );
    for kernel in &kernels.offered {
        assert!(!names(&kernel.packages).contains(&"linux-headers-7.0.0-42"));
    }
    assert!(kernels.reserved.contains("linux-headers-7.0.0-42"));

    // The one running shares its base too, known to dpkg or not.
    let alone = Machine::with(&["7.0.0-42-generic", "7.0.0-44-generic", "7.0.0-48-generic"]);
    let kernels = alone.kernels(Some("7.0.0-42-custom"));
    assert_eq!(offered(&kernels), ["7.0.0-42-generic"]);
    assert!(!names(&kernels.offered[0].packages).contains(&"linux-headers-7.0.0-42"));
}

#[test]
fn no_package_of_another_kernel_goes_with_an_old_one() {
    // Kernels the user built (`make bindeb-pkg`): the version of one is the
    // start of another's.
    let machine = Machine::with(&["6.12.0", "6.12.0-rc7", "6.13.0"]);
    let kernels = machine.kernels(Some("6.12.0"));
    assert_eq!(offered(&kernels), ["6.12.0-rc7"]);
    assert_eq!(
        names(&kernels.offered[0].packages),
        [
            "linux-image-6.12.0-rc7",
            "linux-modules-6.12.0-rc7",
            "linux-headers-6.12.0-rc7"
        ]
    );
    // Its packages may be the other's: it stays whole.
    assert_eq!(offered(&machine.kernels(Some("6.12.0-rc7"))), NONE);

    // Whatever the names, and whichever runs or is half installed.
    let versions = [
        "6.12.0",
        "6.12.0-rc7",
        "6.12.0-rc7-custom",
        "6.12.90+deb13.1-amd64",
        "6.12.90+deb13.1-cloud-amd64",
        "7.0.0-42",
        "7.0.0-42-generic",
        "7.0.0-42-lowlatency",
        "7.0.0-48-generic",
    ];
    for running in versions {
        for half in versions {
            let whole: Vec<&str> = versions
                .into_iter()
                .filter(|&version| version != half)
                .collect();
            let mut machine = Machine::with(&whole);
            machine.half(half, "half-configured");
            let kernels = machine.kernels(Some(running));
            let gone: BTreeSet<&str> = kernels
                .offered
                .iter()
                .map(|kernel| kernel.version.as_str())
                .collect();
            assert!(!gone.is_empty(), "{running} running, {half} half");
            assert!(!gone.contains(running) && !gone.contains(half));
            for kernel in &kernels.offered {
                for package in names(&kernel.packages) {
                    for stays in versions.iter().filter(|version| !gone.contains(*version)) {
                        assert!(
                            !package.ends_with(&format!("-{stays}")),
                            "{package} goes with {}, {running} running, {half} half",
                            kernel.version
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn an_image_whose_name_is_not_its_kernel_s_stays() {
    // Debian's image without a signature, and one its builder named: the
    // kernel running is theirs, though their names say another.
    for (package, running) in [
        (
            "linux-image-6.12.107+deb13-amd64-unsigned",
            "6.12.107+deb13-amd64",
        ),
        ("linux-image-6.12-mine", "6.12.0-mine"),
    ] {
        let mut machine = Machine::with(&[
            "6.12.90+deb13-amd64",
            "6.12.100+deb13-amd64",
            "6.12.117+deb13-amd64",
        ]);
        machine
            .package(package)
            .file(&format!("vmlinuz-{running}"), "image")
            .file(&format!("initrd.img-{running}"), "initrd");
        let kernels = machine.kernels(Some(running));
        assert_eq!(offered(&kernels), ["6.12.90+deb13"], "{package}");
        assert!(kernels.reserved.contains(package), "{package}");
    }
}

#[test]
fn a_kernel_asked_for_by_name_or_held_stays() {
    let versions = [
        "7.0.0-38-generic",
        "7.0.0-42-generic",
        "7.0.0-44-generic",
        "7.0.0-48-generic",
    ];
    for field in ["Depends", "Pre-Depends", "Recommends"] {
        let mut machine = Machine::with(&versions);
        machine.package(&format!(
            "linux-image-oem|{field}: linux-modules-7.0.0-38-generic"
        ));
        let kernels = machine.kernels(Some("7.0.0-48-generic"));
        assert_eq!(
            kept(&kernels),
            [
                ("7.0.0-48", Kept::Running),
                ("7.0.0-38", Kept::NeededBy("linux-image-oem".to_owned())),
            ],
            "{field}"
        );
        // Two that can start are kept already.
        assert_eq!(offered(&kernels), ["7.0.0-42", "7.0.0-44"], "{field}");
    }

    let mut machine = Machine::with(&versions);
    machine.package("linux-tools-7.0.0-38-generic|Status: hold ok installed");
    assert_eq!(
        kept(&machine.kernels(Some("7.0.0-48-generic"))).last(),
        Some(&("7.0.0-38", Kept::Held))
    );
}

#[test]
fn a_name_every_kernel_provides_keeps_none() {
    let mut machine = Machine::with(&["7.0.0-44-generic", "7.0.0-48-generic"]);
    machine
        .file("vmlinuz-7.0.0-42-generic", "image")
        .package("dkms|Recommends: linux-headers")
        .package("linux-image-7.0.0-42-generic|Provides: linux-image")
        .package("linux-headers-7.0.0-42-generic|Provides: linux-headers");
    assert_eq!(
        offered(&machine.kernels(Some("7.0.0-48-generic"))),
        ["7.0.0-42"]
    );
}

#[test]
fn names_of_debian_ubuntu_hwe_and_unsigned_images_are_read() {
    for (name, version) in [
        ("linux-image-7.0.0-48-generic", Some("7.0.0-48-generic")),
        (
            "linux-image-unsigned-7.0.0-48-generic",
            Some("7.0.0-48-generic"),
        ),
        (
            "linux-image-6.12.90+deb13.1-amd64",
            Some("6.12.90+deb13.1-amd64"),
        ),
        ("linux-image-6.12.90+deb13.1-amd64-dbg", None),
        ("linux-image-7.0.0-48-generic-dbgsym", None),
        ("linux-image-generic-hwe-26.04", None),
        ("linux-image-amd64", None),
        ("linux-modules-7.0.0-48-generic", None),
    ] {
        assert_eq!(image_version(name), version, "{name}");
    }
    for (version, shared) in [
        ("7.0.0-42-generic", "7.0.0-42"),
        ("6.12.90+deb13.1-cloud-amd64", "6.12.90+deb13.1"),
        ("7.1.0", "7.1.0"),
    ] {
        assert_eq!(base(version), shared, "{version}");
    }
    let ubuntu = "7.0.0-56-generic";
    let debian = "6.12.90+deb13.1-amd64";
    for (name, version) in [
        ("linux-headers-7.0.0-56-generic", ubuntu),
        ("linux-hwe-7.0-headers-7.0.0-56", ubuntu),
        ("linux-modules-nvidia-595-open-7.0.0-56-generic", ubuntu),
        ("linux-headers-6.12.90+deb13.1-common", debian),
        ("linux-kbuild-6.12.90+deb13.1", debian),
    ] {
        assert!(belongs(name, version), "{name} {version}");
    }
    for name in [
        "linux-headers-7.0.0-5",
        "linux-headers-17.0.0-56-generic",
        "linux-7.0.0-56-generic",
        "v4l2-7.0.0-56-generic",
    ] {
        assert!(!belongs(name, ubuntu), "{name}");
    }
}

#[test]
fn the_version_of_a_distribution_is_not_a_kernel_s() {
    for name in [
        "linux-headers-7.0.0-44",
        "linux-hwe-7.0-headers-7.0.0-56",
        "linux-image-6.12.90+deb13.1-amd64",
    ] {
        assert!(bears_version(name), "{name}");
    }
    for name in [
        "linux-generic-hwe-26.04",
        "linux-generic",
        "linux-tools-common",
        "linux-modules-nvidia-595-open-generic-hwe-26.04",
    ] {
        assert!(!bears_version(name), "{name}");
    }
}
