use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use super::*;
use crate::packages::packagekit::error_code;
use crate::packages::snapd::{InUse, Publisher};

/// `PkInfoEnum` values that are neither security nor held back.
const INFO_LOW: u32 = 3;
const INFO_ENHANCEMENT: u32 = 4;
const INFO_NORMAL: u32 = 5;
const INFO_BUGFIX: u32 = 6;
const INFO_IMPORTANT: u32 = 7;
/// `PkErrorEnum::NoCache`: no class of its own.
const NO_CACHE: u32 = 18;

/// Sources that answer what they are given, count the refreshes asked, and
/// say they wait (while listing, or while downloading) when told to.
struct Fake {
    refresh: fn() -> Result<(), PackageKitError>,
    system: fn() -> Result<Vec<Package>, PackageKitError>,
    installed: fn(&[&str]) -> Result<Vec<Package>, PackageKitError>,
    stamp: fn() -> io::Result<Option<SystemTime>>,
    fixes: fn(&[&str]) -> io::Result<Vec<SecurityFix>>,
    snaps: fn() -> Result<Vec<Refresh>, SnapdError>,
    in_use: fn() -> Result<Vec<InUse>, SnapdError>,
    schedule: fn() -> Result<Schedule, SnapdError>,
    reboot: fn() -> io::Result<Option<RebootRequired>>,
    /// The download size of each identifier asked.
    size: fn(&str) -> Option<u64>,
    details_fail: bool,
    /// The identifiers whose details were asked.
    asked_details: Mutex<Vec<String>>,
    waits: bool,
    refresh_waits: bool,
    refreshes: AtomicU32,
}

impl Default for Fake {
    fn default() -> Self {
        Self {
            refresh: || Ok(()),
            system: || Ok(Vec::new()),
            installed: |_| Ok(Vec::new()),
            stamp: || Ok(None),
            fixes: |_| Ok(Vec::new()),
            snaps: || Ok(Vec::new()),
            in_use: || Ok(Vec::new()),
            schedule: || Ok(Schedule::default()),
            reboot: || Ok(None),
            size: |id| u64::try_from(id.len()).ok(),
            details_fail: false,
            asked_details: Mutex::new(Vec::new()),
            waits: false,
            refresh_waits: false,
            refreshes: AtomicU32::new(0),
        }
    }
}

impl Sources for Fake {
    fn refresh_system(&self, waiting: &dyn Fn(bool)) -> Result<(), PackageKitError> {
        self.refreshes.fetch_add(1, Ordering::SeqCst);
        if self.refresh_waits {
            waiting(true);
            waiting(false);
        }
        (self.refresh)()
    }
    fn system(&self, waiting: &dyn Fn(bool)) -> Result<Vec<Package>, PackageKitError> {
        if self.waits {
            waiting(true);
            waiting(false);
        }
        (self.system)()
    }
    fn installed(
        &self,
        names: &[&str],
        waiting: &dyn Fn(bool),
    ) -> Result<Vec<Package>, PackageKitError> {
        if self.waits {
            waiting(true);
            waiting(false);
        }
        (self.installed)(names)
    }
    fn details(
        &self,
        ids: &[String],
        _waiting: &dyn Fn(bool),
    ) -> Result<Vec<Details>, PackageKitError> {
        self.asked_details.lock().unwrap().extend_from_slice(ids);
        if self.details_fail {
            return Err(PackageKitError::Vanished);
        }
        // An identifier whose size is `Some(0)` gets no details at all.
        Ok(ids
            .iter()
            .filter(|id| (self.size)(id) != Some(0))
            .map(|id| Details {
                id: id.clone(),
                download_size: (self.size)(id),
            })
            .collect())
    }
    fn lists_downloaded_at(&self) -> io::Result<Option<SystemTime>> {
        (self.stamp)()
    }
    fn security_fixes(&self, names: &[&str]) -> io::Result<Vec<SecurityFix>> {
        (self.fixes)(names)
    }
    fn snaps(&self) -> Result<Vec<Refresh>, SnapdError> {
        (self.snaps)()
    }
    fn snaps_in_use(&self) -> Result<Vec<InUse>, SnapdError> {
        (self.in_use)()
    }
    fn schedule(&self) -> Result<Schedule, SnapdError> {
        (self.schedule)()
    }
    fn reboot(&self) -> io::Result<Option<RebootRequired>> {
        (self.reboot)()
    }
}

