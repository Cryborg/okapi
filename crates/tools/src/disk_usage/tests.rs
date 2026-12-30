//! Analyses of real temporary folders, their sizes checked against a plain
//! walk by path.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use okapi_platform::{Device, Mount, MountClass, MountList};

use super::*;

/// How long a test waits for an analysis: a deadlock fails, it never hangs.
const WAIT: Duration = Duration::from_secs(20);
const BLOCK: usize = 4096;

fn threads(count: usize) -> std::num::NonZeroUsize {
    std::num::NonZeroUsize::new(count).unwrap()
}

/// A file of `blocks` blocks of data that does not compress.
fn file(path: &Path, blocks: usize) -> PathBuf {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut state: u32 = 0x9E37_79B9 ^ u32::try_from(blocks).unwrap();
    let data: Vec<u8> = (0..blocks * BLOCK)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state.to_le_bytes()[0]
        })
        .collect();
    fs::write(path, data).unwrap();
    path.to_path_buf()
}

/// What `root` takes, read by path without following a link: every entry
/// below it and itself, a file of several names counted once.
fn oracle(root: &Path) -> Size {
    let mut seen = BTreeSet::new();
    let mut total = Size::default();
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        let metadata = fs::symlink_metadata(&path).unwrap();
        if metadata.is_dir() {
            total.add(Size {
                allocated: metadata.blocks() * 512,
                apparent: metadata.size(),
                files: 0,
            });
            for entry in fs::read_dir(&path).unwrap() {
                pending.push(entry.unwrap().path());
            }
            continue;
        }
        let first = metadata.nlink() == 1 || seen.insert((metadata.dev(), metadata.ino()));
        total.add(Size {
            allocated: if first { metadata.blocks() * 512 } else { 0 },
            apparent: if first { metadata.size() } else { 0 },
            files: 1,
        });
    }
    total
}

/// The analysis of `root`, run to its end, far within the wait: a thread
/// never told of the end shows as a slow test, not a passing one.
fn analyzed(root: &Path, count: usize) -> UsageScan {
    let started = Instant::now();
    let scan = UsageScan::start(root, threads(count), Extent::Disk).unwrap();
    assert_eq!(scan.wait(WAIT), Some(Outcome::Complete));
    assert!(started.elapsed() < WAIT / 4, "{:?}", started.elapsed());
    scan
}

/// No table of mounts.
fn no_mounts(_root: &Path) -> MountList {
    MountList::default()
}

/// A mount of `filesystem`, its device `minor`, showing the folder `root` of
/// it at `point`.
fn mount(filesystem: &str, minor: u32, root: &str, point: PathBuf) -> Mount {
    Mount {
        id: 1,
        device: Device { major: 0, minor },
        root: root.into(),
        mount_point: point,
        filesystem: filesystem.to_owned(),
        source: "/dev/sda".to_owned(),
        class: MountClass::Block,
    }
}

fn mounted(mounts: Vec<Mount>) -> MountList {
    MountList {
        mounts,
        malformed: 0,
    }
}

/// The analysis of `root` with `hook` before each folder read, to its end.
fn hooked(root: &Path, count: usize, hook: fn(&Path) -> bool) -> UsageScan {
    let scan =
        UsageScan::start_with(root, threads(count), Extent::Disk, no_mounts, Some(hook)).unwrap();
    assert_eq!(scan.wait(WAIT), Some(Outcome::Complete));
    scan
}

/// The directory at `names` below the root.
fn find(scan: &UsageScan, names: &[&str]) -> Entry {
    let mut entry = scan.view(NodeId::ROOT).unwrap().directory;
    for name in names {
        entry = scan
            .view(entry.id)
            .unwrap()
            .children
            .into_iter()
            .find(|child| child.name == OsStr::new(name))
            .unwrap_or_else(|| panic!("no {name}"));
    }
    entry
}

#[test]
fn what_a_folder_takes_is_summed_at_every_level() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    file(&root.join("a/x"), 3);
    file(&root.join("a/b/y"), 5);
    file(&root.join("z"), 1);
    let sparse = fs::File::create(root.join("sparse")).unwrap();
    sparse.set_len(10 << 20).unwrap();
    let scan = analyzed(root, 4);
    let total = scan.view(NodeId::ROOT).unwrap().directory;
    assert_eq!(total.total, oracle(root));
    assert!(!total.partial);
    assert_eq!(total.total.files, 4);
    assert!(total.total.apparent >= 10 << 20);
    assert!(
        total.total.allocated < 1 << 20,
        "the sparse file takes little"
    );
    assert_eq!(find(&scan, &["a"]).total, oracle(&root.join("a")));
    let a = fs::symlink_metadata(root.join("a")).unwrap();
    assert_eq!(
        scan.identity(find(&scan, &["a"]).id),
        Some(okapi_platform::FileIdentity::new(a.dev(), a.ino()))
    );
    assert_eq!(find(&scan, &["a", "b"]).total, oracle(&root.join("a/b")));
    assert_eq!(scan.progress().files, 4);
    assert_eq!(scan.progress().directories, 3);
    assert_eq!(scan.progress().allocated, total.total.allocated);
}

#[test]
fn a_file_of_several_names_is_counted_once_in_the_first_folder_whatever_the_threads() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let shared = file(&root.join("d0/shared"), 768);
    file(&root.join("d0/witness"), 256);
    for index in 1..40 {
        let directory = root.join(format!("d{index}"));
        fs::create_dir(&directory).unwrap();
        fs::hard_link(&shared, directory.join("shared")).unwrap();
    }
    for _ in 0..5 {
        let scan = analyzed(root, 4);
        assert_eq!(
            scan.view(NodeId::ROOT).unwrap().directory.total,
            oracle(root)
        );
        let counters: Vec<(NodeId, Option<NodeId>)> = scan
            .view(NodeId::ROOT)
            .unwrap()
            .children
            .iter()
            .map(|child| {
                let (files, _) = scan.files(child.id).unwrap();
                let shared = files.iter().find(|file| file.name == "shared").unwrap();
                (child.id, shared.counted_in)
            })
            .collect();
        let unmarked: Vec<NodeId> = counters
            .iter()
            .filter(|(_, counted_in)| counted_in.is_none())
            .map(|(id, _)| *id)
            .collect();
        assert_eq!(unmarked, [find(&scan, &["d0"]).id], "the name counted");
        assert!(
            counters
                .iter()
                .all(|(_, counted_in)| counted_in.is_none_or(|counter| counter == unmarked[0])),
            "every other name points to it"
        );
    }
}

#[test]
fn a_link_is_never_followed() {
    let temporary = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    file(&elsewhere.path().join("big"), 1280);
    let root = temporary.path();
    file(&root.join("small"), 1);
    symlink(elsewhere.path(), root.join("link")).unwrap();
    let scan = analyzed(root, 2);
    let total = scan.view(NodeId::ROOT).unwrap().directory.total;
    assert_eq!(total, oracle(root));
    assert!(total.allocated < 1 << 20);
    assert_eq!(
        scan.view(NodeId::ROOT).unwrap().children,
        Vec::<Entry>::new()
    );
    let (files, _) = scan.files(NodeId::ROOT).unwrap();
    assert!(
        files
            .iter()
            .any(|file| file.name == "link" && file.kind == FileKind::Link)
    );
}

