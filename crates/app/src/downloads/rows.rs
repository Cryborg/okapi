//! What the screen holds of each download (what the age, the order and the
//! boxes read of it), and the lines it shows of them: the list, the
//! confirmation, the receipt. A download is held by its rank in the report,
//! never by its line. Words are Slint's; names are cut here.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use okapi_rules::Language;
use okapi_tools::downloads::{
    Content, Download, DownloadsReport, KeepReason, MIN_AGE, TrashReceipt, TrashResult,
};

use slint::SharedString;

use crate::shown::{grouped, name_of, shown, size};
use crate::sorting::{Column, Sorting};
use crate::ui;
use crate::user_files::kind_shown;

const fn days(count: u64) -> Duration {
    Duration::from_hours(24 * count)
}

/// The ages the filter offers: a week (all the engine lists), a month,
/// three, six, a year.
pub(super) const AGES: [Duration; 5] = [MIN_AGE, days(30), days(90), days(180), days(365)];
/// The age shown first, by its rank in [`AGES`]: a month.
pub(super) const FIRST_AGE: usize = 1;
/// The downloads the confirmation names; the others are counted.
const CONFIRM_NAMED: usize = 5;
/// The last characters of a name, always shown: they hold its extension.
const NAME_END: usize = 12;
/// A name no longer than this fits wherever it shows: never cut.
const NAME_FITS: usize = 16;

/// What the screen reads of a download, by its rank in the report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Facts {
    pub path: PathBuf,
    pub on_disk: u64,
    pub changed: SystemTime,
    pub content: Content,
}

impl Facts {
    pub(super) fn of(download: &Download) -> Self {
        Self {
            path: download.path().to_path_buf(),
            on_disk: download.on_disk(),
            changed: download.changed(),
            content: download.content(),
        }
    }

    /// Whether it is left alone since `age` at `now`.
    fn older(&self, age: Duration, now: SystemTime) -> bool {
        now.duration_since(self.changed)
            .is_ok_and(|elapsed| elapsed >= age)
    }
}

/// How the list is ordered: by date of the last change or by size on disk,
/// by path between equals whichever way.
pub(super) type Sort = Sorting<ui::DownloadsSort>;

impl Column for ui::DownloadsSort {
    /// The largest first; the oldest first, the downloads this screen looks
    /// for.
    fn descending_first(self) -> bool {
        self == Self::Size
    }
}

/// The ranks of the downloads left alone since `age` at `now`, in `sort`'s
/// order.
pub(super) fn visible(
    downloads: &[Facts],
    age: Duration,
    now: SystemTime,
    sort: Sort,
) -> Vec<usize> {
    let mut ranks: Vec<usize> = (0..downloads.len())
        .filter(|&rank| downloads[rank].older(age, now))
        .collect();
    ranks.sort_by(|&left, &right| {
        let (left, right) = (&downloads[left], &downloads[right]);
        let ascending = match sort.column {
            ui::DownloadsSort::Changed => left.changed.cmp(&right.changed),
            ui::DownloadsSort::Size => left.on_disk.cmp(&right.on_disk),
        };
        sort.directed(ascending)
            .then_with(|| left.path.cmp(&right.path))
    });
    ranks
}

/// The name of `path`, in two parts: its last [`NAME_END`] characters, and
/// what comes before them; a short one whole in the first.
fn cut_name(path: &Path) -> ui::CutName {
    let whole = name_of(path);
    if whole.chars().count() <= NAME_FITS {
        return ui::CutName {
            start: whole.as_str().into(),
            end: SharedString::new(),
            whole: whole.into(),
        };
    }
    let at = whole
        .char_indices()
        .rev()
        .nth(NAME_END - 1)
        .map_or(0, |(at, _)| at);
    // A space at the end of the first part would not be drawn.
    let start = whole[..at].trim_end();
    let end = &whole[start.len()..];
    ui::CutName {
        start: start.into(),
        end: end.into(),
        whole: whole.as_str().into(),
    }
}

/// Whether `content` is a folder, and the kind of a file.
fn looks(content: Content) -> (bool, ui::FileKindShown) {
    match content {
        Content::Folder { .. } => (true, ui::FileKindShown::Other),
        Content::File { kind, .. } => (false, kind_shown(kind)),
    }
}

/// The lines of the downloads `ranks`, an instant said by `moment`.
pub(super) fn lines(
    downloads: &[Facts],
    checked: &[bool],
    ranks: &[usize],
    language: Language,
    moment: impl Fn(SystemTime) -> ui::Moment,
) -> Vec<ui::DownloadRow> {
    ranks
        .iter()
        .filter_map(|&rank| downloads.get(rank).map(|download| (rank, download)))
        .map(|(rank, download)| {
            let (folder, kind) = looks(download.content);
            let entries = match download.content {
                Content::Folder { entries } => entries,
                Content::File { .. } => 0,
            };
            ui::DownloadRow {
                name: cut_name(&download.path),
                folder,
                entries: shown(entries),
                entries_shown: grouped(entries, language).into(),
                kind,
                unfinished: matches!(
                    download.content,
                    Content::File {
                        unfinished: true,
                        ..
                    }
                ),
                changed: moment(download.changed),
                size: size(download.on_disk),
                checked: checked.get(rank) == Some(&true),
            }
        })
        .collect()
}