fn package(info: u32, name: &str) -> Package {
    Package {
        info,
        id: format!("{name};2.0-1ubuntu1;amd64;resolute-updates"),
        summary: format!("{name}, said briefly"),
    }
}

/// Six packages, out of order: two of security, one held back, three
/// others of every other kind.
#[expect(clippy::unnecessary_wraps, reason = "the shape of a source")]
fn mixed() -> Result<Vec<Package>, PackageKitError> {
    Ok(vec![
        package(info::BLOCKED, "aardvark"),
        package(INFO_BUGFIX, "zlib1g"),
        package(info::SECURITY, "openssl"),
        package(INFO_LOW, "bash"),
        package(info::SECURITY, "curl"),
        package(INFO_IMPORTANT, "mesa"),
    ])
}

fn quiet(_: bool) {}

fn snap(name: &str, title: Option<&str>, validation: Option<&str>) -> Refresh {
    Refresh {
        name: name.into(),
        title: title.map(Into::into),
        version: format!("{name} 1.0"),
        publisher: Some(Publisher {
            display_name: format!("{name} publisher"),
            validation: validation.map(Into::into),
        }),
        download_size: u64::try_from(name.len()).ok(),
    }
}

#[test]
fn security_comes_first_held_back_last_by_name() {
    // Catches a kind misread or an order lost.
    let fake = Fake {
        system: mixed,
        ..Fake::default()
    };
    let Outcome::Read(updates) = read_system(&fake, false, &quiet).updates else {
        panic!("read");
    };
    let shown: Vec<(&str, Kind)> = updates
        .iter()
        .map(|update| (update.name.as_str(), update.kind))
        .collect();
    assert_eq!(
        shown,
        [
            ("curl", Kind::Security),
            ("openssl", Kind::Security),
            ("bash", Kind::Other),
            ("mesa", Kind::Other),
            ("zlib1g", Kind::Other),
            ("aardvark", Kind::Blocked),
        ]
    );
    assert_eq!(updates[0].version, "2.0-1ubuntu1");
    assert_eq!(updates[0].summary, "curl, said briefly");
    assert_eq!(updates[0].id, "curl;2.0-1ubuntu1;amd64;resolute-updates");
    // A lesser kind is no security; an unknown one is no update at all.
    let fake = Fake {
        system: || {
            Ok(vec![
                package(99, "odd"),
                package(1, "installed"),
                package(2, "available"),
                package(10, "downloading"),
                package(11, "updating"),
                package(INFO_LOW, "low"),
                package(INFO_ENHANCEMENT, "new"),
                package(INFO_NORMAL, "plain"),
            ])
        },
        ..Fake::default()
    };
    let Outcome::Read(updates) = read_system(&fake, false, &quiet).updates else {
        panic!("read");
    };
    let names: Vec<&str> = updates.iter().map(|update| update.name.as_str()).collect();
    assert_eq!(names, ["low", "new", "plain"]);
    assert!(updates.iter().all(|update| update.kind == Kind::Other));
}

/// Updates to 2.0-1ubuntu1 that PackageKit calls ordinary, but `aardvark`
/// (held back), `zlib1g` (of security already) and `late`, whose installed
/// version is not said.
#[expect(clippy::unnecessary_wraps, reason = "the shape of a source")]
fn copied() -> Result<Vec<Package>, PackageKitError> {
    let mut packages: Vec<Package> = ["same", "hidden", "fixed", "ahead", "other-arch", "late"]
        .map(|name| package(INFO_BUGFIX, name))
        .into();
    packages.push(package(info::BLOCKED, "aardvark"));
    packages.push(package(info::SECURITY, "zlib1g"));
    Ok(packages)
}

/// Each at 1.0 but `fixed` (1.5) and `late`, not said.
#[expect(clippy::unnecessary_wraps, reason = "the shape of a source")]
fn copied_installed(names: &[&str]) -> Result<Vec<Package>, PackageKitError> {
    Ok(names
        .iter()
        .filter(|name| **name != "late")
        .map(|name| Package {
            info: info::INSTALLED,
            id: format!(
                "{name};{};amd64;installed",
                if *name == "fixed" { "1.5" } else { "1.0" }
            ),
            summary: String::new(),
        })
        .collect())
}

