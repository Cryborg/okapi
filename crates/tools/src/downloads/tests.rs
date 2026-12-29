//! Readings of real temporary folders, and moves to a trash of their own.
//! The date of an inode's change cannot be set back: the instant ages are
//! measured from is put later instead.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime};

use okapi_engine::Exclusions;
use okapi_platform::{Directory, EntryStatus, Trash};

use super::search::Machine;
use super::*;

/// How long a test waits for a reading: a deadlock fails, it never hangs.
const WAIT: Duration = Duration::from_secs(20);
/// Longer than the tick of a coarse clock.
const TICK: Duration = Duration::from_millis(30);
const DAY: Duration = Duration::from_hours(24);

struct Sandbox {
    _temporary: tempfile::TempDir,
    downloads: PathBuf,
    data: PathBuf,
}

fn sandbox() -> Sandbox {
    let temporary = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(temporary.path()).unwrap();
    let (downloads, data) = (base.join("downloads"), base.join("data"));
    fs::create_dir(&downloads).unwrap();
    fs::create_dir(&data).unwrap();
    Sandbox {
        _temporary: temporary,
        downloads,
        data,
    }
}

fn options(exclusions: Exclusions) -> SearchOptions {
    SearchOptions {
        min_age: MIN_AGE,
        now: SystemTime::now() + MIN_AGE + DAY,
        exclusions,
    }
}

fn completed(search: DownloadsSearch) -> DownloadsSearch {
    assert_eq!(search.wait(WAIT), Some(Outcome::Complete));
    search
}

fn changed(path: &Path) -> SystemTime {
    let metadata = fs::symlink_metadata(path).unwrap();
    let nanoseconds = u32::try_from(metadata.ctime_nsec()).unwrap();
    SystemTime::UNIX_EPOCH + Duration::new(u64::try_from(metadata.ctime()).unwrap(), nanoseconds)
}

/// Writes `path` again, the same content, past a tick, its modification
/// date set back: only the change of its inode says it was written.
fn written_again(path: &Path) {
    let modified = fs::metadata(path).unwrap().modified().unwrap();
    std::thread::sleep(TICK);
    fs::write(path, fs::read(path).unwrap()).unwrap();
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(modified).unwrap();
}

impl Sandbox {
    fn path(&self, name: &str) -> PathBuf {
        self.downloads.join(name)
    }

    fn file(&self, name: &str) -> PathBuf {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, name).unwrap();
        path
    }

    fn read_with(&self, options: SearchOptions) -> DownloadsSearch {
        completed(DownloadsSearch::start(&self.downloads, options).unwrap())
    }

    fn read(&self) -> DownloadsSearch {
        self.read_with(options(Exclusions::none()))
    }

    fn read_on(&self, machine: Machine) -> DownloadsSearch {
        let options = options(Exclusions::none());
        completed(DownloadsSearch::start_on(&self.downloads, options, machine).unwrap())
    }

    fn bin(&self) -> Trash {
        Trash::in_folder(&self.data).unwrap()
    }

    fn trashed(&self) -> BTreeSet<String> {
        fs::read_dir(self.data.join("Trash/files"))
            .map(|entries| {
                entries
                    .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn download<'s>(&self, search: &'s DownloadsSearch, name: &str) -> &'s Download {
        let path = self.path(name);
        search
            .report()
            .unwrap()
            .downloads()
            .iter()
            .find(|download| download.path() == path)
            .unwrap()
    }

    fn moved_but(
        &self,
        search: &DownloadsSearch,
        names: &[&str],
        exclusions: &Exclusions,
    ) -> Vec<TrashResult> {
        let ids: Vec<DownloadId> = names
            .iter()
            .map(|name| self.download(search, name).id())
            .collect();
        results(&trash(
            search.report().unwrap(),
            &ids,
            &self.bin(),
            exclusions,
        ))
    }

    fn moved(&self, search: &DownloadsSearch, names: &[&str]) -> Vec<TrashResult> {
        self.moved_but(search, names, &Exclusions::none())
    }
}

