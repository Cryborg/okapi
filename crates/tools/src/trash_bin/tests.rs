//! Readings and restorations of trashes of temporary folders, never the
//! user's; a table of mounts says which folders stand for another mount.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::fs::{MetadataExt as _, symlink};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use jiff::tz::TimeZone;
use okapi_engine::VolumeTrashFolder;
use okapi_platform::{Device, Mount, MountClass, MountList, file_identity};

use super::origin::{Named, Resolver};
use super::restoring::put_back;
use super::*;

const EARLIER: &str = "2026-11-14T22:47:05";
const LATER: &str = "2026-11-14T22:47:06";

fn mount(id: u32, mount_point: &Path) -> Mount {
    Mount {
        id,
        device: Device {
            major: 8,
            minor: id,
        },
        root: PathBuf::from("/"),
        mount_point: mount_point.to_path_buf(),
        filesystem: "ext4".to_owned(),
        source: format!("/dev/sd{id}"),
        class: MountClass::Block,
    }
}

/// The mounts at `mount_points`, numbered from 1.
fn mounts(mount_points: &[&Path]) -> Vec<Mount> {
    (1..)
        .zip(mount_points)
        .map(|(id, mount_point)| mount(id, mount_point))
        .collect()
}

struct Sandbox {
    _temporary: tempfile::TempDir,
    root: PathBuf,
    data: PathBuf,
    volumes: Vec<VolumeTrashFolder>,
    /// Where a mount is, beside `/`.
    mounted: Vec<PathBuf>,
}

impl Sandbox {
    /// A home folder with its trash, on the only mount.
    fn new() -> Self {
        let temporary = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temporary.path()).unwrap();
        let data = root.join("home/share");
        let sandbox = Self {
            _temporary: temporary,
            root,
            data,
            volumes: Vec::new(),
            mounted: Vec::new(),
        };
        make_trash(&sandbox.home_trash());
        sandbox
    }

    fn path(&self, below: &str) -> PathBuf {
        self.root.join(below)
    }

    fn home_trash(&self) -> PathBuf {
        self.data.join("Trash")
    }

    /// Mounts a volume at `name`, with a trash; the trash.
    fn volume(&mut self, name: &str) -> PathBuf {
        let mount_point = self.path(name);
        let trash = mount_point.join(".Trash-1000");
        make_trash(&trash);
        self.mounted.push(mount_point.clone());
        self.volumes.push(volume_trash(mount_point, &trash));
        trash
    }

    fn places(&self) -> Places {
        self.places_in(TimeZone::UTC)
    }

    fn places_in(&self, zone: TimeZone) -> Places {
        let mut points = vec![Path::new("/")];
        points.extend(self.mounted.iter().map(PathBuf::as_path));
        let list = MountList {
            mounts: mounts(&points),
            malformed: 0,
        };
        Places::new(self.data.clone(), self.volumes.clone(), Ok(list), zone).unwrap()
    }

    fn read(&self) -> BinReport {
        read(&self.places()).unwrap()
    }
}

fn volume_trash(mount_point: PathBuf, trash: &Path) -> VolumeTrashFolder {
    let files = trash.join("files");
    VolumeTrashFolder {
        mount_point,
        identity: file_identity(&fs::metadata(&files).unwrap()).unwrap(),
        files,
    }
}

fn make_trash(trash: &Path) {
    fs::create_dir_all(trash.join("files")).unwrap();
    fs::create_dir_all(trash.join("info")).unwrap();
}

fn information(trash: &Path, name: &str) -> PathBuf {
    trash.join("info").join(format!("{name}.trashinfo"))
}

/// Says that the entry `name` of `trash` was at `origin` and went at `date`.
fn say(trash: &Path, name: &str, origin: &Path, date: &str) {
    fs::write(
        information(trash, name),
        format!(
            "[Trash Info]\nPath={}\nDeletionDate={date}\n",
            origin.display()
        ),
    )
    .unwrap();
}

/// Puts a file `name`, which holds its own name, in `trash`, said to come
/// from `origin`.
fn trashed(trash: &Path, name: &str, origin: &Path, date: &str) {
    fs::write(trash.join("files").join(name), name).unwrap();
    say(trash, name, origin, date);
}