fn kinds(fake: &Fake) -> Vec<(String, Kind)> {
    let Outcome::Read(updates) = read_system(fake, false, &quiet).updates else {
        panic!("read");
    };
    updates
        .into_iter()
        .map(|update| (update.name, update.kind))
        .collect()
}

#[test]
fn an_update_that_brings_a_fix_is_of_security_whatever_packagekit_says() {
    // Catches Ubuntu's fixes copied to `-updates` not counted, one hidden
    // by a newer version, and one installed already or not yet offered
    // counted.
    let fake = Fake {
        system: copied,
        installed: copied_installed,
        fixes: |names| {
            assert_eq!(names.len(), 6, "neither the held back nor the known one");
            let fix = |name: &str, version: &str, arch: &str| SecurityFix {
                name: name.into(),
                version: version.into(),
                arch: arch.into(),
            };
            Ok(vec![
                fix("same", "2.0-1ubuntu1", "amd64"),
                fix("hidden", "1.5", "amd64"),
                fix("fixed", "1.5", "amd64"),
                fix("ahead", "2.0-1ubuntu2", "amd64"),
                fix("other-arch", "2.0-1ubuntu1", "i386"),
                fix("late", "1.5", "amd64"),
                fix("aardvark", "2.0-1ubuntu1", "amd64"),
            ])
        },
        ..Fake::default()
    };
    let expected = [
        ("hidden", Kind::Security),
        ("same", Kind::Security),
        ("zlib1g", Kind::Security),
        ("ahead", Kind::Other),
        ("fixed", Kind::Other),
        ("late", Kind::Other),
        ("other-arch", Kind::Other),
        ("aardvark", Kind::Blocked),
    ];
    assert_eq!(
        kinds(&fake),
        expected.map(|(name, kind)| (name.to_owned(), kind))
    );
}

#[test]
fn security_lists_unreadable_leave_the_kinds_packagekit_says() {
    let fake = Fake {
        system: copied,
        installed: copied_installed,
        fixes: |_| Err(io::ErrorKind::PermissionDenied.into()),
        ..Fake::default()
    };
    let kinds = kinds(&fake);
    assert_eq!(kinds.len(), 8);
    let security = |(name, kind): &(String, Kind)| (*kind == Kind::Security) == (name == "zlib1g");
    assert!(kinds.iter().all(security), "{kinds:?}");
}

#[test]
fn what_upgrading_everything_would_also_do_is_no_update() {
    // Catches a package apt would install, remove, obsolete or downgrade
    // counted, shown and sent as an update; and one of them taken for the
    // other architecture of an update.
    let fake = Fake {
        system: || {
            Ok(vec![
                package(info::SECURITY, "openssl"),
                package(INFO_NORMAL, "bash"),
                package(info::BLOCKED, "aardvark"),
                package(info::INSTALL, "linux-image-7.1"),
                package(info::REMOVE, "libold1"),
                package(info::OBSOLETE, "python3-gone"),
                Package {
                    info: info::DOWNGRADE,
                    id: "bash;5.1-1;i386;resolute".into(),
                    summary: String::new(),
                },
            ])
        },
        ..Fake::default()
    };
    let Outcome::Read(updates) = read_system(&fake, false, &quiet).updates else {
        panic!("read");
    };
    let names: Vec<&str> = updates.iter().map(|update| update.name.as_str()).collect();
    assert_eq!(names, ["openssl", "bash", "aardvark"]);
}

