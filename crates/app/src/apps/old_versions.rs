//! The tab of the old versions the package managers keep
//! (`okapi_tools::apps::old_versions`): found on a thread of its own each
//! time the list is read, never replaced under what the user checked or
//! confirms; removed on a thread by `PackageKit`, snapd and flatpak's helper,
//! by identifiers of the report shown only (invariant 1), each written in the
//! history as it goes; the tab and the list read again after. The kernels and
//! the packages are looked at before the question, which names all that would
//! go. Nothing is checked beforehand (invariant 5).

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};

use okapi_store::{PackageSource, UninstallEntry, UninstallPart};

use okapi_tools::apps::debs::DebUnread;
use okapi_tools::apps::debs::removal::{
    DebCheck, DebRefusal, DebService, DebsEnded, DebsOver, GoingPackage, PackageName, check_debs,
    retire_debs,
};
use okapi_tools::apps::kernels::{Kept, KeptKernel, OldKernel};
use okapi_tools::apps::old_versions::{
    DebsAside, OldKind, OldReading, OldVersion, OldVersionId, OldVersionReport, OldVersions,
    Retired, Room,
};
use okapi_tools::apps::uninstall::Why;
use okapi_tools::apps::{AppKey, Source};
use slint::{ComponentHandle as _, ModelRc, SharedString, VecModel};

use super::leftovers::shown_name;
use super::rows::Entry;
use super::{AppsScreen, Record, State, check_state, toggle_all};
use crate::shown::{part, shown, size};
use crate::ui;

/// Finds the old versions, measuring until the flag is set.
pub type Find = Arc<dyn Fn(&AtomicBool) -> OldVersions + Send + Sync>;
/// Asks snapd and flatpak to remove old versions of a report, each told as it
/// ends: whether runtimes went while their room is not given back.
pub type Retire = Arc<
    dyn Fn(&OldVersionReport, &[OldVersionId], &dyn Fn(&OldVersion, &Retired)) -> bool
        + Send
        + Sync,
>;

/// What the tab asks of the machine: the system's, or a test's.
#[derive(Clone)]
pub struct OldVersionSeams {
    pub find: Find,
    pub retire: Retire,
    /// What looks at the kernels and packages asked, and removes them.
    pub debs: Arc<dyn DebService>,
}

impl std::fmt::Debug for OldVersionSeams {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OldVersionSeams")
            .finish_non_exhaustive()
    }
}

/// What a removal said, once over.
#[derive(Debug, Default)]
pub(super) struct Ended {
    removed: usize,
    /// Kept for want of the rights, or not asked once a daemon stopped
    /// (refused, absent, silent): what stopped it counts otherwise.
    kept_for_rights: usize,
    /// Kept otherwise: changed since, failed.
    kept_otherwise: usize,
    /// Runtimes went, flatpak's repository not pruned: their room is not
    /// given back yet.
    unpruned: bool,
    /// A history line could not be written.
    unrecorded: bool,
    /// Packages went without having been shown.
    also: Vec<String>,
    /// Some of a kernel or of the packages went, and some did not: the counts
    /// would not say it.
    halfway: bool,
}

impl Ended {
    const fn kept(&self) -> usize {
        self.kept_for_rights + self.kept_otherwise
    }

    fn count(&mut self, retired: &Retired) {
        match retired {
            Retired::Removed => self.removed += 1,
            // Gone before, or by another: not this removal's.
            Retired::Gone => {}
            Retired::Failed(Why::NotAuthorized) | Retired::NotAsked => self.kept_for_rights += 1,
            Retired::Changed | Retired::Failed(_) => self.kept_otherwise += 1,
        }
    }

    const fn outcome(&self) -> ui::OldOutcome {
        if self.halfway {
            return ui::OldOutcome::Interrupted;
        }
        match (self.removed, self.kept_for_rights, self.kept_otherwise) {
            // All gone before it was asked: the list read again says so.
            (0, 0, 0) => ui::OldOutcome::None,
            (0, 1.., 0) => ui::OldOutcome::Refused,
            (0, _, _) => ui::OldOutcome::Nothing,
            (_, 0, 0) => ui::OldOutcome::Done,
            _ => ui::OldOutcome::Partly,
        }
    }
}

/// What a look at the kernels and packages asked found: all that would go.
type Looked = Result<DebCheck, DebRefusal>;

/// What a removal under way says.
#[derive(Debug)]
enum News {
    /// Whether it waits for another installation.
    Waiting(bool),
    /// Nothing was asked: what would go is no longer what was shown.
    Changed(Looked),
    Ended(Ended),
}

/// The question before a removal.
#[derive(Default)]
enum Ask {
    #[default]
    None,
    Checking(Receiver<Looked>),
    /// All that would go is named, with what the look at the packages found
    /// when there were any.
    Shown(Option<DebCheck>),
    Refused(DebRefusal),
}

impl Ask {
    const fn is_open(&self) -> bool {
        !matches!(self, Self::None)
    }

    const fn shown(&self) -> ui::OldAsk {
        match self {
            Self::None => ui::OldAsk::None,
            Self::Checking(_) => ui::OldAsk::Checking,
            Self::Shown(_) => ui::OldAsk::Ready,
            Self::Refused(refusal) => match refusal {
                DebRefusal::Useful(_) => ui::OldAsk::Refused,
                DebRefusal::Unfinished { .. } => ui::OldAsk::Unfinished,
                DebRefusal::Interrupted => ui::OldAsk::Interrupted,
                DebRefusal::Busy => ui::OldAsk::Busy,
                DebRefusal::Nothing | DebRefusal::Failed(_) => ui::OldAsk::Failed,
            },
        }
    }
}

/// What the tab says of the last removal.
enum Told {
    Ended(Ended),
    /// Nothing of what was asked was there to go any more.
    NothingLeft,
    /// Its thread ended without a word: what went is in the list read again.
    CutShort,
}

