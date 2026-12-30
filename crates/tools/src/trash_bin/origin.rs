//! Where an entry of a trash goes back to: the path its `.trashinfo` says,
//! its links resolved one name at a time, without ever touching a mount the
//! trash's own path does not cross (a network share that stopped answering
//! would hold the reading).

use std::collections::{BTreeSet, HashMap};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use okapi_platform::{Mount, mount_of};

/// How many links are followed on one path, as Linux does (`MAXSYMLINKS`).
const MOST_LINKS: usize = 40;

/// Where an entry of a trash was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// It can be put back there. Links resolved, but for what follows a name
    /// missing, or that is no folder.
    Place(PathBuf),
    /// Known, but on another mount than its trash: moving it back would copy
    /// it.
    OtherDisk(PathBuf),
    /// Its `.trashinfo` does not say it, or it has none.
    Unknown,
}

/// What a name on the way is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Named {
    Folder,
    /// A link, and what it says.
    Link(PathBuf),
    /// Missing, not a folder, or not readable: nothing below it is read.
    Unusable,
}

/// What the name at `path`, whose folders are all real ones, is.
pub(super) fn named(path: &Path) -> Named {
    let read = fs::symlink_metadata(path).and_then(|metadata| {
        if metadata.is_dir() {
            Ok(Named::Folder)
        } else if metadata.is_symlink() {
            fs::read_link(path).map(Named::Link)
        } else {
            Ok(Named::Unusable)
        }
    });
    read.unwrap_or_else(|error| {
        if error.kind() != io::ErrorKind::NotFound {
            tracing::debug!(path = ?path, %error, code = error.raw_os_error(), "folder of an origin unreadable");
        }
        Named::Unusable
    })
}

/// Resolves the origins of the entries of one trash, each folder once.
pub(super) struct Resolver<'a, R> {
    /// What a relative path starts from: resolved.
    base: &'a Path,
    mounts: &'a [Mount],
    /// The mount of the trash.
    own: Option<u32>,
    /// The mounts the path of the trash crosses.
    crossed: BTreeSet<u32>,
    named: R,
    /// The origin of an entry of each folder already met, as written.
    folders: HashMap<PathBuf, Folder>,
}

/// Where a folder leads.
#[derive(Debug, Clone)]
struct Folder {
    path: PathBuf,
    /// Whether it is on the mount of the trash.
    own_mount: bool,
}

impl<'a, R: Fn(&Path) -> Named> Resolver<'a, R> {
    /// For the trash whose `files` folder is `files`, a real path.
    pub(super) fn new(base: &'a Path, files: &Path, mounts: &'a [Mount], named: R) -> Self {
        let mount_id = |path: &Path| mount_of(path, mounts).map(|mount| mount.id);
        Self {
            base,
            mounts,
            own: mount_id(files),
            crossed: files.ancestors().filter_map(mount_id).collect(),
            named,
            folders: HashMap::new(),
        }
    }

    /// Where the path `written` in a `.trashinfo` leads. Its last name is
    /// kept as it is: an entry that was a link goes back as one.
    pub(super) fn origin(&mut self, written: &Path) -> Origin {
        let written = self.base.join(written);
        let (Some(folder), Some(name)) = (written.parent(), written.file_name()) else {
            return Origin::Unknown;
        };
        let found = if let Some(found) = self.folders.get(folder) {
            found
        } else {
            let found = self.resolved(folder);
            self.folders.entry(folder.to_path_buf()).or_insert(found)
        };
        let path = found.path.join(name);
        if found.own_mount {
            Origin::Place(path)
        } else {
            Origin::OtherDisk(path)
        }
    }

    /// Where the absolute path `folder` leads.
    fn resolved(&self, folder: &Path) -> Folder {
        let mut reached = PathBuf::new();
        // The names still to follow, the next one last.
        let mut left = names_of(folder);
        let mut links = 0;
        while let Some(name) = left.pop() {
            match Path::new(&name).components().next() {
                None | Some(Component::CurDir) => continue,
                Some(Component::RootDir | Component::Prefix(_)) => {
                    reached = PathBuf::from(&name);
                    continue;
                }
                Some(Component::ParentDir) => {
                    // The root is its own parent.
                    reached.pop();
                    continue;
                }
                Some(Component::Normal(_)) => {}
            }
            let next = reached.join(&name);
            // Judged before it is read: reading a name is what a share that
            // stopped answering holds.
            if !self.is_crossed(&next) {
                return Folder {
                    path: with_names(next, &left),
                    own_mount: false,
                };
            }
            match (self.named)(&next) {
                Named::Folder => reached = next,
                Named::Link(target) if links < MOST_LINKS => {
                    links += 1;
                    left.extend(names_of(&target));
                }
                Named::Link(_) | Named::Unusable => {
                    reached = with_names(next, &left);
                    break;
                }
            }
        }
        let own_mount = self
            .mount_id(&reached)
            .is_some_and(|id| self.own == Some(id));
        Folder {
            path: reached,
            own_mount,
        }
    }

    fn mount_id(&self, path: &Path) -> Option<u32> {
        mount_of(path, self.mounts).map(|mount| mount.id)
    }

    fn is_crossed(&self, path: &Path) -> bool {
        self.mount_id(path)
            .is_some_and(|id| self.crossed.contains(&id))
    }
}

/// The components of `path`, the first one last.
fn names_of(path: &Path) -> Vec<OsString> {
    path.components()
        .rev()
        .map(|component| component.as_os_str().to_os_string())
        .collect()
}

/// `path` followed by the names `left`, the next one last.
fn with_names(mut path: PathBuf, left: &[OsString]) -> PathBuf {
    path.extend(
        left.iter()
            .rev()
            .map(OsString::as_os_str)
            .filter(|name| *name != OsStr::new(".")),
    );
    path
}