/// `ranks`, the largest first: the order a confirmation names them in.
pub(super) fn largest_first(downloads: &[Facts], mut ranks: Vec<usize>) -> Vec<usize> {
    ranks.sort_by_key(|&rank| Reverse(downloads.get(rank).map(|download| download.on_disk)));
    ranks
}

/// What the confirmation says of the downloads chosen.
#[derive(Debug)]
pub(super) struct Confirmed {
    /// The first [`CONFIRM_NAMED`], each said hidden by the filter or not.
    pub named: Vec<ui::ChosenDownload>,
    /// How many more it counts, and how many of them the filter hides.
    pub more: usize,
    pub more_hidden: usize,
}

/// What the confirmation says of the downloads `chosen`, in their order,
/// `lines` the ranks the list shows.
pub(super) fn confirmed(downloads: &[Facts], chosen: &[usize], lines: &[usize]) -> Confirmed {
    let (named, others) = chosen.split_at(chosen.len().min(CONFIRM_NAMED));
    Confirmed {
        named: named
            .iter()
            .filter_map(|&rank| downloads.get(rank).map(|download| (rank, download)))
            .map(|(rank, download)| {
                let (folder, kind) = looks(download.content);
                ui::ChosenDownload {
                    name: cut_name(&download.path),
                    folder,
                    kind,
                    size: size(download.on_disk),
                    hidden: !lines.contains(&rank),
                }
            })
            .collect(),
        more: others.len(),
        more_hidden: others.iter().filter(|rank| !lines.contains(rank)).count(),
    }
}

/// What the receipt says of a download kept for `reason`.
fn receipt_why(reason: KeepReason) -> ui::ReceiptWhy {
    match reason {
        KeepReason::Changed => ui::ReceiptWhy::Changed,
        KeepReason::Gone => ui::ReceiptWhy::Gone,
        KeepReason::OtherDevice => ui::ReceiptWhy::OtherDevice,
        KeepReason::Refused(_) => ui::ReceiptWhy::Refused,
        KeepReason::Excluded => ui::ReceiptWhy::Excluded,
        KeepReason::UnsupportedSystem => ui::ReceiptWhy::Unsupported,
        KeepReason::UnknownDownload => {
            tracing::error!(
                reason = reason.key(),
                "a download the screen never asks for was asked for"
            );
            ui::ReceiptWhy::Okapi
        }
    }
}

/// What a move to the trash comes to, as the receipt says it.
#[derive(Debug, Default)]
pub(super) struct Receipt {
    pub trashed: usize,
    /// Gone to the trash too, but not known to be the download checked.
    pub unchecked: usize,
    /// What went to the trash, checked or not, on disk.
    pub moved_bytes: u64,
    /// What stayed, or went unchecked, and why.
    pub kept: Vec<ui::KeptDownload>,
}

/// The receipt of `receipt`, its downloads found in `report`.
pub(super) fn receipt(report: &DownloadsReport, receipt: &TrashReceipt) -> Receipt {
    let mut said = Receipt::default();
    let mut reasons: BTreeMap<&'static str, usize> = BTreeMap::new();
    for outcome in receipt.outcomes() {
        let download = report.find(outcome.id);
        let why = match outcome.result {
            TrashResult::Trashed { bytes } => {
                said.trashed += 1;
                said.moved_bytes = said.moved_bytes.saturating_add(bytes);
                continue;
            }
            TrashResult::Unchecked => {
                said.unchecked += 1;
                said.moved_bytes = said
                    .moved_bytes
                    .saturating_add(download.map_or(0, Download::on_disk));
                *reasons.entry("unchecked").or_default() += 1;
                ui::ReceiptWhy::Unchecked
            }
            TrashResult::Kept(reason) => {
                *reasons.entry(reason.key()).or_default() += 1;
                receipt_why(reason)
            }
        };
        let Some(download) = download else {
            tracing::error!(id = ?outcome.id, "a download of the receipt unknown to the report");
            said.kept.push(ui::KeptDownload {
                why,
                ..ui::KeptDownload::default()
            });
            continue;
        };
        let (folder, kind) = looks(download.content());
        said.kept.push(ui::KeptDownload {
            name: cut_name(download.path()),
            folder,
            kind,
            why,
        });
    }
    tracing::info!(
        trashed = said.trashed,
        bytes = receipt.trashed_bytes(),
        unchecked = said.unchecked,
        moved_bytes = said.moved_bytes,
        kept = said.kept.len(),
        ?reasons,
        "move of downloads to the trash ended"
    );
    said
}