fn origins(report: &BinReport) -> Vec<Origin> {
    report
        .items()
        .iter()
        .map(|item| item.origin().clone())
        .collect()
}

/// Restores every entry of `report`, asked in the reverse of its order; what
/// became of each, in its order.
fn restored(report: &BinReport) -> Vec<RestoreResult> {
    let ids: Vec<BinItemId> = report.items().iter().rev().map(BinItem::id).collect();
    restore(report, &ids)
        .outcomes()
        .iter()
        .map(|outcome| outcome.result)
        .collect()
}

const RESTORED: RestoreResult = RestoreResult::Restored;

const fn kept(reason: KeepReason) -> RestoreResult {
    RestoreResult::Kept(reason)
}

#[test]
fn an_entry_is_listed_by_its_own_name_and_goes_back() {
    let sandbox = Sandbox::new();
    let trash = sandbox.home_trash();
    let origin = sandbox.path("home/photo.jpg");
    // Named otherwise in the trash, as when the name was taken there.
    trashed(&trash, "photo.jpg.2", &origin, LATER);
    fs::create_dir(trash.join("files/folder")).unwrap();
    say(&trash, "folder", &sandbox.path("home/folder"), EARLIER);
    symlink("nowhere", trash.join("files/link")).unwrap();
    say(
        &trash,
        "link",
        &sandbox.path("home/link"),
        "2026-11-14T22:47:04",
    );
    // An information without its entry: one being trashed, maybe.
    say(&trash, "coming", &sandbox.path("home/coming"), LATER);
    let report = sandbox.read();
    let [photo, folder, link] = report.items() else {
        panic!("{:?}", report.items());
    };
    assert_eq!(photo.name(), "photo.jpg");
    assert_eq!(*photo.origin(), Origin::Place(origin.clone()));
    assert_eq!(
        photo.content(),
        Content::File {
            kind: FileKind::Image,
            bytes: 11,
        }
    );
    assert_eq!(folder.content(), Content::Folder);
    assert_eq!(link.content(), Content::Link);
    assert_eq!(report.find(photo.id()), Some(photo));
    let ids: Vec<_> = report.items().iter().map(BinItem::id).collect();
    assert_eq!(restore(&report, &ids).restored(), 3);
    assert!(sandbox.path("home/link").is_symlink());
    assert_eq!(fs::read(origin).unwrap(), b"photo.jpg.2");
    assert!(sandbox.path("home/folder").is_dir());
    assert!(!information(&trash, "photo.jpg.2").exists());
    assert!(information(&trash, "coming").exists());
    assert_eq!(sandbox.read().items(), []);
}

#[test]
fn an_identifier_of_another_report_restores_nothing() {
    let sandbox = Sandbox::new();
    let origin = sandbox.path("home/a");
    trashed(&sandbox.home_trash(), "a", &origin, LATER);
    let (report, other) = (sandbox.read(), sandbox.read());
    let foreign = other.items()[0].id();
    assert!(report.find(foreign).is_none());
    let receipt = restore(&report, &[foreign, foreign]);
    assert_eq!(
        receipt.outcomes(),
        [RestoreOutcome {
            id: foreign,
            result: kept(KeepReason::UnknownItem),
        }]
    );
    assert_eq!(receipt.restored(), 0);
    assert!(!origin.exists());
}

#[test]
fn the_absolute_origin_of_the_home_trash_holds_on_its_own_mount() {
    let mut sandbox = Sandbox::new();
    sandbox.mounted.push(sandbox.path("home"));
    let trash = sandbox.home_trash();
    let (inside, outside) = (sandbox.path("home/deep/a"), sandbox.path("elsewhere/b"));
    trashed(&trash, "a", &inside, LATER);
    trashed(&trash, "b", &outside, EARLIER);
    // Relative: from the data folder.
    trashed(&trash, "c", Path::new("notes/c"), "2026-11-14T22:47:04");
    let report = sandbox.read();
    assert_eq!(
        origins(&report),
        [
            Origin::Place(inside.clone()),
            Origin::OtherDisk(outside.clone()),
            Origin::Place(sandbox.data.join("notes/c")),
        ]
    );
    assert_eq!(
        restored(&report),
        [RESTORED, kept(KeepReason::NoPlace), RESTORED]
    );
    assert!(inside.exists() && sandbox.data.join("notes/c").exists());
    assert!(!sandbox.path("elsewhere").exists());
}

