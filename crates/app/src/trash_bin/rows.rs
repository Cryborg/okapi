//! What the screen holds of each entry of the trashes, and the lines it
//! shows of them: those the search lets through, in the order set. An entry
//! is held by its rank in the list kept, never by its line. Words are
//! Slint's; names and folders are cut here.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::SystemTime;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use okapi_tools::trash_bin::{
    BinItem, BinItemId, Content, KeepReason, Origin, RestoreReceipt, RestoreResult,
};

use crate::shown::{folder_shown, size, truncated};
use crate::sorting::{Column, Sorting, by_name};
use crate::ui;
use crate::user_files::{cut_name, kind_shown};

/// An entry of the list, its box and why it stayed.
#[derive(Debug, Clone)]
pub(super) struct Entry {
    pub id: BinItemId,
    name: String,
    /// The folder it was in, as shown; empty when unknown.
    place: String,
    deleted: Option<SystemTime>,
    content: Content,
    pub restorable: bool,
    pub checked: bool,
    pub why: ui::TrashBinWhy,
}

impl Entry {
    /// `item` as read, unchecked, its folder from `home`.
    pub(super) fn of(item: &BinItem, home: Option<&Path>) -> Self {
        let (place, why) = match item.origin() {
            Origin::Place(path) => (folder_shown(path, home), ui::TrashBinWhy::None),
            Origin::OtherDisk(path) => (folder_shown(path, home), ui::TrashBinWhy::OtherDisk),
            Origin::Unknown => (String::new(), ui::TrashBinWhy::UnknownOrigin),
        };
        Self {
            id: item.id(),
            name: item.name().to_string_lossy().into_owned(),
            place,
            deleted: item.deleted(),
            content: item.content(),
            restorable: why == ui::TrashBinWhy::None,
            checked: false,
            why,
        }
    }

    /// Whether its name or the folder it was in holds `search`, in any case.
    fn matches(&self, search: &str) -> bool {
        let search = search.trim().to_lowercase();
        self.name.to_lowercase().contains(&search) || self.place.to_lowercase().contains(&search)
    }

    fn row(&self, view: &View<'_>) -> ui::TrashBinRow {
        let deleted = self.deleted.and_then(|at| moment(at, view.now, view.zone));
        let (kind, bytes) = match self.content {
            Content::File { kind, bytes } => (kind_shown(kind), bytes),
            Content::Folder | Content::Link => (ui::FileKindShown::Other, 0),
        };
        ui::TrashBinRow {
            name: cut_name(&self.name),
            folder: self.content == Content::Folder,
            link: self.content == Content::Link,
            kind,
            size: size(bytes),
            place: truncated(&self.place, view.room).into(),
            whole_place: self.place.as_str().into(),
            dated: deleted.is_some(),
            deleted: deleted.unwrap_or_default(),
            restorable: self.restorable,
            checked: self.checked,
            why: self.why,
        }
    }
}

/// `at` as the window says it at `now`, with its whole date even today or
/// yesterday: the panel always writes it.
fn moment(at: SystemTime, now: Timestamp, zone: &TimeZone) -> Option<ui::Moment> {
    let at = Timestamp::try_from(at)
        .inspect_err(|error| tracing::debug!(%error, "a deletion beyond what a date holds"))
        .ok()?;
    let date = at.to_zoned(zone.clone()).date();
    Some(ui::Moment {
        day_of_month: date.day().into(),
        month: date.month().into(),
        year: date.year().into(),
        ..crate::dashboard::moment(at.as_second(), now, zone)?
    })
}

/// How the list is ordered: by date of deletion or by name, as read (the
/// last deleted first) between equals whichever way.
pub(super) type Sort = Sorting<ui::TrashBinSort>;

impl Column for ui::TrashBinSort {
    /// The last deleted first.
    fn descending_first(self) -> bool {
        self == Self::Deleted
    }
}