/// The names listed, in the report's order.
fn listed(search: &DownloadsSearch) -> Vec<String> {
    search
        .report()
        .unwrap()
        .downloads()
        .iter()
        .map(|download| {
            let name = download.path().file_name().unwrap();
            name.to_str().unwrap().to_owned()
        })
        .collect()
}

fn unlisted(search: &DownloadsSearch) -> Unlisted {
    *search.report().unwrap().unlisted()
}

fn results(receipt: &TrashReceipt) -> Vec<TrashResult> {
    receipt
        .outcomes()
        .iter()
        .map(|outcome| outcome.result)
        .collect()
}

const fn kept(reason: KeepReason) -> TrashResult {
    TrashResult::Kept(reason)
}

#[test]
fn a_file_and_a_folder_are_one_download_each_the_oldest_first() {
    let sandbox = sandbox();
    sandbox.file("z.pdf");
    std::thread::sleep(TICK);
    sandbox.file("photos/deep/one.jpg");
    sandbox.file("photos/two.jpg");
    std::thread::sleep(TICK);
    sandbox.file("a.pdf");
    let search = sandbox.read();
    assert_eq!(listed(&search), ["z.pdf", "photos", "a.pdf"]);
    assert_eq!(unlisted(&search), Unlisted::default());
    assert_eq!(
        sandbox.download(&search, "photos").content(),
        Content::Folder { entries: 3 }
    );
    assert_eq!(
        sandbox.download(&search, "z.pdf").content(),
        Content::File {
            kind: FileKind::Document,
            unfinished: false,
        }
    );
    let report = search.report().unwrap();
    assert_eq!(report.folder(), sandbox.downloads);
    assert!(report.lies_on(&sandbox.bin()));
}

#[test]
fn a_download_a_browser_gave_up_is_told_and_an_empty_file_listed() {
    let sandbox = sandbox();
    sandbox.file("film.mp4.part");
    sandbox.file("setup.CRDOWNLOAD");
    fs::write(sandbox.path("film.mp4"), "").unwrap();
    let search = sandbox.read();
    let unfinished = |name: &str| match sandbox.download(&search, name).content() {
        Content::File { unfinished, .. } => unfinished,
        Content::Folder { .. } => panic!("a file"),
    };
    assert!(unfinished("film.mp4.part"));
    assert!(unfinished("setup.CRDOWNLOAD"));
    assert!(!unfinished("film.mp4"));
}

#[test]
fn a_folder_is_as_recent_as_its_last_entry_written_however_deep() {
    let sandbox = sandbox();
    let deep = sandbox.file("unpacked/deep/er/file");
    sandbox.file("old/file");
    written_again(&deep);
    // To the nanosecond: old enough for all but the file written again.
    let at = |now| SearchOptions {
        now,
        ..options(Exclusions::none())
    };
    let written = changed(&deep);
    assert!(written > changed(&sandbox.path("unpacked/deep/er")));
    let search = sandbox.read_with(at(written + MIN_AGE - Duration::from_nanos(1)));
    assert_eq!(listed(&search), ["old"]);
    assert_eq!(unlisted(&search).recent, 1);
    let search = sandbox.read_with(at(written + MIN_AGE));
    assert_eq!(listed(&search), ["old", "unpacked"]);
    assert_eq!(sandbox.download(&search, "unpacked").changed(), written);
}

#[test]
fn a_folder_an_entry_was_removed_from_deep_in_it_is_recent() {
    let sandbox = sandbox();
    let removed = sandbox.file("folder/deep/er/file");
    std::thread::sleep(TICK);
    fs::remove_file(&removed).unwrap();
    let search = sandbox.read();
    assert_eq!(
        sandbox.download(&search, "folder").changed(),
        changed(&sandbox.path("folder/deep/er"))
    );
}

#[test]
fn a_folder_changed_after_all_it_holds_has_its_own_date() {
    let sandbox = sandbox();
    sandbox.file("folder/file");
    std::thread::sleep(TICK);
    let folder = sandbox.path("folder");
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
    let search = sandbox.read();
    let download = sandbox.download(&search, "folder");
    assert_eq!(download.changed(), changed(&folder));
    assert!(download.changed() > changed(&folder.join("file")));
}

