//! What a reading found: the entries of every trash, each known by an
//! identifier valid in this report only (invariant 1).

use std::cmp::Reverse;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use okapi_engine::report_nonce;
use okapi_platform::Information;

use super::origin::Origin;
use crate::file_kind::FileKind;

/// The identifier of an entry, valid only in the report that gave it. Those
/// of one report are ordered as its entries are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BinItemId {
    report: u64,
    index: usize,
}

/// What an entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Content {
    File {
        /// By the extension of its own name.
        kind: FileKind,
        bytes: u64,
    },
    Folder,
    Link,
}

/// What the `.trashinfo` of an entry said, as written: what it must still
/// say for the entry to be the one shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Said {
    origin: Option<PathBuf>,
    date: Option<SystemTime>,
}

impl From<Information> for Said {
    fn from(information: Information) -> Self {
        Self {
            origin: information.origin,
            date: information.date,
        }
    }
}

/// An entry of a trash, as it was read.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Entry {
    pub(super) name: OsString,
    pub(super) origin: Origin,
    pub(super) deleted: Option<SystemTime>,
    pub(super) content: Content,
    /// The `files` folder of its trash.
    pub(super) files: PathBuf,
    /// Its name there.
    pub(super) trashed: OsString,
    /// `None` when it has no `.trashinfo` that can be read.
    pub(super) said: Option<Said>,
}

impl Entry {
    /// The last trashed first, those without a date at the end; at the same
    /// second, the shortest origin: a folder goes back before what was
    /// trashed from it.
    fn rank(&self) -> impl Ord + '_ {
        let origin = match &self.origin {
            Origin::Place(path) | Origin::OtherDisk(path) => Some(path),
            Origin::Unknown => None,
        };
        (
            Reverse(self.deleted),
            origin.map(|path| path.as_os_str().len()),
            &self.name,
            &self.files,
            &self.trashed,
        )
    }
}

/// An entry of a trash.
#[derive(Debug, PartialEq, Eq)]
pub struct BinItem {
    id: BinItemId,
    entry: Entry,
}

impl BinItem {
    #[must_use]
    pub const fn id(&self) -> BinItemId {
        self.id
    }

    /// The name it had where it was; the one it has in the trash when
    /// nothing says it.
    #[must_use]
    pub fn name(&self) -> &OsStr {
        &self.entry.name
    }

    #[must_use]
    pub const fn origin(&self) -> &Origin {
        &self.entry.origin
    }

    /// When it went to the trash, if known.
    #[must_use]
    pub const fn deleted(&self) -> Option<SystemTime> {
        self.entry.deleted
    }

    #[must_use]
    pub const fn content(&self) -> Content {
        self.entry.content
    }

    /// The `files` folder of its trash.
    pub(super) fn files(&self) -> &Path {
        &self.entry.files
    }

    /// Its name in the trash.
    pub(super) fn trashed(&self) -> &OsStr {
        &self.entry.trashed
    }

    /// What its `.trashinfo` said.
    pub(super) const fn said(&self) -> Option<&Said> {
        self.entry.said.as_ref()
    }
}

/// What a reading found. It cannot be built outside this crate nor
/// serialized: a restoration takes the report and identifiers of it
/// (invariant 1).
#[derive(Debug)]
pub struct BinReport {
    id: u64,
    items: Vec<BinItem>,
    /// The user's data folder, whose trash takes nothing back.
    data: PathBuf,
}

impl BinReport {
    /// Orders `entries` as they go back ([`Entry::rank`]), and numbers them.
    pub(super) fn new(mut entries: Vec<Entry>, data: PathBuf) -> Self {
        let id = report_nonce();
        entries.sort_by(|left, right| left.rank().cmp(&right.rank()));
        let items = entries
            .into_iter()
            .enumerate()
            .map(|(index, entry)| BinItem {
                id: BinItemId { report: id, index },
                entry,
            })
            .collect();
        Self { id, items, data }
    }

    /// The entries, the last trashed first, those without a date at the end.
    #[must_use]
    pub fn items(&self) -> &[BinItem] {
        &self.items
    }

    pub(super) fn data(&self) -> &Path {
        &self.data
    }

    /// The entry `id` names, if it is of this report.
    #[must_use]
    pub fn find(&self, id: BinItemId) -> Option<&BinItem> {
        (id.report == self.id)
            .then(|| self.items.get(id.index))
            .flatten()
    }
}