#[test]
fn an_unreadable_folder_leaves_its_ancestors_partial() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    file(&root.join("a/closed/inside"), 4);
    file(&root.join("a/open"), 1);
    let closed = root.join("a/closed");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&closed).is_ok() {
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
        eprintln!("skipped: root reads every folder");
        return;
    }
    let scan = analyzed(root, 2);
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(scan.progress().unreadable, 1);
    assert!(scan.settled());
    let entry = find(&scan, &["a", "closed"]);
    assert_eq!(
        entry.state,
        NodeState::Unreadable(std::io::ErrorKind::PermissionDenied)
    );
    assert!(entry.partial);
    assert!(find(&scan, &["a"]).partial);
    assert!(scan.view(NodeId::ROOT).unwrap().directory.partial);
    assert_eq!(scan.view(NodeId::ROOT).unwrap().directory.total.files, 1);
}

#[test]
fn a_mount_point_is_never_entered() {
    let Ok(list) = okapi_platform::mounts() else {
        eprintln!("skipped: no mount table");
        return;
    };
    let cgroup = Path::new("/sys/fs/cgroup");
    if !list.mounts.iter().any(|mount| mount.mount_point == cgroup) {
        eprintln!("skipped: no cgroup mount");
        return;
    }
    let scan = analyzed(Path::new("/sys/fs"), 2);
    let entry = find(&scan, &["cgroup"]);
    assert_eq!(entry.state, NodeState::OtherMount);
    assert_eq!(entry.total, Size::default());
    assert_eq!(scan.view(entry.id).unwrap().children, Vec::<Entry>::new());
}

/// The folder `listed` of the tests below, said a mount point by the table.
fn listed_mount(root: &Path) -> MountList {
    mounted(vec![mount("ext4", 1, "/", root.join("listed"))])
}

#[test]
fn a_mount_point_of_the_table_is_never_read() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    file(&root.join("kept"), 1);
    // `listed` a link: read, it would count as one entry.
    let elsewhere = tempfile::tempdir().unwrap();
    symlink(elsewhere.path(), root.join("listed")).unwrap();
    let scan = UsageScan::start_with(root, threads(2), Extent::Disk, listed_mount, None).unwrap();
    assert_eq!(scan.wait(WAIT), Some(Outcome::Complete));
    let entry = find(&scan, &["listed"]);
    assert_eq!(entry.state, NodeState::OtherMount);
    assert_eq!(scan.view(NodeId::ROOT).unwrap().directory.total.files, 1);
    let (files, _) = scan.files(NodeId::ROOT).unwrap();
    assert!(files.iter().all(|file| file.name != "listed"), "never read");
    assert!(
        matches!(scan.files(entry.id), Err(FilesError::NotRead)),
        "a mount is never opened"
    );
}

/// The table says the root a mount point too.
fn root_mounted(root: &Path) -> MountList {
    mounted(vec![mount("ext4", 1, "/", root.to_path_buf())])
}

#[test]
fn a_root_that_is_a_mount_point_is_read() {
    let temporary = tempfile::tempdir().unwrap();
    file(&temporary.path().join("f"), 1);
    let scan = UsageScan::start_with(
        temporary.path(),
        threads(1),
        Extent::Disk,
        root_mounted,
        None,
    )
    .unwrap();
    assert_eq!(scan.wait(WAIT), Some(Outcome::Complete));
    let root = scan.view(NodeId::ROOT).unwrap().directory;
    assert_eq!(root.state, NodeState::Read);
    assert_eq!(root.total.files, 1);
}

/// Panics on reading the folder `boom`.
fn boom(path: &Path) -> bool {
    assert!(
        path.file_name() != Some(OsStr::new("boom")),
        "a panic, for the test"
    );
    false
}

/// On reading a folder of the folder `root`, does `change` to every other
/// folder of it.
fn to_siblings(path: &Path, change: fn(&Path)) {
    let Some(parent) = path.parent() else {
        return;
    };
    if parent.file_name() != Some(OsStr::new("root")) {
        return;
    }
    for entry in fs::read_dir(parent).unwrap() {
        let sibling = entry.unwrap().path();
        if sibling != path && sibling.is_dir() && !sibling.is_symlink() {
            change(&sibling);
        }
    }
}

fn remove_siblings(path: &Path) -> bool {
    to_siblings(path, |sibling| fs::remove_dir_all(sibling).unwrap());
    false
}

static REPLACED: AtomicBool = AtomicBool::new(false);

/// Once, on reading a first folder of `root`, moves `folder`, `file` and
/// `link` away and puts in their place a new folder, a file and a link to
/// the full folder moved away.
fn replace_siblings(path: &Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    if parent.file_name() != Some(OsStr::new("root")) || REPLACED.swap(true, Ordering::SeqCst) {
        return false;
    }
    for name in ["folder", "file", "link"] {
        let sibling = parent.join(name);
        if sibling == path {
            continue;
        }
        let away = parent.join(format!("{name}.away"));
        fs::rename(&sibling, &away).unwrap();
        match name {
            "folder" => fs::create_dir(&sibling).unwrap(),
            "file" => fs::write(&sibling, b"x").unwrap(),
            _ => symlink(&away, &sibling).unwrap(),
        }
    }
    false
}

/// Cancels the analysis as it reads the folder `root`, before any entry.
fn cancel_at_root(path: &Path) -> bool {
    path.file_name() == Some(OsStr::new("root"))
}

/// The root once the thread reading it when the analysis was cancelled has
/// written it: `wait` says the end at once, the thread finishes its folder.
fn settled_root(scan: &UsageScan) -> Entry {
    let started = Instant::now();
    loop {
        let root = scan.view(NodeId::ROOT).unwrap().directory;
        if root.state != NodeState::Pending || started.elapsed() > WAIT {
            return root;
        }
        std::thread::yield_now();
    }
}

#[test]
fn a_folder_replaced_during_the_analysis_is_a_doubt_and_never_followed() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("root");
    for name in ["folder", "file", "link"] {
        file(&root.join(name).join("inside"), 8);
    }
    let scan = hooked(&root, 1, replace_siblings);
    let view = scan.view(NodeId::ROOT).unwrap();
    assert!(view.directory.partial, "{view:?}");
    let read: Vec<&Entry> = view
        .children
        .iter()
        .filter(|child| child.state == NodeState::Read)
        .collect();
    assert_eq!(read.len(), 1, "only the first folder read: {view:?}");
    assert_eq!(view.directory.total.files, 1, "nothing moved away counted");
    assert_eq!(view.children.len(), 3);
    for name in ["folder", "file", "link"] {
        let replaced = view.children.iter().find(|child| child.name == name);
        if let Some(replaced) = replaced.filter(|child| child.state != NodeState::Read) {
            assert_eq!(replaced.state, NodeState::Changed, "{name}");
        }
    }
    for child in view
        .children
        .iter()
        .filter(|child| child.state != NodeState::Read)
    {
        assert!(child.partial, "a replaced folder is a doubt: {child:?}");
    }
}