#[test]
fn the_origin_of_a_volume_never_leaves_it() {
    let mut sandbox = Sandbox::new();
    let trash = sandbox.volume("key");
    let outside = sandbox.path("home/c");
    trashed(&trash, "a", Path::new("deep/a"), LATER);
    trashed(&trash, "b", &sandbox.path("key/b"), EARLIER);
    trashed(&trash, "c", &outside, "2026-11-14T22:47:04");
    trashed(&trash, "d", Path::new("../home/d"), "2026-11-14T22:47:03");
    let report = sandbox.read();
    assert_eq!(
        origins(&report),
        [
            Origin::Place(sandbox.path("key/deep/a")),
            Origin::Place(sandbox.path("key/b")),
            Origin::OtherDisk(outside.clone()),
            Origin::Unknown,
        ]
    );
    let no_place = kept(KeepReason::NoPlace);
    assert_eq!(restored(&report), [RESTORED, RESTORED, no_place, no_place]);
    assert!(sandbox.path("key/deep/a").exists());
    assert!(!outside.exists() && !sandbox.path("home/d").exists());
}

#[test]
fn a_trash_shown_twice_is_read_once() {
    let mut sandbox = Sandbox::new();
    let trash = sandbox.volume("key");
    trashed(&trash, "a", Path::new("a"), LATER);
    // The same volume mounted twice, and the trash of the home folder made
    // a link to its trash.
    sandbox.volumes.push(sandbox.volumes[0].clone());
    fs::remove_dir_all(sandbox.home_trash()).unwrap();
    symlink(&trash, sandbox.home_trash()).unwrap();
    assert_eq!(
        origins(&sandbox.read()),
        [Origin::Place(sandbox.path("key/a"))]
    );
}

#[test]
fn an_origin_through_a_link_is_shown_resolved() {
    let sandbox = Sandbox::new();
    fs::create_dir(sandbox.path("home/real")).unwrap();
    symlink("real", sandbox.path("home/link")).unwrap();
    let trash = sandbox.home_trash();
    trashed(&trash, "a", &sandbox.path("home/link/a"), LATER);
    let report = sandbox.read();
    assert_eq!(
        origins(&report),
        [Origin::Place(sandbox.path("home/real/a"))]
    );
    // The link led elsewhere since: what was shown is what is done.
    fs::remove_file(sandbox.path("home/link")).unwrap();
    symlink("elsewhere", sandbox.path("home/link")).unwrap();
    assert_eq!(restored(&report), [RESTORED]);
    assert!(sandbox.path("home/real/a").exists());
}

#[test]
fn a_link_put_on_the_way_since_the_reading_keeps_the_entry() {
    let sandbox = Sandbox::new();
    fs::create_dir(sandbox.path("home/folder")).unwrap();
    fs::create_dir(sandbox.path("home/elsewhere")).unwrap();
    let trash = sandbox.home_trash();
    trashed(&trash, "a", &sandbox.path("home/folder/a"), LATER);
    let report = sandbox.read();
    fs::remove_dir(sandbox.path("home/folder")).unwrap();
    symlink("elsewhere", sandbox.path("home/folder")).unwrap();
    assert_eq!(restored(&report), [kept(KeepReason::Blocked)]);
    assert!(trash.join("files/a").exists());
    assert!(!sandbox.path("home/elsewhere/a").exists());
}