#[test]
fn the_download_is_the_updates_sizes_summed_when_all_are_known() {
    // Catches a total that counts what is held back, or passes a part for
    // the whole.
    let fake = Fake {
        system: mixed,
        ..Fake::default()
    };
    let reading = read_system(&fake, false, &quiet);
    let asked = fake.asked_details.lock().unwrap().clone();
    assert_eq!(asked.len(), 5, "the held back one never asked");
    assert!(!asked.iter().any(|id| id.starts_with("aardvark;")));
    let expected: u64 = asked.iter().map(|id| id.len() as u64).sum();
    assert_eq!(reading.download_size, Some(expected));

    let fake = Fake {
        system: mixed,
        size: |id| (!id.starts_with("bash;")).then_some(10),
        ..Fake::default()
    };
    assert_eq!(
        read_system(&fake, false, &quiet).download_size,
        None,
        "one unknown"
    );
    let fake = Fake {
        system: mixed,
        size: |id| {
            if id.starts_with("bash;") {
                Some(0)
            } else {
                Some(10)
            }
        },
        ..Fake::default()
    };
    assert_eq!(
        read_system(&fake, false, &quiet).download_size,
        None,
        "one with no details"
    );
    // Nothing to install: nothing asked (the bus refuses an empty list).
    let fake = Fake {
        system: || Ok(vec![package(info::BLOCKED, "aardvark")]),
        ..Fake::default()
    };
    assert_eq!(read_system(&fake, false, &quiet).download_size, Some(0));
    assert!(fake.asked_details.lock().unwrap().is_empty());
    let fake = Fake {
        system: mixed,
        details_fail: true,
        ..Fake::default()
    };
    let reading = read_system(&fake, false, &quiet);
    assert_eq!(reading.download_size, None, "details not read");
    assert!(
        matches!(reading.updates, Outcome::Read(_)),
        "the list still read"
    );
}

#[test]
fn a_wait_for_another_program_is_passed_on() {
    let heard = RefCell::new(Vec::new());
    let fake = Fake {
        waits: true,
        ..Fake::default()
    };
    read_system(&fake, false, &|waiting| heard.borrow_mut().push(waiting));
    assert_eq!(*heard.borrow(), [true, false]);
    // While reading the versions installed too.
    let heard = RefCell::new(Vec::new());
    let fake = Fake {
        system: mixed,
        waits: true,
        ..Fake::default()
    };
    read_system(&fake, false, &|waiting| heard.borrow_mut().push(waiting));
    assert_eq!(*heard.borrow(), [true, false, true, false]);
    // While downloading the lists too: the longest wait.
    let heard = RefCell::new(Vec::new());
    let fake = Fake {
        refresh_waits: true,
        ..Fake::default()
    };
    read_system(&fake, true, &|waiting| heard.borrow_mut().push(waiting));
    assert_eq!(*heard.borrow(), [true, false]);
}

#[test]
fn a_package_whose_identifier_cannot_be_read_makes_the_list_fail() {
    // Catches a list short of a package passing for the whole one.
    let fake = Fake {
        system: || {
            Ok(vec![
                package(info::SECURITY, "openssl"),
                Package {
                    info: info::SECURITY,
                    id: "broken;id".into(),
                    summary: String::new(),
                },
            ])
        },
        ..Fake::default()
    };
    assert_eq!(
        read_system(&fake, false, &quiet).updates,
        Outcome::Failed(Failure::Broken)
    );
}

#[test]
fn a_name_of_two_architectures_says_each() {
    let fake = Fake {
        system: || {
            Ok(vec![
                Package {
                    info: INFO_NORMAL,
                    id: "libc6;2.42-1;i386;resolute-updates".into(),
                    summary: String::new(),
                },
                package(INFO_NORMAL, "bash"),
                package(INFO_NORMAL, "libc6"),
            ])
        },
        ..Fake::default()
    };
    let Outcome::Read(updates) = read_system(&fake, false, &quiet).updates else {
        panic!("read");
    };
    let names: Vec<&str> = updates.iter().map(|update| update.name.as_str()).collect();
    assert_eq!(names, ["bash", "libc6:amd64", "libc6:i386"]);
}

/// Installed: `libc6` for i386 alone, and `bash`, asked once each.
#[expect(clippy::unnecessary_wraps, reason = "the shape of a source")]
fn installed(names: &[&str]) -> Result<Vec<Package>, PackageKitError> {
    assert_eq!(names, ["bash", "libc6"], "each name once");
    Ok(vec![
        Package {
            info: info::INSTALLED,
            id: "libc6;2.41-1;i386;installed:resolute".into(),
            summary: String::new(),
        },
        Package {
            info: info::INSTALLED,
            id: "bash;5.2-1;amd64;installed:resolute".into(),
            summary: String::new(),
        },
    ])
}

