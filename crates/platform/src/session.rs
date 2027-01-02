use std::fs::File;
use std::io;
use std::path::Path;

/// Whether the process may write to `path` as the system judges it (its
/// mode, its ACLs, the search permission of its parents), without opening
/// it: a daemon its socket starts stays asleep.
///
/// # Errors
///
/// `path` cannot be judged: [`io::ErrorKind::NotFound`]...
#[cfg(target_os = "linux")]
pub fn may_write(path: &Path) -> io::Result<bool> {
    use rustix::fs::{Access, AtFlags, CWD, accessat};
    use rustix::io::Errno;

    // For the real user, as `ensure_modifiable` (`directory/linux.rs`)
    // asks: the process is never set-user-ID.
    match accessat(CWD, path, Access::WRITE_OK, AtFlags::empty()) {
        Ok(()) => Ok(true),
        Err(Errno::ACCESS) => Ok(false),
        Err(errno) => Err(errno.into()),
    }
}

/// The user the process acts as (its effective user), who removes what a
/// cleaning removes.
#[cfg(target_os = "linux")]
#[must_use]
pub fn effective_user() -> Option<u32> {
    Some(rustix::process::geteuid().as_raw())
}

/// The user the process acts as: unknown here yet.
#[cfg(not(target_os = "linux"))]
#[must_use]
pub const fn effective_user() -> Option<u32> {
    None
}

/// The user who started the process (its real user), whom the system's
/// access checks (`accessat`) judge, and the cleaning's with them.
#[cfg(target_os = "linux")]
#[must_use]
pub fn real_user() -> Option<u32> {
    Some(rustix::process::getuid().as_raw())
}

/// The user who started the process: unknown here yet.
#[cfg(not(target_os = "linux"))]
#[must_use]
pub const fn real_user() -> Option<u32> {
    None
}

/// Whether the process runs as root: the command line refuses to run then,
/// removals that need the administrator go through the privileged helper.
#[must_use]
pub fn running_as_root() -> bool {
    effective_user() == Some(crate::directory::ROOT_USER)
}

/// What a directory Okapi creates allows: its owner only may read or enter
/// it.
#[cfg(unix)]
pub(crate) const PRIVATE_DIRECTORY: u32 = 0o700;

/// Creates `directory` and its missing parents, `directory` itself readable
/// by its owner only (what Okapi keeps there may list file names), and makes
/// it so if it already existed: through a
/// link, its target. Where rights are not Unix ones (Windows), the directory
/// is created and its rights are left as they are.
///
/// # Errors
///
/// The system's error.
pub fn create_private_directory(directory: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(PRIVATE_DIRECTORY)
            .create(directory)?;
        std::fs::set_permissions(
            directory,
            std::fs::Permissions::from_mode(PRIVATE_DIRECTORY),
        )
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(directory)
    }
}

/// Makes the names in `directory` durable: after a file is renamed into it,
/// a power cut may otherwise bring the old one back.
///
/// # Errors
///
/// The system's error.
#[cfg(unix)]
pub fn sync_directory(directory: &Path) -> io::Result<()> {
    File::open(directory)?.sync_all()
}

/// Does not make the names in `directory` durable where a directory cannot
/// be opened as a file (Windows): a rename there may not survive a power cut.
///
/// # Errors
///
/// None.
#[cfg(not(unix))]
pub fn sync_directory(_directory: &Path) -> io::Result<()> {
    Ok(())
}

/// Opens the journal at `path` for appending (and reading), creating it readable by its
/// owner only. A link, a pipe or anything but a regular file is refused,
/// never followed nor waited on.
///
/// # Errors
///
/// The system's error, or [`io::ErrorKind::InvalidInput`] when `path` is not a
/// regular file.
#[cfg(target_os = "linux")]
pub fn open_journal(path: &Path) -> io::Result<File> {
    use rustix::fs::{CWD, Mode, OFlags, openat};

    /// Readable and writable by its owner only: it lists file names.
    const OWNER_ONLY: Mode = Mode::RUSR.union(Mode::WUSR);
    // Readable too: the history checks how its last line ends through the
    // descriptor it writes to, never by its path again.
    let flags = OFlags::RDWR
        | OFlags::APPEND
        | OFlags::CREATE
        | OFlags::NOFOLLOW
        | OFlags::NONBLOCK
        | OFlags::CLOEXEC;
    let file = File::from(openat(CWD, path, flags, OWNER_ONLY)?);
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // A journal created earlier with looser rights is made private too.
    rustix::fs::fchmod(&file, OWNER_ONLY)?;
    Ok(file)
}

