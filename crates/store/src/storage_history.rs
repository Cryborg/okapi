//! Readings of the disk of the home folder, one a week for thirteen months:
//! its space, and what the large folders of the home folder take, to tell
//! what fills it up. The user is followed when the file exists: they agreed
//! to it, and removing it forgets everything. No name of a file is kept.
//!
//! A reading cannot be made again: a file that cannot be read is never
//! replaced, only erased when the user asks.

mod changes;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use okapi_platform::Space;
use serde::{Deserialize, Serialize};

use crate::{StoreError, file};

pub use changes::{Change, ChangedPart, Changes, Period, SHOWN_SHARE};

const STORAGE_HISTORY_FILE: &str = "storage-history.json";
/// The format this Okapi reads.
const STORAGE_HISTORY_VERSION: u32 = 1;

/// How deep below the home folder a reading goes: deep enough to name
/// `.local/share/Steam`, not what an application keeps inside its folder.
pub const READING_LEVELS: usize = 3;
/// A folder is kept from one part in this many of the volume.
pub const KEPT_SHARE: u64 = 1_000;
/// Calendar days between two readings kept: one closer replaces the last.
pub const READING_INTERVAL_DAYS: i32 = 7;
/// Thirteen months: this month can be compared to the same one last year.
const KEPT_DAYS: i32 = 396;
/// The largest size kept, so that any two have a signed difference.
const MOST_BYTES: u64 = i64::MAX.unsigned_abs();
/// Between two folders of a path in the file, whatever the system.
const SEPARATOR: &str = "/";

/// What a reading says of the volume and of the home folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Totals {
    day: i32,
    total: u64,
    used: u64,
    available: u64,
    home: u64,
    adds_up: bool,
}

/// One reading, to add to the history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    totals: Totals,
    folders: BTreeMap<String, u64>,
    omitted: usize,
}

impl Reading {
    /// The reading of `day` (the local calendar day, in days since
    /// 1970-01-01), from one whole analysis of the home folder: the `space`
    /// of its volume read after it, what `home` takes, and its `folders` by
    /// path from it, each with those that hold it, which take no less.
    /// `adds_up` tells whether what the home folder takes and the rest of
    /// the volume add up to the space used (not where files share their
    /// data).
    ///
    /// Kept: the folders of at least one part in [`KEPT_SHARE`] of the
    /// volume, but those whose path is not Unicode ([`Self::omitted`]),
    /// which the folder that holds them still counts.
    #[must_use]
    pub fn new(
        day: i32,
        space: Space,
        home: u64,
        adds_up: bool,
        folders: Vec<(PathBuf, u64)>,
    ) -> Self {
        let least = space.total / KEPT_SHARE;
        let mut kept = BTreeMap::new();
        let mut omitted = 0;
        for (path, size) in folders {
            if size < least {
                continue;
            }
            match folder_key(&path) {
                Some(folder) => {
                    kept.insert(folder, size.min(MOST_BYTES));
                }
                None => omitted += 1,
            }
        }
        Self {
            totals: Totals {
                day,
                total: space.total.min(MOST_BYTES),
                used: space.used.min(MOST_BYTES),
                available: space.available.min(MOST_BYTES),
                home: home.min(MOST_BYTES),
                adds_up,
            },
            folders: kept,
            omitted,
        }
    }

    /// How many folders large enough were left out, their path not Unicode.
    #[must_use]
    pub const fn omitted(&self) -> usize {
        self.omitted
    }
}

/// How the file names the folder at `path`, relative to the home folder;
/// `None` when it cannot: not Unicode, or no path of a folder below it.
fn folder_key(path: &Path) -> Option<String> {
    let names = path
        .components()
        .map(|component| match component {
            Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    (!names.is_empty()).then(|| names.join(SEPARATOR))
}

/// The last reading, folders aside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LastReading {
    /// In days since 1970-01-01.
    pub day: i32,
    pub space: Space,
    /// What the home folder took.
    pub home: u64,
}

/// How [`StorageHistory::record`] ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordEnd {
    Added,
    /// Added in the place of the last one, too close to the one before it or
    /// dated in the future.
    Replaced,
    /// Nothing written: several readings are dated in the future, so today's
    /// date is the wrong one.
    ClockWrong,
    /// Nothing written: the user stopped the following meanwhile.
    Stopped,
}

/// The history once [`StorageHistory::record`] ended, as its file is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recorded {
    /// Empty when the following was stopped.
    pub history: StorageHistory,
    pub end: RecordEnd,
}