#[cfg(test)]
mod tests {
    use std::io;

    use okapi_tools::downloads::{FileKind, Refusal};

    use super::*;

    const NOW: SystemTime = SystemTime::UNIX_EPOCH;

    fn now() -> SystemTime {
        NOW + days(1_000)
    }

    /// A download at `path` taking `on_disk` bytes, last changed `age`
    /// before [`now`].
    fn download(path: &str, on_disk: u64, age: Duration) -> Facts {
        Facts {
            path: PathBuf::from(path),
            on_disk,
            changed: now() - age,
            content: Content::File {
                kind: FileKind::Other,
                unfinished: false,
            },
        }
    }

    #[test]
    fn each_age_takes_what_is_just_as_old_and_nothing_younger() {
        assert_eq!(AGES[FIRST_AGE], days(30));
        let instant = Duration::from_nanos(1);
        for age in AGES {
            let downloads = [
                download("/t/just", 1, age),
                download("/t/younger", 1, age.saturating_sub(instant)),
                download("/t/older", 1, age + instant),
            ];
            let sort = Sorting::by(ui::DownloadsSort::Changed);
            assert_eq!(visible(&downloads, age, now(), sort), [2, 0], "{age:?}");
        }
    }

    #[test]
    fn each_column_sorts_its_own_way_first_then_by_path() {
        // By age, the oldest first: c, a, b, d; by size: b, d, a, c.
        let downloads = [
            download("/t/a", 2, days(40)),
            download("/t/b", 9, days(35)),
            download("/t/c", 1, days(50)),
            download("/t/d", 9, days(35)),
        ];
        let order = |sort| visible(&downloads, days(30), now(), sort);
        let changed = Sorting::by(ui::DownloadsSort::Changed);
        assert_eq!(order(changed), [2, 0, 1, 3]);
        assert_eq!(
            order(changed.clicked(ui::DownloadsSort::Changed)),
            [1, 3, 0, 2]
        );
        let size = changed.clicked(ui::DownloadsSort::Size);
        assert_eq!(order(size), [1, 3, 0, 2]);
        assert_eq!(order(size.clicked(ui::DownloadsSort::Size)), [2, 0, 1, 3]);
    }

    #[test]
    fn a_name_is_cut_before_its_last_characters_and_loses_none() {
        let cut = |name: &str| {
            let cut = cut_name(&Path::new("/t").join(name));
            assert_eq!(cut.whole, name);
            assert_eq!(format!("{}{}", cut.start, cut.end), name);
            (cut.start.to_string(), cut.end.to_string())
        };
        assert_eq!(cut("court.zip"), ("court.zip".into(), String::new()));
        // Characters, not bytes.
        assert_eq!(
            cut("été-été-été-été.zip"),
            ("été-été".into(), "-été-été.zip".into())
        );
        // The space goes with the end.
        assert_eq!(
            cut("facture 2026-03-12a"),
            ("facture".into(), " 2026-03-12a".into())
        );
        assert_eq!(
            cut("facture 2026-03-12ab"),
            ("facture".into(), " 2026-03-12ab".into())
        );
    }

    #[test]
    fn the_confirmation_names_the_largest_and_counts_the_others() {
        let downloads: Vec<Facts> = (0..7)
            .map(|index| download(&format!("/t/{index}"), index + 1, days(40)))
            .collect();
        let chosen = largest_first(&downloads, vec![0, 1, 2, 3, 4, 5, 6]);
        // The filter hides the second largest and one of those counted.
        let said = confirmed(&downloads, &chosen, &[0, 2, 3, 4, 6]);
        let named: Vec<(String, bool)> = said
            .named
            .iter()
            .map(|download| (download.name.whole.to_string(), download.hidden))
            .collect();
        assert_eq!(
            named,
            [
                ("6".to_owned(), false),
                ("5".to_owned(), true),
                ("4".to_owned(), false),
                ("3".to_owned(), false),
                ("2".to_owned(), false),
            ]
        );
        assert_eq!((said.more, said.more_hidden), (2, 1));
    }

    #[test]
    fn each_reason_has_its_own_word() {
        let refused = KeepReason::Refused(Refusal::from(&io::Error::from(
            io::ErrorKind::PermissionDenied,
        )));
        for (reason, why) in [
            (KeepReason::Changed, ui::ReceiptWhy::Changed),
            (KeepReason::Gone, ui::ReceiptWhy::Gone),
            (KeepReason::OtherDevice, ui::ReceiptWhy::OtherDevice),
            (refused, ui::ReceiptWhy::Refused),
            (KeepReason::Excluded, ui::ReceiptWhy::Excluded),
            (KeepReason::UnsupportedSystem, ui::ReceiptWhy::Unsupported),
            (KeepReason::UnknownDownload, ui::ReceiptWhy::Okapi),
        ] {
            assert_eq!(receipt_why(reason), why, "{reason:?}");
        }
    }
}
