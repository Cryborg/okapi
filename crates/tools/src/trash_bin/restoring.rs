//! Entries of the trashes put back where they were, or in a folder the user
//! chose, named by identifiers of a report only (invariant 1), one after the
//! other: each is read again just before it goes. In doubt it stays in its
//! trash.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use okapi_platform::{
    EntryStatus, InformationRefusal, RestoreError, TrashContents, Unreached, effective_user,
    home_trash, is_volume_trash_name, one_at_a_time,
};

use super::origin::Origin;
use super::reading::canonical;
use super::report::{BinItem, BinItemId, BinReport, Said};
use crate::trashing::Refusal;

/// Why an entry stayed in its trash, or was no longer there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepReason {
    /// The identifier is not of this report (invariant 1).
    UnknownItem,
    /// Nothing says where it was, or it was on another disk.
    NoPlace,
    /// Something has its name where it goes.
    Taken,
    /// A link or a file is now on the way to where it goes.
    Blocked,
    /// It is no longer in its trash, or the trash is no longer there.
    Gone,
    /// Its `.trashinfo` no longer says what was read, or a link is now on
    /// the way to its trash.
    Changed,
    /// Where it goes is on another filesystem, or another mount.
    OtherDevice,
    /// The folder chosen for it is in a trash.
    InTrash,
    /// The system refused, with its error.
    Refused(Refusal),
}

impl KeepReason {
    /// A stable key, for traces.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::UnknownItem => "unknownItem",
            Self::NoPlace => "noPlace",
            Self::Taken => "taken",
            Self::Blocked => "blocked",
            Self::Gone => "gone",
            Self::Changed => "changed",
            Self::OtherDevice => "otherDevice",
            Self::InTrash => "inTrash",
            Self::Refused(_) => "refused",
        }
    }
}

impl From<&io::Error> for KeepReason {
    fn from(error: &io::Error) -> Self {
        Self::Refused(error.into())
    }
}

impl From<RestoreError> for KeepReason {
    fn from(error: RestoreError) -> Self {
        match error {
            RestoreError::Taken => Self::Taken,
            RestoreError::Blocked => Self::Blocked,
            RestoreError::Gone => Self::Gone,
            RestoreError::OtherDevice => Self::OtherDevice,
            RestoreError::Io(error) => (&error).into(),
        }
    }
}

/// What became of an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreResult {
    /// Back at its place ([`Origin::Place`]), or in the folder chosen.
    Restored,
    Kept(KeepReason),
}

/// What became of one identifier asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestoreOutcome {
    pub id: BinItemId,
    pub result: RestoreResult,
}

/// What a restoration did, one outcome per identifier asked for, each once,
/// in the order they were restored: that of the report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreReceipt {
    outcomes: Vec<RestoreOutcome>,
}

impl RestoreReceipt {
    #[must_use]
    pub fn outcomes(&self) -> &[RestoreOutcome] {
        &self.outcomes
    }

    /// How many entries are back.
    #[must_use]
    pub fn restored(&self) -> usize {
        self.outcomes
            .iter()
            .filter(|outcome| outcome.result == RestoreResult::Restored)
            .count()
    }
}

/// Puts the entries `ids` of `report` back where they were, the last trashed
/// first whatever their order in `ids`: a folder is back before what was
/// trashed from it, and of two entries of one place the last has it. Nothing
/// changes a trash meanwhile, in all of Okapi: this may wait for it, and
/// reads the disk, so it is never called on the interface's thread.
#[must_use]
pub fn restore(report: &BinReport, ids: &[BinItemId]) -> RestoreReceipt {
    let _span =
        tracing::info_span!("trash_bin", operation = "restore", requested = ids.len()).entered();
    let _one_at_a_time = one_at_a_time();
    let user = effective_user();
    // Ordered as the report is.
    let ids: BTreeSet<BinItemId> = ids.iter().copied().collect();
    let outcomes = ids
        .into_iter()
        .map(|id| {
            let result = restored(report, id, |item| put_back(item, user));
            RestoreOutcome { id, result }
        })
        .collect();
    let receipt = RestoreReceipt { outcomes };
    tracing::info!(
        restored = receipt.restored(),
        kept = receipt.outcomes().len() - receipt.restored(),
        "restoration finished"
    );
    receipt
}

/// Puts the entry `id` of `report` in `folder`, which the user chose, under
/// its own name, whatever its origin. Like [`restore`], it may wait and reads
/// the disk: never called on the interface's thread.
#[must_use]
pub fn restore_into(report: &BinReport, id: BinItemId, folder: &Path) -> RestoreResult {
    let _span = tracing::info_span!("trash_bin", operation = "restore_into", ?folder).entered();
    let _one_at_a_time = one_at_a_time();
    let user = effective_user();
    restored(report, id, |item| {
        put_into(item, folder, report.data(), user)
    })
}