#[test]
fn each_update_knows_the_version_it_replaces_by_name_and_architecture() {
    // Catches a version taken by name alone, or from another architecture.
    let fake = Fake {
        system: || {
            Ok(vec![
                Package {
                    info: INFO_NORMAL,
                    id: "libc6;2.42-1;i386;resolute-updates".into(),
                    summary: String::new(),
                },
                package(INFO_NORMAL, "bash"),
                package(INFO_NORMAL, "libc6"),
            ])
        },
        installed,
        ..Fake::default()
    };
    let Outcome::Read(updates) = read_system(&fake, false, &quiet).updates else {
        panic!("read");
    };
    let installed: Vec<(&str, Option<&str>)> = updates
        .iter()
        .map(|update| (update.name.as_str(), update.installed.as_deref()))
        .collect();
    assert_eq!(
        installed,
        [
            ("bash", Some("5.2-1")),
            ("libc6:amd64", None),
            ("libc6:i386", Some("2.41-1")),
        ]
    );
}

#[test]
fn versions_installed_not_said_leave_the_updates_listed() {
    let fake = Fake {
        system: mixed,
        installed: |_| Err(PackageKitError::Vanished),
        in_use: || Err(SnapdError::Malformed("test")),
        snaps: || Ok(vec![snap("zoom-client", None, None)]),
        ..Fake::default()
    };
    let Outcome::Read(updates) = read_system(&fake, false, &quiet).updates else {
        panic!("read");
    };
    assert_eq!(updates.len(), 6);
    assert!(updates.iter().all(|update| update.installed.is_none()));
    let Outcome::Read(snaps) = read_snaps(&fake) else {
        panic!("read");
    };
    assert_eq!(snaps.updates[0].installed, None);
}

#[test]
fn each_snap_knows_the_version_it_replaces() {
    let fake = Fake {
        snaps: || {
            Ok(vec![
                snap("zoom-client", None, None),
                snap("snap-store", None, None),
            ])
        },
        in_use: || {
            Ok(vec![
                InUse {
                    name: "snap-store".into(),
                    version: "41.3".into(),
                },
                InUse {
                    name: "zoom-client".into(),
                    version: String::new(),
                },
            ])
        },
        ..Fake::default()
    };
    let Outcome::Read(snaps) = read_snaps(&fake) else {
        panic!("read");
    };
    let installed: Vec<(&str, Option<&str>)> = snaps
        .updates
        .iter()
        .map(|update| (update.name.as_str(), update.installed.as_deref()))
        .collect();
    assert_eq!(
        installed,
        [("zoom-client", None), ("snap-store", Some("41.3"))],
        "a version not said is none"
    );
}

#[test]
fn the_lists_are_dated_by_apt_s_stamp_if_it_can_be_read() {
    let fake = Fake {
        stamp: || {
            Ok(Some(
                SystemTime::UNIX_EPOCH + Duration::from_secs(1_763_100_007),
            ))
        },
        ..Fake::default()
    };
    assert_eq!(
        read_system(&fake, false, &quiet).listed_at,
        Some(Timestamp::from_second(1_763_100_007).unwrap())
    );
    let fake = Fake {
        stamp: || Err(io::ErrorKind::PermissionDenied.into()),
        ..Fake::default()
    };
    assert_eq!(read_system(&fake, false, &quiet).listed_at, None);
}

#[test]
fn snaps_are_titled_by_title_or_name_and_vouched_for_by_the_store() {
    let fake = Fake {
        snaps: || {
            Ok(vec![
                snap("zoom-client", Some("Zoom"), None),
                snap("snap-store", Some("App Center"), Some("verified")),
                snap("bare", Some("  "), Some("starred")),
                snap("core22", None, Some("unproven")),
            ])
        },
        schedule: || {
            Ok(Schedule {
                next: Some("2026-11-15T01:37:00+01:00".into()),
                hold: None,
            })
        },
        ..Fake::default()
    };
    let Outcome::Read(snaps) = read_snaps(&fake) else {
        panic!("read");
    };
    let shown: Vec<(&str, &str, bool)> = snaps
        .updates
        .iter()
        .map(|update| (update.title.as_str(), update.name.as_str(), update.verified))
        .collect();
    // Each field where it belongs.
    assert_eq!(
        snaps.updates[1],
        SnapUpdate {
            name: "snap-store".into(),
            title: "App Center".into(),
            publisher: Some("snap-store publisher".into()),
            verified: true,
            version: "snap-store 1.0".into(),
            installed: None,
            download_size: Some(10),
        }
    );
    assert_eq!(
        shown,
        [
            ("Zoom", "zoom-client", false),
            ("App Center", "snap-store", true),
            ("bare", "bare", true),
            ("core22", "core22", false),
        ]
    );
    assert_eq!(
        snaps.next_refresh,
        Some("2026-11-15T00:37:00Z".parse().unwrap())
    );
}

