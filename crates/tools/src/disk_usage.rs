//! What takes the space of a folder: an analysis on threads of its own
//! ([`UsageScan`]), read as it goes, directory by directory ([`View`]), the
//! files of one read again when it is opened ([`UsageScan::files`]), one
//! directory read again whole when asked ([`UsageScan::read_again`]). It
//! never follows a link, enters no other disk mounted below, counts a file
//! of several names once, and removes nothing.

mod files;
mod parts;
mod scan;
mod tree;

pub use files::{FileEntry, FileKind};
pub use scan::{
    AgainError, Extent, FilesError, Outcome, Progress, ReadAgain, ScanError, UsageScan,
    default_threads, shares_data,
};
pub use tree::{Entry, NodeId, NodeState, Size, View};

// Real folders, read through descriptors: Linux only.
#[cfg(test)]
#[cfg(target_os = "linux")]
mod tests;
