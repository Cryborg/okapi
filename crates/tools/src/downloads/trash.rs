//! Downloads moved to the trash, named by identifiers of a report only
//! (invariant 1), one after the other: each is read again just before it
//! goes, a folder to its deepest entry, and once in the trash (invariant 7).

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::sync::atomic::AtomicBool;

use okapi_engine::Exclusions;
use okapi_platform::{Directory, Trash, tells_mount_roots};

use super::report::{Download, DownloadId, DownloadsReport};
use crate::listing::{Unlocated, located};
use crate::print::{MOST_ENTRIES, Print, Unprinted, Walk, excluded};
pub use crate::trashing::Refusal;
use crate::trashing::{Moved, deleted_now, moved, one_at_a_time};

/// Why a download stayed where it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepReason {
    /// The identifier is not of this report (invariant 1).
    UnknownDownload,
    /// This system cannot tell a mount point from a folder: nothing moves.
    UnsupportedSystem,
    /// The user excluded it, or something in it, since the reading.
    Excluded,
    /// It is on another filesystem than the trash.
    OtherDevice,
    /// It is no longer what was read: written, replaced, given to another
    /// or given another name, it or, for a folder, anything in it.
    Changed,
    /// It is no longer at its path.
    Gone,
    /// The system refused, with its error.
    Refused(Refusal),
}

impl KeepReason {
    /// A stable key, for traces.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::UnknownDownload => "unknownDownload",
            Self::UnsupportedSystem => "unsupportedSystem",
            Self::Excluded => "excluded",
            Self::OtherDevice => "otherDevice",
            Self::Changed => "changed",
            Self::Gone => "gone",
            Self::Refused(_) => "refused",
        }
    }
}

impl From<Unlocated> for KeepReason {
    fn from(unlocated: Unlocated) -> Self {
        match unlocated {
            Unlocated::Changed => Self::Changed,
            Unlocated::Gone => Self::Gone,
            Unlocated::Refused(error) => Self::Refused((&error).into()),
        }
    }
}

impl From<Unprinted> for KeepReason {
    fn from(unprinted: Unprinted) -> Self {
        match unprinted {
            Unprinted::Excluded => Self::Excluded,
            Unprinted::Io(error) => Self::Refused((&error).into()),
            Unprinted::TooLarge
            | Unprinted::Mount
            | Unprinted::Foreign
            | Unprinted::Changed
            | Unprinted::Cancelled => Self::Changed,
        }
    }
}

/// What became of a download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrashResult {
    /// In the trash; what it takes on disk, at most, is freed once the
    /// trash is emptied.
    Trashed {
        bytes: u64,
    },
    Kept(KeepReason),
    /// Something went to the trash in its name that is not known to be the
    /// download as checked: it stays there, restorable, nothing counted.
    Unchecked,
}

/// What became of one identifier asked for: its download is found in the
/// report by [`DownloadsReport::find`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrashOutcome {
    pub id: DownloadId,
    pub result: TrashResult,
}

/// What a moving to the trash did, one outcome per identifier asked for, in
/// their order, each once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashReceipt {
    outcomes: Vec<TrashOutcome>,
}

impl TrashReceipt {
    #[must_use]
    pub fn outcomes(&self) -> &[TrashOutcome] {
        &self.outcomes
    }

    /// What went to the trash.
    #[must_use]
    pub fn trashed_bytes(&self) -> u64 {
        self.outcomes
            .iter()
            .map(|outcome| match outcome.result {
                TrashResult::Trashed { bytes } => bytes,
                TrashResult::Kept(_) | TrashResult::Unchecked => 0,
            })
            .fold(0, u64::saturating_add)
    }
}

/// Moves the downloads `ids` of `report` to `bin`, each whole, but never one
/// the user excludes, in whole or in part (`exclusions`, read afresh). Two
/// movings, of any tool, never run at once: this one may wait for another,
/// and reads the disk, so it is never called on the interface's thread.
#[must_use]
pub fn trash(
    report: &DownloadsReport,
    ids: &[DownloadId],
    bin: &Trash,
    exclusions: &Exclusions,
) -> TrashReceipt {
    let _span = tracing::info_span!("downloads_trash", requested = ids.len()).entered();
    let _one_at_a_time = one_at_a_time();
    let supported = tells_mount_roots();
    if !supported {
        tracing::warn!("this system cannot tell a mount point: nothing is moved");
    }
    let deleted_at = deleted_now();
    let mover = Mover {
        report,
        bin,
        exclusions,
        deleted_at: &deleted_at,
    };
    let mut seen = BTreeSet::new();
    let outcomes: Vec<TrashOutcome> = ids
        .iter()
        .copied()
        .filter(|id| seen.insert(*id))
        .map(|id| {
            let result = match report.find(id) {
                None => TrashResult::Kept(KeepReason::UnknownDownload),
                Some(_) if !supported => TrashResult::Kept(KeepReason::UnsupportedSystem),
                Some(download) => mover.run(download),
            };
            trace(report, id, result);
            TrashOutcome { id, result }
        })
        .collect();
    let receipt = TrashReceipt { outcomes };
    tracing::info!(
        trashed = receipt
            .outcomes()
            .iter()
            .filter(|outcome| matches!(outcome.result, TrashResult::Trashed { .. }))
            .count(),
        bytes = receipt.trashed_bytes(),
        "moving to the trash finished"
    );
    receipt
}