/// A search under way, and how to stop its measures.
struct Finding {
    receiver: Receiver<OldVersions>,
    stop: Arc<AtomicBool>,
}

/// The tab's state, kept by the screen's.
#[derive(Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts of the tab: each source unread, other persons, a search failed, a removal waiting, a search owed"
)]
pub(super) struct OldVersionsState {
    report: Option<Arc<OldVersionReport>>,
    /// The kernels that stay and the room of `/boot`, when read.
    debs_aside: Option<DebsAside>,
    debs: ui::OldDebs,
    snaps_unread: bool,
    flatpaks_unread: bool,
    other_accounts: bool,
    /// The last search ended without a word, or could not start.
    failed: bool,
    /// The old versions checked, by their rank in the report.
    checked: BTreeSet<usize>,
    finding: Option<Finding>,
    retiring: Option<Receiver<News>>,
    /// The removal waits for another installation.
    waiting: bool,
    ask: Ask,
    /// A search asked while one could not start: made once free.
    again: bool,
    /// What the last removal said, until closed.
    told: Option<Told>,
    kernels_model: Rc<VecModel<ui::OldVersionLine>>,
    kept_kernels_model: Rc<VecModel<ui::KeptKernelLine>>,
    packages_model: Rc<VecModel<ui::OldVersionLine>>,
    snaps_model: Rc<VecModel<ui::OldVersionLine>>,
    flatpaks_model: Rc<VecModel<ui::OldVersionLine>>,
    going_model: Rc<VecModel<ui::OldVersionLine>>,
    useful_model: Rc<VecModel<SharedString>>,
}

impl OldVersionsState {
    /// Whether a new report would come under the user's hand.
    fn held(&self) -> bool {
        self.busy() || self.ask.is_open() || !self.checked.is_empty()
    }

    fn versions(&self) -> &[OldVersion] {
        self.report
            .as_ref()
            .map_or(&[][..], |report| report.versions())
    }

    /// The old versions checked, the kernels and packages (`debs`) or the
    /// others.
    fn checked_of(&self, debs: bool) -> impl Iterator<Item = &OldVersion> {
        self.checked
            .iter()
            .filter_map(|index| self.versions().get(*index))
            .filter(move |version| is_deb(version) == debs)
    }

    /// The question once the kernels and packages checked were looked at:
    /// with none left to go, it is about the others alone, if any.
    fn ask_what_was_looked_at(&mut self, looked: Looked) {
        self.ask = match looked {
            Ok(check) => Ask::Shown(Some(check)),
            Err(DebRefusal::Nothing) => {
                for debs in [ui::OldCardKind::Kernels, ui::OldCardKind::Packages] {
                    let ranks = self.ranks_of(debs);
                    self.checked.retain(|rank| !ranks.contains(rank));
                }
                self.again = true;
                if self.checked.is_empty() {
                    self.told = Some(Told::NothingLeft);
                    Ask::None
                } else {
                    Ask::Shown(None)
                }
            }
            Err(refusal) => Ask::Refused(refusal),
        };
    }

    /// The ranks in the report of the old versions of the card `kind`.
    fn ranks_of(&self, kind: ui::OldCardKind) -> BTreeSet<usize> {
        self.report
            .iter()
            .flat_map(|report| report.versions().iter().enumerate())
            .filter(|(_, version)| card_of(version) == kind)
            .map(|(rank, _)| rank)
            .collect()
    }

    pub(super) const fn busy(&self) -> bool {
        self.finding.is_some() || self.retiring.is_some()
    }

    /// Whether something here ends on a thread, to be heard.
    pub(super) const fn awaited(&self) -> bool {
        self.busy() || matches!(self.ask, Ask::Checking(_))
    }

    pub(super) const fn retiring(&self) -> bool {
        self.retiring.is_some()
    }
}

impl State {
    /// Whether an uninstallation, or something of the leftovers, holds the
    /// old versions back: none is checked nor removed meanwhile.
    const fn old_versions_held_back(&self) -> bool {
        self.operation.is_some() || self.leftovers.acting()
    }
}

/// The history line of what is `kind`, gone; `shown` its name.
fn entry_of(kind: &OldKind, shown: &str, time: i64) -> UninstallEntry {
    match kind {
        OldKind::Revision(revision) => {
            let (freed, later) = match revision.room {
                Room::Now(bytes) => (Some(bytes), None),
                Room::Later(bytes) => (Some(0), Some(bytes)),
                Room::Shared(_) => (Some(0), None),
                Room::Unknown => (None, None),
            };
            UninstallEntry {
                time,
                source: PackageSource::Snap,
                name: format!("{shown} {}", revision.version),
                packages: vec![format!("{} {}", revision.snap, revision.revision)],
                freed_bytes: freed,
                // Its data of that revision, for every account.
                data_removed: true,
                part: UninstallPart::OldVersion,
                later_bytes: later,
            }
        }
        OldKind::Runtime(runtime) => UninstallEntry {
            time,
            source: PackageSource::Flatpak,
            name: format!("{} {}", runtime.reference.id(), runtime.reference.branch()),
            packages: vec![runtime.reference.to_string()],
            // The prune may have been skipped: never said freed.
            freed_bytes: None,
            data_removed: false,
            part: UninstallPart::UnusedRuntime,
            later_bytes: None,
        },
        OldKind::Kernel(kernel) => UninstallEntry {
            time,
            source: PackageSource::Deb,
            name: shown.to_owned(),
            packages: kernel.packages.iter().map(|id| id.name.clone()).collect(),
            freed_bytes: Some(kernel.bytes),
            data_removed: false,
            part: UninstallPart::OldKernel,
            later_bytes: None,
        },
        OldKind::Package(package) => packages_entry(&[(shown, package.bytes)], time),
    }
}

