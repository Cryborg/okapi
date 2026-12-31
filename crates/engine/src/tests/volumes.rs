//! The trashes of the mounted volumes: where they are found, what is offered
//! of them, and their cleaning. A folder whose name starts with [`DISK`]
//! stands for the top of a volume, which a test cannot mount.

use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};

use super::clean::{clean, ids};
use super::trash::{Bin, DAY};
use super::*;
use crate::clean::{CleanResult, KeepReason};
use crate::report::Origin;
use crate::volumes::{Volume, VolumeTrashFolder, locate, volume_trashes_in};

/// How the folders that stand for the top of a volume are named.
const DISK: &str = "disk";
/// A folder marked so is read by the planning as another one than the one
/// reached: replaced in between.
const REPLACED_MARK: Duration = Duration::from_hours(300_010);

fn top_of_a_disk(path: &Path) -> std::io::Result<Option<bool>> {
    if path
        .file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with(DISK))
    {
        return Ok(Some(true));
    }
    okapi_platform::mount_root(path)
}

fn identity_unless_replaced(metadata: &fs::Metadata) -> Option<FileIdentity> {
    let identity = file_identity(metadata)?;
    if metadata.modified().ok()? == SystemTime::UNIX_EPOCH + REPLACED_MARK {
        return Some(FileIdentity::new(identity.device(), u64::MAX));
    }
    Some(identity)
}

fn mark(path: &Path, mark: Duration) {
    File::open(path)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH + mark)
        .unwrap();
}

fn readers() -> Readers {
    Readers {
        mount_root: top_of_a_disk,
        entry_owner: marked_entry_owner,
        ..Readers::SYSTEM
    }
}

/// Who runs the tests, and owns what they write.
fn user(fixture: &Fixture) -> u32 {
    fs::metadata(fixture.path("")).unwrap().uid()
}

fn own_trash(fixture: &Fixture, disk: &str) -> String {
    format!("{disk}/.Trash-{}", user(fixture))
}

fn shared_trash(fixture: &Fixture, disk: &str) -> String {
    format!("{disk}/.Trash/{}", user(fixture))
}

fn permit(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn volume<'a>(bin: &'a Bin<'_>, fixture: &Fixture, disk: &str) -> Volume<'a> {
    Volume {
        rule: &bin.rule,
        mount_point: fixture.path(disk),
    }
}

/// The run of `bin`, scanning `entries` instead.
fn run_of<'a>(bin: &'a Bin<'_>, entries: Vec<RuleEntry<'a>>) -> Run<'a> {
    let mut run = bin.run();
    run.entries = entries;
    run.readers.mount_root = top_of_a_disk;
    run
}

/// The `files` folders found at the top of `disk`.
fn found(fixture: &Fixture) -> Vec<PathBuf> {
    locate(
        &fixture.path(DISK),
        user(fixture),
        &Exclusions::none(),
        readers(),
    )
    .into_iter()
    .map(|(files, identity)| {
        let read = file_identity(&fs::metadata(&files).unwrap());
        assert_eq!(Some(identity), read, "{files:?}");
        files
    })
    .collect()
}

#[test]
fn both_trashes_of_the_user_are_found_the_shared_one_only_when_sticky() {
    let fixture = Fixture::new();
    fixture.directory(DISK);
    assert_eq!(found(&fixture), [] as [PathBuf; 0], "a volume without any");
    let shared = fixture.directory(&format!("{}/files", shared_trash(&fixture, DISK)));
    let own = fixture.directory(&format!("{}/files", own_trash(&fixture, DISK)));
    assert_eq!(
        found(&fixture),
        [own.as_path()],
        "one refused, the other read"
    );
    permit(&fixture.path("disk/.Trash"), 0o1777);
    assert_eq!(found(&fixture), [shared.as_path(), own.as_path()]);
    // Whoever made it: the specification asks for the sticky bit alone.
    mark(&fixture.path("disk/.Trash"), FOREIGN_MARK);
    assert_eq!(found(&fixture), [shared, own]);
}

