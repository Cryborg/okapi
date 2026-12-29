//! The reading itself, on a thread of its own: each entry directly in the
//! folder, judged one after the other, a folder by all it holds. Cancelled,
//! it gives no report.

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use okapi_engine::Exclusions;
use okapi_platform::{Directory, EntryStatus, EntryType, effective_user};

use super::report::{Download, DownloadsReport, Entry, Unlisted};
use crate::listing::{Mounts, Opened, Root, SearchError, Seen, hidden, open_roots};
use crate::mounts::mounts_below;
use crate::print::{MOST_ENTRIES, Unprinted, Walk, excluded};
use crate::searching::{Outcome, Searching};

/// The youngest download the screen lists: one under way is written, hence
/// younger, whatever program names it.
pub const MIN_AGE: Duration = Duration::from_hours(7 * 24);

/// What a reading honours.
#[derive(Debug, Clone)]
pub struct SearchOptions {
    /// What changed more recently is not listed ([`MIN_AGE`] on the screen).
    pub min_age: Duration,
    /// The instant ages are measured from.
    pub now: SystemTime,
    /// What the user never wants touched.
    pub exclusions: Exclusions,
}

impl SearchOptions {
    /// Whether what last changed at `changed` is too young to be listed; a
    /// date to come is.
    fn too_young(&self, changed: SystemTime) -> bool {
        self.now
            .duration_since(changed)
            .map_or(true, |age| age < self.min_age)
    }
}

/// What a test sets of the machine the folder is read on.
#[derive(Clone, Copy)]
pub(crate) struct Machine {
    /// Reads the mount points below the folder.
    pub(crate) mounts: Mounts,
    /// The user whose downloads they must be; none is listed without.
    pub(crate) user: Option<u32>,
    /// The most entries a folder may hold to be listed.
    pub(crate) most_entries: u64,
}

impl Machine {
    pub(crate) fn this() -> Self {
        Self {
            mounts: mounts_below,
            user: effective_user(),
            most_entries: MOST_ENTRIES,
        }
    }
}

/// A reading of the downloads folder, on a thread of its own.
#[derive(Debug)]
pub struct DownloadsSearch {
    searching: Searching<DownloadsReport, ()>,
}

impl DownloadsSearch {
    /// Starts reading `folder`, and returns once it is opened and its names
    /// read, which happens on the caller's thread: never call it from the
    /// interface's (a folder on a mount that stopped answering would hold
    /// it). The folder is read where it is (a link is followed to it, none
    /// in it).
    ///
    /// # Errors
    ///
    /// [`SearchError::Root`] when it is not a folder that can be read,
    /// [`SearchError::Thread`] when the system gives no thread.
    pub fn start(folder: &Path, options: SearchOptions) -> Result<Self, SearchError> {
        Self::start_on(folder, options, Machine::this())
    }

    pub(crate) fn start_on(
        folder: &Path,
        options: SearchOptions,
        machine: Machine,
    ) -> Result<Self, SearchError> {
        let span = tracing::info_span!(
            "downloads",
            folder = %folder.display(),
            min_age = ?options.min_age
        );
        let _entered = span.enter();
        if machine.user.is_none() {
            tracing::warn!("the user is unknown: no download is the user's, none is listed");
        }
        let Opened { roots, directories } = open_roots([(folder, None)])?;
        let (root, directory) = roots
            .into_iter()
            .zip(directories)
            .next()
            .ok_or(SearchError::NoRoot)?;
        let names = directory.names().map_err(|error| {
            tracing::warn!(path = %root.path.display(), %error, code = error.raw_os_error(), "downloads folder not read");
            SearchError::Root {
                path: root.path.clone(),
                error,
            }
        })?;
        let searching =
            Searching::spawn("okapi-downloads", span.clone(), (), move |cancelled, ()| {
                read(cancelled, root, &directory, names, &options, machine)
            })
            .map_err(|error| {
                tracing::warn!(%error, "search thread not started");
                SearchError::Thread(error)
            })?;
        Ok(Self { searching })
    }

    /// Stops the reading, if it runs: nothing found is kept. A thread held
    /// in a system call ends on its own.
    pub fn cancel(&self) {
        self.searching.cancel();
    }

    /// Waits at most `timeout` for the reading to end: its outcome, `None`
    /// while it runs.
    #[must_use]
    pub fn wait(&self, timeout: Duration) -> Option<Outcome> {
        self.searching.wait(timeout)
    }

    /// What the reading found, once it is complete.
    #[must_use]
    pub fn report(&self) -> Option<&DownloadsReport> {
        self.searching.report()
    }
}