#[test]
fn a_cancellation_in_the_middle_of_a_folder_leaves_it_partial() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("root");
    for name in ["a", "b", "c"] {
        file(&root.join(name), 1);
    }
    let scan = UsageScan::start_with(
        &root,
        threads(1),
        Extent::Disk,
        no_mounts,
        Some(cancel_at_root),
    )
    .unwrap();
    assert_eq!(scan.wait(WAIT), Some(Outcome::Cancelled));
    let root_entry = settled_root(&scan);
    assert_eq!(root_entry.state, NodeState::Read);
    assert!(root_entry.partial, "cut short");
    assert_eq!(root_entry.total.files, 0);
}

#[test]
fn the_files_of_a_folder_cut_short_never_read_a_mount_point() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("root");
    file(&root.join("kept"), 1);
    // `listed`, said a mount point by the table, a link: read, it would be
    // listed as one.
    let elsewhere = tempfile::tempdir().unwrap();
    symlink(elsewhere.path(), root.join("listed")).unwrap();
    let scan = UsageScan::start_with(
        &root,
        threads(1),
        Extent::Disk,
        listed_mount,
        Some(cancel_at_root),
    )
    .unwrap();
    assert_eq!(scan.wait(WAIT), Some(Outcome::Cancelled));
    assert_eq!(settled_root(&scan).state, NodeState::Read);
    let (files, _) = scan.files(NodeId::ROOT).unwrap();
    let names: Vec<&OsStr> = files.iter().map(|file| file.name.as_os_str()).collect();
    assert_eq!(names, [OsStr::new("kept")]);
}

/// How many threads are reading `x` or `y` at once, and whether two did.
static INSIDE: AtomicUsize = AtomicUsize::new(0);
static MET: AtomicBool = AtomicBool::new(false);

/// Holds the reading of `x` and `y` until both are read at once (or a
/// quarter of the wait passed).
fn meet(path: &Path) -> bool {
    if !matches!(path.file_name().and_then(OsStr::to_str), Some("x" | "y")) {
        return false;
    }
    INSIDE.fetch_add(1, Ordering::SeqCst);
    let started = Instant::now();
    while started.elapsed() < WAIT / 4 {
        if INSIDE.load(Ordering::SeqCst) >= 2 {
            MET.store(true, Ordering::SeqCst);
            break;
        }
        std::thread::yield_now();
    }
    false
}

#[test]
fn two_threads_meeting_one_file_of_two_names_count_it_once() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    // Many names in each, so that a check then an insertion apart would
    // race on one of them.
    fs::create_dir(root.join("y")).unwrap();
    for index in 0..500 {
        let shared = file(&root.join(format!("x/n{index}")), 1);
        fs::hard_link(&shared, root.join(format!("y/n{index}"))).unwrap();
    }
    let scan = hooked(root, 2, meet);
    assert!(MET.load(Ordering::SeqCst), "both folders read at once");
    assert_eq!(
        scan.view(NodeId::ROOT).unwrap().directory.total,
        oracle(root)
    );
}

#[test]
fn a_folder_removed_before_its_reading_leaves_no_doubt() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("root");
    for name in ["a", "b", "c"] {
        file(&root.join(name).join("f"), 1);
    }
    let scan = UsageScan::start_with(
        &root,
        threads(1),
        Extent::Disk,
        no_mounts,
        Some(remove_siblings),
    )
    .unwrap();
    assert_eq!(scan.wait(WAIT), Some(Outcome::Complete));
    let view = scan.view(NodeId::ROOT).unwrap();
    let gone = view
        .children
        .iter()
        .filter(|child| child.state == NodeState::Gone)
        .count();
    assert_eq!(gone, 2, "{view:?}");
    assert!(!view.directory.partial, "a folder gone is no doubt");
}

#[test]
fn a_panic_in_a_thread_leaves_one_folder_unread_and_the_analysis_ends() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    file(&root.join("boom/lost"), 1);
    file(&root.join("fine/kept"), 1);
    let scan =
        UsageScan::start_with(root, threads(1), Extent::Disk, no_mounts, Some(boom)).unwrap();
    assert_eq!(scan.wait(WAIT), Some(Outcome::Complete));
    assert_eq!(
        find(&scan, &["boom"]).state,
        NodeState::Unreadable(std::io::ErrorKind::Other)
    );
    assert_eq!(find(&scan, &["fine"]).total.files, 1);
}

#[test]
fn a_cancellation_after_the_end_changes_nothing() {
    let temporary = tempfile::tempdir().unwrap();
    file(&temporary.path().join("f"), 1);
    let scan = analyzed(temporary.path(), 1);
    scan.cancel();
    assert_eq!(scan.wait(WAIT), Some(Outcome::Complete));
    assert!(!scan.is_cancelled());
}

#[test]
fn two_names_of_one_file_in_one_folder_count_once() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let first = file(&root.join("first"), 3);
    fs::hard_link(&first, root.join("second")).unwrap();
    let scan = analyzed(root, 1);
    assert_eq!(
        scan.view(NodeId::ROOT).unwrap().directory.total,
        oracle(root)
    );
    let (files, _) = scan.files(NodeId::ROOT).unwrap();
    let counted: Vec<(&OsStr, Option<NodeId>)> = files
        .iter()
        .map(|file| (file.name.as_os_str(), file.counted_in))
        .collect();
    assert_eq!(
        counted,
        [
            (OsStr::new("first"), None),
            (OsStr::new("second"), Some(NodeId::ROOT))
        ],
        "the first name counted, the other points here"
    );
}

#[test]
fn a_folder_replaced_since_the_analysis_is_not_listed() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    file(&root.join("old/f"), 1);
    let scan = analyzed(root, 1);
    let old = find(&scan, &["old"]);
    assert_eq!(scan.files(old.id).unwrap().0.len(), 1, "read again before");
    fs::rename(root.join("old"), root.join("moved")).unwrap();
    file(&root.join("old/other"), 1);
    assert!(matches!(scan.files(old.id), Err(FilesError::Changed)));
}

#[test]
fn a_folder_removed_since_the_analysis_is_said_gone() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    file(&root.join("old/f"), 1);
    let scan = analyzed(root, 1);
    let old = find(&scan, &["old"]);
    fs::remove_dir_all(root.join("old")).unwrap();
    assert!(matches!(scan.files(old.id), Err(FilesError::Gone)));
}