/// Opens the journal at `path` for reading and writing, only if it exists,
/// never through a link nor waiting: what an exclusive lock needs on a
/// network filesystem, where `flock` asks for a file open for writing.
///
/// # Errors
///
/// The system's error (`NotFound` when there is none), or
/// [`io::ErrorKind::InvalidInput`] when `path` is not a regular file.
#[cfg(target_os = "linux")]
pub fn open_existing_journal(path: &Path) -> io::Result<File> {
    use rustix::fs::{CWD, Mode, OFlags, openat};

    let flags = OFlags::RDWR | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = File::from(openat(CWD, path, flags, Mode::empty())?);
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(file)
}

/// Opens the journal at `path` for reading and writing, only if it exists.
///
/// # Errors
///
/// The system's error.
#[cfg(not(target_os = "linux"))]
pub fn open_existing_journal(path: &Path) -> io::Result<File> {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
}

/// Opens the file at `path` for reading, a link followed, without ever
/// waiting: a pipe opens at once (and is then told apart by its type).
///
/// # Errors
///
/// The system's error.
#[cfg(target_os = "linux")]
pub fn open_for_reading(path: &Path) -> io::Result<File> {
    use rustix::fs::{CWD, Mode, OFlags, openat};

    let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC;
    Ok(File::from(openat(CWD, path, flags, Mode::empty())?))
}

/// Opens the file at `path` for reading.
///
/// # Errors
///
/// The system's error.
#[cfg(not(target_os = "linux"))]
pub fn open_for_reading(path: &Path) -> io::Result<File> {
    File::open(path)
}

/// Opens the journal at `path` for appending (and reading).
///
/// # Errors
///
/// The system's error.
#[cfg(not(target_os = "linux"))]
pub fn open_journal(path: &Path) -> io::Result<File> {
    std::fs::OpenOptions::new()
        .read(true)
        .append(true)
        .create(true)
        .open(path)
}

/// Takes a shared lock on `journal`, which many may hold, unless someone
/// holds the exclusive one: `Ok(false)` then. Released when `journal` is
/// closed. Where locks would forbid writing to what they lock (Windows'),
/// none is taken: `Ok(true)`, and [`try_lock_journal_exclusive`] never
/// gets one. On a CIFS mount, Linux makes `flock` such a lock too: two runs
/// writing there at once may see a write refused (`EACCES`), which their
/// caller says.
///
/// # Errors
///
/// The system's error (a filesystem without locks).
#[cfg(unix)]
pub fn try_lock_journal_shared(journal: &File) -> io::Result<bool> {
    match journal.try_lock_shared() {
        Ok(()) => Ok(true),
        Err(std::fs::TryLockError::WouldBlock) => Ok(false),
        Err(std::fs::TryLockError::Error(error)) => Err(error),
    }
}

/// Takes the exclusive lock on `journal` unless someone holds a lock on it:
/// `Ok(false)` then, and always where locks are not taken
/// ([`try_lock_journal_shared`]). Released when `journal` is closed.
///
/// # Errors
///
/// The system's error (a filesystem without locks).
#[cfg(unix)]
pub fn try_lock_journal_exclusive(journal: &File) -> io::Result<bool> {
    match journal.try_lock() {
        Ok(()) => Ok(true),
        Err(std::fs::TryLockError::WouldBlock) => Ok(false),
        Err(std::fs::TryLockError::Error(error)) => Err(error),
    }
}

/// No lock is taken here: a shared lock of Windows would forbid writing.
///
/// # Errors
///
/// None.
#[cfg(not(unix))]
pub fn try_lock_journal_shared(_journal: &File) -> io::Result<bool> {
    Ok(true)
}

/// No lock is taken here: whoever needs the exclusive one does without.
///
/// # Errors
///
/// None.
#[cfg(not(unix))]
pub fn try_lock_journal_exclusive(_journal: &File) -> io::Result<bool> {
    Ok(false)
}

