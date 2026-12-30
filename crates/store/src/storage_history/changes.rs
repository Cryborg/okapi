//! What changed between two readings: the fewest folders that explain it,
//! each byte told once, by the deepest folder whose change counts.

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use super::{MOST_BYTES, SEPARATOR, StorageHistory, Totals};

/// A change is shown from one part in this many of the volume: twice what a
/// folder must weigh to be kept, as one left out may weigh anything below
/// that. What is shown is thus wrong by half of it at most.
pub const SHOWN_SHARE: u64 = 500;
/// Where what is shown of the home folder itself is held, as no folder is
/// named so.
const HOME: &str = "";

/// How far back to look for what changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    Month,
    Quarter,
    Year,
}

impl Period {
    const fn days(self) -> i32 {
        match self {
            Self::Month => 30,
            Self::Quarter => 91,
            Self::Year => 365,
        }
    }
}

/// What a line of the changes is about. A folder is named by its path from
/// the home folder; "the rest" is what the other lines below it leave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangedPart {
    Folder(String),
    RestOfFolder(String),
    RestOfHome,
    RestOfDisk,
}

impl ChangedPart {
    fn folder(&self) -> Option<&str> {
        match self {
            Self::Folder(folder) | Self::RestOfFolder(folder) => Some(folder),
            Self::RestOfHome | Self::RestOfDisk => None,
        }
    }
}

/// One line of what changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub what: ChangedPart,
    /// In bytes, below zero when it shrank.
    pub change: i64,
    /// What it takes at the last reading, `None` when its folder is too
    /// small to be kept.
    pub today: Option<u64>,
    /// What it took at each reading since [`Changes::since`]: `None` where
    /// its folder was too small to be kept, or where the rest of the disk
    /// could not be told.
    pub series: Vec<Option<u64>>,
}

/// What changed between a reading and the last one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changes {
    /// The day of the reading compared to the last one, in days since
    /// 1970-01-01.
    pub since: i32,
    /// The change of the space used on the disk.
    pub disk: i64,
    /// The day of each reading since then and the space used, those the
    /// [`Change::series`] are of.
    pub readings: Vec<(i32, u64)>,
    /// What grew, the most first, then what shrank, the most first.
    pub lines: Vec<Change>,
}

/// What the lines found below a folder show of it.
#[derive(Debug)]
struct Shown {
    /// What they take at each reading.
    sizes: Vec<u64>,
    /// How many times over what they take may be wrong by the size of a
    /// folder too small to be kept, as some start or end at zero.
    unsure: u64,
}

/// The change from the first of `sizes` to the last.
fn change(sizes: &[u64]) -> i64 {
    match sizes {
        // None is above `MOST_BYTES`: neither the casts nor the difference
        // can wrap.
        [first, .., last] => last.cast_signed() - first.cast_signed(),
        [] | [_] => 0,
    }
}

/// The line of `what`, which takes `sizes`, `below` of them shown already by
/// other lines; `None` when what is left changed by less than `threshold`,
/// counted [`Shown::unsure`] times: a few folders cleaned until too small to
/// be kept, what is left would seem to grow by all that remains of them.
fn line(what: ChangedPart, sizes: &[u64], below: Option<&Shown>, threshold: u64) -> Option<Change> {
    let left = change(sizes).saturating_sub(below.map_or(0, |below| change(&below.sizes)));
    let unsure = below.map_or(0, |below| below.unsure);
    if left.unsigned_abs() < threshold.saturating_mul(unsure.max(1)) {
        return None;
    }
    let series: Vec<Option<u64>> = sizes
        .iter()
        .enumerate()
        .map(|(index, size)| {
            let shown = below.map_or(0, |below| below.sizes[index]);
            (*size > 0).then(|| size.saturating_sub(shown))
        })
        .collect();
    Some(Change {
        what,
        change: left,
        today: series.last().copied().flatten(),
        series,
    })
}