#[test]
fn a_home_behind_a_link_is_read_and_restored() {
    let mut sandbox = Sandbox::new();
    fs::create_dir(sandbox.path("disk")).unwrap();
    fs::rename(sandbox.path("home"), sandbox.path("disk/home")).unwrap();
    symlink(sandbox.path("disk/home"), sandbox.path("home")).unwrap();
    sandbox.mounted.push(sandbox.path("disk"));
    // Written as the user followed it.
    trashed(&sandbox.home_trash(), "a", &sandbox.path("home/a"), LATER);
    let report = sandbox.read();
    let place = sandbox.path("disk/home/a");
    assert_eq!(origins(&report), [Origin::Place(place.clone())]);
    assert_eq!(restored(&report), [RESTORED]);
    assert!(place.exists());
}

/// Where the path `written` leads, for the trash at `files` whose relative
/// paths start from `/base`, among `links`: every other name is a folder, but
/// those that say `gone`, and none below `silent` may be read.
fn led(
    written: &str,
    files: &str,
    mount_points: &[&str],
    links: &[(&str, &str)],
    silent: &str,
) -> Origin {
    let points: Vec<&Path> = mount_points.iter().map(Path::new).collect();
    let named = |path: &Path| {
        assert!(!path.starts_with(silent), "{path:?} read");
        if path.file_name() == Some(OsStr::new("gone")) {
            return Named::Unusable;
        }
        links
            .iter()
            .find(|(link, _)| path == Path::new(link))
            .map_or(Named::Folder, |(_, target)| Named::Link(target.into()))
    };
    Resolver::new(
        Path::new("/base"),
        Path::new(files),
        &mounts(&points),
        named,
    )
    .origin(Path::new(written))
}

const HOME_FILES: &str = "/home/a/.local/share/Trash/files";
const KEY_FILES: &str = "/media/key/.Trash-1000/files";

#[test]
fn a_silent_mount_is_never_touched_even_behind_a_link() {
    let points = ["/", "/home", "/mnt/nas"];
    let links = [("/home/a/NAS", "/mnt/nas"), ("/home/a/up", "../../mnt")];
    for (written, expected) in [
        ("/mnt/nas/deep/f", "/mnt/nas/deep/f"),
        ("/home/a/NAS/deep/f", "/mnt/nas/deep/f"),
        ("/home/a/up/nas/f", "/mnt/nas/f"),
        // Beside the share: read, and on another mount than the trash.
        ("/mnt/f", "/mnt/f"),
    ] {
        assert_eq!(
            led(written, HOME_FILES, &points, &links, "/mnt/nas"),
            Origin::OtherDisk(expected.into()),
            "{written}"
        );
    }
}

#[test]
fn a_link_out_of_a_volume_is_another_disk() {
    let points = ["/", "/home", "/media/key"];
    let links = [
        ("/media/key/home", "/home/a"),
        ("/media/key/system", "/opt"),
        ("/media/key/inside", "deep/er"),
    ];
    let lead = |written| led(written, KEY_FILES, &points, &links, "/home");
    assert_eq!(
        lead("/media/key/home/f"),
        Origin::OtherDisk("/home/a/f".into())
    );
    assert_eq!(
        lead("/media/key/system/f"),
        Origin::OtherDisk("/opt/f".into())
    );
    assert_eq!(
        lead("/media/key/inside/f"),
        Origin::Place("/media/key/deep/er/f".into())
    );
}

#[test]
fn links_are_followed_one_after_the_other_but_never_the_entry_s_own_name() {
    let links = [
        ("/home/a/one", "two"),
        ("/home/a/two", "/home/a/three"),
        ("/home/a/three", "../b"),
        ("/home/b/f", "/home/b/elsewhere"),
    ];
    // A link has the name of the entry now: it is taken, not followed.
    assert_eq!(
        led(
            "/home/a/one/f",
            HOME_FILES,
            &["/", "/home"],
            &links,
            "/none"
        ),
        Origin::Place("/home/b/f".into())
    );
}

#[test]
fn a_loop_of_links_ends() {
    let links = [
        ("/home/a/loop", "loop"),
        ("/home/a/x", "y"),
        ("/home/a/y", "x"),
    ];
    for written in ["/home/a/loop/f", "/home/a/x/f"] {
        assert_eq!(
            led(written, HOME_FILES, &["/", "/home"], &links, "/none"),
            Origin::Place(written.into())
        );
    }
}

