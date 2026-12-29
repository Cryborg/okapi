//! The table of mounts, read once for a walk, and the mount points below a
//! folder: a walk never even reads one (`EntryStatus::other_mount` judges the
//! rest), but the parts of its disk an analysis enters
//! ([`crate::disk_usage`]).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use okapi_platform::{MountList, mount_of};

/// The mounts of this process; none, said, when they cannot be read.
pub(crate) fn table() -> MountList {
    match okapi_platform::mounts() {
        Ok(list) => {
            if list.malformed > 0 {
                tracing::warn!(
                    lines = list.malformed,
                    "mounts partly unreadable: a mount missed is read for being one"
                );
            }
            list
        }
        Err(error) => {
            // Each directory is still read for being a mount root.
            tracing::warn!(%error, "mounts unreadable: a mount that stopped answering may hold the walk");
            MountList::default()
        }
    }
}

/// The mount points of `list` strictly below `root`, and the filesystem
/// `root` is on.
pub(crate) fn points_below(root: &Path, list: &MountList) -> (BTreeSet<PathBuf>, Option<String>) {
    let filesystem = mount_of(root, &list.mounts).map(|mount| mount.filesystem.clone());
    let below = list
        .mounts
        .iter()
        .map(|mount| &mount.mount_point)
        .filter(|point| point.starts_with(root) && *point != root)
        .cloned()
        .collect();
    (below, filesystem)
}

/// [`points_below`], in the table as it is now.
#[cfg(any(feature = "duplicates", feature = "large-files"))]
pub(crate) fn mounts_below(root: &Path) -> (BTreeSet<PathBuf>, Option<String>) {
    points_below(root, &table())
}