/// Reads the entries `names` of `directory`, opened as `root`; `None` once
/// cancelled.
pub(super) fn read(
    cancelled: &AtomicBool,
    root: Root,
    directory: &Directory,
    names: Vec<OsString>,
    options: &SearchOptions,
    machine: Machine,
) -> Option<DownloadsReport> {
    let started = Instant::now();
    if options.exclusions.excludes(&root.path)
        || options.exclusions.excludes_through_identity(&root.path)
    {
        tracing::info!("the downloads folder is excluded: not read");
        return Some(DownloadsReport::of_excluded(root));
    }
    let (mounts, _) = (machine.mounts)(&root.path);
    let reader = Reader {
        root: &root,
        directory,
        mounts: &mounts,
        options,
        machine,
        cancelled,
    };
    let mut entries = Vec::new();
    let mut unlisted = Unlisted::default();
    for name in names {
        if cancelled.load(Ordering::Acquire) {
            return None;
        }
        let path = root.path.join(&name);
        match reader.examined(&name, path) {
            Ok(entry) => entries.push(entry),
            Err(Skipped::Cancelled) => return None,
            Err(Skipped::Gone) => {}
            Err(Skipped::Unlisted(reason)) => *reason.count(&mut unlisted) += 1,
        }
    }
    let report = DownloadsReport::new(root, entries, unlisted);
    let downloads = report.downloads();
    tracing::info!(
        elapsed = ?started.elapsed(),
        found = downloads.len(),
        folders = downloads.iter().filter(|download| download.print().is_some()).count(),
        bytes = downloads.iter().map(Download::on_disk).fold(0, u64::saturating_add),
        ?unlisted,
        "downloads read"
    );
    Some(report)
}

/// Why an entry is not listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reason {
    Recent,
    Hidden,
    Other,
    Excluded,
    OtherOwner,
    Mount,
    Unverifiable,
}

impl Reason {
    /// Its count among `unlisted`.
    const fn count(self, unlisted: &mut Unlisted) -> &mut u64 {
        match self {
            Self::Recent => &mut unlisted.recent,
            Self::Hidden => &mut unlisted.hidden,
            Self::Other => &mut unlisted.others,
            Self::Excluded => &mut unlisted.excluded,
            Self::OtherOwner => &mut unlisted.other_owners,
            Self::Mount => &mut unlisted.mounts,
            Self::Unverifiable => &mut unlisted.unverifiable,
        }
    }
}

/// Why an entry gives no download.
#[derive(Debug, PartialEq, Eq)]
enum Skipped {
    Unlisted(Reason),
    /// Gone since the names were read.
    Gone,
    /// The reading was cancelled.
    Cancelled,
}

impl From<&Unprinted> for Skipped {
    fn from(unprinted: &Unprinted) -> Self {
        match unprinted {
            Unprinted::Cancelled => Self::Cancelled,
            // Written while read: it is in use.
            Unprinted::Changed => Self::Unlisted(Reason::Recent),
            Unprinted::Excluded => Self::Unlisted(Reason::Excluded),
            Unprinted::TooLarge | Unprinted::Mount | Unprinted::Foreign | Unprinted::Io(_) => {
                Self::Unlisted(Reason::Unverifiable)
            }
        }
    }
}

/// Why an entry read as `status` in a folder of `device` is not a download
/// of `user`'s left alone, as far as its status alone tells.
fn unfit(
    status: &EntryStatus,
    device: u64,
    user: Option<u32>,
    options: &SearchOptions,
) -> Option<Reason> {
    if !matches!(status.kind, EntryType::File | EntryType::Directory) {
        Some(Reason::Other)
    } else if status.identity.device() != device || status.mount_root == Some(true) {
        // By its device too: an empty btrfs subvolume is no mount, and the
        // trash could not take it.
        Some(Reason::Mount)
    } else if user != Some(status.owner) {
        Some(Reason::OtherOwner)
    } else if options.too_young(status.changed) {
        Some(Reason::Recent)
    } else {
        None
    }
}

/// What every entry's reading shares.
struct Reader<'a> {
    root: &'a Root,
    directory: &'a Directory,
    /// The mount points below the folder: never read, one that stopped
    /// answering would hold the reading for good.
    mounts: &'a BTreeSet<PathBuf>,
    options: &'a SearchOptions,
    machine: Machine,
    cancelled: &'a AtomicBool,
}