#[test]
fn what_follows_a_name_missing_is_kept_as_written() {
    let links = [("/home/a/link", "real/gone/deep")];
    for (written, expected) in [
        ("/home/a/gone/deep/f", "/home/a/gone/deep/f"),
        ("/home/a/link/f", "/home/a/real/gone/deep/f"),
    ] {
        assert_eq!(
            led(written, HOME_FILES, &["/", "/home"], &links, "/none"),
            Origin::Place(expected.into())
        );
    }
}

#[test]
fn nothing_is_read_without_the_table_of_mounts() {
    let sandbox = Sandbox::new();
    let partly = MountList {
        mounts: mounts(&[Path::new("/")]),
        malformed: 1,
    };
    for list in [Ok(partly), Err(io::ErrorKind::PermissionDenied.into())] {
        assert!(matches!(
            Places::new(sandbox.data.clone(), Vec::new(), list, TimeZone::UTC),
            Err(ReadError::Mounts(_))
        ));
    }
}

#[test]
fn an_entry_without_information_is_listed() {
    let sandbox = Sandbox::new();
    let trash = sandbox.home_trash();
    trashed(&trash, "known", &sandbox.path("home/known"), EARLIER);
    fs::write(trash.join("files/left.pdf"), "by hand").unwrap();
    fs::write(trash.join("files/odd"), "odd").unwrap();
    fs::write(information(&trash, "odd"), "not an information").unwrap();
    let report = sandbox.read();
    let names: Vec<_> = report.items().iter().map(BinItem::name).collect();
    assert_eq!(names, ["known", "left.pdf", "odd"], "undated ones last");
    for item in &report.items()[1..] {
        assert_eq!((item.origin(), item.deleted()), (&Origin::Unknown, None));
    }
    let no_place = kept(KeepReason::NoPlace);
    assert_eq!(restored(&report), [RESTORED, no_place, no_place]);
    assert!(trash.join("files/left.pdf").exists());
    // Without its folder of information, all of them are.
    trashed(&trash, "known", &sandbox.path("home/known"), EARLIER);
    fs::remove_dir_all(trash.join("info")).unwrap();
    assert_eq!(origins(&sandbox.read()), [const { Origin::Unknown }; 3]);
}

#[test]
fn a_trash_absent_is_empty_and_not_created() {
    let sandbox = Sandbox::new();
    fs::remove_dir_all(sandbox.home_trash()).unwrap();
    assert_eq!(sandbox.read().items(), []);
    assert!(!sandbox.home_trash().exists());
    fs::remove_dir(&sandbox.data).unwrap();
    assert_eq!(sandbox.read().items(), []);
    assert!(!sandbox.data.exists());
}

#[test]
fn a_home_trash_unreadable_is_an_error_that_of_a_volume_is_passed_over() {
    let mut sandbox = Sandbox::new();
    let trash = sandbox.volume("key");
    trashed(&sandbox.home_trash(), "a", &sandbox.path("home/a"), LATER);
    fs::rename(trash.join("files"), trash.join("moved")).unwrap();
    symlink("moved", trash.join("files")).unwrap();
    assert_eq!(sandbox.read().items().len(), 1);
    let files = sandbox.home_trash().join("files");
    fs::rename(&files, sandbox.home_trash().join("moved")).unwrap();
    symlink("moved", &files).unwrap();
    assert!(matches!(read(&sandbox.places()), Err(ReadError::Home(_))));
}

#[test]
fn a_folder_goes_back_before_the_file_trashed_before_it() {
    // The folder went after its file, or at the same second.
    for went in [LATER, EARLIER] {
        let sandbox = Sandbox::new();
        let trash = sandbox.home_trash();
        trashed(&trash, "a", &sandbox.path("home/project/a"), EARLIER);
        fs::create_dir(trash.join("files/project")).unwrap();
        fs::write(trash.join("files/project/kept"), "kept").unwrap();
        say(&trash, "project", &sandbox.path("home/project"), went);
        assert_eq!(restored(&sandbox.read()), [RESTORED; 2]);
        for name in ["a", "kept"] {
            assert!(sandbox.path("home/project").join(name).exists(), "{name}");
        }
    }
}

