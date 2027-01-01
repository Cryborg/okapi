//! Which copies of each group are checked to go to the trash, and why the
//! others stay: the rule applied to a result, the quick selections, a copy
//! checked or not by hand. One copy of a group always stays unchecked; the
//! move to the trash refuses the last one anyway
//! ([`KeepReason::LastCopy`](super::KeepReason::LastCopy)). A copy in a
//! folder always kept is never checked, the others are; the move still asks
//! of it what it asks of any copy that stays.

use std::cmp::Ordering;
use std::path::Path;
use std::time::SystemTime;

use okapi_platform::PersonalKind;

use super::report::most_freed;

/// What the rules read of a copy.
#[derive(Debug, Clone, Copy)]
pub struct Facts<'a> {
    pub path: &'a Path,
    pub modified: SystemTime,
    /// What it takes on disk.
    pub on_disk: u64,
    /// Moving it frees what it takes on disk: it has no other name.
    pub frees: bool,
    /// It lies on the filesystem of the trash: a move never copies.
    pub trashable: bool,
    /// The personal folder it lies in, by its rank among those known: the
    /// rank of its kind in the `folders` of [`preselected`].
    pub folder: Option<usize>,
    /// The folder always kept the search found it in, by its rank in the
    /// report.
    pub reference: Option<usize>,
}

impl Facts<'_> {
    /// Whether it may go to the trash: no folder always kept holds it, it
    /// has no other name, and the trash takes it.
    const fn may_go(&self) -> bool {
        self.reference.is_none() && self.frees && self.trashable
    }
}

/// Why a copy is kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// It lies in this folder always kept, by its rank in the report.
    Reference(usize),
    /// It has other names: moving it would free nothing.
    OtherNames,
    /// It lies outside the folders where the others are, by their ranks:
    /// Downloads, the Desktop, or both (one or two ranks).
    Outside(Vec<usize>),
    Oldest,
    Newest,
    Shortest,
    /// It lies in this folder, chosen by the user.
    InFolder(usize),
    /// It lies outside the personal folders, known: the rule leaves it to the
    /// user.
    OutsidePersonal,
    /// It lies on another filesystem than the trash, which cannot take it.
    OtherDevice,
}

/// A rule the user applies to every group at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quick {
    Oldest,
    Newest,
    Shortest,
    /// The copies in this personal folder, by its rank.
    InFolder(usize),
    /// The copies in this folder always kept, by its rank in the report.
    InReference(usize),
}

/// One copy as chosen: checked to go to the trash, or kept, with why the
/// last rule applied kept it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chosen {
    Checked,
    Kept(Option<Reason>),
}

impl Default for Chosen {
    fn default() -> Self {
        Self::Kept(None)
    }
}

impl Chosen {
    #[must_use]
    pub const fn is_checked(&self) -> bool {
        matches!(self, Self::Checked)
    }

    /// Checked when it may go, kept for no rule's reason otherwise.
    const fn going_if(may_go: bool) -> Self {
        if may_go {
            Self::Checked
        } else {
            Self::Kept(None)
        }
    }
}

/// What is checked: copies, files and groups.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    pub bytes: u64,
    pub files: usize,
    pub groups: usize,
}

/// Where a copy lies, from the place the user chose most surely to the one
/// copies come to and are left: Downloads last, where applications write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    Settled,
    Desktop,
    Downloads,
}

fn place(copy: &Facts<'_>, folders: &[PersonalKind]) -> Place {
    match copy.folder.and_then(|rank| folders.get(rank)) {
        Some(PersonalKind::Download) => Place::Downloads,
        Some(PersonalKind::Desktop) => Place::Desktop,
        // A kind to come is placed here by a decision, never by default.
        Some(
            PersonalKind::Documents
            | PersonalKind::Pictures
            | PersonalKind::Music
            | PersonalKind::Videos,
        )
        | None => Place::Settled,
    }
}