#[test]
fn a_trash_another_account_may_have_put_there_is_left_alone() {
    let fixture = Fixture::new();
    let own = own_trash(&fixture, DISK);
    let shared = shared_trash(&fixture, DISK);
    fixture.directory(&format!("{shared}/files"));
    permit(&fixture.path("disk/.Trash"), 0o1777);
    fixture.directory(&format!("{own}/files"));
    assert_eq!(found(&fixture).len(), 2);
    for folder in [&own, &shared] {
        for relative in [folder.clone(), format!("{folder}/files")] {
            let path = fixture.path(&relative);
            mark(&path, FOREIGN_MARK);
            assert_eq!(found(&fixture).len(), 1, "{relative}, another's");
            mark(&path, Duration::from_hours(1));
            assert_eq!(found(&fixture).len(), 2);
        }
    }
    // A link in the place of each folder of the way, to one that would do.
    for relative in [
        own.clone(),
        format!("{own}/files"),
        "disk/.Trash".to_owned(),
        shared.clone(),
        format!("{shared}/files"),
    ] {
        let path = fixture.path(&relative);
        let aside = fixture.path("aside");
        fs::rename(&path, &aside).unwrap();
        symlink(&aside, &path).unwrap();
        assert_eq!(found(&fixture).len(), 1, "{relative}, a link");
        fs::remove_file(&path).unwrap();
        fs::rename(&aside, &path).unwrap();
        assert_eq!(found(&fixture).len(), 2);
    }
}

#[test]
fn a_trash_whose_entries_cannot_be_removed_is_left_alone() {
    let fixture = Fixture::new();
    if user(&fixture) == okapi_platform::ROOT_USER {
        return; // Root writes everywhere.
    }
    let files = fixture.directory(&format!("{}/files", own_trash(&fixture, DISK)));
    permit(&files, 0o555);
    assert_eq!(found(&fixture), [] as [PathBuf; 0]);
    permit(&files, 0o755);
    assert_eq!(found(&fixture), [files]);
}

#[test]
fn a_folder_that_is_not_the_top_of_a_mount_is_not_looked_at() {
    let fixture = Fixture::new();
    fixture.directory(&format!("{}/files", own_trash(&fixture, "folder")));
    let located = locate(
        &fixture.path("folder"),
        user(&fixture),
        &Exclusions::none(),
        readers(),
    );
    assert_eq!(located, []);
}

#[test]
fn a_volume_the_user_excludes_is_not_even_read() {
    let fixture = Fixture::new();
    fixture.directory(&format!("{}/files", own_trash(&fixture, DISK)));
    let unread = Readers {
        mount_root: |path| panic!("{path:?} read"),
        ..readers()
    };
    let excluded = Exclusions::new([fixture.path(DISK)]).unwrap();
    assert_eq!(
        locate(&fixture.path(DISK), user(&fixture), &excluded, unread),
        []
    );
}

#[test]
fn one_trash_excluded_leaves_the_other_of_the_volume() {
    let fixture = Fixture::new();
    fixture.directory(&format!("{}/files", own_trash(&fixture, DISK)));
    let shared = fixture.directory(&format!("{}/files", shared_trash(&fixture, DISK)));
    permit(&fixture.path("disk/.Trash"), 0o1777);
    let excluded = Exclusions::new([fixture.path(&own_trash(&fixture, DISK))]).unwrap();
    let located = locate(&fixture.path(DISK), user(&fixture), &excluded, readers());
    assert_eq!(
        located.iter().map(|(files, _)| files).collect::<Vec<_>>(),
        [&shared]
    );
}

#[test]
fn each_volume_with_something_old_in_its_trash_has_its_line_unchecked() {
    let fixture = Fixture::new();
    let home = Bin::new(&fixture);
    let own = Bin::at(&fixture, &own_trash(&fixture, "disk-a"));
    let shared = Bin::at(&fixture, &shared_trash(&fixture, "disk-a"));
    permit(&fixture.path("disk-a/.Trash"), 0o1777);
    let other = Bin::at(&fixture, &own_trash(&fixture, "disk-b"));
    let recent = Bin::at(&fixture, &own_trash(&fixture, "disk-c"));
    for (bin, age) in [
        (&home, 41 * DAY),
        (&own, 41 * DAY),
        (&shared, 41 * DAY),
        (&other, 41 * DAY),
        (&recent, 20 * DAY),
    ] {
        bin.file("photo.jpg");
        bin.went("photo.jpg", age);
    }
    // The same trash reached twice: one line.
    let volumes =
        ["disk-a", "disk-b", "disk-c", "disk-b"].map(|disk| volume(&home, &fixture, disk));
    let mut entries = vec![RuleEntry::Target(&home.rule)];
    entries.extend(volumes.iter().map(RuleEntry::VolumeTrash));
    let report = run_of(&home, entries).scan();
    assert_eq!(report.issues(), []);
    let lines: Vec<_> = report
        .groups()
        .iter()
        .map(|group| (group.volume().map(Path::to_path_buf), group.items().len()))
        .collect();
    assert_eq!(
        lines,
        [
            (None, 1),
            (Some(fixture.path("disk-a")), 2),
            (Some(fixture.path("disk-b")), 1),
        ]
    );
    for group in report.groups() {
        assert!(group.is_trash());
        assert!(!group.is_selected_by_default());
        assert!(!group.is_checked_by_default());
        assert_eq!(group.label().as_str(), "Trash");
    }
    // The dashboard counts the computer's alone.
    let counted: Vec<_> = report
        .groups_off_volumes()
        .map(|group| group.volume().is_none())
        .collect();
    assert_eq!(counted, [true]);
    assert_eq!(
        report.groups()[1].origins()[0].key(),
        [
            "volumeTrash".to_owned(),
            fixture.path("disk-a").display().to_string()
        ]
    );
}

