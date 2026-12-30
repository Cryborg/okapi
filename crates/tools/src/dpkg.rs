//! What dpkg's own files say (`/var/lib/dpkg`), read and never written:
//! whether it or apt is at work, or was cut short; its packages ([`database`]), and
//! those the distribution came with ([`base`]).

pub mod base;
pub mod database;

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;

/// Where dpkg keeps its state.
pub const DPKG_DIRECTORY: &str = "/var/lib/dpkg";
/// Where the kernel lists the file locks held.
pub const PROC_LOCKS: &str = "/proc/locks";
/// How many reads of [`PROC_LOCKS`] say no lock is held before it is taken
/// so: the kernel gives it out a page at a time, and a lock released between
/// two pages makes the next one skip a lock still held.
const LOCKS_READS: usize = 2;
/// The locks dpkg and apt take: dpkg's own, apt's front end's, and those of
/// apt's lists and downloads (any one held is an installation at work).
pub const LOCK_FILES: [&str; 4] = [
    "/var/lib/dpkg/lock",
    "/var/lib/dpkg/lock-frontend",
    "/var/lib/apt/lists/lock",
    "/var/cache/apt/archives/lock",
];

/// How many updates dpkg has not yet folded into `status`: some means it is
/// writing, or was cut short, and `status` alone is not the truth.
///
/// # Errors
///
/// The system's error reading `updates/`.
pub fn pending_updates(dpkg: &Path) -> io::Result<usize> {
    let mut pending = 0;
    for entry in fs::read_dir(dpkg.join("updates"))? {
        if is_update(&entry?) {
            pending += 1;
        }
    }
    Ok(pending)
}

/// What dpkg and apt are doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    Idle,
    /// One of them writes, or downloads.
    AtWork,
    /// dpkg stopped before its end: it must finish first.
    CutShort,
}

/// What dpkg and apt are doing, by the updates of `dpkg` not folded into
/// `status`, and who holds one of `lock_files` by `locks` (the kernel's
/// list, `/proc/locks`). Updates left alone do not say dpkg was cut short:
/// they are its journal while it works, and a dpkg at work, or an apt
/// waiting on a question, holds its locks however long it is quiet.
///
/// # Errors
///
/// The system's error reading `updates/`, a lock's identity or `locks`.
pub fn activity(dpkg: &Path, lock_files: &[&Path], locks: &Path) -> io::Result<Activity> {
    let before = pending_updates(dpkg)?;
    let at_work = any_held(lock_files, locks)?;
    let after = pending_updates(dpkg)?;
    Ok(judged(before, at_work, after))
}

/// What the updates left `before` and `after` the locks were read, and
/// whether one was held, say.
fn judged(before: usize, at_work: bool, after: usize) -> Activity {
    match (before, after) {
        _ if at_work => Activity::AtWork,
        // It ended in between.
        (_, 0) => Activity::Idle,
        // It started in between.
        (0, _) => Activity::AtWork,
        _ => Activity::CutShort,
    }
}

