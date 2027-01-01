//! Persistent settings, history and journal: what the user set in
//! `$XDG_CONFIG_HOME/okapi/settings.json`, the layout of the dashboard
//! beside it (`dashboard.json`), one line per cleaning in
//! `$XDG_STATE_HOME/okapi/history.jsonl` (its deletion log, when kept, on the
//! line before), per application uninstalled and per installation of
//! updates, set aside as `history.1.jsonl` before a cleaning once grown too
//! large (the one set aside before then lost), the summary of the last analysis
//! beside it (`last-analysis.json`), how the user last left the interface
//! (`interface.json`, there too: the sidebar's fold and its groups closed),
//! what they unchecked among the results (`selections.json`, there too), their
//! consent to the automatic cleaning (`automatic.json`, there too), the
//! applications seen installed (`seen-apps.json`, there too), the readings of
//! the disk's space when the user has it followed (`storage-history.json`,
//! there too), and every trace in the journal. A cleaning's receipt becomes
//! its history line here, the one form both interfaces write; nothing here
//! depends on an interface.

mod automatic;
mod dashboard;
mod file;
mod history;
mod interface_state;
pub mod journal;
mod last_analysis;
mod seen_apps;
mod selections;
mod settings;
mod storage_history;

use std::io;
use std::path::PathBuf;

use thiserror::Error;

pub use automatic::AutomaticConsent;
pub use dashboard::{DashboardLayout, DashboardWidget, LoadedLayout, WidgetSize};
pub use history::{
    AdminReason, AdminRecord, Deletions, History, HistoryEntry, HistoryOutcome, HistoryRead,
    HistoryRecord, HistoryUnavailable, LastCleaning, Opened, OperationEnd, OperationReason,
    OperationRecord, PackageSource, UninstallEntry, UninstallPart, UpdateEntry, UpdatedPackage,
    seconds,
};
pub use interface_state::{HiddenDiskAlert, InterfaceState, SidebarGroup};
pub use last_analysis::LastAnalysis;
pub use seen_apps::{SeenApp, SeenApps};
pub use selections::Selections;
pub use settings::{Replaced, Settings, Theme};
pub use storage_history::{
    Change, ChangedPart, Changes, KEPT_SHARE, LastReading, Period, READING_INTERVAL_DAYS,
    READING_LEVELS, Reading, RecordEnd, Recorded, SHOWN_SHARE, StorageHistory,
};

/// A file Okapi keeps could not be used.
#[derive(Debug, Error)]
pub enum StoreError {
    #[error("`{}` cannot be read: {error}", path.display())]
    Unreadable {
        path: PathBuf,
        #[source]
        error: io::Error,
    },

    /// A link (dotfiles) that leads nowhere: the file exists but cannot be
    /// reached, which is never taken for none.
    #[error("`{}` is a link that leads nowhere", path.display())]
    BrokenLink { path: PathBuf },

    /// A directory, a pipe or a device where a file is expected, or, for a
    /// file to replace, a link (never written through).
    #[error("`{}` is not a regular file", path.display())]
    NotAFile { path: PathBuf },

    #[error("`{}` is larger than {limit} bytes", path.display())]
    TooLarge { path: PathBuf, limit: u64 },

    #[error("`{}` is invalid: {error}", path.display())]
    Invalid {
        path: PathBuf,
        #[source]
        error: serde_json::Error,
    },

    #[error("`{}` has version {version}, this Okapi reads version {supported}", path.display())]
    UnsupportedVersion {
        path: PathBuf,
        version: u32,
        supported: u32,
    },

    #[error("`{}` cannot be written: {error}", path.display())]
    Unwritable {
        path: PathBuf,
        #[source]
        error: io::Error,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unsupported_version_names_the_one_this_okapi_reads() {
        let error = StoreError::UnsupportedVersion {
            path: PathBuf::from("/okapi/dashboard.json"),
            version: 5,
            supported: 3,
        };
        assert_eq!(
            error.to_string(),
            "`/okapi/dashboard.json` has version 5, this Okapi reads version 3"
        );
    }
}