#[test]
fn a_root_replaced_since_the_analysis_is_not_listed() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("root");
    file(&root.join("f"), 1);
    file(&root.join("sub/g"), 1);
    let scan = analyzed(&root, 1);
    let sub = find(&scan, &["sub"]);
    fs::rename(&root, temporary.path().join("moved")).unwrap();
    file(&root.join("sub/g"), 1);
    assert!(matches!(scan.files(NodeId::ROOT), Err(FilesError::Changed)));
    assert!(matches!(scan.files(sub.id), Err(FilesError::Changed)));
}

/// `root/sub/listed` said a mount point by the table.
fn nested_mount(root: &Path) -> MountList {
    mounted(vec![mount("ext4", 1, "/", root.join("sub/listed"))])
}

/// Cancels the analysis as it reads the folder `sub`.
fn cancel_at_sub(path: &Path) -> bool {
    path.file_name() == Some(OsStr::new("sub"))
}

#[test]
fn the_files_of_a_nested_folder_cut_short_never_read_a_mount_point() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    file(&root.join("sub/kept"), 1);
    let elsewhere = tempfile::tempdir().unwrap();
    symlink(elsewhere.path(), root.join("sub/listed")).unwrap();
    let scan = UsageScan::start_with(
        root,
        threads(1),
        Extent::Disk,
        nested_mount,
        Some(cancel_at_sub),
    )
    .unwrap();
    assert_eq!(scan.wait(WAIT), Some(Outcome::Cancelled));
    let started = Instant::now();
    let sub = loop {
        let sub = find(&scan, &["sub"]);
        if sub.state != NodeState::Pending || started.elapsed() > WAIT {
            break sub;
        }
        std::thread::yield_now();
    };
    assert_eq!(
        scan.path(sub.id),
        Some(root.canonicalize().unwrap().join("sub"))
    );
    let (files, _) = scan.files(sub.id).unwrap();
    let names: Vec<&OsStr> = files.iter().map(|file| file.name.as_os_str()).collect();
    assert_eq!(names, [OsStr::new("kept")]);
}

#[test]
fn a_folder_made_since_the_analysis_is_no_file_of_it() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    file(&root.join("f"), 1);
    let scan = analyzed(root, 1);
    fs::create_dir(root.join("new")).unwrap();
    let (files, _) = scan.files(NodeId::ROOT).unwrap();
    let names: Vec<&OsStr> = files.iter().map(|file| file.name.as_os_str()).collect();
    assert_eq!(names, [OsStr::new("f")]);
}

#[test]
fn the_files_of_a_root_that_is_a_mount_point_are_read() {
    let cgroup = Path::new("/sys/fs/cgroup");
    if okapi_platform::mount_root(cgroup).ok().flatten() != Some(true) {
        eprintln!("skipped: no cgroup mount");
        return;
    }
    let scan = analyzed(cgroup, 2);
    assert!(scan.files(NodeId::ROOT).is_ok());
}

#[test]
fn a_mount_missed_by_the_table_is_still_never_entered() {
    let dev = Path::new("/dev");
    let Some(mounted) = ["pts", "shm", "mqueue", "hugepages"]
        .into_iter()
        .find(|name| okapi_platform::mount_root(&dev.join(name)).ok().flatten() == Some(true))
    else {
        eprintln!("skipped: no mount under /dev");
        return;
    };
    let scan = UsageScan::start_with(dev, threads(2), Extent::Disk, no_mounts, None).unwrap();
    assert_eq!(scan.wait(WAIT), Some(Outcome::Complete));
    let entry = find(&scan, &[mounted]);
    assert_eq!(entry.state, NodeState::OtherMount);
    assert_eq!(entry.total, Size::default());
    assert_eq!(scan.view(entry.id).unwrap().children, Vec::<Entry>::new());
}

#[test]
fn a_folder_whose_parent_was_replaced_is_not_listed() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    file(&root.join("a/b/f"), 1);
    let scan = analyzed(root, 1);
    let b = find(&scan, &["a", "b"]);
    // `b` itself, moved into a new `a`: only its parent changed.
    fs::rename(root.join("a"), root.join("a.old")).unwrap();
    fs::create_dir(root.join("a")).unwrap();
    fs::rename(root.join("a.old/b"), root.join("a/b")).unwrap();
    assert!(matches!(scan.files(b.id), Err(FilesError::Changed)));
}

#[test]
fn a_folder_whose_parent_was_removed_is_said_gone() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    file(&root.join("a/b/f"), 1);
    let scan = analyzed(root, 1);
    let b = find(&scan, &["a", "b"]);
    fs::remove_dir_all(root.join("a")).unwrap();
    assert!(matches!(scan.files(b.id), Err(FilesError::Gone)));
}

#[test]
fn a_root_removed_since_the_analysis_is_said_gone() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("root");
    file(&root.join("sub/f"), 1);
    let scan = analyzed(&root, 1);
    let sub = find(&scan, &["sub"]);
    fs::remove_dir_all(&root).unwrap();
    assert!(matches!(scan.files(NodeId::ROOT), Err(FilesError::Gone)));
    assert!(matches!(scan.files(sub.id), Err(FilesError::Gone)));
}

#[test]
fn a_root_reached_through_a_link_since_the_analysis_is_not_listed() {
    let temporary = tempfile::tempdir().unwrap();
    let base = temporary.path().join("base");
    let root = base.join("root");
    file(&root.join("sub/f"), 1);
    let scan = analyzed(&root, 1);
    let sub = find(&scan, &["sub"]);
    assert!(scan.files(sub.id).is_ok(), "read again before");
    // The very root, its parent moved and its old path now a link to it.
    fs::rename(&base, temporary.path().join("moved")).unwrap();
    symlink(temporary.path().join("moved"), &base).unwrap();
    assert!(matches!(scan.files(NodeId::ROOT), Err(FilesError::Changed)));
    assert!(matches!(scan.files(sub.id), Err(FilesError::Changed)));
}

#[test]
fn a_folder_the_system_refuses_on_the_way_is_a_refusal() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    file(&root.join("a/b/f"), 1);
    let scan = analyzed(root, 1);
    let b = find(&scan, &["a", "b"]);
    let closed = root.join("a");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    let files = scan.files(b.id);
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
    if files.is_ok() {
        eprintln!("skipped: root reads every folder");
        return;
    }
    assert!(
        matches!(
            files,
            Err(FilesError::Io(ref error)) if error.kind() == std::io::ErrorKind::PermissionDenied
        ),
        "{files:?}"
    );
}