/// The one history line of all the `packages` a removal took, by name and
/// size: named after the largest.
fn packages_entry(packages: &[(&str, Option<u64>)], time: i64) -> UninstallEntry {
    UninstallEntry {
        time,
        source: PackageSource::Deb,
        name: packages
            .iter()
            .max_by_key(|(_, bytes)| *bytes)
            .map(|(name, _)| (*name).to_owned())
            .unwrap_or_default(),
        packages: packages
            .iter()
            .map(|(name, _)| (*name).to_owned())
            .collect(),
        freed_bytes: packages.iter().map(|(_, bytes)| *bytes).sum(),
        data_removed: false,
        part: UninstallPart::UnneededPackage,
        later_bytes: None,
    }
}

/// The command that repairs an installation left unfinished, shown to copy and
/// never run (invariant 4): only the names of the `kernels` asked come from
/// the system, and [`PackageName`] holds no other character than a package's.
/// They go first, by dpkg: apt refuses all until the repair, which fails for
/// want of room without them.
fn repair_command(kernels: &[PackageName]) -> String {
    const REPAIR: &str = "sudo apt --fix-broken install";
    if kernels.is_empty() {
        return REPAIR.to_owned();
    }
    let names: Vec<&str> = kernels.iter().map(PackageName::as_str).collect();
    format!("sudo dpkg --remove {} && {REPAIR}", names.join(" "))
}

/// Which card of the tab lists `version`.
const fn card_of(version: &OldVersion) -> ui::OldCardKind {
    match version.kind() {
        OldKind::Kernel(_) => ui::OldCardKind::Kernels,
        OldKind::Package(_) => ui::OldCardKind::Packages,
        OldKind::Revision(_) => ui::OldCardKind::Snaps,
        OldKind::Runtime(_) => ui::OldCardKind::Flatpaks,
    }
}

/// Whether `version` goes by `PackageKit`, once looked at.
const fn is_deb(version: &OldVersion) -> bool {
    matches!(version.kind(), OldKind::Kernel(_) | OldKind::Package(_))
}

/// What a line names, as the user knows it: a snap by the name the list
/// shows it, else the one Okapi saw it by, else its own.
fn title(
    version: &OldVersion,
    entries: &HashMap<AppKey, Entry>,
    seen: &okapi_store::SeenApps,
) -> String {
    match version.kind() {
        OldKind::Revision(revision) => entries
            .get(&AppKey {
                source: Source::Snap,
                id: revision.snap.clone(),
            })
            .map_or_else(
                || shown_name(seen, Source::Snap, &revision.snap).0,
                |entry| entry.app.name.clone(),
            ),
        OldKind::Runtime(runtime) => runtime.reference.id().to_owned(),
        OldKind::Kernel(kernel) => kernel.shown.clone(),
        OldKind::Package(package) => package.id.name.clone(),
    }
}

/// What a line gives back, as far as known.
const fn bytes_of(version: &OldVersion) -> Option<u64> {
    match version.kind() {
        OldKind::Revision(revision) => match revision.room {
            Room::Now(bytes) | Room::Later(bytes) => Some(bytes),
            Room::Shared(_) | Room::Unknown => None,
        },
        OldKind::Runtime(runtime) => runtime.bytes,
        OldKind::Kernel(kernel) => Some(kernel.bytes),
        OldKind::Package(package) => package.bytes,
    }
}

/// What `versions` give back, as far as known.
fn sum<'a>(versions: impl Iterator<Item = &'a OldVersion>) -> u64 {
    versions.filter_map(bytes_of).fold(0, u64::saturating_add)
}

/// The line of `version`, ranked `index` in its report, unchecked and named
/// by its own name; its version in use dated from `now` in `zone`.
fn line_of(
    index: usize,
    version: &OldVersion,
    now: jiff::Timestamp,
    zone: &jiff::tz::TimeZone,
) -> ui::OldVersionLine {
    let index = shown(index);
    match version.kind() {
        OldKind::Revision(revision) => {
            let (room, bytes) = match revision.room {
                Room::Now(bytes) => (ui::OldRoom::Now, bytes),
                Room::Later(bytes) => (ui::OldRoom::Later, bytes),
                Room::Shared(bytes) => (ui::OldRoom::Shared, bytes),
                Room::Unknown => (ui::OldRoom::Unknown, 0),
            };
            let since = revision
                .current_since
                .and_then(|since| crate::dashboard::moment(since.as_second(), now, zone));
            ui::OldVersionLine {
                index,
                kind: ui::OldCardKind::Snaps,
                name: revision.snap.as_str().into(),
                version: revision.version.as_str().into(),
                revision: revision.revision.as_str().into(),
                room,
                size: size(bytes),
                has_since: since.is_some(),
                since: since.unwrap_or_default(),
                ..ui::OldVersionLine::default()
            }
        }
        OldKind::Runtime(runtime) => ui::OldVersionLine {
            index,
            kind: ui::OldCardKind::Flatpaks,
            name: runtime.reference.id().into(),
            version: runtime.reference.branch().into(),
            room: if runtime.bytes.is_some() {
                ui::OldRoom::About
            } else {
                ui::OldRoom::Unknown
            },
            size: size(runtime.bytes.unwrap_or(0)),
            ..ui::OldVersionLine::default()
        },
        OldKind::Kernel(kernel) => ui::OldVersionLine {
            index,
            ..kernel_line(kernel)
        },
        OldKind::Package(package) => ui::OldVersionLine {
            index,
            summary: package.summary.as_str().into(),
            ..package_line(&package.id.name, package.bytes)
        },
    }
}

fn kernel_line(kernel: &OldKernel) -> ui::OldVersionLine {
    ui::OldVersionLine {
        kind: ui::OldCardKind::Kernels,
        name: kernel.shown.as_str().into(),
        package_count: shown(kernel.packages.len()),
        room: ui::OldRoom::Now,
        size: size(kernel.bytes),
        ..ui::OldVersionLine::default()
    }
}