#[cfg(test)]
#[cfg(target_os = "linux")]
mod tests {
    use std::io::Write;
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    /// A socket the user owns, then one its mode closes, then none.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_system_says_whether_a_socket_may_be_written_to() {
        let directory = tempfile::tempdir().unwrap();
        let socket = directory.path().join("docker.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let with_mode = |mode| {
            std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(mode)).unwrap();
            may_write(&socket).unwrap()
        };
        assert!(with_mode(0o600), "its owner");
        assert!(with_mode(0o200), "writing is what counts");
        // A process the modes do not bind (root, or one that overrides
        // them) writes whatever they say.
        let probe = directory.path().join("closed");
        std::fs::write(&probe, b"").unwrap();
        std::fs::set_permissions(&probe, std::fs::Permissions::from_mode(0o000)).unwrap();
        let bound = std::fs::OpenOptions::new()
            .write(true)
            .open(&probe)
            .is_err();
        assert_eq!(with_mode(0o400), !bound, "readable is not writable");
        assert_eq!(with_mode(0o000), !bound);
        let error = may_write(&directory.path().join("none.sock")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn the_journal_is_appended_to_and_private() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("okapi.log");
        open_journal(&path).unwrap().write_all(b"one\n").unwrap();
        open_journal(&path).unwrap().write_all(b"two\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\ntwo\n");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        open_journal(&path).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "made private again");
    }

    #[test]
    fn an_existing_journal_is_opened_only_if_it_is_one() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("history.1.jsonl");
        assert_eq!(
            open_existing_journal(&path).unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
        assert!(!path.exists(), "never created");
        std::fs::write(&path, b"kept").unwrap();
        assert!(try_lock_journal_exclusive(&open_existing_journal(&path).unwrap()).unwrap());
        let link = directory.path().join("link");
        symlink(&path, &link).unwrap();
        assert!(open_existing_journal(&link).is_err());
        assert!(open_existing_journal(directory.path()).is_err());
    }

    /// Whether `try_lock` ends up taking a lock whose holder was just closed:
    /// a program another test starts meanwhile has a copy of that holder from
    /// its `fork` to its `exec`, and the lock with it.
    fn taken_once_released(try_lock: impl Fn() -> io::Result<bool>) -> bool {
        (0..500).any(|_| {
            try_lock().unwrap() || {
                std::thread::sleep(std::time::Duration::from_millis(10));
                false
            }
        })
    }

    #[test]
    fn a_journal_locked_by_writers_is_never_locked_whole_and_the_reverse() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("history.jsonl");
        let one = open_journal(&path).unwrap();
        let two = open_journal(&path).unwrap();
        let rotator = open_journal(&path).unwrap();
        assert!(try_lock_journal_shared(&one).unwrap());
        assert!(try_lock_journal_shared(&two).unwrap(), "many writers");
        assert!(!try_lock_journal_exclusive(&rotator).unwrap());
        drop(one);
        assert!(!try_lock_journal_exclusive(&rotator).unwrap(), "one left");
        drop(two);
        assert!(taken_once_released(|| try_lock_journal_exclusive(&rotator)));
        let late = open_journal(&path).unwrap();
        assert!(!try_lock_journal_shared(&late).unwrap(), "held whole");
        drop(rotator);
        assert!(taken_once_released(|| try_lock_journal_shared(&late)));
    }

    #[test]
    fn a_private_directory_is_made_private_even_if_it_existed() {
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("state/okapi");
        create_private_directory(&state).unwrap();
        let mode = std::fs::metadata(&state).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o755)).unwrap();
        create_private_directory(&state).unwrap();
        let mode = std::fs::metadata(&state).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    #[test]
    fn a_directory_is_synced_and_a_missing_one_is_an_error() {
        let directory = tempfile::tempdir().unwrap();
        sync_directory(directory.path()).unwrap();
        assert_eq!(
            sync_directory(&directory.path().join("missing"))
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::NotFound
        );
    }

    #[test]
    fn a_link_or_a_pipe_is_never_a_journal() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("target");
        std::fs::write(&target, b"kept").unwrap();
        let link = directory.path().join("link.log");
        symlink(&target, &link).unwrap();
        assert!(open_journal(&link).is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "kept");
        let pipe = directory.path().join("pipe.log");
        rustix::fs::mknodat(
            rustix::fs::CWD,
            &pipe,
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
            0,
        )
        .unwrap();
        // Without a reader, opening it fails at once (`ENXIO`): never a wait.
        assert!(open_journal(&pipe).is_err());
        assert!(open_journal(directory.path()).is_err());
    }
}