/// The copy the rule keeps among `copies`, and why: one outside Downloads
/// and the Desktop (else one on the Desktop rather than in Downloads), else
/// one with other names, else the oldest, else the one of the shortest
/// path, each step among those the previous one left; the reason is the
/// step that left one alone, none when only the order of the paths did.
/// `None` without copies. Where a copy lies comes before its names and its
/// date: an application that sees only Downloads may give its copy there a
/// second name or an older date, and never makes a copy outside it go.
fn keeper(copies: &[Facts<'_>], folders: &[PersonalKind]) -> Option<(usize, Option<Reason>)> {
    let mut left: Vec<usize> = (0..copies.len()).collect();
    if left.len() < 2 {
        return left.first().map(|&alone| (alone, None));
    }
    let best = left
        .iter()
        .map(|&index| place(&copies[index], folders))
        .min();
    let (kept, aside): (Vec<usize>, Vec<usize>) = left
        .iter()
        .partition(|&&index| Some(place(&copies[index], folders)) == best);
    let mut ranks: Vec<usize> = aside
        .iter()
        .filter_map(|&index| copies[index].folder)
        .collect();
    ranks.sort_unstable();
    ranks.dedup();
    if narrowed(&mut left, kept) {
        return Some((left[0], Some(Reason::Outside(ranks))));
    }
    let other_names = left
        .iter()
        .copied()
        .filter(|&index| !copies[index].frees)
        .collect();
    if narrowed(&mut left, other_names) {
        return Some((left[0], Some(Reason::OtherNames)));
    }
    let oldest = left.iter().map(|&index| copies[index].modified).min();
    let oldest = left
        .iter()
        .copied()
        .filter(|&index| Some(copies[index].modified) == oldest)
        .collect();
    if narrowed(&mut left, oldest) {
        return Some((left[0], Some(Reason::Oldest)));
    }
    let shortest = shortest(copies, &left);
    if narrowed(&mut left, shortest) {
        return Some((left[0], Some(Reason::Shortest)));
    }
    Some((left[0], None))
}

/// Narrows `left` to `kept` when that sets some apart, but never to none:
/// whether one is left alone by it.
fn narrowed(left: &mut Vec<usize>, kept: Vec<usize>) -> bool {
    if kept.is_empty() || kept.len() == left.len() {
        return false;
    }
    *left = kept;
    left.len() == 1
}

/// Those of `left` whose path is the shortest.
fn shortest(copies: &[Facts<'_>], left: &[usize]) -> Vec<usize> {
    let length = |index: usize| copies[index].path.as_os_str().len();
    let least = left.iter().map(|&index| length(index)).min();
    left.iter()
        .copied()
        .filter(|&index| Some(length(index)) == least)
        .collect()
}

/// A group as the rule chooses it at the result. The rule looks only at
/// the copies in a personal folder that the trash takes: a copy of an
/// application's folder, or on another disk (removable, maybe), is never
/// checked beforehand, nor kept by the rule at the expense of one of the
/// user's. Among them, the keeper is kept with its reason, every other that
/// may go is checked; there is no keeper among them when a folder always
/// kept holds a copy of the group, which is then the one that stays.
#[must_use]
pub fn preselected(copies: &[Facts<'_>], folders: &[PersonalKind]) -> Vec<Chosen> {
    let ruled: Vec<usize> = (0..copies.len())
        .filter(|&index| copies[index].folder.is_some() && copies[index].trashable)
        .collect();
    let among: Vec<Facts<'_>> = ruled.iter().map(|&index| copies[index]).collect();
    let kept = if in_reference(copies).is_empty() {
        keeper(&among, folders).map(|(rank, reason)| (ruled[rank], reason))
    } else {
        None
    };
    copies
        .iter()
        .enumerate()
        .map(|(index, copy)| match &kept {
            // The folders unknown, no copy is said outside them: one in
            // Documents would be.
            _ if folders.is_empty() => Chosen::Kept(None),
            _ if copy.folder.is_none() => Chosen::Kept(Some(Reason::OutsidePersonal)),
            Some((keeper, reason)) if *keeper == index => Chosen::Kept(reason.clone()),
            _ => Chosen::going_if(copy.may_go()),
        })
        .collect()
}

/// The copies that lie in a folder always kept.
fn in_reference(copies: &[Facts<'_>]) -> Vec<usize> {
    (0..copies.len())
        .filter(|&index| copies[index].reference.is_some())
        .collect()
}

/// A group as `quick` chooses it, or `None` when it does not apply (no
/// copy of the group in its folder): the copies it keeps, with their
/// reason, every other that may go checked, wherever it is. Asked for one
/// copy, it takes those of the folders always kept when there are some.
#[must_use]
pub fn quick_selected(copies: &[Facts<'_>], quick: Quick) -> Option<Vec<Chosen>> {
    let all: Vec<usize> = (0..copies.len()).collect();
    let by_date = |wanted: Ordering| {
        let date = |index: usize| copies[index].modified;
        let best = all.iter().map(|&index| date(index)).reduce(|best, other| {
            if other.cmp(&best) == wanted {
                other
            } else {
                best
            }
        });
        let alike: Vec<usize> = all
            .iter()
            .copied()
            .filter(|&index| Some(date(index)) == best)
            .collect();
        shortest(copies, &alike).first().copied()
    };
    let always_kept = in_reference(copies);
    let (kept, reason): (Vec<usize>, Reason) = match quick {
        Quick::Oldest | Quick::Newest | Quick::Shortest if !always_kept.is_empty() => {
            return Some(all_but(copies, &always_kept, None));
        }
        Quick::Oldest => (
            by_date(Ordering::Less).into_iter().collect(),
            Reason::Oldest,
        ),
        Quick::Newest => (
            by_date(Ordering::Greater).into_iter().collect(),
            Reason::Newest,
        ),
        Quick::Shortest => (
            shortest(copies, &all)
                .first()
                .copied()
                .into_iter()
                .collect(),
            Reason::Shortest,
        ),
        Quick::InFolder(folder) => (
            all.iter()
                .copied()
                .filter(|&index| copies[index].folder == Some(folder))
                .collect(),
            Reason::InFolder(folder),
        ),
        Quick::InReference(rank) => (
            all.iter()
                .copied()
                .filter(|&index| copies[index].reference == Some(rank))
                .collect(),
            Reason::Reference(rank),
        ),
    };
    (!kept.is_empty()).then(|| all_but(copies, &kept, Some(&reason)))
}

/// Every copy that may go checked, but those `kept` for `reason`.
fn all_but(copies: &[Facts<'_>], kept: &[usize], reason: Option<&Reason>) -> Vec<Chosen> {
    copies
        .iter()
        .enumerate()
        .map(|(index, copy)| {
            if kept.contains(&index) {
                Chosen::Kept(reason.cloned())
            } else {
                Chosen::going_if(copy.may_go())
            }
        })
        .collect()
}

/// Why the copy is said kept: the folder always kept it lies in, chosen by
/// the user; then what the file itself is (on another disk than the trash,
/// of other names), always true; else why the last rule applied kept it.
/// None for a copy checked.
#[must_use]
pub fn said_reason(copy: &Facts<'_>, chosen: &Chosen) -> Option<Reason> {
    match chosen {
        Chosen::Checked => None,
        Chosen::Kept(_) if let Some(rank) = copy.reference => Some(Reason::Reference(rank)),
        Chosen::Kept(_) if !copy.trashable => Some(Reason::OtherDevice),
        Chosen::Kept(_) if !copy.frees => Some(Reason::OtherNames),
        Chosen::Kept(reason) => reason.clone(),
    }
}

/// What moving all copies but one of a group away frees at most, as the
/// screen can: a copy always kept, of other names, or on another disk than
/// the trash, never goes.
#[must_use]
pub fn gain(copies: &[Facts<'_>]) -> u64 {
    most_freed(
        copies
            .iter()
            .map(|copy| copy.may_go().then_some(copy.on_disk)),
    )
}

/// Whether the copy `index` is the last one of its group left unchecked.
#[must_use]
pub fn is_last(chosen: &[Chosen], index: usize) -> bool {
    chosen.get(index).is_some_and(|choice| !choice.is_checked())
        && !chosen
            .iter()
            .enumerate()
            .any(|(other, choice)| other != index && !choice.is_checked())
}

/// Whether the copy `index` of a group may be checked: it has no other
/// name, the trash takes it, and another copy of its group stays unchecked.
#[must_use]
pub fn checkable(copies: &[Facts<'_>], chosen: &[Chosen], index: usize) -> bool {
    let Some(copy) = copies.get(index) else {
        return false;
    };
    let others_left = chosen
        .iter()
        .enumerate()
        .any(|(other, choice)| other != index && !choice.is_checked());
    copy.may_go() && others_left
}

/// Turns the copy `index` of a group checked or unchecked, as the user
/// asked: whether it changed. A checked copy can always be unchecked; it
/// is then kept for no rule's reason.
pub fn toggle(copies: &[Facts<'_>], chosen: &mut [Chosen], index: usize) -> bool {
    let checkable = checkable(copies, chosen, index);
    match chosen.get_mut(index) {
        Some(choice @ Chosen::Checked) => *choice = Chosen::Kept(None),
        Some(choice @ Chosen::Kept(_)) if checkable => *choice = Chosen::Checked,
        _ => return false,
    }
    true
}

/// What the copies checked come to: `groups` gives, for each group, what
/// each of its copies checked takes on disk.
#[must_use]
pub fn totals(groups: impl IntoIterator<Item = impl IntoIterator<Item = u64>>) -> Totals {
    let mut totals = Totals::default();
    for checked in groups {
        let files_before = totals.files;
        for on_disk in checked {
            totals.files += 1;
            totals.bytes = totals.bytes.saturating_add(on_disk);
        }
        if totals.files > files_before {
            totals.groups += 1;
        }
    }
    totals
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use super::*;

    const DOCUMENTS: usize = 0;
    const PICTURES: usize = 1;
    const DOWNLOAD: usize = 2;
    const DESKTOP: usize = 3;

    /// The personal folders, by rank.
    const FOLDERS: [(PersonalKind, &str); 4] = [
        (PersonalKind::Documents, "/home/ana/Documents"),
        (PersonalKind::Pictures, "/home/ana/Images"),
        (PersonalKind::Download, "/home/ana/Téléchargements"),
        (PersonalKind::Desktop, "/home/ana/Bureau"),
    ];

    fn folders() -> [PersonalKind; 4] {
        FOLDERS.map(|(kind, _)| kind)
    }

    /// A copy at `path`, modified `days` after the origin, freeing what it
    /// takes on disk or not.
    struct Copy {
        path: PathBuf,
        days: u64,
        on_disk: u64,
        frees: bool,
        trashable: bool,
        reference: Option<usize>,
    }

    fn copy(path: &str, days: u64) -> Copy {
        Copy {
            path: PathBuf::from(path),
            days,
            on_disk: 10,
            frees: true,
            trashable: true,
            reference: None,
        }
    }

    /// A copy in the first folder always kept.
    fn always_kept(path: &str, days: u64) -> Copy {
        Copy {
            reference: Some(0),
            ..copy(path, days)
        }
    }

    /// Whether a copy has no other name and may go, its personal folder, its
    /// days, the folder always kept it lies in.
    type Kind<'a> = (bool, bool, Option<&'a str>, u64, Option<usize>);

    fn elsewhere(path: &str, days: u64) -> Copy {
        Copy {
            trashable: false,
            ..copy(path, days)
        }
    }

    fn taking(on_disk: u64, copy: Copy) -> Copy {
        Copy { on_disk, ..copy }
    }

    fn linked(path: &str, days: u64) -> Copy {
        Copy {
            frees: false,
            ..copy(path, days)
        }
    }

    fn facts<'a>(copies: &'a [Copy], folders: &[PersonalKind]) -> Vec<Facts<'a>> {
        copies
            .iter()
            .map(|copy| Facts {
                path: &copy.path,
                modified: SystemTime::UNIX_EPOCH + Duration::from_secs(copy.days * 86_400),
                on_disk: copy.on_disk,
                frees: copy.frees,
                trashable: copy.trashable,
                folder: FOLDERS
                    .iter()
                    .position(|(_, folder)| copy.path.starts_with(folder))
                    .filter(|&rank| rank < folders.len()),
                reference: copy.reference,
            })
            .collect()
    }

    fn kept(copies: &[Copy]) -> Option<(usize, Option<Reason>)> {
        let folders = folders();
        keeper(&facts(copies, &folders), &folders)
    }

    /// Why a rule kept the copy, if it did.
    fn reason(chosen: &Chosen) -> Option<Reason> {
        match chosen {
            Chosen::Checked => None,
            Chosen::Kept(reason) => reason.clone(),
        }
    }

    fn checked(chosen: &[Chosen]) -> Vec<bool> {
        chosen.iter().map(Chosen::is_checked).collect()
    }

    #[test]
    fn a_copy_outside_downloads_is_kept_before_one_of_other_names_in_them() {
        let folders = folders();
        // An application that sees only Downloads gave its copy a second
        // name there: the user's copy stays, nothing is checked.
        let copies = [
            copy("/home/ana/Documents/contrat.pdf", 1),
            linked("/home/ana/Téléchargements/contrat.pdf", 1),
        ];
        assert_eq!(
            kept(&copies),
            Some((0, Some(Reason::Outside(vec![DOWNLOAD]))))
        );
        let chosen = preselected(&facts(&copies, &folders), &folders);
        assert_eq!(checked(&chosen), [false, false]);
        // Among the copies outside them, other names still come first.
        let copies = [
            copy("/home/ana/Documents/a.mp4", 1),
            linked("/home/ana/Images/long/way/a.mp4", 9),
            copy("/home/ana/Téléchargements/a.mp4", 5),
        ];
        assert_eq!(kept(&copies), Some((1, Some(Reason::OtherNames))));
        let chosen = preselected(&facts(&copies, &folders), &folders);
        assert_eq!(checked(&chosen), [true, false, true]);
    }

    #[test]
    fn a_copy_on_the_desktop_is_kept_before_one_in_downloads_however_named_or_dated() {
        let folders = folders();
        let linked_there = [
            copy("/home/ana/Bureau/contrat.pdf", 5),
            linked("/home/ana/Téléchargements/contrat.pdf", 5),
        ];
        assert_eq!(
            kept(&linked_there),
            Some((0, Some(Reason::Outside(vec![DOWNLOAD]))))
        );
        let older_there = [
            copy("/home/ana/Bureau/contrat.pdf", 5),
            copy("/home/ana/Téléchargements/contrat.pdf", 1),
        ];
        assert_eq!(
            kept(&older_there),
            Some((0, Some(Reason::Outside(vec![DOWNLOAD]))))
        );
        let chosen = preselected(&facts(&older_there, &folders), &folders);
        assert_eq!(checked(&chosen), [false, true]);
        // Kept outside both: the reason names both.
        let three = [
            copy("/home/ana/Téléchargements/a.pdf", 1),
            copy("/home/ana/Documents/a.pdf", 9),
            copy("/home/ana/Bureau/a.pdf", 2),
        ];
        assert_eq!(
            kept(&three),
            Some((1, Some(Reason::Outside(vec![DOWNLOAD, DESKTOP]))))
        );
    }

    #[test]
    fn a_copy_outside_downloads_and_the_desktop_is_kept_before_an_older_one_in_them() {
        let copies = [
            copy("/home/ana/Bureau/a.jpg", 1),
            copy("/home/ana/Images/2026/a.jpg", 7),
            copy("/home/ana/Téléchargements/a.jpg", 3),
        ];
        assert_eq!(
            kept(&copies),
            Some((1, Some(Reason::Outside(vec![DOWNLOAD, DESKTOP]))))
        );
        let in_downloads = [
            copy("/home/ana/Téléchargements/a.jpg", 1),
            copy("/home/ana/Images/2026/a.jpg", 7),
        ];
        assert_eq!(
            kept(&in_downloads),
            Some((1, Some(Reason::Outside(vec![DOWNLOAD]))))
        );
    }

    #[test]
    fn then_the_oldest_then_the_shortest_path_then_the_first_path() {
        let oldest = [
            copy("/home/ana/Documents/b.tar", 9),
            copy("/home/ana/Documents/long/b.tar", 2),
            copy("/home/ana/Images/b.tar", 5),
        ];
        assert_eq!(kept(&oldest), Some((1, Some(Reason::Oldest))));
        let shortest = [
            copy("/home/ana/Documents/long/b.tar", 2),
            copy("/home/ana/Documents/b.tar", 2),
            copy("/home/ana/Images/b.tar", 5),
        ];
        assert_eq!(kept(&shortest), Some((1, Some(Reason::Shortest))));
        let tied = [
            copy("/home/ana/Documents/x/b.tar", 2),
            copy("/home/ana/Documents/y/b.tar", 2),
        ];
        assert_eq!(kept(&tied), Some((0, None)));
        assert_eq!(kept(&[]), None);
    }

    #[test]
    fn only_copies_in_personal_folders_are_checked_beforehand() {
        let folders = folders();
        let copies = [
            copy("/home/ana/Android/Sdk/lib.so", 1),
            copy("/home/ana/Documents/lib.so", 4),
            copy("/home/ana/Téléchargements/lib.so", 8),
        ];
        let chosen = preselected(&facts(&copies, &folders), &folders);
        // The keeper is chosen among the copies of personal folders, older
        // as the one of an application is: Downloads' copy goes.
        assert_eq!(checked(&chosen), [false, false, true]);
        assert_eq!(reason(&chosen[0]), Some(Reason::OutsidePersonal));
        assert_eq!(reason(&chosen[1]), Some(Reason::Outside(vec![DOWNLOAD])));
        assert_eq!(reason(&chosen[2]), None);
        let alone = [
            copy("/home/ana/Android/Sdk/lib.so", 1),
            copy("/home/ana/Téléchargements/lib.so", 8),
        ];
        let chosen = preselected(&facts(&alone, &folders), &folders);
        assert_eq!(checked(&chosen), [false, false]);
        assert_eq!(reason(&chosen[1]), None);
        let outside = [
            copy("/home/ana/Android/Sdk/a/lib.so", 1),
            copy("/home/ana/Android/Sdk/b/lib.so", 4),
        ];
        assert_eq!(
            checked(&preselected(&facts(&outside, &folders), &folders)),
            [false, false]
        );
    }

    #[test]
    fn with_the_folders_unknown_no_copy_is_said_outside_them() {
        let copies = [
            copy("/home/ana/Documents/lib.so", 1),
            copy("/home/ana/Téléchargements/lib.so", 8),
        ];
        let chosen = preselected(&facts(&copies, &[]), &[]);
        assert_eq!(checked(&chosen), [false, false]);
        assert_eq!(reason(&chosen[0]), None);
        assert_eq!(reason(&chosen[1]), None);
    }

    #[test]
    fn a_copy_of_other_names_is_never_checked_beforehand() {
        let folders = folders();
        let copies = [
            linked("/home/ana/Documents/a.mp4", 1),
            linked("/home/ana/Images/a.mp4", 2),
            copy("/home/ana/Téléchargements/a.mp4", 3),
        ];
        let chosen = preselected(&facts(&copies, &folders), &folders);
        assert_eq!(checked(&chosen), [false, false, true]);
        assert_eq!(reason(&chosen[0]), Some(Reason::Oldest));
    }

    #[test]
    fn with_a_copy_always_kept_every_other_of_the_personal_folders_is_checked() {
        let folders = folders();
        let copies = [
            always_kept("/media/ana/Archives/a.jpg", 9),
            copy("/home/ana/Documents/a.jpg", 1),
            copy("/home/ana/Téléchargements/a.jpg", 2),
            copy("/home/ana/Android/a.jpg", 1),
            linked("/home/ana/Images/a.jpg", 1),
            elsewhere("/home/ana/Images/b.jpg", 1),
        ];
        let facts = facts(&copies, &folders);
        let chosen = preselected(&facts, &folders);
        assert_eq!(checked(&chosen), [false, true, true, false, false, false]);
        assert_eq!(
            said_reason(&facts[0], &chosen[0]),
            Some(Reason::Reference(0))
        );
        assert_eq!(reason(&chosen[3]), Some(Reason::OutsidePersonal));
        // The only one out of the folder always kept is checked too.
        let pair = &facts[..2];
        assert_eq!(checked(&preselected(pair, &folders)), [false, true]);
    }

    #[test]
    fn asked_for_one_copy_a_quick_selection_takes_the_one_always_kept() {
        let folders = folders();
        let copies = [
            copy("/home/ana/Documents/a", 1),
            always_kept("/media/ana/Archives/deep/down/a", 5),
            copy("/home/ana/Images/a", 9),
            copy("/home/ana/Android/a", 4),
        ];
        let facts = facts(&copies, &folders);
        for quick in [Quick::Oldest, Quick::Newest, Quick::Shortest] {
            let chosen = quick_selected(&facts, quick).unwrap();
            assert_eq!(checked(&chosen), [true, false, true, true], "{quick:?}");
        }
        // The copies of a folder asked for stay beside it.
        let chosen = quick_selected(&facts, Quick::InFolder(PICTURES)).unwrap();
        assert_eq!(checked(&chosen), [true, false, false, true]);
        assert_eq!(quick_selected(&facts, Quick::InFolder(DOWNLOAD)), None);
        // The folder always kept asked for: only its own groups change.
        let chosen = quick_selected(&facts, Quick::InReference(0)).unwrap();
        assert_eq!(checked(&chosen), [true, false, true, true]);
        assert_eq!(quick_selected(&facts, Quick::InReference(1)), None);
    }

    #[test]
    fn a_copy_always_kept_is_never_checked_and_says_so_before_anything_else() {
        let folders = folders();
        let copies = [
            Copy {
                frees: false,
                trashable: false,
                ..always_kept("/media/ana/Archives/a", 1)
            },
            copy("/home/ana/Images/a", 2),
        ];
        let facts = facts(&copies, &folders);
        let mut chosen = vec![Chosen::default(); 2];
        assert!(!toggle(&facts, &mut chosen, 0));
        assert_eq!(
            said_reason(&facts[0], &chosen[0]),
            Some(Reason::Reference(0)),
            "before its other names"
        );
        assert!(toggle(&facts, &mut chosen, 1), "it keeps the other");
        assert_eq!(gain(&facts), 10);
    }

    #[test]
    fn each_quick_selection_keeps_its_copy_wherever_the_others_are() {
        let folders = folders();
        let copies = [
            copy("/home/ana/Android/Sdk/a.png", 5),
            copy("/home/ana/Documents/a.png", 1),
            copy("/home/ana/Images/long/a.png", 9),
            linked("/home/ana/Bureau/a.png", 3),
        ];
        let facts = facts(&copies, &folders);
        let quick = |rule| checked(&quick_selected(&facts, rule).unwrap());
        assert_eq!(quick(Quick::Oldest), [true, false, true, false]);
        assert_eq!(quick(Quick::Newest), [true, true, false, false]);
        assert_eq!(quick(Quick::Shortest), [true, true, true, false]);
        assert_eq!(quick(Quick::InFolder(PICTURES)), [true, true, false, false]);
        let newest = quick_selected(&facts, Quick::Newest).unwrap();
        assert_eq!(reason(&newest[2]), Some(Reason::Newest));
        assert_eq!(reason(&newest[1]), None);
        assert_eq!(quick_selected(&facts, Quick::InFolder(DOWNLOAD)), None);
    }

    #[test]
    fn a_quick_selection_on_dates_alike_keeps_the_shortest_path() {
        let folders = folders();
        let copies = [
            copy("/home/ana/Documents/long/a.png", 1),
            copy("/home/ana/Documents/a.png", 1),
        ];
        let facts = facts(&copies, &folders);
        for rule in [Quick::Oldest, Quick::Newest] {
            assert_eq!(
                checked(&quick_selected(&facts, rule).unwrap()),
                [true, false]
            );
        }
    }

    #[test]
    fn the_last_copy_unchecked_and_one_of_other_names_cannot_be_checked() {
        let folders = folders();
        let copies = [
            copy("/home/ana/Documents/a", 1),
            copy("/home/ana/Images/a", 2),
            linked("/home/ana/Bureau/a", 3),
        ];
        let facts = facts(&copies, &folders);
        let mut chosen = vec![Chosen::default(); 3];
        assert!(!checkable(&facts, &chosen, 2), "other names");
        assert!(toggle(&facts, &mut chosen, 0));
        assert!(toggle(&facts, &mut chosen, 1), "the third stays");
        assert_eq!(checked(&chosen), [true, true, false]);
        let two = &facts[..2];
        let mut chosen = vec![Chosen::Checked, Chosen::default()];
        assert!(!toggle(two, &mut chosen, 1), "the last unchecked");
        assert_eq!(checked(&chosen), [true, false]);
        assert!(
            toggle(two, &mut chosen, 0),
            "a checked copy is always unchecked"
        );
        assert!(toggle(two, &mut chosen, 1));
        assert_eq!(checked(&chosen), [false, true]);
        assert!(!checkable(two, &chosen, 7));
    }

    #[test]
    fn the_totals_count_what_is_checked() {
        assert_eq!(
            totals([vec![13, 7], Vec::new(), vec![3]]),
            Totals {
                bytes: 23,
                files: 3,
                groups: 2,
            }
        );
    }

    #[test]
    fn a_copy_the_trash_cannot_take_is_never_checked() {
        let folders = folders();
        let copies = [
            copy("/home/ana/Documents/a.mov", 1),
            elsewhere("/home/ana/Images/a.mov", 5),
            copy("/home/ana/Téléchargements/a.mov", 3),
        ];
        let three = facts(&copies, &folders);
        let chosen = preselected(&three, &folders);
        assert_eq!(checked(&chosen), [false, false, true]);
        assert_eq!(
            said_reason(&three[1], &chosen[1]),
            Some(Reason::OtherDevice)
        );
        assert!(!checkable(&three, &chosen, 1));
        let newest = quick_selected(&three, Quick::Newest).unwrap();
        assert_eq!(checked(&newest), [true, false, true]);
        // What the file is is said whatever the rule.
        assert_eq!(
            said_reason(&three[1], &newest[1]),
            Some(Reason::OtherDevice)
        );
        let oldest = quick_selected(&three, Quick::Oldest).unwrap();
        assert_eq!(
            said_reason(&three[1], &oldest[1]),
            Some(Reason::OtherDevice)
        );
        assert_eq!(said_reason(&three[0], &oldest[0]), Some(Reason::Oldest));
        assert_eq!(said_reason(&three[2], &oldest[2]), None);
        // Only Documents' and Downloads' copies can go, and one stays.
        assert_eq!(gain(&three), 20);
        assert_eq!(gain(&three[1..2]), 0);
    }

    #[test]
    fn the_gain_is_the_most_the_copies_that_may_go_free_on_disk() {
        let folders = folders();
        let all_go = [
            taking(5, copy("/home/ana/Documents/b", 1)),
            taking(1, copy("/home/ana/Images/b", 2)),
            taking(7, copy("/home/ana/Bureau/b", 3)),
        ];
        assert_eq!(gain(&facts(&all_go, &folders)), 12, "the smallest stays");
        let one_stays = [
            taking(5, copy("/home/ana/Documents/b", 1)),
            taking(100, linked("/home/ana/Images/b", 2)),
            taking(1, copy("/home/ana/Bureau/b", 3)),
        ];
        assert_eq!(gain(&facts(&one_stays, &folders)), 6);
    }

    #[test]
    fn a_step_that_would_keep_none_is_passed_over() {
        let folders = folders();
        let all_passing = [
            copy("/home/ana/Téléchargements/b/a.zip", 4),
            copy("/home/ana/Téléchargements/a.zip", 2),
        ];
        let facts_passing = facts(&all_passing, &folders);
        assert_eq!(
            keeper(&facts_passing, &folders),
            Some((1, Some(Reason::Oldest)))
        );
        let two_named = [
            linked("/home/ana/Documents/a", 4),
            linked("/home/ana/Images/a", 2),
            copy("/home/ana/Bureau/a", 1),
        ];
        let facts_named = facts(&two_named, &folders);
        assert_eq!(
            keeper(&facts_named, &folders),
            Some((1, Some(Reason::Oldest)))
        );
    }

    /// Every group of two or three copies, of every name, folder, disk and
    /// date: whatever the rule, the quick selection or the boxes the user
    /// turns, one copy at least stays unchecked.
    #[test]
    fn one_copy_of_every_group_always_stays_unchecked() {
        let folders = folders();
        let places = [
            None,
            Some("Documents"),
            Some("Bureau"),
            Some("Téléchargements"),
        ];
        let mut kinds = Vec::new();
        for frees in [true, false] {
            for trashable in [true, false] {
                for place in places {
                    for days in [1, 2] {
                        kinds.push((frees, trashable, place, days, None));
                    }
                }
            }
        }
        for place in places {
            kinds.push((true, true, place, 1, Some(0)));
        }
        let build = |picked: &[Kind<'_>]| -> Vec<Copy> {
            picked
                .iter()
                .enumerate()
                .map(
                    |(index, &(frees, trashable, place, days, reference))| Copy {
                        path: PathBuf::from(format!(
                            "/home/ana/{}/{index}/a",
                            place.unwrap_or("Android")
                        )),
                        days,
                        on_disk: 10,
                        frees,
                        trashable,
                        reference,
                    },
                )
                .collect()
        };
        let mut groups = Vec::new();
        for &first in &kinds {
            for &second in &kinds {
                groups.push(build(&[first, second]));
                for &third in &kinds {
                    groups.push(build(&[first, second, third]));
                }
            }
        }
        let some_left = |chosen: &[Chosen]| chosen.iter().any(|choice| !choice.is_checked());
        let none_always_kept = |facts: &[Facts<'_>], chosen: &[Chosen]| {
            facts
                .iter()
                .zip(chosen)
                .all(|(copy, choice)| copy.reference.is_none() || !choice.is_checked())
        };
        for copies in &groups {
            let facts = facts(copies, &folders);
            let mut chosen = preselected(&facts, &folders);
            assert!(some_left(&chosen) && none_always_kept(&facts, &chosen));
            // No copy is checked beforehand for a keeper in a place less
            // surely chosen (Downloads, an application's reach), unless the
            // user always keeps that one.
            let always_kept = !in_reference(&facts).is_empty();
            let kept_places: Vec<Place> = facts
                .iter()
                .zip(&chosen)
                .filter(|(copy, choice)| copy.folder.is_some() && !choice.is_checked())
                .map(|(copy, _)| place(copy, &folders))
                .collect();
            for (copy, choice) in facts.iter().zip(&chosen) {
                let here = place(copy, &folders);
                assert!(
                    !choice.is_checked()
                        || always_kept
                        || kept_places.iter().any(|kept| *kept <= here),
                    "a copy checked for a keeper in a worse place"
                );
            }
            for quick in [
                Quick::Oldest,
                Quick::Newest,
                Quick::Shortest,
                Quick::InFolder(DOCUMENTS),
                Quick::InFolder(DOWNLOAD),
                Quick::InReference(0),
            ] {
                if let Some(quick) = quick_selected(&facts, quick) {
                    assert!(some_left(&quick) && none_always_kept(&facts, &quick));
                }
            }
            for round in 0..2 * facts.len() {
                toggle(&facts, &mut chosen, round % facts.len());
                assert!(some_left(&chosen) && none_always_kept(&facts, &chosen));
                for (index, choice) in chosen.iter().enumerate() {
                    assert!(!choice.is_checked() || facts[index].may_go());
                }
            }
        }
    }

    #[test]
    fn the_rule_never_keeps_a_copy_the_trash_cannot_take_at_the_expense_of_one_it_can() {
        let folders = folders();
        // Documents on a disk of its own (removable, maybe), the oldest:
        // the copy of Downloads is the one the rule keeps, nothing goes.
        let copies = [
            elsewhere("/home/ana/Documents/a.mov", 1),
            copy("/home/ana/Téléchargements/a.mov", 3),
        ];
        let two = facts(&copies, &folders);
        let chosen = preselected(&two, &folders);
        assert_eq!(checked(&chosen), [false, false]);
        assert_eq!(said_reason(&two[0], &chosen[0]), Some(Reason::OtherDevice));
        // Three: the two the trash takes are ruled among themselves.
        let three = [
            elsewhere("/home/ana/Documents/b.mov", 1),
            copy("/home/ana/Images/b.mov", 5),
            copy("/home/ana/Téléchargements/b.mov", 3),
        ];
        let chosen = preselected(&facts(&three, &folders), &folders);
        assert_eq!(checked(&chosen), [false, false, true]);
        assert_eq!(reason(&chosen[1]), Some(Reason::Outside(vec![DOWNLOAD])));
    }

    #[test]
    fn a_copy_checked_then_unchecked_by_hand_is_kept_for_no_rule() {
        let folders = folders();
        let copies = [
            copy("/home/ana/Documents/c", 1),
            copy("/home/ana/Images/c", 2),
            copy("/home/ana/Bureau/c", 3),
        ];
        let three = facts(&copies, &folders);
        let mut chosen = preselected(&three, &folders);
        assert_eq!(reason(&chosen[0]), Some(Reason::Oldest));
        assert!(toggle(&three, &mut chosen, 1));
        assert!(toggle(&three, &mut chosen, 0), "the keeper checked");
        assert_eq!(said_reason(&three[0], &chosen[0]), None);
        assert!(toggle(&three, &mut chosen, 0));
        assert_eq!(said_reason(&three[0], &chosen[0]), None, "its reason gone");
        assert!(!is_last(&chosen, 0));
        assert!(toggle(&three, &mut chosen, 1));
        assert!(is_last(&chosen, 0));
        assert!(!is_last(&chosen, 1), "a checked copy is no last one");
    }
}
