//! Copies of one content in the user's folders: a search on threads of its
//! own ([`DuplicateSearch`]) lists the plain files, then tells those of one
//! size apart by the blake3 key of their ends, then of all their content.
//! It never follows a link, never enters another mount, a hidden folder nor
//! a project (but one the user chose), and counts a file of several names
//! once. Copies go to the trash only by identifiers of that report, each
//! read again just before, never the last of a group nor one of a folder of
//! reference ([`Reference`]) ([`trash`]); which are checked beforehand, and
//! which one is kept, is the rule of `choice`. What it found
//! ([`DuplicateReport`]) names each copy by an identifier valid in it only.

// Its rule is told by the kinds of Linux's personal folders.
#[cfg(target_os = "linux")]
pub mod choice;
mod compare;
mod reference;
mod report;
mod search;
mod trash;

pub use crate::listing::{SearchError, SearchStats};
pub use crate::searching::Outcome;
pub use reference::{Reference, ReferenceRefusal};
pub use report::{CopyId, DuplicateReport, FileCopy, Group};
pub use search::{
    DuplicateSearch, MIN_SIZE, Progress, SearchOptions, StartError, default_threads,
    threads_for_roots,
};
pub use trash::{KeepReason, Refusal, TrashOutcome, TrashReceipt, TrashResult, trash};

// Real folders, read through descriptors: Linux only.
#[cfg(test)]
#[cfg(target_os = "linux")]
mod tests;
