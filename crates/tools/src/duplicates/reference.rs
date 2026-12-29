//! The folders of reference: chosen by the user, their files are compared
//! and keep the other copies, but never go (invariant 7). What one must be
//! ([`Reference::read`]) and which of the folders searched are one, or lie
//! in one ([`open`]).

use std::io;
use std::path::{Path, PathBuf};

use okapi_engine::Exclusions;
use okapi_platform::{Directory, filesystem_is_sure, filesystem_of};

use super::search::StartError;
use crate::listing::{Opened, Root, SearchError, open_roots};

/// How the type of the filesystem a real path lies on is read.
pub(super) type FilesystemReader = fn(&Path) -> io::Result<Option<String>>;

/// Why a folder cannot be one of reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ReferenceRefusal {
    #[error("not an absolute path without `..`")]
    Invalid,
    #[error("not a folder")]
    NotADirectory,
    #[error("unreadable: {0}")]
    Unreadable(io::ErrorKind),
    /// Its filesystem is unknown, may show the files of another again (FUSE,
    /// network, stacked) or keeps no change date of its own (FAT): a copy
    /// there would keep nothing.
    #[error("on a filesystem where no copy can be checked")]
    UnsureFilesystem,
}

/// A folder of reference, as it was when read: where it really was, none
/// when it was absent, and what tells a path below it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    path: PathBuf,
    real: Option<PathBuf>,
    /// This folder alone, as the exclusions compare one: by its path, then
    /// by the identity of the folders on the way to a file.
    folder: Exclusions,
}

impl Reference {
    /// Reads the folder of reference at `path`: the one rule of what it must
    /// be, asked when it is chosen and at each search. Absent (a disk
    /// unplugged, a link to nowhere, a folder renamed), it is told so by
    /// [`Self::real`], and still protects its path. It reads the disk: never
    /// call it from the interface's thread.
    ///
    /// # Errors
    ///
    /// Why it cannot be one: what it protects would be guessed.
    pub fn read(path: &Path) -> Result<Self, ReferenceRefusal> {
        Self::read_with(path, filesystem_of)
    }

    /// [`Self::read`], its filesystem read by `filesystem`.
    pub(super) fn read_with(
        path: &Path,
        filesystem: FilesystemReader,
    ) -> Result<Self, ReferenceRefusal> {
        let reference = Self::judged(path, filesystem);
        match &reference {
            Ok(reference) => tracing::debug!(
                path = %path.display(),
                real = ?reference.real,
                "folder of reference read"
            ),
            Err(refusal) => {
                tracing::warn!(path = %path.display(), ?refusal, "folder of reference refused");
            }
        }
        reference
    }