impl Reader<'_> {
    /// The entry `name`, at `path`, if it is a download to list.
    fn examined(&self, name: &OsStr, path: PathBuf) -> Result<Entry, Skipped> {
        let skipped = |reason: Reason| {
            tracing::debug!(path = %path.display(), ?reason, "not listed");
            Skipped::Unlisted(reason)
        };
        if hidden(name) {
            return Err(skipped(Reason::Hidden));
        }
        if self.mounts.contains(&path) {
            return Err(skipped(Reason::Mount));
        }
        if self.mounts.iter().any(|mount| mount.starts_with(&path)) {
            tracing::info!(path = %path.display(), "folder holding a mount: not read, not listed");
            return Err(Skipped::Unlisted(Reason::Unverifiable));
        }
        let status = match self.directory.status_of(name) {
            Ok(status) => status,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                tracing::debug!(path = %path.display(), "gone since listed");
                return Err(Skipped::Gone);
            }
            Err(error) => {
                tracing::info!(path = %path.display(), %error, code = error.raw_os_error(), "entry unreadable: not listed");
                return Err(Skipped::Unlisted(Reason::Unverifiable));
            }
        };
        let device = self.root.identity.device();
        if let Some(reason) = unfit(&status, device, self.machine.user, self.options) {
            return Err(skipped(reason));
        }
        if excluded(&self.options.exclusions, &path) {
            return Err(skipped(Reason::Excluded));
        }
        let print = if status.kind == EntryType::Directory {
            let walk = Walk {
                owner: status.owner,
                device,
                most: self.machine.most_entries,
                exclusions: &self.options.exclusions,
                cancelled: self.cancelled,
            };
            let print = walk
                .print_in(self.directory, name, status.identity)
                .map_err(|unprinted| {
                    tracing::info!(path = %path.display(), ?unprinted, "folder not listed");
                    Skipped::from(&unprinted)
                })?;
            if print
                .newest
                .is_some_and(|newest| self.options.too_young(newest))
            {
                return Err(skipped(Reason::Recent));
            }
            Some(print)
        } else {
            None
        };
        Ok(Entry {
            path,
            seen: Seen::of(&status),
            print,
        })
    }
}

#[cfg(test)]
mod tests {
    use okapi_platform::FileIdentity;

    use super::*;

    const DEVICE: u64 = 7;
    const USER: u32 = 1000;
    const AGE: Duration = Duration::from_secs(100);

    fn now() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_000)
    }

    /// The status of a file of the user's exactly old enough.
    fn status() -> EntryStatus {
        let changed = now() - AGE;
        EntryStatus {
            kind: EntryType::File,
            identity: FileIdentity::new(DEVICE, 2),
            last_change: changed,
            modified: changed,
            changed,
            links: 1,
            owner: USER,
            sticky: false,
            locked: false,
            size: 0,
            allocated: None,
            mount_root: Some(false),
        }
    }

    fn judged_for(user: Option<u32>, status: &EntryStatus) -> Option<Reason> {
        let options = SearchOptions {
            min_age: AGE,
            now: now(),
            exclusions: Exclusions::none(),
        };
        unfit(status, DEVICE, user, &options)
    }

    fn judged(status: &EntryStatus) -> Option<Reason> {
        judged_for(Some(USER), status)
    }

    #[test]
    fn a_file_or_a_folder_of_the_user_s_old_enough_is_fit() {
        assert_eq!(judged(&status()), None);
        let folder = EntryStatus {
            kind: EntryType::Directory,
            ..status()
        };
        assert_eq!(judged(&folder), None);
    }

    #[test]
    fn each_thing_a_status_tells_alone_makes_an_entry_unfit() {
        for kind in [EntryType::Link, EntryType::Other] {
            assert_eq!(
                judged(&EntryStatus { kind, ..status() }),
                Some(Reason::Other)
            );
        }
        let mounted = EntryStatus {
            mount_root: Some(true),
            ..status()
        };
        assert_eq!(judged(&mounted), Some(Reason::Mount));
        let subvolume = EntryStatus {
            identity: FileIdentity::new(DEVICE + 1, 2),
            ..status()
        };
        assert_eq!(judged(&subvolume), Some(Reason::Mount), "said no mount");
        let foreign = EntryStatus {
            owner: USER + 1,
            ..status()
        };
        assert_eq!(judged(&foreign), Some(Reason::OtherOwner));
        assert_eq!(judged_for(None, &status()), Some(Reason::OtherOwner));
    }

    #[test]
    fn the_age_is_that_of_the_inode_s_change_and_a_date_to_come_is_recent() {
        let changed_at = |changed| EntryStatus {
            changed,
            ..status()
        };
        let younger = now() - AGE + Duration::from_nanos(1);
        assert_eq!(judged(&changed_at(younger)), Some(Reason::Recent));
        let to_come = now() + Duration::from_secs(1);
        assert_eq!(judged(&changed_at(to_come)), Some(Reason::Recent));
        for modified in [now(), now() + AGE] {
            let modified = EntryStatus {
                modified,
                last_change: modified,
                ..status()
            };
            assert_eq!(judged(&modified), None, "its content's date says nothing");
        }
    }

    #[test]
    fn a_folder_not_printed_is_unlisted_by_why() {
        let unlisted = Skipped::Unlisted;
        for (unprinted, expected) in [
            (Unprinted::Cancelled, Skipped::Cancelled),
            (Unprinted::Changed, unlisted(Reason::Recent)),
            (Unprinted::Excluded, unlisted(Reason::Excluded)),
            (Unprinted::TooLarge, unlisted(Reason::Unverifiable)),
            (Unprinted::Mount, unlisted(Reason::Unverifiable)),
            (Unprinted::Foreign, unlisted(Reason::Unverifiable)),
            (
                Unprinted::Io(io::ErrorKind::PermissionDenied.into()),
                unlisted(Reason::Unverifiable),
            ),
        ] {
            assert_eq!(Skipped::from(&unprinted), expected, "{unprinted:?}");
        }
    }
}