#[test]
fn of_two_entries_of_one_place_the_last_trashed_has_it() {
    let sandbox = Sandbox::new();
    let trash = sandbox.home_trash();
    let origin = sandbox.path("home/a");
    trashed(&trash, "a", &origin, EARLIER);
    trashed(&trash, "a.2", &origin, LATER);
    assert_eq!(
        restored(&sandbox.read()),
        [RESTORED, kept(KeepReason::Taken)]
    );
    assert_eq!(fs::read(origin).unwrap(), b"a.2");
    assert!(trash.join("files/a").exists() && information(&trash, "a").exists());
}

#[test]
fn an_information_rewritten_since_keeps_its_entry() {
    let sandbox = Sandbox::new();
    let trash = sandbox.home_trash();
    let origin = |name: &str| sandbox.path("home").join(name);
    for name in ["dated", "moved", "removed"] {
        trashed(&trash, name, &origin(name), EARLIER);
    }
    let report = sandbox.read();
    say(&trash, "dated", &origin("dated"), LATER);
    say(&trash, "moved", &origin("other"), EARLIER);
    fs::remove_file(information(&trash, "removed")).unwrap();
    assert_eq!(restored(&report), [kept(KeepReason::Changed); 3]);
    for name in ["dated", "moved", "removed"] {
        assert!(trash.join("files").join(name).exists(), "{name}");
        assert!(!origin(name).exists(), "{name}");
    }
}

#[test]
fn an_entry_gone_or_its_volume_gone_is_kept() {
    let mut sandbox = Sandbox::new();
    let key = sandbox.volume("key");
    trashed(&key, "a", Path::new("a"), LATER);
    let home = sandbox.home_trash();
    trashed(&home, "b", &sandbox.path("home/b"), EARLIER);
    let report = sandbox.read();
    // Unmounted: its mount point is an empty folder again.
    fs::rename(sandbox.path("key"), sandbox.path("unplugged")).unwrap();
    fs::create_dir(sandbox.path("key")).unwrap();
    fs::remove_file(home.join("files/b")).unwrap();
    assert_eq!(restored(&report), [kept(KeepReason::Gone); 2]);
    assert!(sandbox.path("unplugged/.Trash-1000/files/a").exists());
    assert_eq!(fs::read_dir(sandbox.path("key")).unwrap().count(), 0);
}

#[test]
fn nothing_is_taken_from_the_trash_of_another_account() {
    let sandbox = Sandbox::new();
    let trash = sandbox.home_trash();
    trashed(&trash, "a", &sandbox.path("home/a"), LATER);
    let report = sandbox.read();
    let owner = fs::metadata(&trash).unwrap().uid();
    for user in [Some(owner.wrapping_add(1)), None] {
        assert!(matches!(
            put_back(&report.items()[0], user),
            Err(KeepReason::Refused(_))
        ));
    }
    assert!(trash.join("files/a").exists());
}

#[test]
fn a_restoration_waits_for_another_change_of_a_trash() {
    let sandbox = Sandbox::new();
    let trash = sandbox.home_trash();
    trashed(&trash, "a", &sandbox.path("home/a"), LATER);
    let report = sandbox.read();
    let held = okapi_platform::one_at_a_time();
    std::thread::scope(|scope| {
        let restoration = scope.spawn(|| restored(&report));
        std::thread::sleep(Duration::from_millis(50));
        assert!(trash.join("files/a").exists(), "it waits for the other");
        drop(held);
        assert_eq!(restoration.join().unwrap(), [RESTORED]);
    });
    trashed(&trash, "b", &sandbox.path("elsewhere/b"), LATER);
    let report = sandbox.read();
    let held = okapi_platform::one_at_a_time();
    let chosen = sandbox.path("home");
    std::thread::scope(|scope| {
        let restoration = scope.spawn(|| restore_into(&report, id_of(&report, "b"), &chosen));
        std::thread::sleep(Duration::from_millis(50));
        assert!(trash.join("files/b").exists(), "so does one into a folder");
        drop(held);
        assert_eq!(restoration.join().unwrap(), RESTORED);
    });
}