fn package_line(name: &str, bytes: Option<u64>) -> ui::OldVersionLine {
    ui::OldVersionLine {
        kind: ui::OldCardKind::Packages,
        name: name.into(),
        room: if bytes.is_some() {
            ui::OldRoom::Now
        } else {
            ui::OldRoom::Unknown
        },
        size: size(bytes.unwrap_or_default()),
        ..ui::OldVersionLine::default()
    }
}

/// The lines of the kernels and packages of `check`: those asked, the largest
/// first, then those that go with them.
fn checked_lines(check: &DebCheck) -> Vec<ui::OldVersionLine> {
    let mut packages: Vec<&GoingPackage> = check.packages().iter().collect();
    packages.sort_by_key(|package| (package.asked.is_none(), Reverse(package.bytes)));
    check
        .kernels()
        .iter()
        .map(|(_, kernel)| kernel_line(kernel))
        .chain(packages.into_iter().map(|package| ui::OldVersionLine {
            dependent: package.asked.is_none(),
            ..package_line(&package.id.name, package.bytes)
        }))
        .collect()
}

/// What the kernels and packages of `check` give back, as far as known.
fn checked_bytes(check: &DebCheck) -> u64 {
    check
        .kernels()
        .iter()
        .map(|(_, kernel)| kernel.bytes)
        .chain(check.packages().iter().filter_map(|package| package.bytes))
        .fold(0, u64::saturating_add)
}

fn kept_line(kernel: &KeptKernel) -> ui::KeptKernelLine {
    let (reason, needed_by) = match &kernel.reason {
        Kept::Running => (ui::KeptReason::Running, ""),
        Kept::Newest => (ui::KeptReason::Newest, ""),
        Kept::Fallback => (ui::KeptReason::Fallback, ""),
        Kept::Held => (ui::KeptReason::Held, ""),
        Kept::NeededBy(package) => (ui::KeptReason::Needed, package.as_str()),
    };
    ui::KeptKernelLine {
        name: kernel.shown.as_str().into(),
        reason,
        needed_by: needed_by.into(),
    }
}

/// Says on `global` what would go gives back, and when: the kernels and
/// packages of `check`, and `others`.
fn show_rooms(global: &ui::OldVersions<'_>, check: Option<&DebCheck>, others: &[&OldVersion]) {
    let rooms = || {
        others.iter().filter_map(|version| match version.kind() {
            OldKind::Revision(revision) => Some(revision.room),
            OldKind::Runtime(_) | OldKind::Kernel(_) | OldKind::Package(_) => None,
        })
    };
    let room_sum =
        |wanted: fn(Room) -> Option<u64>| rooms().filter_map(wanted).fold(0, u64::saturating_add);
    let snaps_now = room_sum(|room| match room {
        Room::Now(bytes) => Some(bytes),
        _ => None,
    });
    let later = room_sum(|room| match room {
        Room::Later(bytes) => Some(bytes),
        _ => None,
    });
    let of_debs = check.map_or(0, checked_bytes);
    let (alone, now) = if others.is_empty() {
        (of_debs, snaps_now)
    } else {
        (0, snaps_now.saturating_add(of_debs))
    };
    global.set_checked_packages(check.is_some_and(|check| !check.packages().is_empty()));
    global.set_freed(size(alone));
    global.set_has_freed(alone > 0);
    global.set_checked_snaps(rooms().next().is_some());
    global.set_checked_now(size(now));
    global.set_has_now(now > 0);
    global.set_checked_later(size(later));
    global.set_has_later(later > 0);
    let runtimes = || {
        others
            .iter()
            .copied()
            .filter(|version| matches!(version.kind(), OldKind::Runtime(_)))
    };
    global.set_checked_runtimes(runtimes().next().is_some());
    global.set_checked_about(size(sum(runtimes())));
    global.set_has_about(runtimes().any(|version| bytes_of(version).is_some()));
}

impl AppsScreen {
    pub(super) fn attach_old_versions(&self, window: &ui::AppWindow) {
        let old = window.global::<ui::OldVersions>();
        {
            let state = self.0.borrow();
            let models = &state.old_versions;
            old.set_kernels(ModelRc::from(Rc::clone(&models.kernels_model)));
            old.set_kept_kernels(ModelRc::from(Rc::clone(&models.kept_kernels_model)));
            old.set_packages(ModelRc::from(Rc::clone(&models.packages_model)));
            old.set_snaps(ModelRc::from(Rc::clone(&models.snaps_model)));
            old.set_flatpaks(ModelRc::from(Rc::clone(&models.flatpaks_model)));
            old.set_going(ModelRc::from(Rc::clone(&models.going_model)));
            old.set_useful(ModelRc::from(Rc::clone(&models.useful_model)));
        }
        let weak = Rc::downgrade(&self.0);
        let on = move |action: fn(&Self)| {
            let weak = weak.clone();
            move || {
                if let Some(state) = weak.upgrade() {
                    action(&Self(state));
                }
            }
        };
        old.on_retire(on(Self::ask_retire));
        old.on_cancel(on(Self::cancel_retire));
        old.on_confirm(on(Self::confirm_retire));
        old.on_close_outcome(on(Self::close_retired));
        // Asked only: Slint does not say whether the system's clipboard got it.
        old.on_copied(|| tracing::info!("copy of the command that repairs asked"));
        let weak = Rc::downgrade(&self.0);
        old.on_toggle_all(move |kind| {
            if let Some(state) = weak.upgrade() {
                Self(state).toggle_all_old(kind);
            }
        });
        let weak = Rc::downgrade(&self.0);
        old.on_toggle(move |index| {
            let Some(state) = weak.upgrade() else { return };
            if let Ok(index) = usize::try_from(index) {
                Self(state).toggle_old(index);
            } else {
                tracing::warn!(index, "an old version out of the list refused");
            }
        });
    }