#[test]
fn a_download_takes_what_it_takes_on_disk_a_folder_all_its_entries() {
    const BLOCKS_LENGTH: u64 = 1 << 26;
    let sandbox = sandbox();
    let hollow = sandbox.file("folder/hollow");
    let file = fs::File::options().write(true).open(&hollow).unwrap();
    file.set_len(BLOCKS_LENGTH).unwrap();
    sandbox.file("folder/deep/file");
    let alone = fs::File::create(sandbox.path("alone")).unwrap();
    alone.set_len(BLOCKS_LENGTH).unwrap();
    let search = sandbox.read();
    let on_disk = |name: &str| {
        const SECTOR: u64 = 512;
        fs::metadata(sandbox.path(name)).unwrap().blocks() * SECTOR
    };
    let expected = on_disk("folder/hollow") + on_disk("folder/deep") + on_disk("folder/deep/file");
    let download = sandbox.download(&search, "folder");
    assert_eq!(download.on_disk(), expected);
    assert!(expected < BLOCKS_LENGTH, "not its length");
    let alone = sandbox.download(&search, "alone");
    assert_eq!(alone.on_disk(), on_disk("alone"), "a file neither");
}

#[test]
fn what_is_no_download_of_the_user_s_is_only_counted() {
    let sandbox = sandbox();
    sandbox.file("kept");
    sandbox.file(".hidden");
    symlink(sandbox.path("kept"), sandbox.path("link")).unwrap();
    let excluded = sandbox.file("excluded");
    let inside = sandbox.file("holding/deep/excluded");
    let exclusions = Exclusions::new([excluded, inside]).unwrap();
    let search = sandbox.read_with(options(exclusions));
    assert_eq!(listed(&search), ["kept"]);
    assert_eq!(
        unlisted(&search),
        Unlisted {
            hidden: 1,
            others: 1,
            excluded: 2,
            ..Unlisted::default()
        }
    );
}

#[test]
fn a_folder_holding_an_extension_excluded_is_not_listed() {
    let sandbox = sandbox();
    sandbox.file("folder/deep/keys.kdbx");
    let exclusions = Exclusions::new([PathBuf::from("*.kdbx")]).unwrap();
    let search = sandbox.read_with(options(exclusions));
    assert_eq!(listed(&search), Vec::<String>::new());
    assert_eq!(unlisted(&search).excluded, 1);
}

/// Gives the file `name` another name out of the downloads: excluded there,
/// only its identity tells it here.
fn alias(sandbox: &Sandbox, name: &str) -> PathBuf {
    let alias = sandbox.data.join("alias");
    fs::hard_link(sandbox.file(name), &alias).unwrap();
    alias
}

#[test]
fn a_file_excluded_under_another_path_is_not_listed() {
    let sandbox = sandbox();
    let exclusions = Exclusions::new([alias(&sandbox, "file")]).unwrap();
    let search = sandbox.read_with(options(exclusions));
    assert_eq!(listed(&search), Vec::<String>::new());
    assert_eq!(unlisted(&search).excluded, 1);
}

#[test]
fn a_mount_or_a_folder_holding_one_is_never_read() {
    fn mounts(root: &Path) -> (BTreeSet<PathBuf>, Option<String>) {
        let points = ["mounted", "holding/deep/mounted"].map(|name| root.join(name));
        (points.into(), None)
    }
    let sandbox = sandbox();
    sandbox.file("mounted/file");
    sandbox.file("holding/deep/mounted/file");
    sandbox.file("holding2");
    let search = sandbox.read_on(Machine {
        mounts,
        ..Machine::this()
    });
    assert_eq!(listed(&search), ["holding2"]);
    assert_eq!(
        unlisted(&search),
        Unlisted {
            mounts: 1,
            unverifiable: 1,
            ..Unlisted::default()
        }
    );
}

#[test]
fn nothing_of_another_user_is_listed_nor_a_folder_too_large() {
    let sandbox = sandbox();
    sandbox.file("large/one");
    sandbox.file("large/two");
    sandbox.file("small/one");
    let search = sandbox.read_on(Machine {
        most_entries: 1,
        ..Machine::this()
    });
    assert_eq!(listed(&search), ["small"]);
    assert_eq!(unlisted(&search).unverifiable, 1);
    let search = sandbox.read_on(Machine {
        user: Machine::this().user.map(|user| user + 1),
        ..Machine::this()
    });
    assert_eq!(listed(&search), Vec::<String>::new());
    assert_eq!(unlisted(&search).other_owners, 2);
}