#[test]
fn the_files_of_a_folder_are_read_again_largest_first() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    file(&root.join("f/small"), 1);
    file(&root.join("f/large"), 6);
    let odd = OsStr::from_bytes(b"caf\xe9");
    file(&root.join("f").join(odd), 3);
    file(&root.join("f/sub/inner"), 2);
    // Of one size, by name; the sparse one, large but taking little, last.
    file(&root.join("f/tie-b"), 2);
    file(&root.join("f/tie-a"), 2);
    fs::File::create(root.join("f/sparse"))
        .unwrap()
        .set_len(10 << 20)
        .unwrap();
    let scan = analyzed(root, 2);
    let folder = find(&scan, &["f"]);
    let (files, unreadable) = scan.files(folder.id).unwrap();
    assert_eq!(unreadable, 0);
    let names: Vec<&OsStr> = files.iter().map(|file| file.name.as_os_str()).collect();
    assert_eq!(
        names,
        [
            OsStr::new("large"),
            odd,
            OsStr::new("tie-a"),
            OsStr::new("tie-b"),
            OsStr::new("small"),
            OsStr::new("sparse")
        ]
    );
    assert!(
        files
            .iter()
            .all(|file| file.kind == FileKind::File && file.counted_in.is_none())
    );
    // The folder swapped for a link since: never followed.
    let sub = find(&scan, &["f", "sub"]);
    fs::rename(root.join("f/sub"), root.join("moved")).unwrap();
    symlink(root.join("moved"), root.join("f/sub")).unwrap();
    assert!(matches!(scan.files(sub.id), Err(FilesError::Changed)));
}

#[test]
fn one_thread_or_eight_find_the_same_and_a_deep_chain_ends() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    for index in 0..300 {
        file(
            &root.join(format!("d{}/d{index}/f", index % 17)),
            index % 3 + 1,
        );
    }
    let one = analyzed(root, 1)
        .view(NodeId::ROOT)
        .unwrap()
        .directory
        .total;
    let eight = analyzed(root, 8)
        .view(NodeId::ROOT)
        .unwrap()
        .directory
        .total;
    assert_eq!(one, oracle(root));
    assert_eq!(eight, one);

    let deep = tempfile::tempdir().unwrap();
    let mut path = deep.path().to_path_buf();
    for _ in 0..300 {
        path.push("d");
    }
    file(&path.join("bottom"), 1);
    let scan = analyzed(deep.path(), 1);
    assert_eq!(
        scan.view(NodeId::ROOT).unwrap().directory.total,
        oracle(deep.path())
    );
    assert_eq!(scan.progress().directories, 301);
}

#[test]
fn a_root_that_is_a_file_is_refused_and_a_link_is_followed_there_only() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let plain = file(&root.join("plain"), 1);
    fs::create_dir(root.join("folder")).unwrap();
    symlink(root.join("folder"), root.join("link")).unwrap();
    assert!(matches!(
        UsageScan::start(&plain, threads(1), Extent::Disk),
        Err(ScanError::Root(_))
    ));
    // Given by its link, the folder is analyzed where it is.
    let scan = analyzed(&root.join("link"), 1);
    assert_eq!(scan.root(), root.join("folder").canonicalize().unwrap());
}

/// The folder `names` of `scan` read again and put in its place.
fn read_again(scan: &UsageScan, names: &[&str]) {
    let of = find(scan, names).id;
    let again = scan
        .read_again(of, threads(4), &AtomicBool::new(false))
        .unwrap();
    assert!(scan.replace(again));
}

/// Every folder of `scan` holds what the disk does.
fn assert_as_the_disk(scan: &UsageScan, root: &Path) {
    let mut waiting = vec![(NodeId::ROOT, root.to_path_buf())];
    while let Some((id, path)) = waiting.pop() {
        let view = scan.view(id).unwrap();
        assert!(!view.directory.partial, "{}", path.display());
        let files: Vec<PathBuf> = fs::read_dir(&path)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_dir())
            .collect();
        assert_eq!(view.children.len(), files.len(), "{}", path.display());
        for child in view.children {
            waiting.push((child.id, path.join(&child.name)));
        }
    }
    assert_eq!(
        scan.view(NodeId::ROOT).unwrap().directory.total,
        oracle(root)
    );
}

#[test]
fn a_folder_read_again_is_as_a_whole_analysis_would_find_it() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let shared = file(&root.join("m/deep/shared"), 5);
    for name in ["a", "z"] {
        fs::create_dir(root.join(name)).unwrap();
        fs::hard_link(&shared, root.join(name).join("shared")).unwrap();
    }
    file(&root.join("m/removed/f"), 7);
    file(&root.join("m/deep/f"), 3);
    let scan = analyzed(root, 4);
    let before = scan.view(NodeId::ROOT).unwrap();

    fs::remove_dir_all(root.join("m/removed")).unwrap();
    file(&root.join("m/new/deeper/f"), 9);
    file(&root.join("m/deep/f"), 30);
    let again = scan
        .read_again(find(&scan, &["m"]).id, threads(4), &AtomicBool::new(false))
        .unwrap();
    assert_eq!(scan.view(NodeId::ROOT).unwrap(), before, "not before");
    assert!(scan.replace(again));
    assert_as_the_disk(&scan, root);
    let whole = analyzed(root, 4);
    for names in [&["a"][..], &["m"], &["m", "deep"], &["m", "new"], &["z"]] {
        assert_eq!(
            find(&scan, names).total,
            find(&whole, names).total,
            "{names:?}"
        );
    }

    // The name counted goes, then the next one: read again one by one.
    for (name, counter) in [("a", &["m", "deep"][..]), ("m", &["z"])] {
        let gone = root.join(name).join(if name == "m" { "deep" } else { "" });
        fs::remove_file(gone.join("shared")).unwrap();
        read_again(&scan, &[name]);
        assert_as_the_disk(&scan, root);
        assert_eq!(
            find(&scan, counter).total,
            find(&analyzed(root, 4), counter).total
        );
    }
    // The files of a folder below the one read again are read as before.
    let (files, _) = scan.files(find(&scan, &["m", "new", "deeper"]).id).unwrap();
    assert_eq!(files.len(), 1);
}

#[test]
fn a_file_of_two_names_with_one_gone_is_counted_once_where_the_other_is() {
    for (gone, left) in [("a", "b"), ("b", "a")] {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        let shared = file(&root.join("a/shared"), 50);
        fs::create_dir(root.join("b")).unwrap();
        fs::hard_link(&shared, root.join("b/shared")).unwrap();
        let scan = analyzed(root, 2);
        fs::remove_file(root.join(gone).join("shared")).unwrap();
        // The folder of the name gone, not read again, still tells that name
        // in its files.
        read_again(&scan, &[left]);
        let whole = analyzed(root, 2);
        for names in [&[][..], &["a"], &["b"]] {
            assert_eq!(
                find(&scan, names).total.allocated,
                find(&whole, names).total.allocated,
                "{gone} gone: {names:?}"
            );
        }
    }
}

