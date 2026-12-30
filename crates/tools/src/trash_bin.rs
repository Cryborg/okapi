//! What the user's trashes hold, that of the home folder and those of the
//! mounted volumes, and its restoration: [`read`] lists each entry with its
//! name, where it was and when it went, the last trashed first, and changes
//! nothing. The report ([`BinReport`]) names each by an identifier valid in
//! it only; [`restore`] puts back only those identifiers, each read again
//! just before, never over anything and never by a copy; [`restore_into`]
//! puts one of them in a folder the user chose. Nothing is ever deleted here.

mod origin;
mod reading;
mod report;
mod restoring;

pub use crate::file_kind::FileKind;
pub use crate::trashing::Refusal;
pub use origin::Origin;
pub use reading::{Places, ReadError, read};
pub use report::{BinItem, BinItemId, BinReport, Content};
pub use restoring::{
    KeepReason, RestoreOutcome, RestoreReceipt, RestoreResult, restore, restore_into,
};

#[cfg(test)]
mod tests;