#[test]
fn a_downloads_folder_excluded_is_told_and_not_read() {
    let sandbox = sandbox();
    let file = sandbox.file("file");
    let whole = Exclusions::new([sandbox.downloads.clone()]).unwrap();
    let search = sandbox.read_with(options(whole.clone()));
    assert!(search.report().unwrap().excluded());
    assert_eq!(listed(&search), Vec::<String>::new());
    // Another folder at the path excluded: its path alone tells it.
    fs::rename(&sandbox.downloads, sandbox.data.join("moved")).unwrap();
    fs::create_dir(&sandbox.downloads).unwrap();
    sandbox.file("file");
    let search = sandbox.read_with(options(whole));
    assert!(search.report().unwrap().excluded(), "by its path");
    // Excluded where it lay, then moved here: only its identity tells it, as
    // through a bind mount.
    let elsewhere = sandbox.data.join("moved");
    let moved = Exclusions::new([elsewhere.clone()]).unwrap();
    fs::remove_dir_all(&sandbox.downloads).unwrap();
    fs::rename(&elsewhere, &sandbox.downloads).unwrap();
    let search = sandbox.read_with(options(moved));
    assert!(search.report().unwrap().excluded(), "by its identity");
    let one = Exclusions::new([file]).unwrap();
    let search = sandbox.read_with(options(one));
    assert!(!search.report().unwrap().excluded(), "only a file of it");
}

#[test]
fn a_link_to_the_downloads_folder_is_followed_to_it() {
    let sandbox = sandbox();
    sandbox.file("file");
    let link = sandbox.data.join("link");
    symlink(&sandbox.downloads, &link).unwrap();
    let search = completed(DownloadsSearch::start(&link, options(Exclusions::none())).unwrap());
    assert_eq!(search.report().unwrap().folder(), sandbox.downloads);
    assert!(matches!(
        sandbox.moved(&search, &["file"])[..],
        [TrashResult::Trashed { .. }]
    ));
}

#[test]
fn a_folder_absent_or_closed_starts_no_reading() {
    let sandbox = sandbox();
    let absent = DownloadsSearch::start(&sandbox.path("absent"), options(Exclusions::none()));
    assert!(
        matches!(absent, Err(SearchError::Root { ref error, .. }) if error.kind() == io::ErrorKind::NotFound)
    );
    fs::set_permissions(&sandbox.downloads, fs::Permissions::from_mode(0o000)).unwrap();
    // Root, or a process allowed to read through any permission, reads it.
    let readable = fs::read_dir(&sandbox.downloads).is_ok();
    let closed = DownloadsSearch::start(&sandbox.downloads, options(Exclusions::none()));
    fs::set_permissions(&sandbox.downloads, fs::Permissions::from_mode(0o700)).unwrap();
    if !readable {
        assert!(
            matches!(closed, Err(SearchError::Root { ref error, .. }) if error.kind() == io::ErrorKind::PermissionDenied)
        );
    }
}

/// Reads `names` in the downloads folder, as if it had listed them.
fn read_names(sandbox: &Sandbox, names: &[&str], cancelled: bool) -> Option<DownloadsReport> {
    let opened = crate::listing::open_roots([(sandbox.downloads.as_path(), None)]).unwrap();
    super::search::read(
        &AtomicBool::new(cancelled),
        opened.roots.into_iter().next().unwrap(),
        &opened.directories[0],
        names.iter().map(Into::into).collect(),
        &options(Exclusions::none()),
        Machine::this(),
    )
}

#[test]
fn a_reading_cancelled_gives_no_report() {
    let sandbox = sandbox();
    sandbox.file("file");
    assert!(read_names(&sandbox, &["file"], true).is_none());
}

#[test]
fn what_went_since_the_names_were_read_is_neither_listed_nor_counted() {
    let sandbox = sandbox();
    let report = read_names(&sandbox, &["gone"], false).unwrap();
    assert_eq!(report.downloads(), &[]);
    assert_eq!(report.unlisted(), &Unlisted::default());
}

