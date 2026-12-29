//! What a folder holds, to its deepest entry, read through descriptors from
//! the folder opened (never a link, never another mount): how many entries,
//! what they take, and a digest of each one's inode, inode change and size.
//! Read at the analysis and again just before the move, the two must agree
//! (invariant 7). A modification date is no part of it: one in the future
//! would hide a write, and every write moves the inode's change anyway.

use std::collections::hash_map::DefaultHasher;
use std::ffi::{OsStr, OsString};
use std::hash::{Hash as _, Hasher as _};
use std::io;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use okapi_engine::Exclusions;
use okapi_platform::{Directory, EntryType, FileIdentity, Unreached, gone_or_failed};

/// The most entries walked: past it, the folder is too large to be checked.
pub const MOST_ENTRIES: u64 = 100_000;
/// How many entries of a folder are read between two looks at the
/// cancellation.
const CANCEL_LOOK_EVERY: usize = 1024;

/// What a folder holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Print {
    pub(crate) entries: u64,
    pub(crate) digest: u64,
    /// What its entries take on disk: shown, never compared (the blocks of
    /// a file may change with no write, compressed or trimmed later).
    pub(crate) bytes: u64,
    /// The latest inode change of its entries (`None`: it holds none): it
    /// tells the folder's age, the digest compares each one.
    pub(crate) newest: Option<SystemTime>,
}

impl Print {
    /// Whether `other` read the same entries.
    pub(crate) fn same_as(&self, other: &Self) -> bool {
        (self.entries, self.digest) == (other.entries, other.digest)
    }
}

/// Whether `exclusions` touch what lies at `path`: it, what holds it (by path
/// or by identity, through a bind mount), or a path below it. What lies
/// inside is read by the walk.
pub(crate) fn excluded(exclusions: &Exclusions, path: &Path) -> bool {
    exclusions.excludes(path)
        || exclusions.excludes_below(path)
        || exclusions.excludes_through_identity(path)
}

/// Why a folder cannot be printed: then it is never moved.
#[derive(Debug)]
pub(crate) enum Unprinted {
    /// More entries than [`MOST_ENTRIES`].
    TooLarge,
    /// A mount inside it: moving it would cross filesystems.
    Mount,
    /// An entry the user does not own: once in the trash, the user could
    /// not remove it from there.
    Foreign,
    /// An entry the user excludes: moving the folder would take it along.
    Excluded,
    /// Something on the way changed while walking: an entry gone, swapped
    /// for a link, a folder for another or mounted on since it was read.
    Changed,
    /// The walk was cancelled: what it read is dropped.
    Cancelled,
    /// The system refused to read an entry.
    Io(io::Error),
}

impl From<Unreached> for Unprinted {
    fn from(unreached: Unreached) -> Self {
        match unreached {
            Unreached::Changed => Self::Changed,
            Unreached::Io(error) => Self::Io(error),
        }
    }
}

/// What every entry walked must be.
pub(crate) struct Walk<'a> {
    /// Who owns each one.
    pub(crate) owner: u32,
    /// The device each one is on.
    pub(crate) device: u64,
    /// The most entries walked.
    pub(crate) most: u64,
    pub(crate) exclusions: &'a Exclusions,
    /// Raised to stop it.
    pub(crate) cancelled: &'a AtomicBool,
}

/// A folder to walk, opened only when its turn comes: the descriptors held
/// are those of the folders on the way, never one per folder waiting.
struct Waiting {
    parent: Rc<Directory>,
    name: OsString,
    identity: FileIdentity,
}

impl Waiting {
    /// The folder it names, if it is still the one read.
    fn opened(&self) -> Result<Rc<Directory>, Unprinted> {
        entered(&self.parent, &self.name, self.identity).map(Rc::new)
    }
}

/// The folder `name` of `parent`, if it is still the folder `identity` read
/// there ([`okapi_platform::enter`]): one gone since is no longer what was
/// read either.
fn entered(
    parent: &Directory,
    name: &OsStr,
    identity: FileIdentity,
) -> Result<Directory, Unprinted> {
    let (folder, _) = okapi_platform::enter(parent, name, identity)?.ok_or(Unprinted::Changed)?;
    Ok(folder)
}

