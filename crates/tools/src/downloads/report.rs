//! What a reading found: the downloads left alone, the oldest first, each
//! known by an identifier valid in this report only (invariant 1).

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use okapi_engine::report_nonce;
use okapi_platform::{EntryStatus, EntryType, FileIdentity, Trash};

use crate::file_kind::FileKind;
use crate::listing::{Root, Seen};
use crate::print::Print;

/// The extensions browsers give a download under way (Firefox, Chromium):
/// one left alone was given up.
const UNFINISHED: [&str; 2] = ["part", "crdownload"];

/// The identifier of a download, valid only in the report that gave it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DownloadId {
    report: u64,
    index: usize,
}

/// What a download is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Content {
    File {
        kind: FileKind,
        /// A browser never finished it.
        unfinished: bool,
    },
    Folder {
        /// How many entries it holds, to the deepest.
        entries: u64,
    },
}

/// A file or a folder of the downloads folder, as it was read.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) path: PathBuf,
    pub(crate) seen: Seen,
    /// What it holds, for a folder.
    pub(crate) print: Option<Print>,
}

impl Entry {
    /// When it last changed: for a folder, it or anything in it.
    pub(crate) fn changed(&self) -> SystemTime {
        self.print
            .and_then(|print| print.newest)
            .map_or(self.seen.changed, |newest| newest.max(self.seen.changed))
    }
}

/// A download left alone.
#[derive(Debug, PartialEq, Eq)]
pub struct Download {
    id: DownloadId,
    entry: Entry,
}

impl Download {
    #[must_use]
    pub const fn id(&self) -> DownloadId {
        self.id
    }

    /// Its canonical path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.entry.path
    }

    /// What it was when read: what showing it in its folder checks it still
    /// is.
    #[must_use]
    pub const fn identity(&self) -> FileIdentity {
        self.entry.seen.identity
    }

    /// When it last changed on this disk (its inode's change, which an
    /// archive unpacked does not set back): for a folder, it or anything in
    /// it. Renaming counts as a change: it may look newer than it is, never
    /// older.
    #[must_use]
    pub fn changed(&self) -> SystemTime {
        self.entry.changed()
    }

    /// What it takes on disk, the most the trash frees once emptied.
    #[must_use]
    pub fn on_disk(&self) -> u64 {
        self.entry
            .print
            .map_or(self.entry.seen.on_disk, |print| print.bytes)
    }

    #[must_use]
    pub fn content(&self) -> Content {
        match self.entry.print {
            Some(print) => Content::Folder {
                entries: print.entries,
            },
            None => Content::File {
                kind: FileKind::of(self.path()),
                unfinished: self.path().extension().is_some_and(|extension| {
                    UNFINISHED
                        .iter()
                        .any(|known| extension.eq_ignore_ascii_case(known))
                }),
            },
        }
    }

    pub(crate) const fn seen(&self) -> &Seen {
        &self.entry.seen
    }

    pub(crate) const fn print(&self) -> Option<&Print> {
        self.entry.print.as_ref()
    }

    /// Whether `status`, read in the trash once moved, is this download. A
    /// folder is known by its identity: what it holds was read just before.
    pub(crate) fn is_moved(&self, status: &EntryStatus) -> bool {
        if self.entry.print.is_some() {
            status.kind == EntryType::Directory && status.identity == self.identity()
        } else {
            self.entry.seen.is_moved(status)
        }
    }
}

/// How many entries of the downloads folder are not listed, by why.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Unlisted {
    /// Changed too recently, or while read.
    pub recent: u64,
    pub hidden: u64,
    /// Neither a file nor a folder: a link, a socket, a pipe.
    pub others: u64,
    /// Excluded by the user, or holding what is.
    pub excluded: u64,
    /// Another user's.
    pub other_owners: u64,
    pub mounts: u64,
    /// Not read whole: a folder holding a mount, another user's entry or
    /// too many entries, or an entry the system refused.
    pub unverifiable: u64,
}

/// What a reading found. It cannot be built outside this crate nor
/// serialized: moving downloads away takes the report and identifiers of it
/// (invariant 1).
#[derive(Debug)]
pub struct DownloadsReport {
    id: u64,
    root: Root,
    downloads: Vec<Download>,
    unlisted: Unlisted,
    excluded: bool,
}

impl DownloadsReport {
    /// Numbers `entries`, the oldest first, then by path.
    pub(crate) fn new(root: Root, mut entries: Vec<Entry>, unlisted: Unlisted) -> Self {
        let id = report_nonce();
        entries.sort_by(|left, right| {
            left.changed()
                .cmp(&right.changed())
                .then_with(|| left.path.cmp(&right.path))
        });
        let downloads = entries
            .into_iter()
            .enumerate()
            .map(|(index, entry)| Download {
                id: DownloadId { report: id, index },
                entry,
            })
            .collect();
        Self {
            id,
            root,
            downloads,
            unlisted,
            excluded: false,
        }
    }

    /// The report of a folder the user excludes: none of its entries was read.
    pub(crate) fn of_excluded(root: Root) -> Self {
        Self {
            excluded: true,
            ..Self::new(root, Vec::new(), Unlisted::default())
        }
    }

    /// The downloads, the oldest first.
    #[must_use]
    pub fn downloads(&self) -> &[Download] {
        &self.downloads
    }

    /// The folder read, where it really is.
    #[must_use]
    pub fn folder(&self) -> &Path {
        &self.root.path
    }

    /// Whether the user excludes the whole folder: none of its entries was
    /// read.
    #[must_use]
    pub const fn excluded(&self) -> bool {
        self.excluded
    }

    #[must_use]
    pub const fn unlisted(&self) -> &Unlisted {
        &self.unlisted
    }

    /// Whether the folder lies on the device of `bin`: the trash takes only
    /// what lies on its own.
    #[must_use]
    pub fn lies_on(&self, bin: &Trash) -> bool {
        self.root.identity.device() == bin.device()
    }

    /// The download with this identifier, if it comes from this report.
    #[must_use]
    pub fn find(&self, id: DownloadId) -> Option<&Download> {
        if id.report != self.id {
            return None;
        }
        self.downloads.get(id.index)
    }

    pub(crate) const fn root(&self) -> &Root {
        &self.root
    }
}