#[test]
fn a_deletion_date_is_local_time() {
    let sandbox = Sandbox::new();
    let trash = sandbox.home_trash();
    trashed(
        &trash,
        "summer",
        &sandbox.path("home/s"),
        "2026-07-15T12:00:00",
    );
    trashed(
        &trash,
        "winter",
        &sandbox.path("home/w"),
        "2026-01-15T12:00:00",
    );
    let paris = TimeZone::posix("CET-1CEST,M3.5.0,M10.5.0/3").unwrap();
    let report = read(&sandbox.places_in(paris)).unwrap();
    let deleted: Vec<_> = report.items().iter().map(BinItem::deleted).collect();
    let at = |text: &str| Some(SystemTime::from(text.parse::<jiff::Timestamp>().unwrap()));
    assert_eq!(
        deleted,
        [at("2026-07-15T10:00:00Z"), at("2026-01-15T11:00:00Z")]
    );
}

/// The entry of `report` named `name`.
fn id_of(report: &BinReport, name: &str) -> BinItemId {
    let item = report.items().iter().find(|item| item.name() == name);
    item.unwrap_or_else(|| panic!("no entry {name}")).id()
}

#[test]
fn an_entry_without_origin_goes_into_the_folder_chosen() {
    let sandbox = Sandbox::new();
    let trash = sandbox.home_trash();
    fs::write(trash.join("files/left.pdf"), "by hand").unwrap();
    fs::write(trash.join("files/odd"), "odd").unwrap();
    fs::write(information(&trash, "odd"), "not an information").unwrap();
    fs::create_dir(sandbox.path("home/real")).unwrap();
    symlink("real", sandbox.path("home/chosen")).unwrap();
    let report = sandbox.read();
    for name in ["left.pdf", "odd"] {
        // Through a link, as the user may choose it.
        let result = restore_into(&report, id_of(&report, name), &sandbox.path("home/chosen"));
        assert_eq!(result, RESTORED, "{name}");
        assert!(sandbox.path("home/real").join(name).exists(), "{name}");
        assert!(!trash.join("files").join(name).exists(), "{name}");
    }
}

#[test]
fn an_entry_of_another_disk_goes_into_the_folder_chosen_under_its_own_name() {
    let mut sandbox = Sandbox::new();
    sandbox.mounted.push(sandbox.path("home"));
    let trash = sandbox.home_trash();
    trashed(&trash, "b.2", &sandbox.path("elsewhere/b"), LATER);
    let report = sandbox.read();
    assert!(matches!(origins(&report)[..], [Origin::OtherDisk(_)]));
    let chosen = sandbox.path("home");
    assert_eq!(
        restore_into(&report, id_of(&report, "b"), &chosen),
        RESTORED
    );
    assert_eq!(fs::read(chosen.join("b")).unwrap(), b"b.2");
    assert!(!information(&trash, "b.2").exists());
}

#[test]
fn a_folder_chosen_on_another_disk_or_in_a_trash_is_refused() {
    let mut sandbox = Sandbox::new();
    let volume = sandbox.volume("key");
    let trash = sandbox.home_trash();
    fs::create_dir_all(trash.join("files/folder/deep")).unwrap();
    symlink(trash.join("files"), sandbox.path("home/link")).unwrap();
    let recycled = sandbox.path("key/$RECYCLE.BIN/S-1");
    fs::create_dir_all(&recycled).unwrap();
    let report = sandbox.read();
    let id = id_of(&report, "folder");
    for chosen in [
        trash.clone(),
        trash.join("files"),
        // Itself.
        trash.join("files/folder/deep"),
        sandbox.path("home/link"),
        volume.join("files"),
        recycled,
    ] {
        assert_eq!(
            restore_into(&report, id, &chosen),
            kept(KeepReason::InTrash),
            "{chosen:?}"
        );
    }
    // Another filesystem, on every Linux.
    assert_eq!(
        restore_into(&report, id, Path::new("/proc")),
        kept(KeepReason::OtherDevice)
    );
    assert!(trash.join("files/folder/deep").exists());
}