#[test]
fn both_names_of_a_file_in_the_folder_read_again_are_known() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let shared = file(&root.join("m/a/shared"), 50);
    fs::create_dir(root.join("m/b")).unwrap();
    fs::hard_link(&shared, root.join("m/b/shared")).unwrap();
    fs::create_dir(root.join("a")).unwrap();
    fs::hard_link(&shared, root.join("a/shared")).unwrap();
    let scan = analyzed(root, 2);
    // The one outside goes, `a` not read again: the two left are all.
    fs::remove_file(root.join("a/shared")).unwrap();
    read_again(&scan, &["m"]);
    let whole = analyzed(root, 2);
    for name in ["a", "m"] {
        assert_eq!(
            find(&scan, &[name]).total.allocated,
            find(&whole, &[name]).total.allocated,
            "{name}"
        );
    }
    read_again(&scan, &["a"]);
    assert_as_the_disk(&scan, root);
    fs::remove_file(&shared).unwrap();
    read_again(&scan, &["m", "a"]);
    assert_as_the_disk(&scan, root);
}

/// The folder `held` is being read, and may end.
static HELD: AtomicBool = AtomicBool::new(false);
static RELEASED: AtomicBool = AtomicBool::new(false);

fn hold_held(path: &Path) -> bool {
    if path.file_name() == Some(OsStr::new("held")) {
        HELD.store(true, Ordering::SeqCst);
        hold_until(&RELEASED);
    }
    false
}

#[test]
fn nothing_is_read_again_while_a_thread_of_the_analysis_stopped_still_reads() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    file(&root.join("held/f"), 1);
    let scan =
        UsageScan::start_with(root, threads(1), Extent::Disk, no_mounts, Some(hold_held)).unwrap();
    hold_until(&HELD);
    scan.cancel();
    let again = || scan.read_again(NodeId::ROOT, threads(1), &AtomicBool::new(false));
    assert!(matches!(again(), Err(AgainError::Unsettled)));
    RELEASED.store(true, Ordering::SeqCst);
    let started = Instant::now();
    while !scan.settled() && started.elapsed() < WAIT {
        std::thread::yield_now();
    }
    assert!(again().is_ok());
}

#[test]
fn a_folder_no_longer_the_one_analyzed_is_not_read_again() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let elsewhere = tempfile::tempdir().unwrap();
    file(&elsewhere.path().join("big"), 100);
    for name in ["gone", "link", "other"] {
        file(&root.join(name).join("f"), 1);
    }
    let scan = analyzed(root, 2);
    let before = scan.view(NodeId::ROOT).unwrap();
    let gone = find(&scan, &["gone"]).id;
    for name in ["gone", "link", "other"] {
        fs::rename(root.join(name), elsewhere.path().join(name)).unwrap();
    }
    symlink(elsewhere.path().join("link"), root.join("link")).unwrap();
    file(&root.join("other/f"), 50);
    let again = |of| {
        scan.read_again(of, threads(2), &AtomicBool::new(false))
            .unwrap_err()
    };
    assert!(matches!(again(gone), AgainError::Folder(FilesError::Gone)));
    for name in ["link", "other"] {
        assert!(
            matches!(
                again(find(&scan, &[name]).id),
                AgainError::Folder(FilesError::Changed)
            ),
            "{name}"
        );
    }
    assert_eq!(scan.view(NodeId::ROOT).unwrap(), before);
}

#[test]
fn a_folder_that_can_no_longer_be_opened_is_not_read_again() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    file(&root.join("closed/f"), 1);
    let scan = analyzed(root, 2);
    let before = scan.view(NodeId::ROOT).unwrap();
    let closed = root.join("closed");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&closed).is_ok() {
        eprintln!("skipped: root reads every folder");
        return;
    }
    let again = scan.read_again(
        find(&scan, &["closed"]).id,
        threads(2),
        &AtomicBool::new(false),
    );
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(matches!(again, Err(AgainError::Folder(FilesError::Io(_)))));
    assert_eq!(scan.view(NodeId::ROOT).unwrap(), before);
}

/// Moves the folder `moving` away as it is read.
fn move_away(path: &Path) -> bool {
    if path.file_name() == Some(OsStr::new("moving")) {
        fs::rename(path, path.with_extension("away")).unwrap();
    }
    false
}

#[test]
fn a_folder_moved_while_it_is_read_again_is_left_as_it_was() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    file(&root.join("moving/f"), 1);
    let scan = analyzed(root, 2);
    let again = scan.read_again_with(
        find(&scan, &["moving"]).id,
        threads(2),
        &AtomicBool::new(false),
        MountList::default,
        Some(move_away),
    );
    assert!(matches!(again, Err(AgainError::Folder(FilesError::Gone))));
}

/// Told to stop as the folder `endless` below the one read again is read.
static STOP_AGAIN: AtomicBool = AtomicBool::new(false);
/// The second reading came back.
static BACK: AtomicBool = AtomicBool::new(false);

/// Waits for `flag`, a quarter of the wait at most.
fn hold_until(flag: &AtomicBool) {
    let started = Instant::now();
    while !flag.load(Ordering::SeqCst) && started.elapsed() < WAIT / 4 {
        std::thread::yield_now();
    }
}

fn stop_at_endless(path: &Path) -> bool {
    if path.file_name() == Some(OsStr::new("endless")) {
        STOP_AGAIN.store(true, Ordering::SeqCst);
        hold_until(&BACK);
    }
    false
}

#[test]
fn a_second_reading_stopped_leaves_the_first_whole() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    file(&root.join("sub/endless/f"), 1);
    let scan = analyzed(root, 2);
    let before = scan.view(NodeId::ROOT).unwrap();
    file(&root.join("sub/new"), 40);
    let sub = find(&scan, &["sub"]).id;
    let again = scan.read_again_with(
        sub,
        threads(2),
        &STOP_AGAIN,
        MountList::default,
        Some(stop_at_endless),
    );
    BACK.store(true, Ordering::SeqCst);
    assert!(matches!(again, Err(AgainError::Stopped)));
    assert_eq!(scan.view(NodeId::ROOT).unwrap(), before);
    assert_eq!(find(&scan, &["sub", "endless"]).total.files, 1);
}

/// The table of mounts of a machine without any below the root, itself on
/// ext4.
fn on_ext4(root: &Path) -> MountList {
    mounted(vec![mount("ext4", 1, "/", root.to_path_buf())])
}

/// `a` (a file of its own, and one that `b` names too) and `b`, below the
/// root; what each takes of its own, itself included.
fn sharing(root: &Path) -> [u64; 2] {
    file(&root.join("a/own"), 3);
    let shared = file(&root.join("a/shared"), 40);
    fs::create_dir(root.join("b")).unwrap();
    file(&root.join("b/own"), 7);
    let own = ["a", "b"].map(|name| {
        let taken = |path: PathBuf| fs::metadata(path).unwrap().blocks() * 512;
        taken(root.join(name)) + taken(root.join(name).join("own"))
    });
    fs::hard_link(&shared, root.join("b/shared")).unwrap();
    own
}

fn freed(scan: &UsageScan, names: &[&str]) -> Option<u64> {
    find(scan, names).freed()
}