/// The ranks of the entries `search` lets through, in `sort`'s order; those
/// without a date after the others either way.
pub(super) fn visible(entries: &[Entry], search: &str, sort: Sort) -> Vec<usize> {
    let mut ranks: Vec<usize> = (0..entries.len())
        .filter(|&rank| entries[rank].matches(search))
        .collect();
    ranks.sort_by(|&left, &right| {
        let (left, right) = (&entries[left], &entries[right]);
        match sort.column {
            ui::TrashBinSort::Deleted => sort.known_first(left.deleted, right.deleted),
            ui::TrashBinSort::Name => sort.directed(by_name(&left.name, &right.name)),
        }
    });
    ranks
}

/// What the lines are drawn from beside the entries.
#[derive(Debug)]
pub(super) struct View<'a> {
    /// The characters a folder may take.
    pub room: usize,
    pub now: Timestamp,
    pub zone: &'a TimeZone,
}

/// The lines of the entries `ranks`.
pub(super) fn lines(entries: &[Entry], ranks: &[usize], view: &View<'_>) -> Vec<ui::TrashBinRow> {
    ranks
        .iter()
        .filter_map(|&rank| entries.get(rank))
        .map(|entry| entry.row(view))
        .collect()
}

/// Why an entry asked for stayed, as its line says it.
fn why(reason: KeepReason) -> ui::TrashBinWhy {
    match reason {
        KeepReason::Taken => ui::TrashBinWhy::Taken,
        KeepReason::Blocked => ui::TrashBinWhy::Blocked,
        KeepReason::Gone => ui::TrashBinWhy::Gone,
        KeepReason::Changed => ui::TrashBinWhy::Changed,
        KeepReason::OtherDevice => ui::TrashBinWhy::OtherDevice,
        KeepReason::Refused(_) => ui::TrashBinWhy::Refused,
        KeepReason::UnknownItem | KeepReason::NoPlace | KeepReason::InTrash => {
            tracing::error!(
                reason = reason.key(),
                "an entry the screen never asks for was asked for"
            );
            ui::TrashBinWhy::Okapi
        }
    }
}

/// Why an entry asked for in a folder chosen stayed: what is said of its own
/// place in [`why`] is said of that folder.
fn why_not_there(reason: KeepReason) -> ui::TrashBinWhy {
    match reason {
        KeepReason::OtherDevice => ui::TrashBinWhy::FolderOtherDisk,
        KeepReason::InTrash => ui::TrashBinWhy::FolderInTrash,
        // The folder was replaced as the entry went.
        KeepReason::Blocked => ui::TrashBinWhy::Refused,
        _ => why(reason),
    }
}

/// What became of each entry asked for: why it stayed, `None` once back.
pub(super) type Outcomes = BTreeMap<BinItemId, Option<ui::TrashBinWhy>>;

/// What `receipt` says.
pub(super) fn outcomes(receipt: &RestoreReceipt) -> Outcomes {
    let outcomes = receipt.outcomes().iter();
    outcomes
        .map(|outcome| (outcome.id, stayed(outcome.result, why)))
        .collect()
}

/// What `result` says of the entry `id`, asked for in a folder chosen.
pub(super) fn outcome_there(id: BinItemId, result: RestoreResult) -> Outcomes {
    Outcomes::from([(id, stayed(result, why_not_there))])
}

fn stayed(
    result: RestoreResult,
    why: fn(KeepReason) -> ui::TrashBinWhy,
) -> Option<ui::TrashBinWhy> {
    match result {
        RestoreResult::Restored => None,
        RestoreResult::Kept(reason) => Some(why(reason)),
    }
}

/// Takes the entries back by `outcomes` out of `entries`; those that stayed
/// say why, unchecked.
pub(super) fn settle(entries: &mut Vec<Entry>, outcomes: &Outcomes) {
    entries.retain_mut(|entry| match outcomes.get(&entry.id) {
        None => true,
        Some(None) => false,
        Some(Some(why)) => {
            entry.checked = false;
            entry.why = *why;
            true
        }
    });
}