fn trace(report: &DownloadsReport, id: DownloadId, result: TrashResult) {
    let path = report.find(id).map_or_else(String::new, |download| {
        download.path().display().to_string()
    });
    match result {
        TrashResult::Trashed { bytes } => {
            tracing::info!(path, bytes, "download moved to the trash");
        }
        TrashResult::Unchecked => tracing::warn!(
            path,
            "something not known to be the download as checked went to the trash"
        ),
        TrashResult::Kept(KeepReason::UnknownDownload) => tracing::warn!(
            ?id,
            "download of another report asked for: kept (invariant 1)"
        ),
        TrashResult::Kept(reason @ KeepReason::Refused(refusal)) => tracing::warn!(
            path,
            reason = reason.key(),
            kind = ?refusal.kind,
            code = refusal.code,
            "download kept: the system refused"
        ),
        TrashResult::Kept(reason) => tracing::info!(path, reason = reason.key(), "download kept"),
    }
}

/// What every download's moving shares.
struct Mover<'a> {
    report: &'a DownloadsReport,
    bin: &'a Trash,
    exclusions: &'a Exclusions,
    deleted_at: &'a str,
}

impl Mover<'_> {
    /// Moves `download` to the trash, if it is still what was read.
    fn run(&self, download: &Download) -> TrashResult {
        // Checked last, moved right after: the window for a write between
        // them is as small as can be; the trash keeps it restorable.
        let (folder, name) = match self.checked(download) {
            Ok(checked) => checked,
            Err(reason) => return TrashResult::Kept(reason),
        };
        let answer = self
            .bin
            .put(&folder, name, download.path(), self.deleted_at, |status| {
                download.is_moved(status)
            });
        match moved(answer) {
            Moved::Trashed => TrashResult::Trashed {
                bytes: download.on_disk(),
            },
            Moved::Changed => TrashResult::Kept(KeepReason::Changed),
            Moved::OtherDevice => TrashResult::Kept(KeepReason::OtherDevice),
            Moved::Unchecked(trashed_as) => {
                tracing::warn!(path = %download.path().display(), ?trashed_as, "in the trash under this name");
                TrashResult::Unchecked
            }
            Moved::Refused(refusal) => TrashResult::Kept(KeepReason::Refused(refusal)),
        }
    }

    /// The folder holding `download`, opened, and its name there, once every
    /// check of invariant 7 holds.
    ///
    /// # Errors
    ///
    /// Why it stays.
    fn checked<'d>(&self, download: &'d Download) -> Result<(Directory, &'d OsStr), KeepReason> {
        // Nothing is read of what the trash cannot take.
        if !self.report.lies_on(self.bin) {
            return Err(KeepReason::OtherDevice);
        }
        if excluded(self.exclusions, download.path()) {
            return Err(KeepReason::Excluded);
        }
        let (folder, name) = located(download.path(), self.report.root(), download.seen())?;
        if let Some(print) = download.print() {
            self.still_holds(download, print, &folder, name)?;
        }
        Ok((folder, name))
    }

    /// Checks that the folder `download`, `name` in `folder`, holds what was
    /// read, to its deepest entry.
    fn still_holds(
        &self,
        download: &Download,
        print: &Print,
        folder: &Directory,
        name: &OsStr,
    ) -> Result<(), KeepReason> {
        let walk = Walk {
            owner: download.seen().owner,
            device: self.bin.device(),
            most: MOST_ENTRIES,
            exclusions: self.exclusions,
            cancelled: &AtomicBool::new(false),
        };
        let again = walk
            .print_in(folder, name, download.identity())
            .map_err(|unprinted| {
                tracing::debug!(path = %download.path().display(), ?unprinted, "no longer what was read");
                KeepReason::from(unprinted)
            })?;
        if again.same_as(print) {
            Ok(())
        } else {
            tracing::debug!(path = %download.path().display(), ?print, ?again, "print changed");
            Err(KeepReason::Changed)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::*;

    #[test]
    fn a_folder_not_printed_again_is_kept_by_why() {
        let refused = io::Error::from(io::ErrorKind::PermissionDenied);
        let refusal = Refusal::from(&refused);
        for (unprinted, expected) in [
            (Unprinted::Excluded, KeepReason::Excluded),
            (Unprinted::Io(refused), KeepReason::Refused(refusal)),
            (Unprinted::TooLarge, KeepReason::Changed),
            (Unprinted::Mount, KeepReason::Changed),
            (Unprinted::Foreign, KeepReason::Changed),
            (Unprinted::Changed, KeepReason::Changed),
        ] {
            let told = format!("{unprinted:?}");
            assert_eq!(KeepReason::from(unprinted), expected, "{told}");
        }
    }
}