#[test]
fn the_trash_of_a_volume_is_walked_as_deep_as_the_home_folder_s() {
    let fixture = Fixture::new();
    let home = Bin::new(&fixture);
    let own = Bin::at(&fixture, &own_trash(&fixture, DISK));
    own.deep_file("project", Limits::TRASH.depth);
    own.went("project", 41 * DAY);
    let volume = volume(&home, &fixture, DISK);
    let report = run_of(&home, vec![RuleEntry::VolumeTrash(&volume)]).scan();
    assert_eq!(offered_paths(&report), [own.files("project")]);
    assert_eq!(report.issues(), []);
}

#[test]
fn the_trash_of_the_home_folder_linked_to_a_volume_s_is_one_line_its_own() {
    let fixture = Fixture::new();
    let own = Bin::at(&fixture, &own_trash(&fixture, DISK));
    own.file("photo.jpg");
    own.went("photo.jpg", 41 * DAY);
    fixture.directory("share");
    symlink(
        fixture.path(&own_trash(&fixture, DISK)),
        fixture.path("share/Trash"),
    )
    .unwrap();
    let home = Bin::new(&fixture);
    let volume = volume(&home, &fixture, DISK);
    let entries = vec![
        RuleEntry::Target(&home.rule),
        RuleEntry::VolumeTrash(&volume),
    ];
    let report = run_of(&home, entries).scan();
    let [group] = report.groups() else {
        panic!("{:?}", report.groups());
    };
    assert_eq!(group.origins().len(), 2);
    assert_eq!(group.items().len(), 1);
    assert_eq!(group.volume(), None, "named as the home folder's");
    assert_eq!(report.groups_off_volumes().count(), 1);
}

#[test]
fn a_trash_replaced_since_it_was_judged_or_a_variable_s_folder_is_not_walked() {
    let fixture = Fixture::new();
    let bin = Bin::at(&fixture, &own_trash(&fixture, DISK));
    bin.file("photo.jpg");
    bin.went("photo.jpg", 41 * DAY);
    let volume = volume(&bin, &fixture, DISK);
    let mut run = run_of(&bin, vec![RuleEntry::VolumeTrash(&volume)]);
    assert_eq!(offered_paths(&run.scan()), [bin.files("photo.jpg")]);

    let files = format!("{}/files", own_trash(&fixture, DISK));
    run.variables = fixture.variables(&[(Variable::LocalShare, &files)]);
    let report = run.scan();
    assert_eq!(report.groups(), []);
    assert!(
        matches!(
            report.issues(),
            [ScanIssue::ProtectedRoot { origins, .. }]
                if matches!(origins[..], [Origin::VolumeTrash { .. }])
        ),
        "{:?}",
        report.issues()
    );

    run.variables = TemplateVariables::new();
    run.readers.identity = identity_unless_replaced;
    mark(&bin.files(""), REPLACED_MARK);
    let report = run.scan();
    assert_eq!(report.groups(), []);
    assert_eq!(report.issues(), [], "never walked");
}