#[test]
fn a_schedule_that_cannot_be_read_hides_nothing_else() {
    for schedule in [(|| Err(SnapdError::Malformed("test"))) as fn() -> _, || {
        Ok(Schedule {
            next: Some("tomorrow".into()),
            hold: None,
        })
    }] {
        let fake = Fake {
            snaps: || Ok(vec![snap("a", None, None)]),
            schedule,
            ..Fake::default()
        };
        let Outcome::Read(snaps) = read_snaps(&fake) else {
            panic!("read");
        };
        assert_eq!((snaps.updates.len(), snaps.next_refresh), (1, None));
    }
}

#[test]
fn each_source_says_its_own_failure_or_absence() {
    let fake = Fake {
        system: || {
            Err(PackageKitError::Failed {
                code: error_code::CANNOT_GET_LOCK,
                details: "held".into(),
            })
        },
        snaps: || Ok(vec![snap("a", None, None)]),
        ..Fake::default()
    };
    assert_eq!(
        read_system(&fake, false, &quiet).updates,
        Outcome::Failed(Failure::Busy)
    );
    assert!(matches!(read_snaps(&fake), Outcome::Read(snaps) if snaps.updates.len() == 1));

    let fake = Fake {
        refresh: || Err(PackageKitError::Absent),
        system: || Err(PackageKitError::Absent),
        snaps: || {
            Err(SnapdError::Absent {
                socket: PathBuf::from("/run/snapd.socket"),
                source: io::ErrorKind::NotFound.into(),
            })
        },
        ..Fake::default()
    };
    let reading = read_system(&fake, true, &quiet);
    // No PackageKit is no failed download either.
    assert_eq!(
        (reading.updates, reading.refresh),
        (Outcome::Absent, ListsRefresh::NotAsked)
    );
    assert_eq!(read_snaps(&fake), Outcome::Absent);

    // snapd fails, the system is read all the same.
    let fake = Fake {
        system: mixed,
        snaps: || Err(SnapdError::Io(io::ErrorKind::TimedOut.into())),
        ..Fake::default()
    };
    assert_eq!(read_snaps(&fake), Outcome::Failed(Failure::Unanswered));
    assert!(
        matches!(read_system(&fake, false, &quiet).updates, Outcome::Read(updates) if updates.len() == 6)
    );
}

#[test]
fn a_refresh_is_asked_only_when_told_and_its_failure_keeps_the_old_list() {
    let fake = Fake {
        system: mixed,
        ..Fake::default()
    };
    let reading = read_system(&fake, false, &quiet);
    assert_eq!(
        (fake.refreshes.load(Ordering::SeqCst), reading.refresh),
        (0, ListsRefresh::NotAsked)
    );
    let reading = read_system(&fake, true, &quiet);
    assert_eq!(
        (fake.refreshes.load(Ordering::SeqCst), reading.refresh),
        (1, ListsRefresh::Done)
    );

    let fake = Fake {
        refresh: || {
            Err(PackageKitError::Failed {
                code: error_code::NO_NETWORK,
                details: "offline".into(),
            })
        },
        system: mixed,
        ..Fake::default()
    };
    let reading = read_system(&fake, true, &quiet);
    assert_eq!(reading.refresh, ListsRefresh::Failed(Failure::Offline));
    assert!(matches!(&reading.updates, Outcome::Read(updates) if updates.len() == 6));
}