    /// Looks for the old versions on a thread; held until nothing is under
    /// the user's hand.
    pub(super) fn find_old_versions(&self) {
        if self.0.borrow().old_versions.held() {
            tracing::info!("old versions looked for once the user lets go");
            self.0.borrow_mut().old_versions.again = true;
            return;
        }
        let find = Arc::clone(&self.0.borrow().seams.old_versions.find);
        let (sender, receiver) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let spawned = std::thread::Builder::new()
            .name("okapi-old-versions".to_owned())
            .spawn(move || {
                let _ = sender.send(find(&thread_stop));
            });
        {
            let mut state = self.0.borrow_mut();
            let old = &mut state.old_versions;
            old.again = false;
            match spawned {
                Ok(_) => old.finding = Some(Finding { receiver, stop }),
                Err(error) => {
                    tracing::error!(%error, "no thread to look for the old versions");
                    old.failed = true;
                }
            }
        }
        self.show_old_versions();
        self.watch();
    }

    /// Stops the runtimes' measures: the search ends with what it measured.
    pub(super) fn stop_old_versions(&self) {
        if let Some(finding) = &self.0.borrow().old_versions.finding {
            finding.stop.store(true, Ordering::Relaxed);
        }
    }

    /// What the search, the look at the packages or the removal said; a
    /// search owed made once free.
    pub(super) fn take_old_versions(&self) {
        let found = {
            let state = self.0.borrow();
            state
                .old_versions
                .finding
                .as_ref()
                .map(|finding| finding.receiver.try_recv())
        };
        match found {
            Some(Ok(found)) => {
                let stopped = self
                    .0
                    .borrow()
                    .old_versions
                    .finding
                    .as_ref()
                    .is_some_and(|finding| finding.stop.load(Ordering::Relaxed));
                self.found_old_versions(found);
                if stopped {
                    tracing::info!(
                        "old versions found with their measures stopped: looked for again on the page"
                    );
                    self.0.borrow_mut().old_versions.again = true;
                }
            }
            Some(Err(TryRecvError::Disconnected)) => {
                tracing::error!("the search of old versions ended without a word");
                {
                    let mut state = self.0.borrow_mut();
                    state.old_versions.finding = None;
                    state.old_versions.failed = true;
                }
                self.show_old_versions();
            }
            Some(Err(TryRecvError::Empty)) | None => {}
        }
        self.take_check();
        self.take_removal();
        // Made on the page only: a search measures while the page is shown.
        let again = {
            let state = self.0.borrow();
            state.old_versions.again && !state.old_versions.held() && state.on_page
        };
        if again {
            self.find_old_versions();
        }
    }