    fn judged(path: &Path, filesystem: FilesystemReader) -> Result<Self, ReferenceRefusal> {
        let folder = [path.to_path_buf()];
        // An exclusion may be a pattern (`*.log`), a folder never.
        let as_written = Exclusions::as_written(folder.clone())
            .ok()
            .filter(|_| path.is_absolute())
            .ok_or(ReferenceRefusal::Invalid)?;
        let unreadable = |error: io::Error| {
            tracing::debug!(path = %path.display(), %error, code = error.raw_os_error(), "folder of reference unreadable");
            ReferenceRefusal::Unreadable(error.kind())
        };
        // Absence comes first: a link to nowhere would read as unreadable.
        let metadata = match std::fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Self {
                    path: path.to_path_buf(),
                    real: None,
                    folder: as_written,
                });
            }
            Err(error) if error.kind() == io::ErrorKind::NotADirectory => {
                return Err(ReferenceRefusal::NotADirectory);
            }
            Err(error) => return Err(unreadable(error)),
        };
        if !metadata.is_dir() {
            return Err(ReferenceRefusal::NotADirectory);
        }
        let real = std::fs::canonicalize(path).map_err(unreadable)?;
        Directory::open(&real).map_err(unreadable)?;
        let kind = filesystem(&real)
            .inspect_err(|error| {
                tracing::warn!(path = %path.display(), %error, code = error.raw_os_error(), "mounts unreadable: the filesystem of a folder of reference cannot be told");
            })
            .ok()
            .flatten();
        if !filesystem_is_sure(kind.as_deref()) {
            tracing::debug!(path = %path.display(), filesystem = kind, "folder of reference on an unsure filesystem");
            return Err(ReferenceRefusal::UnsureFilesystem);
        }
        let folder = Exclusions::new(folder).map_err(|error| {
            tracing::debug!(path = %path.display(), %error, "folder of reference not located");
            ReferenceRefusal::Unreadable(io::ErrorKind::Other)
        })?;
        Ok(Self {
            path: path.to_path_buf(),
            real: Some(real),
            folder,
        })
    }

    /// As the user chose it.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Where it really was, `None` when it was absent.
    #[must_use]
    pub fn real(&self) -> Option<&Path> {
        self.real.as_deref()
    }

    /// Whether `path` lies in it, or is it, by the path alone: nothing is
    /// read.
    pub(super) fn holds(&self, path: &Path) -> bool {
        self.folder.excludes(path)
    }

    /// Whether `path` or a folder on its way is this very folder, shown or
    /// moved elsewhere.
    pub(super) fn holds_through_identity(&self, path: &Path) -> bool {
        self.folder.excludes_through_identity(path)
    }
}

/// The deepest of `references` that holds `path` as `holds` tells, by its
/// rank.
fn deepest(references: &[Reference], holds: impl Fn(&Reference) -> bool) -> Option<usize> {
    references
        .iter()
        .enumerate()
        .filter(|(_, reference)| holds(reference))
        .max_by_key(|(_, reference)| {
            let place = reference.real().unwrap_or(reference.path());
            place.components().count()
        })
        .map(|(rank, _)| rank)
}

/// The rank of the folder of reference the folder searched `root` is in, if
/// any, by its path or by the identity of a folder on its way.
fn holding(references: &[Reference], root: &Root) -> Option<usize> {
    let by_path = deepest(references, |reference| reference.holds(&root.path));
    let found = by_path.or_else(|| {
        deepest(references, |reference| {
            reference.holds_through_identity(&root.path)
        })
    });
    if let Some(rank) = found {
        tracing::info!(
            path = %root.path.display(),
            reference = ?references.get(rank).map(Reference::path),
            told_by = if by_path.is_some() { "path" } else { "identity" },
            "folder searched lies in one of reference"
        );
    }
    found
}

/// Opens the folders `roots` to search and the `references` that are there,
/// each once, those of reference first: a file seen both ways (a bind mount)
/// is then the reference's.
pub(super) fn open(roots: &[PathBuf], references: &[Reference]) -> Result<Opened, StartError> {
    if roots.is_empty() {
        return Err(SearchError::NoRoot.into());
    }
    for reference in references {
        tracing::info!(
            path = %reference.path.display(),
            real = ?reference.real,
            absent = reference.real.is_none(),
            "folder of reference"
        );
    }
    let present = references
        .iter()
        .enumerate()
        .filter_map(|(rank, reference)| Some((reference.real()?, Some(rank))));
    let searched = roots.iter().map(|root| (root.as_path(), None));
    let Opened { roots, directories } = open_roots(present.chain(searched))?;
    let (kept, ordinary): (Vec<_>, Vec<_>) = roots
        .into_iter()
        .zip(directories)
        .map(|(mut root, directory)| {
            root.reference = root.reference.or_else(|| holding(references, &root));
            (root, directory)
        })
        .partition(|(root, _)| root.reference.is_some());
    if ordinary.is_empty() {
        tracing::warn!("every folder to search is one of reference: nothing could go");
        return Err(StartError::OnlyReferences);
    }
    let (roots, directories) = kept.into_iter().chain(ordinary).unzip();
    Ok(Opened { roots, directories })
}