/// The readings, oldest first, and what each folder took at each of them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawStorageHistory")]
pub struct StorageHistory {
    readings: Vec<Totals>,
    /// By path from the home folder, one size per reading, zero when the
    /// folder was too small to be kept, or not there.
    folders: BTreeMap<String, Vec<u64>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStorageHistory {
    #[expect(dead_code, reason = "checked by `file::check_version` first")]
    version: u32,
    readings: Vec<Totals>,
    folders: BTreeMap<String, Vec<u64>>,
}

impl TryFrom<RawStorageHistory> for StorageHistory {
    type Error = &'static str;

    fn try_from(raw: RawStorageHistory) -> Result<Self, Self::Error> {
        let RawStorageHistory {
            readings, folders, ..
        } = raw;
        if !readings.is_sorted_by_key(|reading| reading.day) {
            return Err("the readings are not in the order of their days");
        }
        if folders.values().any(|sizes| sizes.len() != readings.len()) {
            return Err("a folder has not one size per reading");
        }
        if folders
            .keys()
            .any(|folder| folder_key(Path::new(folder)).as_ref() != Some(folder))
        {
            return Err("a folder is not a path from the home folder");
        }
        let too_large = |size: &u64| *size > MOST_BYTES;
        if folders.values().flatten().any(too_large)
            || readings
                .iter()
                .flat_map(|reading| [reading.total, reading.used, reading.available, reading.home])
                .any(|size| too_large(&size))
        {
            return Err("a size is too large");
        }
        Ok(Self { readings, folders })
    }
}

impl StorageHistory {
    /// The file the readings of `directory` live in.
    #[must_use]
    pub fn path(directory: &Path) -> PathBuf {
        directory.join(STORAGE_HISTORY_FILE)
    }

    /// Reads the readings kept in `directory`; `None` when the user is not
    /// followed.
    ///
    /// # Errors
    ///
    /// [`StoreError::Unreadable`], [`StoreError::BrokenLink`],
    /// [`StoreError::NotAFile`], [`StoreError::TooLarge`],
    /// [`StoreError::UnsupportedVersion`] or [`StoreError::Invalid`].
    pub fn load(directory: &Path) -> Result<Option<Self>, StoreError> {
        let path = Self::path(directory);
        let Some(history) = file::read_versioned::<Self>(&path, STORAGE_HISTORY_VERSION)? else {
            tracing::debug!(path = %path.display(), "storage not followed");
            return Ok(None);
        };
        tracing::info!(
            path = %path.display(),
            readings = history.len(),
            folders = history.folders.len(),
            "storage readings loaded"
        );
        Ok(Some(history))
    }

    /// Starts following the storage, without a reading yet; the history
    /// already in `directory` is left as it is. The history there.
    ///
    /// # Errors
    ///
    /// Those of [`Self::load`] (a file there that cannot be read is left as
    /// it is), and [`StoreError::Unwritable`].
    pub fn start(directory: &Path) -> Result<Self, StoreError> {
        if let Some(there) = file::replaceable(Self::load(directory))? {
            return Ok(there);
        }
        let empty = Self::default();
        empty.save(directory)?;
        Ok(empty)
    }

    /// Adds `reading` to the history of `directory`, read again first. The
    /// last reading gives way when it follows the one before it by less than
    /// [`READING_INTERVAL_DAYS`], or is dated in the future; those of more
    /// than thirteen months go. Two at once may lose the reading of one, and
    /// one that writes while the user stops the following starts it again.
    ///
    /// # Errors
    ///
    /// Those of [`Self::load`] (the file is then left as it is), and
    /// [`StoreError::Unwritable`].
    pub fn record(directory: &Path, reading: Reading) -> Result<Recorded, StoreError> {
        let Some(mut history) = file::replaceable(Self::load(directory))? else {
            tracing::info!("storage reading not kept: no longer followed");
            return Ok(Recorded {
                history: Self::default(),
                end: RecordEnd::Stopped,
            });
        };
        let today = reading.totals.day;
        if history.ahead(today) > 1 {
            tracing::warn!(
                today,
                last = history.readings.last().map(|reading| reading.day),
                "storage reading not kept: several are dated in the future"
            );
            return Ok(Recorded {
                history,
                end: RecordEnd::ClockWrong,
            });
        }
        let omitted = reading.omitted;
        let (replaced, dropped_old) = history.add(reading);
        history.save(directory)?;
        let end = if replaced.is_empty() {
            RecordEnd::Added
        } else {
            RecordEnd::Replaced
        };
        tracing::info!(
            ?end,
            day = today,
            ?replaced,
            readings = history.len(),
            dropped_old,
            folders = history.folders.len(),
            omitted,
            "storage reading kept"
        );
        Ok(Recorded { history, end })
    }