#[test]
fn what_is_asked_for_goes_whole_to_the_trash_restorable() {
    let sandbox = sandbox();
    sandbox.file("file.pdf");
    sandbox.file("folder/deep/file");
    sandbox.file("folder/other");
    sandbox.file("left");
    let search = sandbox.read();
    let bytes = |name: &str| sandbox.download(&search, name).on_disk();
    let ids = ["folder", "file.pdf"].map(|name| sandbox.download(&search, name).id());
    let receipt = trash(
        search.report().unwrap(),
        &ids,
        &sandbox.bin(),
        &Exclusions::none(),
    );
    assert_eq!(
        results(&receipt),
        ["folder", "file.pdf"].map(|name| TrashResult::Trashed { bytes: bytes(name) })
    );
    assert_eq!(receipt.trashed_bytes(), bytes("folder") + bytes("file.pdf"));
    assert_eq!(receipt.outcomes()[0].id, ids[0]);
    assert_eq!(
        sandbox.trashed(),
        BTreeSet::from(["file.pdf".to_owned(), "folder".to_owned()])
    );
    assert!(sandbox.data.join("Trash/files/folder/deep/file").exists());
    assert!(sandbox.path("left").exists());
    let info = fs::read_to_string(sandbox.data.join("Trash/info/folder.trashinfo")).unwrap();
    let path = format!("Path={}\n", sandbox.path("folder").display());
    assert!(info.contains(&path), "{info}");
}

#[test]
fn a_folder_changed_to_its_deepest_entry_since_the_reading_stays() {
    let sandbox = sandbox();
    let names = ["added", "removed", "written", "replaced", "linked", "gone"];
    for name in names {
        sandbox.file(&format!("{name}/deep/file"));
    }
    let search = sandbox.read();
    sandbox.file("added/deep/new");
    fs::remove_file(sandbox.path("removed/deep/file")).unwrap();
    written_again(&sandbox.path("written/deep/file"));
    let elsewhere = sandbox.data.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    fs::rename(sandbox.path("replaced"), elsewhere.join("replaced")).unwrap();
    sandbox.file("replaced/deep/file");
    fs::rename(sandbox.path("linked"), elsewhere.join("linked")).unwrap();
    symlink(elsewhere.join("linked"), sandbox.path("linked")).unwrap();
    fs::remove_dir_all(sandbox.path("gone")).unwrap();
    let reason = |name: &str| match name {
        "gone" => KeepReason::Gone,
        _ => KeepReason::Changed,
    };
    for name in names {
        assert_eq!(
            sandbox.moved(&search, &[name]),
            [kept(reason(name))],
            "{name}"
        );
    }
    assert!(sandbox.trashed().is_empty());
    assert!(elsewhere.join("linked/deep/file").exists());
}

#[test]
fn an_empty_folder_whose_rights_changed_since_the_reading_stays() {
    let sandbox = sandbox();
    let folder = sandbox.path("empty");
    fs::create_dir(&folder).unwrap();
    let search = sandbox.read();
    std::thread::sleep(TICK);
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        sandbox.moved(&search, &["empty"]),
        [kept(KeepReason::Changed)],
        "its own change says it, no entry does"
    );
}

#[test]
fn a_file_written_replaced_or_removed_since_the_reading_stays() {
    let sandbox = sandbox();
    for name in ["written", "replaced", "removed"] {
        sandbox.file(name);
    }
    let search = sandbox.read();
    written_again(&sandbox.path("written"));
    fs::rename(sandbox.path("replaced"), sandbox.data.join("replaced")).unwrap();
    sandbox.file("replaced");
    fs::remove_file(sandbox.path("removed")).unwrap();
    assert_eq!(
        sandbox.moved(&search, &["written", "replaced", "removed"]),
        [
            kept(KeepReason::Changed),
            kept(KeepReason::Changed),
            kept(KeepReason::Gone),
        ]
    );
    assert!(sandbox.trashed().is_empty());
}