/// The analysis of `root`, on ext4 as far as it knows, once settled.
fn settled_on_ext4(root: &Path, hook: Option<fn(&Path) -> bool>) -> UsageScan {
    let scan = UsageScan::start_with(root, threads(1), Extent::Disk, on_ext4, hook).unwrap();
    let started = Instant::now();
    while !scan.settled() && started.elapsed() < WAIT {
        std::thread::yield_now();
    }
    assert!(scan.settled());
    scan
}

#[test]
fn a_folder_frees_what_no_name_outside_it_keeps() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let [a, b] = sharing(root);
    let scan = settled_on_ext4(root, None);
    assert_eq!(freed(&scan, &["a"]), Some(a));
    assert_eq!(freed(&scan, &["b"]), Some(b));
    assert_eq!(freed(&scan, &[]), Some(oracle(root).allocated));
    let (files, _) = scan.files(find(&scan, &["a"]).id).unwrap();
    assert_eq!(files.len(), 2);
    for file in files {
        let expected = if file.name == "own" {
            file.allocated
        } else {
            0
        };
        assert_eq!(file.freed, Some(expected), "{}", file.name.display());
    }

    // The other name gone and `b` read again, the file is only in `a`, not
    // read since: held until it is.
    fs::remove_file(root.join("b/shared")).unwrap();
    read_again(&scan, &["b"]);
    assert_eq!(freed(&scan, &["a"]), Some(a));
    read_again(&scan, &["a"]);
    assert_eq!(
        freed(&scan, &["a"]),
        Some(find(&scan, &["a"]).total.allocated)
    );
}

#[test]
fn a_name_in_a_folder_unreadable_keeps_the_file_and_leaves_the_folder_partial() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let [a, _] = sharing(&root.join("top"));
    let closed = root.join("top/b");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&closed).is_ok() {
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
        eprintln!("skipped: root reads every folder");
        return;
    }
    let scan = settled_on_ext4(root, None);
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(freed(&scan, &["top", "a"]), Some(a));
    assert!(!find(&scan, &["top", "a"]).partial);
    let top = find(&scan, &["top"]);
    assert!(top.partial);
    let shared = fs::metadata(root.join("top/a/shared")).unwrap().blocks() * 512;
    assert_eq!(top.freed(), Some(top.total.allocated - shared));
}

/// Cancels the analysis as it reads its second folder below the root.
fn cancel_at_second(path: &Path) -> bool {
    static BELOW: AtomicUsize = AtomicUsize::new(0);
    matches!(path.file_name().and_then(OsStr::to_str), Some("a" | "b"))
        && BELOW.fetch_add(1, Ordering::SeqCst) == 1
}

#[test]
fn an_analysis_stopped_says_what_its_folders_free_once_settled() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let own = sharing(root);
    let scan = settled_on_ext4(root, Some(cancel_at_second));
    assert_eq!(scan.wait(Duration::ZERO), Some(Outcome::Cancelled));
    assert!(find(&scan, &[]).partial);
    let mut whole = 0;
    for (name, own) in ["a", "b"].into_iter().zip(own) {
        let folder = find(&scan, &[name]);
        if !folder.partial {
            whole += 1;
            assert_eq!(folder.freed(), Some(own), "{name}");
        }
    }
    assert_eq!(whole, 1, "one read, the other cut short");
}

#[test]
fn what_a_removal_frees_is_not_told_where_files_share_their_data_otherwise() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    sharing(root);
    let on_btrfs = |root: &Path| mounted(vec![mount("btrfs", 1, "/", root.to_path_buf())]);
    for mounts in [on_btrfs, no_mounts] {
        let scan = UsageScan::start_with(root, threads(1), Extent::Disk, mounts, None).unwrap();
        assert_eq!(scan.wait(WAIT), Some(Outcome::Complete));
        assert_eq!(freed(&scan, &["a"]), None);
        let (files, _) = scan.files(find(&scan, &["a"]).id).unwrap();
        assert_eq!(files.len(), 2);
        assert!(files.iter().all(|file| file.freed.is_none()));
    }
}

/// A system on btrfs in `root`: `home` a subvolume mounted apart, another
/// one below it at `home/ana/deep`, `home/export` a folder of the system
/// mounted once more, `usb` another disk. Each subvolume has its own device,
/// as on openSUSE. Every file takes its own size.
fn subvolumes(root: &Path) -> Vec<Mount> {
    vec![
        mount("btrfs", 1, "/root", root.to_path_buf()),
        mount("btrfs", 3, "/home", root.join("home")),
        mount("btrfs", 4, "/deep", root.join("home/ana/deep")),
        mount("btrfs", 1, "/root/srv", root.join("home/export")),
        mount("ext4", 2, "/", root.join("usb")),
    ]
}

/// The folders of [`subvolumes`], in a sandbox.
fn system() -> tempfile::TempDir {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    file(&root.join("etc/f"), 1);
    file(&root.join("home/ana/f"), 2);
    file(&root.join("home/ana/deep/f"), 4);
    file(&root.join("home/export/f"), 8);
    file(&root.join("usb/f"), 16);
    temporary
}

/// The analysis of [`system`], as far as `extent`, to its end.
fn analyzed_system(root: &Path, extent: Extent) -> UsageScan {
    let table = |root: &Path| mounted(subvolumes(root));
    let scan = UsageScan::start_with(root, threads(2), extent, table, None).unwrap();
    assert_eq!(scan.wait(WAIT), Some(Outcome::Complete));
    scan
}

/// What `root` takes but the folders at `left_out` below it.
fn oracle_without(root: &Path, left_out: &[&str]) -> Size {
    left_out.iter().fold(oracle(root), |total, name| {
        let out = oracle(&root.join(name));
        Size {
            allocated: total.allocated - out.allocated,
            apparent: total.apparent - out.apparent,
            files: total.files - out.files,
        }
    })
}

#[test]
fn a_part_of_the_disk_mounted_below_counts_in_the_folders_above_it() {
    let system = system();
    let root = system.path();
    let scan = analyzed_system(root, Extent::Disk);
    let home = root.join("home");
    for (names, taken) in [
        (&["home", "ana", "deep"][..], oracle(&home.join("ana/deep"))),
        (&["home", "ana"], oracle(&home.join("ana"))),
        (&["home"], oracle_without(&home, &["export"])),
        (&[], oracle_without(root, &["home/export", "usb"])),
    ] {
        let entry = find(&scan, names);
        assert_eq!(
            (entry.state, entry.total, entry.partial),
            (NodeState::Read, taken, false),
            "{names:?}"
        );
    }
    for names in [&["home", "export"][..], &["usb"]] {
        let entry = find(&scan, names);
        assert_eq!(
            (entry.state, entry.total),
            (NodeState::OtherMount, Size::default()),
            "{names:?}"
        );
    }
}

#[test]
fn an_analysis_of_a_mount_alone_enters_no_part_of_its_disk() {
    let system = system();
    let root = system.path();
    let scan = analyzed_system(root, Extent::Mount);
    assert_eq!(find(&scan, &["home"]).state, NodeState::OtherMount);
    assert_eq!(
        find(&scan, &[]).total,
        oracle_without(root, &["home", "usb"])
    );
}