#[test]
fn a_home_trash_behind_a_link_takes_nothing_back() {
    let sandbox = Sandbox::new();
    fs::create_dir(sandbox.path("disk")).unwrap();
    fs::rename(sandbox.path("home"), sandbox.path("disk/home")).unwrap();
    symlink(sandbox.path("disk/home"), sandbox.path("home")).unwrap();
    let files = sandbox.home_trash().join("files");
    fs::write(files.join("a"), "a").unwrap();
    fs::create_dir(files.join("folder")).unwrap();
    let report = sandbox.read();
    for chosen in [files.clone(), files.join("folder")] {
        assert_eq!(
            restore_into(&report, id_of(&report, "a"), &chosen),
            kept(KeepReason::InTrash)
        );
    }
}

#[test]
fn an_entry_of_a_volume_goes_into_a_folder_of_it_without_any_home_trash() {
    let mut sandbox = Sandbox::new();
    let volume = sandbox.volume("key");
    fs::write(volume.join("files/a"), "a").unwrap();
    fs::remove_dir_all(sandbox.home_trash()).unwrap();
    let chosen = sandbox.path("key/chosen");
    fs::create_dir(&chosen).unwrap();
    let report = sandbox.read();
    assert_eq!(
        restore_into(&report, id_of(&report, "a"), &chosen),
        RESTORED
    );
    assert!(chosen.join("a").exists());
    assert!(!sandbox.home_trash().exists());
}

#[test]
fn a_name_taken_in_the_folder_chosen_is_never_written_over() {
    let sandbox = Sandbox::new();
    let trash = sandbox.home_trash();
    for name in ["file", "folder", "link"] {
        fs::write(trash.join("files").join(name), "trashed").unwrap();
    }
    let chosen = sandbox.path("home/chosen");
    fs::create_dir_all(chosen.join("folder")).unwrap();
    fs::write(chosen.join("file"), "there").unwrap();
    symlink("nowhere", chosen.join("link")).unwrap();
    let report = sandbox.read();
    for name in ["file", "folder", "link"] {
        let result = restore_into(&report, id_of(&report, name), &chosen);
        assert_eq!(result, kept(KeepReason::Taken), "{name}");
        assert!(trash.join("files").join(name).exists(), "{name}");
    }
    assert_eq!(fs::read(chosen.join("file")).unwrap(), b"there");
    assert!(chosen.join("link").is_symlink());
}

#[test]
fn a_folder_chosen_that_is_gone_is_not_created() {
    let sandbox = Sandbox::new();
    fs::write(sandbox.home_trash().join("files/a"), "a").unwrap();
    let report = sandbox.read();
    let gone = sandbox.path("home/gone");
    assert!(matches!(
        restore_into(&report, id_of(&report, "a"), &gone),
        RestoreResult::Kept(KeepReason::Refused(_))
    ));
    assert!(!gone.exists());
}

#[test]
fn an_entry_changed_or_of_another_report_never_goes_into_the_folder_chosen() {
    let sandbox = Sandbox::new();
    let trash = sandbox.home_trash();
    trashed(&trash, "dated", &sandbox.path("home/dated"), EARLIER);
    fs::write(trash.join("files/bare"), "bare").unwrap();
    let (report, other) = (sandbox.read(), sandbox.read());
    // Another entry took the name of one that said nothing.
    say(&trash, "bare", &sandbox.path("home/bare"), LATER);
    say(&trash, "dated", &sandbox.path("home/dated"), LATER);
    let chosen = sandbox.path("home");
    for name in ["bare", "dated"] {
        assert_eq!(
            restore_into(&report, id_of(&report, name), &chosen),
            kept(KeepReason::Changed),
            "{name}"
        );
        assert!(!chosen.join(name).exists(), "{name}");
    }
    assert_eq!(
        restore_into(&report, id_of(&other, "bare"), &chosen),
        kept(KeepReason::UnknownItem)
    );
}
