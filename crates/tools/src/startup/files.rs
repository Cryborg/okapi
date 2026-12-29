//! A file read and replaced in a folder already open, never through a link.

use std::ffi::OsStr;
use std::fs::{File, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use okapi_platform::{Directory, EntryStatus, EntryType, read_desktop_file};

use super::SetError;

/// What a new file allows: everyone may read it, as the system's.
const NEW_FILE_MODE: u32 = 0o644;
/// The bits of a mode a copy keeps: never set-user-ID and its like.
const PERMISSION_BITS: u32 = 0o777;

/// A file as read.
#[derive(Debug)]
pub(super) struct Opened {
    pub(super) text: String,
    status: EntryStatus,
    mode: u32,
}

impl Opened {
    /// Whether `now`, read under its name, is still the file read: a write in
    /// place moves its change date.
    fn unchanged(&self, now: &EntryStatus) -> bool {
        now.identity == self.status.identity
            && now.changed == self.status.changed
            && now.size == self.status.size
    }
}

/// What a name holds in a folder.
#[derive(Debug)]
pub(super) enum Held {
    Nothing,
    Link,
    File(Opened),
    /// Not a regular file, not a text, or refused by the system.
    Unreadable(io::Error),
}

/// What `file` is in `directory`.
pub(super) fn open(directory: &Directory, file: &str) -> Held {
    let name = OsStr::new(file);
    match directory.status_of(name) {
        Ok(status) if status.kind == EntryType::Link => return Held::Link,
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Held::Nothing,
        Err(error) => return Held::Unreadable(error),
    }
    let read = || {
        let (opened, status) = directory.open_file(name)?;
        let mode = opened.metadata()?.permissions().mode() & PERMISSION_BITS;
        Ok(Opened {
            text: read_desktop_file(opened)?,
            status,
            mode,
        })
    };
    read().map_or_else(Held::Unreadable, Held::File)
}

/// Writes `text` as `file` in `directory`, which `path` names for the
/// traces, whole or not at all: over `over`, whose rights it keeps, only if it
/// is still as read, else as a new file only if there is still none.
///
/// # Errors
///
/// [`SetError::Changed`] or [`SetError::Unwritable`]: what was there is as it
/// was.
pub(super) fn write(
    directory: &Directory,
    file: &str,
    text: &str,
    over: Option<&Opened>,
    path: &Path,
) -> Result<(), SetError> {
    let failed = |error| SetError::Unwritable {
        path: path.to_owned(),
        error,
    };
    // No session starts it: it does not end as an `autostart` file does.
    let temporary = format!(".{file}.okapi-{}", std::process::id());
    let temporary = OsStr::new(&temporary);
    let new = directory.create_new_file(temporary).map_err(failed)?;
    let mode = over.map_or(NEW_FILE_MODE, |over| over.mode);
    let written = fill(new, text, mode)
        .and_then(|()| publish(directory, temporary, OsStr::new(file), over))
        .map_err(failed)
        .and_then(|published| published.then_some(()).ok_or(SetError::Changed));
    if written.is_err() {
        if let Err(error) = directory.remove_file(temporary) {
            tracing::warn!(name = ?temporary, %error, code = error.raw_os_error(), "a file half made left behind");
        }
        return written;
    }
    if let Err(error) = directory.sync() {
        tracing::warn!(path = %path.display(), %error, code = error.raw_os_error(), "file written, but it may not survive a power cut");
    }
    Ok(())
}

fn fill(mut new: File, text: &str, mode: u32) -> io::Result<()> {
    new.set_permissions(Permissions::from_mode(mode))?;
    new.write_all(text.as_bytes())?;
    new.sync_all()
}

/// Gives `temporary` the name `file`, over the file `over` or over nothing;
/// `false` when that is no longer what is there.
fn publish(
    directory: &Directory,
    temporary: &OsStr,
    file: &OsStr,
    over: Option<&Opened>,
) -> io::Result<bool> {
    let done = match over {
        None => directory.move_to(temporary, directory, file),
        Some(over) => match directory.status_of(file) {
            Ok(now) if over.unchanged(&now) => directory.rename_over(temporary, file),
            Ok(_) => return Ok(false),
            Err(error) => Err(error),
        },
    };
    match done {
        Ok(()) => Ok(true),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::AlreadyExists | io::ErrorKind::NotFound
            ) =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use super::*;

    fn names(folder: &Path) -> Vec<String> {
        fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect()
    }

    #[test]
    fn a_file_that_changed_meanwhile_is_kept_and_nothing_is_left_behind() {
        let folder = tempfile::tempdir().unwrap();
        let directory = Directory::open(folder.path()).unwrap();
        let path = folder.path().join("a.desktop");
        // Come since it was read as absent.
        fs::write(&path, "theirs").unwrap();
        let kept = write(&directory, "a.desktop", "ours", None, &path);
        assert!(matches!(kept, Err(SetError::Changed)));
        // Another file since it was read.
        let Held::File(read) = open(&directory, "a.desktop") else {
            panic!("a regular file");
        };
        fs::write(folder.path().join("b"), "others").unwrap();
        fs::rename(folder.path().join("b"), &path).unwrap();
        let kept = write(&directory, "a.desktop", "ours", Some(&read), &path);
        assert!(matches!(kept, Err(SetError::Changed)));
        assert_eq!(fs::read_to_string(&path).unwrap(), "others");
        // The same file, written in place since.
        let Held::File(read) = open(&directory, "a.desktop") else {
            panic!("a regular file");
        };
        // Past the tick of a coarse clock: of the same size, only its change date tells.
        std::thread::sleep(Duration::from_millis(30));
        fs::write(&path, "newest").unwrap();
        let kept = write(&directory, "a.desktop", "ours", Some(&read), &path);
        assert!(matches!(kept, Err(SetError::Changed)));
        assert_eq!(fs::read_to_string(&path).unwrap(), "newest");
        fs::remove_file(&path).unwrap();
        let kept = write(&directory, "a.desktop", "ours", Some(&read), &path);
        assert!(matches!(kept, Err(SetError::Changed)));
        assert_eq!(names(folder.path()), Vec::<String>::new());
    }
}