#[test]
fn each_error_is_told_in_the_words_of_its_cause() {
    let failed = |code| PackageKitError::Failed {
        code,
        details: String::new(),
    };
    let timed_out = |waiting| PackageKitError::TimedOut {
        waited: Duration::from_secs(1),
        waiting,
    };
    for (error, failure) in [
        (failed(error_code::CANNOT_GET_LOCK), Failure::Busy),
        (failed(error_code::LOCK_REQUIRED), Failure::Busy),
        (failed(error_code::NO_NETWORK), Failure::Offline),
        (failed(error_code::REPO_NOT_AVAILABLE), Failure::Offline),
        (failed(error_code::NO_MORE_MIRRORS_TO_TRY), Failure::Offline),
        (failed(error_code::CANNOT_FETCH_SOURCES), Failure::Offline),
        (failed(error_code::NOT_AUTHORIZED), Failure::Refused),
        (failed(NO_CACHE), Failure::Broken),
        (timed_out(true), Failure::Busy),
        (timed_out(false), Failure::Unanswered),
        (PackageKitError::Ended { exit: 2 }, Failure::Broken),
        (PackageKitError::Vanished, Failure::Broken),
        (
            PackageKitError::Joining(JoinError::Transport("tcp:".into())),
            Failure::Broken,
        ),
        (
            PackageKitError::Joining(JoinError::Unanswered(Duration::from_secs(10))),
            Failure::Unanswered,
        ),
        // A call to the bus with no reply in time, and one that broke.
        (
            PackageKitError::Bus(zbus::Error::InputOutput(std::sync::Arc::new(
                io::ErrorKind::TimedOut.into(),
            ))),
            Failure::Unanswered,
        ),
        (
            PackageKitError::Bus(zbus::Error::InputOutput(std::sync::Arc::new(
                io::ErrorKind::ConnectionRefused.into(),
            ))),
            Failure::Broken,
        ),
        (
            PackageKitError::Unreadable {
                member: "Package".into(),
            },
            Failure::Broken,
        ),
    ] {
        assert_eq!(failure_of_packagekit(&error), failure, "{error:?}");
    }
    let refused = |kind: &str| SnapdError::Refused {
        status: 500,
        kind: kind.into(),
        message: String::new(),
    };
    for (error, failure) in [
        (
            SnapdError::Io(io::ErrorKind::TimedOut.into()),
            Failure::Unanswered,
        ),
        (
            SnapdError::Io(io::ErrorKind::WouldBlock.into()),
            Failure::Unanswered,
        ),
        (refused(snapd::KIND_NETWORK_TIMEOUT), Failure::Offline),
        (refused(snapd::KIND_DNS_FAILURE), Failure::Offline),
        (refused("login-required"), Failure::Broken),
        (SnapdError::TooLarge, Failure::Broken),
    ] {
        assert_eq!(failure_of_snapd(&error), failure, "{error:?}");
    }
}

#[test]
fn a_restart_awaited_is_told_apart_from_none_and_from_its_check_failing() {
    let fake = Fake {
        reboot: || {
            Ok(Some(RebootRequired {
                packages: Some(vec!["libc6".into()]),
            }))
        },
        ..Fake::default()
    };
    assert_eq!(
        read_reboot(&fake),
        Reboot::Awaited(RebootRequired {
            packages: Some(vec!["libc6".into()])
        })
    );
    let fake = Fake {
        reboot: || Err(io::ErrorKind::PermissionDenied.into()),
        ..Fake::default()
    };
    assert_eq!(read_reboot(&fake), Reboot::Unknown);
    assert_eq!(read_reboot(&Fake::default()), Reboot::NotAwaited);
}

#[test]
fn a_hold_puts_off_the_next_refresh() {
    // Catches a pass said for a time snapd will not refresh at.
    for (hold, next) in [
        (Some("2026-11-20T12:00:00Z"), "2026-11-20T12:00:00Z"),
        (Some("2026-11-01T12:00:00Z"), "2026-11-15T00:37:00Z"),
        (None, "2026-11-15T00:37:00Z"),
    ] {
        let schedule = Schedule {
            next: Some("2026-11-15T01:37:00+01:00".into()),
            hold: hold.map(Into::into),
        };
        assert_eq!(
            next_refresh(Ok(schedule)),
            Some(next.parse().unwrap()),
            "{hold:?}"
        );
    }
}