/// Whether `locks` lists a lock on one of `lock_files`.
fn any_held(lock_files: &[&Path], locks: &Path) -> io::Result<bool> {
    let mut identities = Vec::new();
    for lock in lock_files {
        match fs::metadata(lock) {
            Ok(metadata) => identities.push(metadata),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    for _ in 0..LOCKS_READS {
        let locks = fs::read_to_string(locks)?;
        if identities.iter().any(|metadata| held(metadata, &locks)) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether `locks` names a lock on the file of `metadata`, known by its
/// inode alone: the kernel names a file `major:minor:inode` by its file
/// system's device, which is not the one `stat` gives on btrfs. Another
/// file of the same inode elsewhere can only make it held: busy, never cut
/// short.
fn held(metadata: &fs::Metadata, locks: &str) -> bool {
    let inode = format!(":{}", metadata.ino());
    locks.lines().any(|line| {
        line.split_whitespace()
            .any(|field| field.ends_with(&inode) && field.matches(':').count() == 2)
    })
}

/// Whether `entry` is an update of dpkg: named by number (`tmp.i` is its
/// work file).
fn is_update(entry: &fs::DirEntry) -> bool {
    entry
        .file_name()
        .to_str()
        .is_some_and(|name| !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpkg_writing_is_seen_in_its_updates() {
        let dpkg = tempfile::tempdir().unwrap();
        let updates = dpkg.path().join("updates");
        fs::create_dir(&updates).unwrap();
        fs::write(updates.join("tmp.i"), "").unwrap();
        assert_eq!(
            pending_updates(dpkg.path()).unwrap(),
            0,
            "its work file alone"
        );
        fs::write(updates.join("0003"), "").unwrap();
        assert_eq!(pending_updates(dpkg.path()).unwrap(), 1);
    }

    /// A dpkg with its lock files, and the kernel's list of locks.
    struct Machine {
        dpkg: tempfile::TempDir,
    }

    impl Machine {
        fn new() -> Self {
            let machine = Self {
                dpkg: tempfile::tempdir().unwrap(),
            };
            fs::create_dir(machine.path("updates")).unwrap();
            for file in ["lock", "lock-frontend", "locks"] {
                fs::write(machine.path(file), "").unwrap();
            }
            machine
        }

        fn path(&self, name: &str) -> std::path::PathBuf {
            self.dpkg.path().join(name)
        }

        /// Has the kernel list a lock on the file of `inode`, its device as
        /// btrfs names it, unlike `stat`: never compared.
        fn list(&self, inode: &str) {
            let line = format!("1: POSIX  ADVISORY  WRITE 4242 00:2a:{inode} 0 EOF\n");
            fs::write(self.path("locks"), line).unwrap();
        }

        fn inode(&self, name: &str) -> String {
            fs::metadata(self.path(name)).unwrap().ino().to_string()
        }

        fn activity(&self) -> Activity {
            let lock_files = [self.path("lock"), self.path("lock-frontend")];
            let lock_files = lock_files.each_ref().map(std::path::PathBuf::as_path);
            activity(self.dpkg.path(), &lock_files, &self.path("locks")).unwrap()
        }
    }

    #[test]
    fn dpkg_is_cut_short_only_with_updates_left_and_no_lock_held() {
        // Catches a dpkg at work, however quiet (a long script, a question
        // in a terminal), said cut short; and one cut short said busy.
        let machine = Machine::new();
        let other_file = format!("{}9", machine.inode("lock"));
        machine.list(&other_file);
        assert_eq!(machine.activity(), Activity::Idle, "nothing left");
        fs::write(machine.path("updates/0001"), "").unwrap();
        assert_eq!(machine.activity(), Activity::CutShort, "left, no lock");
        for lock in ["lock", "lock-frontend"] {
            machine.list(&machine.inode(lock));
            assert_eq!(machine.activity(), Activity::AtWork, "{lock} held");
        }
        fs::remove_file(machine.path("lock-frontend")).unwrap();
        machine.list(&other_file);
        assert_eq!(
            machine.activity(),
            Activity::CutShort,
            "a lock file absent is no lock"
        );
        // A lock whose identity cannot be read says neither, nor do locks
        // the kernel does not list.
        let unreadable = machine.path("lock/below-a-file");
        let locks = machine.path("locks");
        assert!(activity(machine.dpkg.path(), &[&unreadable], &locks).is_err());
        assert!(activity(machine.dpkg.path(), &[], &machine.path("none")).is_err());
    }

    #[test]
    fn an_apt_downloading_is_at_work_without_updates() {
        let machine = Machine::new();
        machine.list(&machine.inode("lock-frontend"));
        assert_eq!(machine.activity(), Activity::AtWork);
    }

    #[test]
    fn a_dpkg_that_just_ended_is_not_cut_short() {
        assert_eq!(judged(3, false, 0), Activity::Idle);
        assert_eq!(judged(0, false, 3), Activity::AtWork, "just started");
        assert_eq!(judged(3, false, 3), Activity::CutShort);
        assert_eq!(judged(3, true, 0), Activity::AtWork);
    }
}