    fn take_check(&self) {
        let looked = match &self.0.borrow().old_versions.ask {
            Ask::Checking(receiver) => match receiver.try_recv() {
                Ok(looked) => looked,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    tracing::error!("the look at the packages asked ended without a word");
                    Err(DebRefusal::Failed(Why::Unclear))
                }
            },
            Ask::None | Ask::Shown(_) | Ask::Refused(_) => return,
        };
        tracing::info!(refusal = ?looked.as_ref().err(), "the packages asked looked at");
        self.0
            .borrow_mut()
            .old_versions
            .ask_what_was_looked_at(looked);
        self.show_old_versions();
    }

    fn take_removal(&self) {
        loop {
            let news = {
                let state = self.0.borrow();
                state.old_versions.retiring.as_ref().map(Receiver::try_recv)
            };
            match news {
                Some(Ok(News::Waiting(waiting))) => {
                    tracing::info!(
                        waiting,
                        "whether the removal waits for another installation"
                    );
                    self.0.borrow_mut().old_versions.waiting = waiting;
                    self.show_old_versions();
                }
                Some(Ok(News::Changed(looked))) => {
                    tracing::info!(refusal = ?looked.as_ref().err(), "nothing removed: asked again");
                    self.asked_again(looked);
                }
                Some(Ok(News::Ended(ended))) => {
                    tracing::info!(?ended, "old versions' removal told");
                    self.retired(Some(ended));
                }
                Some(Err(TryRecvError::Disconnected)) => {
                    tracing::error!("the removal of old versions ended without a word");
                    self.retired(None);
                }
                Some(Err(TryRecvError::Empty)) | None => return,
            }
        }
    }

    /// Nothing went: what would go changed since it was shown, and is asked
    /// again as it is now.
    fn asked_again(&self, looked: Looked) {
        {
            let mut state = self.0.borrow_mut();
            let old = &mut state.old_versions;
            old.retiring = None;
            old.waiting = false;
            old.ask_what_was_looked_at(looked);
        }
        self.show_leftovers();
        self.show_lines_now();
    }

    fn found_old_versions(&self, found: OldVersions) {
        {
            let mut state = self.0.borrow_mut();
            let old = &mut state.old_versions;
            old.finding = None;
            old.failed = false;
            // None can be checked while a search runs: nothing is lost.
            old.checked.clear();
            (old.debs_aside, old.debs) = match found.debs {
                Ok(aside) => (Some(aside), ui::OldDebs::Read),
                Err(DebUnread::Absent) => (None, ui::OldDebs::Read),
                Err(DebUnread::Busy) => (None, ui::OldDebs::Busy),
                Err(DebUnread::Interrupted) => (None, ui::OldDebs::Interrupted),
                Err(DebUnread::Failed(_)) => (None, ui::OldDebs::Unread),
            };
            old.snaps_unread = matches!(found.snaps, OldReading::Unread(_));
            old.flatpaks_unread = matches!(found.flatpaks, OldReading::Unread(_));
            old.other_accounts = found.other_accounts;
            tracing::info!(found = found.report.versions().len(), "old versions shown");
            old.report = Some(Arc::new(found.report));
        }
        self.show_old_versions();
    }

    fn toggle_old(&self, index: usize) {
        {
            let mut state = self.0.borrow_mut();
            let held_back = state.old_versions_held_back();
            let old = &mut state.old_versions;
            let in_report = old
                .report
                .as_ref()
                .is_some_and(|report| index < report.versions().len());
            if old.busy() || old.ask.is_open() || held_back {
                tracing::info!(
                    index,
                    "a box ticked while old versions are read or removed, or another action runs: refused"
                );
            } else if !in_report {
                tracing::info!(index, "an old version out of the list refused");
            } else if !old.checked.remove(&index) {
                old.checked.insert(index);
            }
        }
        self.show_old_versions();
    }

    /// Checks every old version of the card `kind`, or unchecks them once all
    /// are.
    fn toggle_all_old(&self, kind: ui::OldCardKind) {
        {
            let mut state = self.0.borrow_mut();
            let held_back = state.old_versions_held_back();
            let old = &mut state.old_versions;
            if old.busy() || old.ask.is_open() || held_back {
                tracing::info!(
                    ?kind,
                    "all the old versions ticked while they are read or removed, or another action runs: refused"
                );
            } else {
                toggle_all(old.ranks_of(kind), &mut old.checked);
            }
        }
        self.show_old_versions();
    }

    /// Asks before the removal of what is checked; the kernels and packages
    /// are looked at first, on a thread.
    fn ask_retire(&self) {
        {
            let mut state = self.0.borrow_mut();
            let held_back = state.old_versions_held_back();
            let service = Arc::clone(&state.seams.old_versions.debs);
            let old = &mut state.old_versions;
            if old.checked.is_empty() {
                tracing::warn!("a removal with nothing checked refused");
            } else if old.busy() || old.ask.is_open() || held_back {
                tracing::warn!("a removal of old versions while another action runs refused");
            } else {
                let debs: Vec<OldVersionId> = old.checked_of(true).map(OldVersion::id).collect();
                old.ask = match old.report.clone() {
                    Some(report) if !debs.is_empty() => look_at(report, debs, service),
                    _ => Ask::Shown(None),
                };
            }
        }
        self.show_old_versions();
        self.watch();
    }

    /// Closes the question; a look at the packages under way changes nothing
    /// and is not waited for.
    fn cancel_retire(&self) {
        self.0.borrow_mut().old_versions.ask = Ask::None;
        self.show_old_versions();
    }

    /// Asks the daemons, on a thread, to remove what was shown: each read
    /// again there, each written in the history as it goes.
    fn confirm_retire(&self) {
        let removal = {
            let mut state = self.0.borrow_mut();
            let held_back = state.old_versions_held_back();
            let old = &mut state.old_versions;
            match (std::mem::take(&mut old.ask), old.report.clone()) {
                (Ask::Shown(check), Some(report)) if !old.busy() && !held_back => {
                    let others: Vec<OldVersionId> =
                        old.checked_of(false).map(OldVersion::id).collect();
                    let names = report
                        .versions()
                        .iter()
                        .map(|version| title(version, &state.entries, &state.leftovers.seen))
                        .collect();
                    Some(Removal {
                        report,
                        check,
                        others,
                        seams: state.seams.old_versions.clone(),
                        record: Arc::clone(&state.seams.record),
                        now: state.seams.now,
                        names,
                    })
                }
                _ => {
                    tracing::warn!(
                        "a removal confirmed with nothing shown, or while another runs: refused"
                    );
                    None
                }
            }
        };
        let Some(removal) = removal else {
            self.show_old_versions();
            return;
        };
        tracing::info!(
            kernels = removal
                .check
                .as_ref()
                .map_or(0, |check| check.kernels().len()),
            packages = removal
                .check
                .as_ref()
                .map_or(0, |check| check.packages().len()),
            others = removal.others.len(),
            "removal of old versions confirmed"
        );
        let (sender, receiver) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("okapi-old-versions-removal".to_owned())
            .spawn(move || {
                let last = removal.run(&sender);
                let _ = sender.send(last);
            });
        match spawned {
            Ok(_) => {
                let mut state = self.0.borrow_mut();
                state.old_versions.retiring = Some(receiver);
                state.old_versions.told = None;
            }
            Err(error) => {
                tracing::error!(%error, "no thread to remove old versions: nothing asked");
                self.0.borrow_mut().old_versions.told = Some(Told::CutShort);
            }
        }
        // The other tabs' actions wait for it: each says so. The leftovers'
        // shows this tab too.
        self.show_leftovers();
        self.show_lines_now();
        self.watch();
    }

    fn retired(&self, ended: Option<Ended>) {
        {
            let mut state = self.0.borrow_mut();
            let old = &mut state.old_versions;
            old.retiring = None;
            old.waiting = false;
            old.checked.clear();
            old.told = Some(ended.map_or(Told::CutShort, Told::Ended));
            old.again = true;
        }
        // Each version gone wrote its line, even before a removal cut short.
        self.0.borrow().history.line_written();
        // The leftovers' actions free again, whether they are read again
        // now or wait for their boxes; it shows this tab too.
        self.show_leftovers();
        // What the daemons keep changed: the list says it too.
        self.refresh();
    }

    fn close_retired(&self) {
        self.0.borrow_mut().old_versions.told = None;
        self.show_old_versions();
    }

    /// Shows the tab as it stands.
    pub(super) fn show_old_versions(&self) {
        let window = self.0.borrow().window.upgrade();
        let Some(window) = window else { return };
        let old_global = window.global::<ui::OldVersions>();
        let state = self.0.borrow();
        let old = &state.old_versions;
        let now = (state.seams.now)();
        let versions = old.versions();
        let lines = |wanted: &dyn Fn(usize, &OldVersion) -> bool| -> Vec<ui::OldVersionLine> {
            versions
                .iter()
                .enumerate()
                .filter(|(index, version)| wanted(*index, version))
                .map(|(index, version)| ui::OldVersionLine {
                    checked: old.checked.contains(&index),
                    name: title(version, &state.entries, &state.leftovers.seen).into(),
                    ..line_of(index, version, now, &state.seams.zone)
                })
                .collect()
        };
        let lines_of = |kind| lines(&|_, version| card_of(version) == kind);
        crate::shown::show(&old.kernels_model, lines_of(ui::OldCardKind::Kernels));
        crate::shown::show(&old.snaps_model, lines_of(ui::OldCardKind::Snaps));
        crate::shown::show(&old.flatpaks_model, lines_of(ui::OldCardKind::Flatpaks));
        let of_packages = |version: &&OldVersion| card_of(version) == ui::OldCardKind::Packages;
        let mut packages = lines_of(ui::OldCardKind::Packages);
        packages.sort_by_key(|line| {
            let rank = usize::try_from(line.index).ok();
            Reverse(rank.and_then(|rank| versions.get(rank)).and_then(bytes_of))
        });
        crate::shown::show(&old.packages_model, packages);
        old_global.set_packages_total(size(sum(versions.iter().filter(of_packages))));
        let state_of = |kind| check_state(&old.ranks_of(kind), &old.checked);
        old_global.set_packages_state(state_of(ui::OldCardKind::Packages));
        old_global.set_snaps_state(state_of(ui::OldCardKind::Snaps));
        old_global.set_flatpaks_state(state_of(ui::OldCardKind::Flatpaks));
        let total = sum(versions.iter());
        old_global.set_total(size(total));
        old_global.set_has_total(total > 0);
        old_global.set_checked_count(shown(old.checked.len()));
        show_aside(&old_global, old);
        let others_checked =
            lines(&|index, version| old.checked.contains(&index) && !is_deb(version));
        show_ask(&old_global, old, others_checked);
        old_global.set_searched(old.report.is_some());
        old_global.set_analysis_failed(old.failed);
        old_global.set_snaps_unread(old.snaps_unread);
        old_global.set_flatpaks_unread(old.flatpaks_unread);
        old_global.set_other_accounts(old.other_accounts);
        old_global.set_finding(old.finding.is_some());
        old_global.set_retiring(old.retiring.is_some());
        old_global.set_waiting(old.waiting);
        old_global.set_debs(old.debs);
        old_global.set_busy(old.busy() || state.old_versions_held_back());
        let quiet = Ended::default();
        let (outcome, ended) = match &old.told {
            None => (ui::OldOutcome::None, &quiet),
            Some(Told::CutShort) => (ui::OldOutcome::Interrupted, &quiet),
            Some(Told::NothingLeft) => (ui::OldOutcome::Nothing, &quiet),
            Some(Told::Ended(ended)) => (ended.outcome(), ended),
        };
        old_global.set_outcome(outcome);
        old_global.set_removed(shown(ended.removed));
        old_global.set_kept(shown(ended.kept()));
        old_global.set_unpruned(ended.unpruned);
        old_global.set_unrecorded(ended.unrecorded);
        old_global.set_also_removed(ended.also.join(", ").into());
    }

    /// The window is gone: a removal under way is followed to its end, each
    /// version within its own limits, for every one the user confirmed to go
    /// and to have its history line (written by its thread).
    pub fn wait_for_old_versions(&self) {
        let retiring = self.0.borrow_mut().old_versions.retiring.take();
        let Some(retiring) = retiring else { return };
        tracing::info!("closed during a removal of old versions: followed to its end");
        let last = retiring
            .iter()
            .find(|news| !matches!(news, News::Waiting(_)));
        if let Some(ended) = last {
            tracing::info!(?ended, "old versions' removal ended");
        } else {
            tracing::error!("the removal of old versions ended without a word");
        }
    }
}