impl Walk<'_> {
    /// The print of the folder `name` of `parent`, if it is still the folder
    /// `identity` read there.
    pub(crate) fn print_in(
        &self,
        parent: &Directory,
        name: &OsStr,
        identity: FileIdentity,
    ) -> Result<Print, Unprinted> {
        self.print(entered(parent, name, identity)?)
    }

    /// The print of `folder`, walked by descriptors.
    fn print(&self, folder: Directory) -> Result<Print, Unprinted> {
        let mut print = Print {
            entries: 0,
            digest: 0,
            bytes: 0,
            newest: None,
        };
        let mut waiting = Vec::new();
        let mut next = Some(Rc::new(folder));
        while let Some(directory) = next.take() {
            self.go_on()?;
            self.read(&directory, &mut print, &mut waiting)?;
            next = waiting.pop().as_ref().map(Waiting::opened).transpose()?;
        }
        Ok(print)
    }

    /// Refused once the walk is cancelled.
    fn go_on(&self) -> Result<(), Unprinted> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(Unprinted::Cancelled);
        }
        Ok(())
    }

    /// Adds the entries of `directory` to `print`, its folders to `waiting`.
    fn read(
        &self,
        directory: &Rc<Directory>,
        print: &mut Print,
        waiting: &mut Vec<Waiting>,
    ) -> Result<(), Unprinted> {
        let names = directory.names().map_err(Unprinted::Io)?;
        // Each name is an entry: past the bound, none is read.
        let listed = u64::try_from(names.len()).unwrap_or(u64::MAX);
        if print.entries.saturating_add(listed) > self.most {
            return Err(Unprinted::TooLarge);
        }
        let mut statuses = Vec::with_capacity(names.len());
        // Every exclusion first: one is told as such whatever entry comes
        // before it.
        for (index, name) in names.into_iter().enumerate() {
            if index % CANCEL_LOOK_EVERY == 0 {
                self.go_on()?;
            }
            let status = directory.status_of(&name).map_err(|error| {
                tracing::debug!(?name, %error, code = error.raw_os_error(), "entry not read: no print");
                gone_or_failed(error)
            })?;
            if self.exclusions.excludes_name(&name)
                || self.exclusions.excludes_identity(status.identity)
            {
                return Err(Unprinted::Excluded);
            }
            statuses.push((name, status));
        }
        for (name, status) in statuses {
            if status.identity.device() != self.device || status.mount_root == Some(true) {
                tracing::debug!(?name, "entry of another mount: no print");
                return Err(Unprinted::Mount);
            }
            if status.owner != self.owner {
                tracing::debug!(
                    ?name,
                    owner = status.owner,
                    "entry of another user: no print"
                );
                return Err(Unprinted::Foreign);
            }
            print.entries += 1;
            let mut hasher = DefaultHasher::new();
            (status.identity, status.changed, status.size).hash(&mut hasher);
            // The entries come in no set order: summed, they need none.
            print.digest = print.digest.wrapping_add(hasher.finish());
            print.bytes = print.bytes.saturating_add(status.on_disk());
            print.newest = print.newest.max(Some(status.changed));
            if status.kind == EntryType::Directory {
                waiting.push(Waiting {
                    parent: Rc::clone(directory),
                    name,
                    identity: status.identity,
                });
            }
        }
        Ok(())
    }
}

// Real folders, read through descriptors: Linux only.
#[cfg(test)]
#[cfg(target_os = "linux")]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn walk_of<'a>(
        folder: &Path,
        exclusions: &'a Exclusions,
        cancelled: &'a AtomicBool,
    ) -> (Walk<'a>, Directory) {
        let directory = Directory::open(folder).unwrap();
        let status = directory.status().unwrap();
        let walk = Walk {
            owner: status.owner,
            device: status.identity.device(),
            most: MOST_ENTRIES,
            exclusions,
            cancelled,
        };
        (walk, directory)
    }

    #[test]
    fn a_walk_cancelled_gives_no_print() {
        let temporary = tempfile::tempdir().unwrap();
        let exclusions = Exclusions::none();
        let cancelled = AtomicBool::new(false);
        let (walk, empty) = walk_of(temporary.path(), &exclusions, &cancelled);
        assert_eq!(walk.print(empty).unwrap().entries, 0);

        cancelled.store(true, Ordering::Release);
        let (walk, empty) = walk_of(temporary.path(), &exclusions, &cancelled);
        assert!(
            matches!(walk.print(empty), Err(Unprinted::Cancelled)),
            "even an empty folder"
        );
    }

    #[test]
    fn a_walk_cancelled_in_a_folder_reads_none_of_its_entries() {
        let temporary = tempfile::tempdir().unwrap();
        let excluded = temporary.path().join("a");
        fs::write(&excluded, "a").unwrap();
        // Read, it would be told excluded.
        let exclusions = Exclusions::new([excluded]).unwrap();
        let cancelled = AtomicBool::new(true);
        let (walk, folder) = walk_of(temporary.path(), &exclusions, &cancelled);
        let mut print = Print {
            entries: 0,
            digest: 0,
            bytes: 0,
            newest: None,
        };
        let read = walk.read(&Rc::new(folder), &mut print, &mut Vec::new());
        assert!(matches!(read, Err(Unprinted::Cancelled)));
    }

    #[test]
    fn a_folder_entered_gone_or_replaced_has_changed_and_one_refused_is_a_refusal() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        fs::create_dir(base.join("kept")).unwrap();
        fs::create_dir(base.join("closed")).unwrap();
        let identity = |name: &str| {
            okapi_platform::file_identity(&fs::symlink_metadata(base.join(name)).unwrap()).unwrap()
        };
        let parent = Directory::open(base).unwrap();
        let name = OsStr::new;
        assert!(entered(&parent, name("kept"), identity("kept")).is_ok());
        assert!(matches!(
            entered(&parent, name("absent"), identity("kept")),
            Err(Unprinted::Changed)
        ));
        // Another folder than the one read at that name.
        assert!(matches!(
            entered(&parent, name("kept"), identity("closed")),
            Err(Unprinted::Changed)
        ));
        // A link to the very folder read: refused all the same.
        std::os::unix::fs::symlink(base.join("kept"), base.join("link")).unwrap();
        assert!(matches!(
            entered(&parent, name("link"), identity("kept")),
            Err(Unprinted::Changed)
        ));
        let closed = identity("closed");
        fs::set_permissions(base.join("closed"), fs::Permissions::from_mode(0o000)).unwrap();
        let refused = entered(&parent, name("closed"), closed);
        fs::set_permissions(base.join("closed"), fs::Permissions::from_mode(0o700)).unwrap();
        if refused.is_ok() {
            eprintln!("skipped: root enters every folder");
            return;
        }
        assert!(
            matches!(refused, Err(Unprinted::Io(ref error)) if error.kind() == std::io::ErrorKind::PermissionDenied),
            "{refused:?}"
        );
    }
}