#[test]
fn a_folder_below_a_part_entered_is_read_again_only_if_it_is_the_same() {
    let system = system();
    let root = system.path();
    let scan = analyzed_system(root, Extent::Disk);
    let home = find(&scan, &["home"]).id;
    let ana = find(&scan, &["home", "ana"]).id;
    let deep = find(&scan, &["home", "ana", "deep"]).id;
    for folder in [home, ana, deep] {
        assert!(scan.files(folder).is_ok(), "{folder:?}");
    }
    // The part itself moved, what it holds with it, then another in its place.
    fs::rename(root.join("home/ana/deep"), root.join("deep.away")).unwrap();
    assert!(matches!(scan.files(deep), Err(FilesError::Gone)));
    fs::create_dir(root.join("home/ana/deep")).unwrap();
    assert!(matches!(scan.files(deep), Err(FilesError::Changed)));
    // A folder of a part, replaced.
    fs::rename(root.join("home/ana"), root.join("ana.away")).unwrap();
    fs::create_dir(root.join("home/ana")).unwrap();
    assert!(matches!(scan.files(ana), Err(FilesError::Changed)));
    assert!(scan.files(home).is_ok());
}

/// Reads the folder at `names` again, `table` the mounts as they are now.
fn read_again_among(scan: &UsageScan, names: &[&str], table: Vec<Mount>) {
    let again = scan
        .read_again_with(
            find(scan, names).id,
            threads(2),
            &AtomicBool::new(false),
            || mounted(table),
            None,
        )
        .unwrap();
    assert!(scan.replace(again));
}

#[test]
fn a_folder_read_again_enters_the_parts_entered_before_and_no_other() {
    let system = system();
    let root = &system.path().canonicalize().unwrap();
    let scan = analyzed_system(root, Extent::Disk);
    file(&root.join("home/ana/deep/new"), 32);

    // From `home`, the folder of the system mounted there shows nothing seen.
    read_again_among(&scan, &["home"], subvolumes(root));
    let home = oracle_without(&root.join("home"), &["export"]);
    assert_eq!(find(&scan, &["home"]).total, home);
    assert_eq!(
        find(&scan, &["home", "export"]).state,
        NodeState::OtherMount
    );
    let deep = find(&scan, &["home", "ana", "deep"]).id;
    assert_eq!(scan.files(deep).unwrap().0.len(), 2);

    // The same folder of another device, then another subvolume, mounted
    // there since.
    let whole = find(&scan, &[]).total;
    for (minor, shown) in [(2, "/deep"), (4, "/other")] {
        let mut table = subvolumes(root);
        table.push(mount("btrfs", minor, shown, root.join("home/ana/deep")));
        read_again_among(&scan, &["home"], table);
        let deep = find(&scan, &["home", "ana", "deep"]);
        assert_eq!(deep.state, NodeState::OtherMount, "{minor} {shown}");
        assert!(find(&scan, &[]).total.allocated < whole.allocated);
    }
    read_again_among(&scan, &["home"], subvolumes(root));
    assert_eq!(find(&scan, &[]).total, whole);
}

/// Puts another folder in the place of `deep` as it is about to be read.
fn swap_deep(path: &Path) -> bool {
    if path.file_name() == Some(OsStr::new("deep")) {
        fs::rename(path, path.with_extension("away")).unwrap();
        fs::create_dir(path).unwrap();
    }
    false
}

#[test]
fn a_part_replaced_since_it_was_listed_is_not_read() {
    let system = system();
    let table = |root: &Path| mounted(subvolumes(root));
    let scan = UsageScan::start_with(
        system.path(),
        threads(1),
        Extent::Disk,
        table,
        Some(swap_deep),
    )
    .unwrap();
    assert_eq!(scan.wait(WAIT), Some(Outcome::Complete));
    let deep = find(&scan, &["home", "ana", "deep"]);
    assert_eq!(deep.state, NodeState::Changed);
}

/// `/sys/fs/cgroup`, a mount of the machine, said a part of the disk of
/// `/sys/fs`.
#[test]
fn a_part_that_is_a_real_mount_is_entered_and_its_folders_read_again() {
    let cgroup = Path::new("/sys/fs/cgroup");
    if okapi_platform::mount_root(cgroup).ok().flatten() != Some(true) {
        eprintln!("skipped: no cgroup mount");
        return;
    }
    let table = |root: &Path| {
        mounted(vec![
            mount("btrfs", 1, "/fs", root.to_path_buf()),
            mount("btrfs", 1, "/cgroup", root.join("cgroup")),
        ])
    };
    let root = cgroup.parent().unwrap();
    let scan = UsageScan::start_with(root, threads(2), Extent::Disk, table, None).unwrap();
    assert_eq!(scan.wait(WAIT), Some(Outcome::Complete));
    let entered = find(&scan, &["cgroup"]);
    assert_eq!(entered.state, NodeState::Read);
    assert!(scan.files(entered.id).is_ok());
    // The groups of a system come and go.
    let below = scan.view(entered.id).unwrap().children;
    assert!(below.iter().any(|child| scan.files(child.id).is_ok()));
}

/// What [`UsageScan::folders`] gives, by path.
fn folders(scan: &UsageScan, levels: usize) -> Vec<(PathBuf, u64)> {
    let mut folders = scan.folders(levels);
    folders.sort();
    folders
}

#[test]
fn the_folders_of_an_analysis_are_given_three_levels_deep_and_no_deeper() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    file(&root.join("f"), 1);
    file(&root.join("a/f"), 2);
    file(&root.join("a/b/c/d/f"), 4);
    fs::create_dir(root.join("empty")).unwrap();
    // Takes more on disk than its length says.
    fs::write(root.join("a/tiny"), [0; 100]).unwrap();
    let scan = analyzed(root, 4);
    let expected = |paths: &[&str]| -> Vec<(PathBuf, u64)> {
        paths
            .iter()
            .map(|path| (path.into(), oracle(&root.join(path)).allocated))
            .collect()
    };
    assert_eq!(
        folders(&scan, 3),
        expected(&["a", "a/b", "a/b/c", "empty"]),
        "what is deeper counts in the folders above it"
    );
    assert_eq!(folders(&scan, 1), expected(&["a", "empty"]));
    assert_eq!(folders(&scan, 0), []);
}

#[test]
fn a_folder_on_another_disk_weighs_nothing() {
    let system = system();
    let root = system.path();
    let scan = analyzed_system(root, Extent::Disk);
    let folders = folders(&scan, 2);
    let of = |path: &str| {
        let found = folders.iter().find(|(folder, _)| folder == Path::new(path));
        found.map(|(_, size)| *size)
    };
    assert_eq!(of("usb"), Some(0));
    assert_eq!(of("home/export"), Some(0));
    assert_eq!(
        of("home/ana"),
        Some(oracle(&root.join("home/ana")).allocated),
        "a part of the same disk counts"
    );
}