#[test]
fn what_the_user_excludes_since_the_reading_stays() {
    let sandbox = sandbox();
    let file = sandbox.file("file");
    let inside = sandbox.file("folder/deep/file");
    sandbox.file("vault/deep/keys.kdbx");
    let alias = alias(&sandbox, "linked");
    let search = sandbox.read();
    let exclusions = Exclusions::new([file, inside, PathBuf::from("*.kdbx"), alias]).unwrap();
    assert_eq!(
        sandbox.moved_but(&search, &["file", "folder", "vault", "linked"], &exclusions),
        [kept(KeepReason::Excluded); 4]
    );
    assert!(sandbox.trashed().is_empty());
}

#[test]
fn an_identifier_of_another_report_moves_nothing_and_one_asked_twice_goes_once() {
    let sandbox = sandbox();
    sandbox.file("file");
    sandbox.file("other");
    let search = sandbox.read();
    let foreign = sandbox.read();
    let twice = sandbox.download(&search, "file").id();
    let ids = [sandbox.download(&foreign, "other").id(), twice, twice];
    let receipt = trash(
        search.report().unwrap(),
        &ids,
        &sandbox.bin(),
        &Exclusions::none(),
    );
    assert!(matches!(
        results(&receipt)[..],
        [
            TrashResult::Kept(KeepReason::UnknownDownload),
            TrashResult::Trashed { .. }
        ]
    ));
    assert_eq!(sandbox.trashed(), BTreeSet::from(["file".to_owned()]));
}

#[test]
fn nothing_goes_to_the_trash_of_another_disk() {
    // Another filesystem than the temporary folders', when there is one.
    let Ok(other) = tempfile::tempdir_in("/dev/shm") else {
        eprintln!("skipped: no other filesystem");
        return;
    };
    let sandbox = sandbox();
    sandbox.file("file");
    let bin = Trash::in_folder(other.path()).unwrap();
    if bin.device() == sandbox.bin().device() {
        eprintln!("skipped: the temporary folders are on it");
        return;
    }
    let search = sandbox.read();
    let report = search.report().unwrap();
    assert!(!report.lies_on(&bin));
    let ids = [sandbox.download(&search, "file").id()];
    // Changed too: the disk is told first, nothing is read on it.
    written_again(&sandbox.path("file"));
    let receipt = trash(report, &ids, &bin, &Exclusions::none());
    assert_eq!(results(&receipt), [kept(KeepReason::OtherDevice)]);
    assert!(sandbox.path("file").exists());
}

#[test]
fn what_is_read_again_in_the_trash_is_the_download_only_by_what_it_is() {
    let sandbox = sandbox();
    let file = sandbox.file("file");
    sandbox.file("folder/file");
    let other = sandbox.path("other");
    fs::create_dir(&other).unwrap();
    let search = sandbox.read();
    let status = |name: &str| {
        let directory = Directory::open(&sandbox.downloads).unwrap();
        directory.status_of(name.as_ref()).unwrap()
    };
    let folder = sandbox.download(&search, "folder");
    assert!(folder.is_moved(&status("folder")));
    assert!(!folder.is_moved(&status("other")), "another folder");
    let as_file = EntryStatus {
        kind: status("file").kind,
        ..status("folder")
    };
    assert!(!folder.is_moved(&as_file), "no folder any more");
    let download = sandbox.download(&search, "file");
    assert!(download.is_moved(&status("file")));
    fs::write(&file, "grown since").unwrap();
    assert!(!download.is_moved(&status("file")), "written meanwhile");
}

#[test]
fn a_move_waits_for_another_tool_s() {
    let sandbox = Arc::new(sandbox());
    sandbox.file("file");
    let search = Arc::new(sandbox.read());
    let held = crate::trashing::one_at_a_time();
    let mover = {
        let (sandbox, search) = (Arc::clone(&sandbox), Arc::clone(&search));
        std::thread::spawn(move || sandbox.moved(&search, &["file"]))
    };
    std::thread::sleep(Duration::from_millis(50));
    assert!(sandbox.path("file").exists(), "it waits for the other");
    drop(held);
    assert!(matches!(
        mover.join().unwrap()[..],
        [TrashResult::Trashed { .. }]
    ));
}