/// Shows on `global` what is told beside the kernels and packages of `old`.
fn show_aside(global: &ui::OldVersions<'_>, old: &OldVersionsState) {
    let aside = old.debs_aside.as_ref();
    let kept = aside.map_or(&[][..], |aside| &aside.kept);
    crate::shown::show(
        &old.kept_kernels_model,
        kept.iter().map(kept_line).collect(),
    );
    let boot = aside.and_then(|aside| aside.boot);
    global.set_has_boot(boot.is_some());
    if let Some(boot) = boot {
        global.set_boot_used(size(boot.used));
        global.set_boot_total(size(boot.total));
        global.set_boot_part(part(boot.used, boot.total));
    }
}

/// Shows on `global` the question of `old`: `others`, the snaps and runtimes
/// checked, go with what the look at the packages found.
fn show_ask(global: &ui::OldVersions<'_>, old: &OldVersionsState, others: Vec<ui::OldVersionLine>) {
    let check = match &old.ask {
        Ask::Shown(check) => check.as_ref(),
        Ask::None | Ask::Checking(_) | Ask::Refused(_) => None,
    };
    let mut going = check.map(checked_lines).unwrap_or_default();
    going.extend(others);
    crate::shown::show(&old.going_model, going);
    show_rooms(global, check, &old.checked_of(false).collect::<Vec<_>>());
    global.set_checked_debs(old.checked_of(true).next().is_some());
    let useful = match &old.ask {
        Ask::Refused(DebRefusal::Useful(names)) => names.iter().map(SharedString::from).collect(),
        _ => Vec::new(),
    };
    crate::shown::show(&old.useful_model, useful);
    if let Ask::Refused(DebRefusal::Unfinished { kernels }) = &old.ask {
        global.set_repair_command(repair_command(kernels).into());
        global.set_repair_removes_kernels(!kernels.is_empty());
    }
    global.set_ask(old.ask.shown());
}