impl StorageHistory {
    /// What changed over `period`: from the latest reading at least that much
    /// older than the last one, or from the first. `None` with fewer than two
    /// readings.
    #[must_use]
    pub fn changes(&self, period: Period) -> Option<Changes> {
        let (last, earlier) = self.readings.split_last()?;
        let start = earlier
            .iter()
            .rposition(|reading| last.day.saturating_sub(reading.day) >= period.days())
            .unwrap_or(0);
        let first = earlier.get(start)?;
        let readings = &self.readings[start..];
        let threshold = last.total / SHOWN_SHARE;

        let of_each = |size: fn(&Totals) -> u64| readings.iter().map(size).collect::<Vec<u64>>();
        let home = of_each(|reading| reading.home);
        let used = of_each(|reading| reading.used);
        let (mut lines, shown) = self.folder_lines(start, threshold);
        lines.extend(line(
            ChangedPart::RestOfHome,
            &home,
            shown.as_ref(),
            threshold,
        ));
        if first.adds_up && last.adds_up {
            // Nothing where it does not add up: not known there.
            let told = of_each(|reading| if reading.adds_up { reading.used } else { 0 });
            let home = Shown {
                sizes: home,
                unsure: 0,
            };
            lines.extend(line(ChangedPart::RestOfDisk, &told, Some(&home), threshold));
        }
        lines.sort_by(|one, other| {
            (one.change < 0)
                .cmp(&(other.change < 0))
                .then_with(|| other.change.unsigned_abs().cmp(&one.change.unsigned_abs()))
                .then_with(|| one.what.folder().cmp(&other.what.folder()))
        });
        tracing::debug!(
            since = first.day,
            until = last.day,
            lines = lines.len(),
            "storage changes found"
        );
        Some(Changes {
            since: first.day,
            disk: change(&used),
            readings: readings
                .iter()
                .map(|reading| (reading.day, reading.used))
                .collect(),
            lines,
        })
    }

    /// The lines of the folders since the reading `start`, and what they show
    /// of the home folder, `None` without a line.
    fn folder_lines(&self, start: usize, threshold: u64) -> (Vec<Change>, Option<Shown>) {
        let mut lines = Vec::new();
        // What the lines found show of each folder that holds them.
        let mut shown: BTreeMap<&str, Shown> = BTreeMap::new();
        // A folder comes before those it holds: backwards, after them.
        for (folder, sizes) in self.folders.iter().rev() {
            let sizes = &sizes[start..];
            let hidden_at_an_end = sizes.first() == Some(&0) || sizes.last() == Some(&0);
            let below = shown.remove(folder.as_str()).map(|below| Shown {
                // Too small to be kept at that end, it bounds all it holds
                // there: unsure once, not once for each of them.
                unsure: if hidden_at_an_end { 1 } else { below.unsure },
                ..below
            });
            let what = if below.is_some() {
                ChangedPart::RestOfFolder(folder.clone())
            } else {
                ChangedPart::Folder(folder.clone())
            };
            let line = line(what, sizes, below.as_ref(), threshold);
            // With a line of its own, the whole folder is shown.
            let covered = if line.is_some() {
                Some(Shown {
                    sizes: sizes.to_vec(),
                    unsure: u64::from(hidden_at_an_end),
                })
            } else {
                below
            };
            let Some(covered) = covered else { continue };
            lines.extend(line);
            let holder = folder
                .rsplit_once(SEPARATOR)
                .map_or(HOME, |(holder, _)| holder);
            let sums = shown.entry(holder).or_insert_with(|| Shown {
                sizes: vec![0; sizes.len()],
                unsure: 0,
            });
            for (sum, size) in sums.sizes.iter_mut().zip(covered.sizes) {
                *sum = sum.saturating_add(size).min(MOST_BYTES);
            }
            sums.unsure = sums.unsure.saturating_add(covered.unsure);
        }
        (lines, shown.remove(HOME))
    }
}