    /// Stops following the storage, on the user's demand alone: removes the
    /// file of `directory`, even one that cannot be read. A link there is
    /// removed, never what it leads to. No file: nothing to do.
    ///
    /// # Errors
    ///
    /// [`StoreError::Unwritable`], or [`StoreError::BrokenLink`] when
    /// `directory` is reached through a link that leads nowhere: the file may
    /// come back with what it leads to.
    pub fn erase(directory: &Path) -> Result<(), StoreError> {
        let there = Self::load(directory).inspect_err(|error| {
            tracing::warn!(%error, "storage readings unreadable: to be erased all the same");
        });
        let path = Self::path(directory);
        match fs::remove_file(&path) {
            Ok(()) => {
                let readings = there.map_or_else(
                    |_| "unknown".to_owned(),
                    |history| history.map_or(0, |history| history.len()).to_string(),
                );
                tracing::info!(path = %path.display(), readings, "storage readings erased");
                Ok(())
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                there.map(drop).inspect_err(|error| {
                    tracing::error!(path = %path.display(), %error, "storage readings not erased");
                })
            }
            Err(error) => {
                tracing::error!(
                    path = %path.display(),
                    %error,
                    code = error.raw_os_error(),
                    "storage readings not erased"
                );
                Err(StoreError::Unwritable { path, error })
            }
        }
    }

    /// Whether a reading is due `today` (as [`Reading::new`] counts days):
    /// none yet, or the last one [`READING_INTERVAL_DAYS`] old or dated in
    /// the future; never when several are, today's date being the wrong one.
    #[must_use]
    pub fn is_due(&self, today: i32) -> bool {
        match self.ahead(today) {
            0 => self
                .readings
                .last()
                .is_none_or(|last| today.saturating_sub(last.day) >= READING_INTERVAL_DAYS),
            1 => true,
            _ => false,
        }
    }

    /// How many readings there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.readings.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.readings.is_empty()
    }

    #[must_use]
    pub fn last(&self) -> Option<LastReading> {
        self.readings.last().map(|last| LastReading {
            day: last.day,
            space: Space {
                total: last.total,
                available: last.available,
                used: last.used,
            },
            home: last.home,
        })
    }

    /// The day of each reading and the space used then, oldest first. Two
    /// may be of the same day.
    pub fn readings(&self) -> impl ExactSizeIterator<Item = (i32, u64)> + '_ {
        self.readings
            .iter()
            .map(|reading| (reading.day, reading.used))
    }

    /// The folders right in the home folder and what each took at the last
    /// reading, the largest first.
    #[must_use]
    pub fn largest_folders(&self) -> Vec<(&str, u64)> {
        let mut folders: Vec<(&str, u64)> = self
            .folders
            .iter()
            .filter(|(folder, _)| !folder.contains(SEPARATOR))
            .filter_map(|(folder, sizes)| Some((folder.as_str(), *sizes.last()?)))
            .filter(|(_, size)| *size > 0)
            .collect();
        folders.sort_by_key(|(_, size)| std::cmp::Reverse(*size));
        folders
    }

    /// How many readings are dated after `today`.
    fn ahead(&self, today: i32) -> usize {
        self.readings.len()
            - self
                .readings
                .partition_point(|reading| reading.day <= today)
    }

    /// Adds `reading`, at most one of those there dated after it: the days
    /// of those that gave way, and how many went for their age.
    fn add(&mut self, reading: Reading) -> (Vec<i32>, usize) {
        let today = reading.totals.day;
        let mut replaced = Vec::new();
        if self.ahead(today) > 0 {
            replaced.extend(self.remove_last());
        }
        if let [.., before, last] = self.readings.as_slice()
            && last.day.saturating_sub(before.day) < READING_INTERVAL_DAYS
        {
            replaced.extend(self.remove_last());
        }
        let before = self.readings.len();
        self.readings.push(reading.totals);
        for (folder, size) in reading.folders {
            self.folders
                .entry(folder)
                .or_insert_with(|| vec![0; before])
                .push(size);
        }
        let old = self
            .readings
            .partition_point(|reading| today.saturating_sub(reading.day) > KEPT_DAYS);
        self.readings.drain(..old);
        for sizes in self.folders.values_mut() {
            // A folder this reading did not keep.
            sizes.resize(before + 1, 0);
            sizes.drain(..old);
        }
        self.folders
            .retain(|_, sizes| sizes.iter().any(|size| *size > 0));
        (replaced, old)
    }

    /// Removes the last reading: its day.
    fn remove_last(&mut self) -> Option<i32> {
        let last = self.readings.pop()?;
        for sizes in self.folders.values_mut() {
            sizes.pop();
        }
        Some(last.day)
    }

    fn save(&self, directory: &Path) -> Result<(), StoreError> {
        file::write_versioned(
            directory,
            STORAGE_HISTORY_FILE,
            STORAGE_HISTORY_VERSION,
            self,
        )
    }
}