/// Looks, on a thread, at what would go with the kernels and packages `ids`
/// of `report`.
fn look_at(
    report: Arc<OldVersionReport>,
    ids: Vec<OldVersionId>,
    service: Arc<dyn DebService>,
) -> Ask {
    let (sender, receiver) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("okapi-packages-check".to_owned())
        .spawn(move || {
            let _ = sender.send(check_debs(&report, &ids, &*service));
        });
    match spawned {
        Ok(_) => Ask::Checking(receiver),
        Err(error) => {
            tracing::error!(%error, "no thread to look at the packages: nothing may go");
            Ask::Refused(DebRefusal::Failed(Why::Unclear))
        }
    }
}

/// A removal confirmed, all it needs on its thread.
struct Removal {
    report: Arc<OldVersionReport>,
    /// The kernels and packages, as shown.
    check: Option<DebCheck>,
    /// The snaps' revisions and the runtimes.
    others: Vec<OldVersionId>,
    seams: OldVersionSeams,
    record: Record,
    now: fn() -> jiff::Timestamp,
    /// What each old version of the report is called, by its rank.
    names: Vec<String>,
}

impl Removal {
    /// Removes the kernels and packages, then the others unless what would
    /// go changed, `sender` hearing a wait for another installation; each
    /// gone written in the history: its last word.
    fn run(&self, sender: &Sender<News>) -> News {
        let mut ended = Ended::default();
        if let Some(check) = &self.check {
            let waiting = |now| {
                let _ = sender.send(News::Waiting(now));
            };
            match retire_debs(check, &*self.seams.debs, &waiting) {
                DebsEnded::Changed(looked) => return News::Changed(looked),
                DebsEnded::Over(over) => self.debs_over(over, &mut ended),
            }
            waiting(false);
        }
        if !self.others.is_empty() {
            let told = std::cell::RefCell::new(ended);
            let unpruned = (self.seams.retire)(&self.report, &self.others, &|version, retired| {
                self.told(version, retired, &mut told.borrow_mut());
            });
            ended = Ended {
                unpruned,
                ..told.into_inner()
            };
        }
        News::Ended(ended)
    }

    /// Counts what became of `version`, and writes its line once gone.
    fn told(&self, version: &OldVersion, retired: &Retired, ended: &mut Ended) {
        ended.count(retired);
        if *retired == Retired::Removed {
            let rank = self
                .report
                .versions()
                .iter()
                .position(|listed| listed.id() == version.id());
            let name = rank
                .and_then(|rank| self.names.get(rank))
                .map_or("", String::as_str);
            self.write(&entry_of(version.kind(), name, self.seconds()), ended);
        }
    }

    /// Counts what became of the kernels and packages, and writes a line for
    /// each kernel gone and one for all the packages.
    fn debs_over(&self, over: DebsOver, ended: &mut Ended) {
        for (id, retired) in &over.ends {
            match self.report.find(*id) {
                Some(kernel) if matches!(kernel.kind(), OldKind::Kernel(_)) => {
                    self.told(kernel, retired, ended);
                }
                _ => ended.count(retired),
            }
        }
        let gone: Vec<(&str, Option<u64>)> = over
            .gone
            .iter()
            .chain(&over.also)
            .map(|package| (package.id.name.as_str(), package.bytes))
            .collect();
        if !gone.is_empty() {
            self.write(&packages_entry(&gone, self.seconds()), ended);
        }
        ended.halfway = over.halfway;
        ended.also = over
            .also
            .into_iter()
            .map(|package| package.id.name)
            .collect();
    }

    fn write(&self, entry: &UninstallEntry, ended: &mut Ended) {
        if let Err(error) = (self.record)(entry) {
            tracing::warn!(%error, name = entry.name, "an old version removed: its history line not written");
            ended.unrecorded = true;
        }
    }

    fn seconds(&self) -> i64 {
        (self.now)().as_second()
    }
}

#[cfg(target_os = "linux")]
mod system {
    //! The system's search and removal.

    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;

    use okapi_rules::Variable;
    use okapi_tools::apps::debs::removal::DebService;
    use okapi_tools::apps::leftovers::InstalledPlaces;
    use okapi_tools::apps::leftovers::installed::SNAP_FILES;
    use okapi_tools::apps::old_versions::{
        self, ACCOUNTS, OldVersion, OldVersionId, OldVersionReport, OldVersions, REVISION_WAIT,
        Retired,
    };
    use okapi_tools::packages::flatpak::SystemHelper;
    use okapi_tools::packages::snapd::Snapd;

    pub(crate) fn find(debs: &dyn DebService, stop: &AtomicBool) -> OldVersions {
        // Without the user's data folder, the user's installation is
        // unplaced: no runtime is proposed.
        let data_home = okapi_platform::template_variables()
            .inspect_err(|error| tracing::warn!(?error, "the session's folders unread"))
            .ok()
            .and_then(|variables| {
                variables
                    .value_of(Variable::LocalShare)
                    .map(Path::to_path_buf)
            });
        let places = InstalledPlaces::new(
            PathBuf::from(SNAP_FILES),
            okapi_tools::apps::flatpak::installations(data_home.as_deref()),
            None,
        );
        old_versions::find(
            Snapd::system().snaps(),
            places,
            Path::new(ACCOUNTS),
            debs,
            stop,
        )
    }

    pub(crate) fn retire(
        report: &OldVersionReport,
        ids: &[OldVersionId],
        told: &dyn Fn(&OldVersion, &Retired),
    ) -> bool {
        old_versions::retire(
            report,
            ids,
            &Snapd::system(),
            &SystemHelper::connect,
            REVISION_WAIT,
            told,
        )
    }
}

impl OldVersionSeams {
    /// The system's.
    #[cfg(target_os = "linux")]
    pub fn system() -> Self {
        let debs = Arc::new(okapi_tools::apps::debs::removal::SystemDebs::session());
        let read = Arc::clone(&debs);
        Self {
            find: Arc::new(move |stop| system::find(&*read, stop)),
            retire: Arc::new(system::retire),
            debs,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