/// What `put` made of the entry `id` of `report`, traced.
fn restored(
    report: &BinReport,
    id: BinItemId,
    put: impl FnOnce(&BinItem) -> Result<PathBuf, KeepReason>,
) -> RestoreResult {
    let Some(item) = report.find(id) else {
        tracing::warn!(?id, "entry of another report asked for: kept (invariant 1)");
        return RestoreResult::Kept(KeepReason::UnknownItem);
    };
    match put(item) {
        Ok(to) => {
            tracing::info!(to = ?to, files = ?item.files(), trashed = ?item.trashed(), "entry of the trash restored");
            RestoreResult::Restored
        }
        Err(reason) => {
            trace_kept(item, reason);
            RestoreResult::Kept(reason)
        }
    }
}

fn trace_kept(item: &BinItem, reason: KeepReason) {
    let (origin, files, trashed) = (item.origin(), item.files(), item.trashed());
    match reason {
        KeepReason::Refused(refusal) => tracing::warn!(
            ?origin,
            ?files,
            ?trashed,
            reason = reason.key(),
            kind = ?refusal.kind,
            code = refusal.code,
            "entry kept in the trash: refused"
        ),
        _ => {
            tracing::info!(
                ?origin,
                ?files,
                ?trashed,
                reason = reason.key(),
                "entry not restored"
            );
        }
    }
}

/// Puts `item` back where it was; where it is now.
///
/// # Errors
///
/// Why it was not put back.
pub(super) fn put_back(item: &BinItem, user: Option<u32>) -> Result<PathBuf, KeepReason> {
    let Origin::Place(to) = item.origin() else {
        return Err(KeepReason::NoPlace);
    };
    move_out(item, to, user)?;
    Ok(to.clone())
}

/// Puts `item` in `folder`, resolved here: no link is followed after. Refused
/// in a trash, that of the data folder `data` or a volume's: nothing would
/// say of it there where it was.
fn put_into(
    item: &BinItem,
    folder: &Path,
    data: &Path,
    user: Option<u32>,
) -> Result<PathBuf, KeepReason> {
    let folder = fs::canonicalize(folder).map_err(|error| KeepReason::from(&error))?;
    let in_home_trash = canonical(&home_trash(data))
        .map_err(|error| KeepReason::from(&error))?
        .is_some_and(|trash| folder.starts_with(trash));
    if in_home_trash || folder.iter().any(is_volume_trash_name) {
        return Err(KeepReason::InTrash);
    }
    let to = folder.join(item.name());
    move_out(item, &to, user)?;
    Ok(to)
}

/// Moves `item` to `to`, if its trash is still `user`'s and still says of it
/// what was read.
///
/// It is not told by its identity: FAT and exFAT give a file another one each
/// time it is read again from the disk. That its `.trashinfo` says the same
/// place and the same date is enough to know it, and nothing is deleted.
fn move_out(item: &BinItem, to: &Path, user: Option<u32>) -> Result<(), KeepReason> {
    let contents = match TrashContents::open(item.files()) {
        Ok(Some(contents)) => contents,
        Ok(None) => return Err(KeepReason::Gone),
        Err(Unreached::Changed) => return Err(KeepReason::Changed),
        Err(Unreached::Io(error)) => return Err((&error).into()),
    };
    let owner = contents
        .status()
        .map_err(|error| KeepReason::from(&error))?
        .owner;
    if user != Some(owner) {
        tracing::warn!(files = ?item.files(), owner, ?user, "trash of another account: nothing taken from it");
        return Err((&io::Error::from(io::ErrorKind::PermissionDenied)).into());
    }
    if let Err(error) = contents.status_of(item.trashed()) {
        return Err(if error.kind() == io::ErrorKind::NotFound {
            KeepReason::Gone
        } else {
            (&error).into()
        });
    }
    let information = information_unchanged(item, &contents)?;
    contents.restore(item.trashed(), to, information.as_ref())?;
    Ok(())
}

/// The status of the `.trashinfo` of `item`, which still says what was read;
/// `None` when none could be read, then as now.
fn information_unchanged(
    item: &BinItem,
    contents: &TrashContents,
) -> Result<Option<EntryStatus>, KeepReason> {
    match (item.said(), contents.information(item.trashed())) {
        (None, Err(refusal)) => {
            tracing::debug!(trashed = ?item.trashed(), reason = %refusal, "information still says nothing");
            Ok(None)
        }
        (Some(_), Err(refusal)) => {
            tracing::debug!(trashed = ?item.trashed(), reason = %refusal, "information no longer read");
            Err(match refusal {
                InformationRefusal::Io(error) => (&error).into(),
                _ => KeepReason::Changed,
            })
        }
        (said, Ok(information)) => {
            let status = information.status;
            if said == Some(&Said::from(information)) {
                Ok(Some(status))
            } else {
                Err(KeepReason::Changed)
            }
        }
    }
}