/// The scan of the trash of a volume holding two old entries, `kept` and
/// `other`, then its cleaning once `change` was made, and `check` on what it
/// left.
fn cleaned_after(
    change: impl FnOnce(&Fixture, &Bin<'_>),
    check: impl FnOnce(&Fixture, &Bin<'_>),
) -> (Vec<CleanResult>, bool) {
    let fixture = Fixture::new();
    let bin = Bin::at(&fixture, &own_trash(&fixture, DISK));
    for name in ["kept", "other"] {
        bin.file(name);
        bin.went(name, 41 * DAY);
    }
    let volume = volume(&bin, &fixture, DISK);
    let run = run_of(&bin, vec![RuleEntry::VolumeTrash(&volume)]);
    let report = run.scan();
    assert_eq!(
        offered_paths(&report),
        ["kept", "other"].map(|name| bin.files(name))
    );
    change(&fixture, &bin);
    let receipt = clean(&run, &report, &ids(&report));
    check(&fixture, &bin);
    // By name: the scan offers them in the order the disk lists them.
    let mut outcomes: Vec<_> = receipt.outcomes().iter().collect();
    outcomes.sort_by_key(|outcome| outcome.path());
    let results = outcomes.into_iter().map(crate::CleanOutcome::result);
    (results.collect(), receipt.is_complete())
}

#[test]
fn an_entry_goes_with_its_information_and_one_already_gone_is_gone() {
    let (results, complete) = cleaned_after(
        |_, bin| fs::remove_file(bin.files("other")).unwrap(),
        |_, bin| {
            assert!(!bin.files("kept").exists());
            assert!(!bin.information("kept").exists());
        },
    );
    assert!(
        matches!(
            results[..],
            [CleanResult::Removed { .. }, CleanResult::Gone]
        ),
        "{results:?}"
    );
    assert!(complete);
}

#[test]
fn a_volume_unmounted_since_the_scan_keeps_its_entries() {
    // Its mount point goes with it, or stays, empty.
    for mount_point_stays in [false, true] {
        let (results, complete) = cleaned_after(
            |fixture, _| {
                fs::rename(fixture.path(DISK), fixture.path("unplugged")).unwrap();
                if mount_point_stays {
                    fixture.directory(DISK);
                }
            },
            |fixture, _| {
                let unplugged = Bin::at(fixture, &own_trash(fixture, "unplugged"));
                for name in ["kept", "other"] {
                    assert!(unplugged.files(name).exists());
                }
            },
        );
        assert_eq!(results, [CleanResult::Kept(KeepReason::Replaced); 2]);
        assert!(!complete, "all of it is still on the volume");
    }
}

#[test]
fn another_volume_in_the_place_of_the_one_scanned_keeps_its_entries() {
    let (results, _) = cleaned_after(
        |fixture, _| {
            fs::rename(fixture.path(DISK), fixture.path("unplugged")).unwrap();
            let another = Bin::at(fixture, &own_trash(fixture, DISK));
            for name in ["kept", "other"] {
                another.file(name);
                another.went(name, 41 * DAY);
            }
        },
        |_, another| {
            for name in ["kept", "other"] {
                assert!(another.files(name).exists());
                assert!(another.information(name).exists());
            }
        },
    );
    assert_eq!(results, [CleanResult::Kept(KeepReason::Replaced); 2]);
}

#[test]
fn the_trashes_of_volumes_are_listed_without_any_rule() {
    use okapi_platform::{Device, Mount, MountClass, MountList};

    let fixture = Fixture::new();
    let files = fixture.directory(&format!("{}/files", own_trash(&fixture, DISK)));
    fixture.directory("disk without any");
    fixture.directory(&format!("{}/files", own_trash(&fixture, "disk of a share")));
    let mount = |id: u32, name: &str, filesystem: &str, class: MountClass| Mount {
        id,
        device: Device {
            major: 8,
            minor: id,
        },
        root: PathBuf::from("/"),
        mount_point: fixture.path(name),
        filesystem: filesystem.to_owned(),
        source: format!("/dev/sd{id}"),
        class,
    };
    let list = |malformed| MountList {
        mounts: vec![
            mount(1, DISK, "vfat", MountClass::Block),
            mount(2, "disk without any", "ext4", MountClass::Block),
            mount(3, "disk of a share", "nfs4", MountClass::Network),
        ],
        malformed,
    };
    let user = user(&fixture);
    assert_eq!(
        volume_trashes_in(Some(user), || Ok(list(0)), readers()),
        [VolumeTrashFolder {
            mount_point: fixture.path(DISK),
            identity: file_identity(&fs::metadata(&files).unwrap()).unwrap(),
            files,
        }]
    );
    assert_eq!(volume_trashes_in(Some(user), || Ok(list(1)), readers()), []);
}
