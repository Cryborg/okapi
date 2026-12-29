//! What lies in the downloads folder: a reading on a thread of its own
//! ([`DownloadsSearch`]) lists each file and each folder directly in it,
//! left alone for a while, the oldest first. A folder is one download, read
//! to its deepest entry and never split. What cannot be judged whole is
//! never listed, only counted ([`Unlisted`]). The report
//! ([`DownloadsReport`]) names each download by an identifier valid in it
//! only; they go to the trash only by those identifiers, each read again
//! just before ([`trash`]).

mod report;
mod search;
mod trash;

pub use crate::file_kind::FileKind;
pub use crate::listing::SearchError;
pub use crate::searching::Outcome;
pub use report::{Content, Download, DownloadId, DownloadsReport, Unlisted};
pub use search::{DownloadsSearch, MIN_AGE, SearchOptions};
pub use trash::{KeepReason, Refusal, TrashOutcome, TrashReceipt, TrashResult, trash};

// Real folders, read through descriptors: Linux only.
#[cfg(test)]
#[cfg(target_os = "linux")]
mod tests;
