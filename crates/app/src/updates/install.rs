//! Installing from the updates screen (`okapi_tools::updates::install`):
//! the system's updates or some snaps, on a thread of their own whose
//! progress the window reads at each tick; what the system's update
//! would remove is shown and accepted first. The window only ever names a
//! line it showed (all the system, a snap's line): what is asked is
//! resolved here from the last reading, never sent as text. Once it ends,
//! the list is read again, and the outcome told from it; without a window
//! any more, only its history line is written.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvError, TryRecvError};

use okapi_store::UpdateEntry;
use okapi_tools::updates::install::{
    self, End, Ended, Phase, Progress, ReadAgain, Simulated, SystemInstall, Why,
};
use okapi_tools::updates::{self, Kind, SnapUpdate, SystemUpdate};
use slint::{ComponentHandle as _, SharedString};

use super::{UpdatesScreen, record, spawn, told};
use crate::disk_usage::READ_EVERY;
use crate::shown::{show, shown, size};
use crate::ui;
use crate::user_files::wait_at_closing;

/// The thread that writes an installation's line in the history.
const RECORD_THREAD: &str = "updates-record";
/// How many names still waiting the outcome says before « et N autres ».
const LEFT_NAMES_FIRST: usize = 6;
/// How many packages removed the confirmation lists before « et N
/// autres »: it must fit the window.
const REMOVED_LINES_FIRST: usize = 8;

/// What an installation updates: what was asked, as it was read.
#[derive(Debug, Clone)]
pub(super) enum Target {
    System(Vec<SystemUpdate>),
    Snaps(Vec<SnapUpdate>),
}

impl Target {
    const fn shown(&self) -> ui::InstallTarget {
        match self {
            Self::System(_) => ui::InstallTarget::System,
            Self::Snaps(_) => ui::InstallTarget::Snaps,
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::System(updates) => updates.len(),
            Self::Snaps(snaps) => snaps.len(),
        }
    }
}

/// Where an installation stands.
#[derive(Default)]
pub(super) enum Install {
    #[default]
    Idle,
    Running(Running),
    /// What the system's update would remove, shown, awaits the user.
    Confirm {
        asked: Vec<SystemUpdate>,
        simulated: Simulated,
    },
    /// It ended; the list is read again (the one search it lets through)
    /// before its outcome is told.
    Verifying {
        target: Target,
        ended: Ended,
        /// When it ended, in seconds, once something was asked of the
        /// system: its history line is dated so. None: its thread never
        /// started, nothing to record.
        ended_at: Option<i64>,
    },
}

impl Install {
    /// Whether one is under way, awaits the user or is read again: no
    /// other may start.
    pub(super) const fn active(&self) -> bool {
        !matches!(self, Self::Idle)
    }

    /// Whether it keeps a search from starting: only under way or awaiting
    /// the user (the reading again that ends it is a search).
    pub(super) const fn blocks_search(&self) -> bool {
        matches!(self, Self::Running(_) | Self::Confirm { .. })
    }
}

pub(super) struct Running {
    target: Target,
    events: Receiver<Event>,
    cancel: Arc<AtomicBool>,
    /// It could be cancelled once: no longer, it is too late.
    was_cancellable: bool,
    /// It follows a confirmation: what it removes may have changed since.
    confirmed: bool,
    /// dpkg was said to run: what it did is on the disk, whatever comes.
    in_dpkg: bool,
}

impl Running {
    /// Keeps what `progress` says that its end is told from.
    fn hear(&mut self, progress: &Progress) {
        self.was_cancellable |= progress.cancellable;
        self.in_dpkg |= progress.in_dpkg;
    }

    /// Its thread gone without its end: it failed, or, once dpkg ran, may be
    /// finishing without Okapi.
    fn gone(&self) -> Ended {
        tracing::error!(
            target = ?self.target.shown(),
            asked = self.target.len(),
            in_dpkg = self.in_dpkg,
            "the installation's thread ended without its end"
        );
        if self.in_dpkg {
            Ended {
                reached_dpkg: true,
                ..Ended::before(End::Failed(Why::Unanswered))
            }
        } else {
            Ended::before(End::Failed(Why::Broken))
        }
    }

    /// Follows it to its end without a window; none when it asks what no one
    /// can answer any more, nothing installed then.
    fn follow(mut self) -> Option<(Target, Ended)> {
        loop {
            match self.events.recv() {
                Ok(Event::Progress(progress)) => self.hear(&progress),
                Ok(Event::System(SystemInstall::Confirm(simulated))) => {
                    tracing::info!(
                        removed = ?simulated.removed_keys(),
                        "closed before what the update removes was accepted: nothing installed"
                    );
                    return None;
                }
                Ok(Event::System(SystemInstall::Ended(ended)) | Event::Snaps(ended)) => {
                    return Some((self.target, ended));
                }
                Err(RecvError) => {
                    let ended = self.gone();
                    return Some((self.target, ended));
                }
            }
        }
    }
}

/// What an installation's thread tells.
#[derive(Debug)]
enum Event {
    Progress(Progress),
    System(SystemInstall),
    Snaps(Ended),
}

/// What was installed and what still waits, by the list read again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Counts {
    pub(super) installed: usize,
    /// Asked and still waiting, as shown (a package's name, a snap's
    /// title).
    pub(super) left: Vec<String>,
}

/// What the outcome tells.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Outcome {
    pub(super) end: ui::InstallEnd,
    /// Why it failed, when it did.
    pub(super) why: Option<Why>,
    /// None when they cannot be known.
    pub(super) counts: Option<Counts>,
}

/// Whether `snap` waits still in `read`: by its name, which snapd keeps (a
/// newer revision come since is the same snap waiting).
pub(super) fn waits(snap: &SnapUpdate, read: &[SnapUpdate]) -> bool {
    read.iter().any(|waiting| waiting.name == snap.name)
}

/// What the outcome tells, from what was asked, how it ended and the list
/// read again (`None`: not read). Once dpkg ran, a failure or a
/// cancellation says no count: what it unpacked is no longer listed, yet
/// not configured. Before it, nothing was installed. Once PackageKit is
/// done, the list read again decides, as it may say done of an update it did
/// not install; not read, the outcome is unverified. Snaps are counted by the
/// list read again, which decides too: snapd undoes a snap that failed,
/// which waits still; not read, what went before the failure is unverified.
pub(super) fn outcome(
    target: &Target,
    ended: &Ended,
    system: Option<&[SystemUpdate]>,
    snaps: Option<&[SnapUpdate]>,
) -> Outcome {
    let why = match ended.end {
        End::Failed(why) => Some(why),
        End::Done | End::Cancelled => None,
    };
    let told = |end, counts| Outcome { end, why, counts };
    let counted = |asked: usize, left: Vec<String>| Counts {
        installed: asked - left.len(),
        left,
    };
    match (target, ended.end) {
        (Target::System(_), End::Failed(_) | End::Cancelled) if ended.reached_dpkg => {
            told(ui::InstallEnd::Stopped, None)
        }
        (Target::System(_), End::Cancelled) => told(ui::InstallEnd::Cancelled, None),
        (Target::System(_), End::Failed(_)) => told(ui::InstallEnd::Failed, None),
        (Target::System(asked), End::Done) => {
            let Some(read) = system else {
                tracing::warn!("PackageKit said done, the list not read again: outcome unknown");
                return told(ui::InstallEnd::Unverified, None);
            };
            let read = install::system_read_again(asked, read);
            let named = |keep: fn(ReadAgain) -> bool| -> Vec<String> {
                asked
                    .iter()
                    .zip(&read)
                    .filter(|(_, read)| keep(**read))
                    .map(|(update, _)| update.name.clone())
                    .collect()
            };
            let not_installed = named(|read| !read.installed());
            if !not_installed.is_empty() {
                tracing::warn!(?not_installed, "PackageKit said done, yet these still wait");
            }
            told(
                ui::InstallEnd::Done,
                Some(Counts {
                    installed: asked.len() - not_installed.len(),
                    left: named(ReadAgain::waiting),
                }),
            )
        }
        (Target::Snaps(asked), end) => match snaps {
            Some(read) => {
                let left: Vec<String> = asked
                    .iter()
                    .filter(|snap| waits(snap, read))
                    .map(|snap| snap.title.clone())
                    .collect();
                // Done by snapd with some still waiting: done, the rest said
                // waiting, never failed without a cause.
                let end = if left.is_empty() || end == End::Done {
                    ui::InstallEnd::Done
                } else {
                    ui::InstallEnd::Failed
                };
                if end == ui::InstallEnd::Done && !left.is_empty() {
                    tracing::warn!(?left, "snapd said done, yet these still wait");
                }
                // Done by the list read again: its failure said nothing true.
                let why = why.filter(|_| end == ui::InstallEnd::Failed);
                Outcome {
                    end,
                    why,
                    counts: Some(counted(asked.len(), left)),
                }
            }
            None if end == End::Done => told(ui::InstallEnd::Done, None),
            None => {
                tracing::warn!("the snaps failed, their list not read again: outcome unknown");
                told(ui::InstallEnd::Unverified, None)
            }
        },
    }
}

impl UpdatesScreen {
    /// Installs every update of the system the last reading shows, held
    /// back aside.
    pub(super) fn update_system(&self) {
        let asked: Vec<SystemUpdate> = self
            .0
            .borrow()
            .system
            .iter()
            .filter(|update| update.kind != Kind::Blocked)
            .cloned()
            .collect();
        if asked.is_empty() {
            tracing::info!("no update of the system waits: nothing asked");
            return;
        }
        if self.may_install() {
            self.start_system(asked, BTreeSet::new(), false);
        }
    }

    /// Refreshes the snap of line `index` of the last reading.
    pub(super) fn update_snap(&self, index: i32) {
        let snap = usize::try_from(index).ok().and_then(|index| {
            self.0
                .borrow()
                .snaps
                .as_ref()
                .and_then(|snaps| snaps.get(index).cloned())
        });
        let Some(snap) = snap else {
            tracing::error!(index, "no snap at this line: nothing asked");
            return;
        };
        if self.may_install() {
            self.start_snaps(vec![snap]);
        }
    }

    /// Refreshes every snap of the last reading.
    pub(super) fn update_snaps(&self) {
        let snaps = self.0.borrow().snaps.clone().unwrap_or_default();
        if snaps.is_empty() {
            tracing::info!("no snap waits: nothing asked");
            return;
        }
        if self.may_install() {
            self.start_snaps(snaps);
        }
    }

    /// What the update removes, shown, is accepted: simulated again, and
    /// installed if it removes nothing more.
    pub(super) fn confirm_update(&self) {
        let install = std::mem::take(&mut self.0.borrow_mut().install);
        let Install::Confirm { asked, simulated } = install else {
            tracing::warn!("a confirmation with nothing to confirm: ignored");
            self.0.borrow_mut().install = install;
            return;
        };
        tracing::info!(removed = ?simulated.removed_keys(), "what the update removes accepted");
        self.start_system(asked, simulated.removed_keys(), true);
    }

    /// Closes the confirmation, or asks the installation to stop if it
    /// still can.
    pub(super) fn cancel_update(&self) {
        let mut state = self.0.borrow_mut();
        match &state.install {
            Install::Confirm { .. } => {
                tracing::info!("what the update removes refused: nothing installed");
                state.install = Install::Idle;
                drop(state);
                self.with_window(|window| {
                    window
                        .global::<ui::Updates>()
                        .set_install_step(ui::InstallStep::Idle);
                });
            }
            Install::Running(running) => {
                tracing::info!("the update's cancel asked");
                running.cancel.store(true, Ordering::Relaxed);
                drop(state);
                self.with_window(|window| {
                    window
                        .global::<ui::Updates>()
                        .set_install_cancel_asked(true);
                });
            }
            Install::Idle | Install::Verifying { .. } => {
                tracing::warn!("a cancel with nothing to cancel: ignored");
            }
        }
    }

    /// The window is gone: an installation under way is followed to its end,
    /// within its own limits, and its line written before the process stops,
    /// as is that of one being read again; a line being written is waited for
    /// a little.
    pub fn shut_down(&self) {
        let (install, recording) = {
            let mut state = self.0.borrow_mut();
            (std::mem::take(&mut state.install), state.recording.take())
        };
        match install {
            Install::Running(running) => {
                tracing::info!("closed during an installation: followed to its end");
                if let Some((target, ended)) = running.follow() {
                    let now = (self.0.borrow().seams.now)().as_second();
                    self.record_without_window(&target, &ended, now);
                }
            }
            Install::Verifying {
                target,
                ended,
                ended_at: Some(time),
            } => self.record_without_window(&target, &ended, time),
            Install::Idle | Install::Confirm { .. } | Install::Verifying { ended_at: None, .. } => {
            }
        }
        if let Some(answer) = recording
            && wait_at_closing(&answer, "an installation's history line") == Some(false)
        {
            tracing::warn!("installation not recorded");
        }
    }

    /// Writes the line of an installation no window tells any more: the lists
    /// the screen holds may be those of before it. The system's is read again
    /// when PackageKit says done, which only the list confirms.
    fn record_without_window(&self, target: &Target, ended: &Ended, time: i64) {
        let system = match (target, ended.end) {
            (Target::System(_), End::Done) => {
                let sources = Arc::clone(&self.0.borrow().seams.sources);
                match updates::read_system(&*sources, false, &|_| {}).updates {
                    updates::Outcome::Read(read) => Some(read),
                    updates::Outcome::Absent | updates::Outcome::Failed(_) => None,
                }
            }
            _ => None,
        };
        let told = outcome(target, ended, system.as_deref(), None);
        let entry = record::entry(target, ended, &told, system.as_deref(), None, time);
        trace_entry(&entry);
        let record = Arc::clone(&self.0.borrow().seams.record);
        match record(&entry) {
            Ok(()) => tracing::info!("installation recorded"),
            Err(error) => tracing::warn!(%error, "installation not recorded"),
        }
    }

    pub(super) fn close_result(&self) {
        self.with_window(|window| window.global::<ui::Updates>().set_result_shown(false));
    }

    /// The last installation again, on what still waits.
    pub(super) fn retry_update(&self) {
        let retry = self.0.borrow().retry.clone();
        match retry {
            Some(Target::System(_)) => self.update_system(),
            Some(Target::Snaps(asked)) => {
                let waiting: Vec<SnapUpdate> = self
                    .0
                    .borrow()
                    .snaps
                    .iter()
                    .flatten()
                    .filter(|snap| waits(snap, &asked))
                    .cloned()
                    .collect();
                if waiting.is_empty() {
                    tracing::info!("none of the snaps tried waits still: nothing asked");
                } else if self.may_install() {
                    self.start_snaps(waiting);
                }
            }
            None => tracing::warn!("nothing installed yet to try again"),
        }
    }

    /// Whether an installation may start: no other, no search.
    fn may_install(&self) -> bool {
        let state = self.0.borrow();
        let free = state.search.is_none() && !state.install.active();
        if !free {
            tracing::warn!("an installation asked while another or a search runs: refused");
        }
        free
    }

    fn start_system(&self, asked: Vec<SystemUpdate>, accepted: BTreeSet<String>, confirmed: bool) {
        let ids: Vec<String> = asked.iter().map(|update| update.id.clone()).collect();
        let installer = Arc::clone(&self.0.borrow().seams.installer);
        let cancel = Arc::new(AtomicBool::new(false));
        let (sender, events) = mpsc::channel();
        let started = spawn("updates-install", {
            let cancel = Arc::clone(&cancel);
            move || {
                let heard = |progress| told(&sender, Event::Progress(progress));
                let outcome =
                    install::install_system(&*installer, &ids, &accepted, &heard, &cancel);
                told(&sender, Event::System(outcome));
            }
        });
        self.started(Target::System(asked), events, cancel, started, confirmed);
    }

    fn start_snaps(&self, asked: Vec<SnapUpdate>) {
        let names: Vec<String> = asked.iter().map(|snap| snap.name.clone()).collect();
        let installer = Arc::clone(&self.0.borrow().seams.installer);
        let (sender, events) = mpsc::channel();
        let started = spawn("updates-install", move || {
            let heard = |progress| told(&sender, Event::Progress(progress));
            told(
                &sender,
                Event::Snaps(install::install_snaps(&*installer, &names, &heard)),
            );
        });
        self.started(
            Target::Snaps(asked),
            events,
            Arc::new(AtomicBool::new(false)),
            started,
            false,
        );
    }

    fn started(
        &self,
        target: Target,
        events: Receiver<Event>,
        cancel: Arc<AtomicBool>,
        started: bool,
        confirmed: bool,
    ) {
        let name: SharedString = match &target {
            Target::Snaps(snaps) if snaps.len() == 1 => snaps[0].title.as_str().into(),
            Target::System(_) | Target::Snaps(_) => SharedString::new(),
        };
        let shown_target = target.shown();
        self.0.borrow_mut().retry = Some(target.clone());
        // The answer of the last line written, if still awaited, belongs
        // to an outcome this one closes: no longer said.
        if self.0.borrow_mut().recording.take().is_some() {
            tracing::warn!(
                "the answer of the last history line no longer awaited: its failure, if any, is in the store's traces alone"
            );
        }
        self.0.borrow().record_timer.stop();
        if !started {
            self.verify(target, Ended::before(End::Failed(Why::Broken)), None);
            return;
        }
        self.0.borrow_mut().install = Install::Running(Running {
            target,
            events,
            cancel,
            was_cancellable: false,
            confirmed,
            in_dpkg: false,
        });
        self.with_window(|window| {
            let updates = window.global::<ui::Updates>();
            updates.set_result_shown(false);
            updates.set_install_target(shown_target);
            updates.set_install_name(name);
            updates.set_install_cancel_asked(false);
            updates.set_install_too_late(false);
            // The confirmation, if any, closes: what it accepted runs.
            updates.set_install_step(ui::InstallStep::Running);
        });
        self.show_progress(&Progress::preparing());
        self.watch_install();
    }

    fn watch_install(&self) {
        let weak = std::rc::Rc::downgrade(&self.0);
        self.0
            .borrow()
            .install_timer
            .start(slint::TimerMode::Repeated, READ_EVERY, move || {
                if let Some(state) = weak.upgrade() {
                    UpdatesScreen(state).take_install();
                }
            });
    }

    /// Shows what the installation's thread told; a thread gone without
    /// its end failed.
    fn take_install(&self) {
        loop {
            let event = {
                let state = self.0.borrow();
                let Install::Running(running) = &state.install else {
                    state.install_timer.stop();
                    return;
                };
                running.events.try_recv()
            };
            match event {
                Ok(Event::Progress(progress)) => self.show_progress(&progress),
                Ok(Event::System(SystemInstall::Confirm(simulated))) => {
                    if let Some(running) = self.stop_running() {
                        self.confirm(running, simulated);
                    }
                    return;
                }
                Ok(Event::System(SystemInstall::Ended(ended)) | Event::Snaps(ended)) => {
                    if let Some(running) = self.stop_running() {
                        self.ended(running.target, ended);
                    }
                    return;
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    if let Some(running) = self.stop_running() {
                        let ended = running.gone();
                        self.ended(running.target, ended);
                    }
                    return;
                }
            }
        }
    }

    /// The installation running, followed no longer.
    fn stop_running(&self) -> Option<Running> {
        let mut state = self.0.borrow_mut();
        state.install_timer.stop();
        match std::mem::take(&mut state.install) {
            Install::Running(running) => Some(running),
            other => {
                state.install = other;
                None
            }
        }
    }

    /// What the update would remove is shown, to be accepted or not.
    fn confirm(&self, running: Running, simulated: Simulated) {
        let Target::System(asked) = running.target else {
            tracing::error!("a confirmation for snaps: none shown");
            self.ended(running.target, Ended::before(End::Failed(Why::Broken)));
            return;
        };
        let removed_more = shown(simulated.removed.len().saturating_sub(REMOVED_LINES_FIRST));
        let removed_count = shown(simulated.removed.len());
        let removed: Vec<ui::RemovedLine> = simulated
            .removed
            .iter()
            .take(REMOVED_LINES_FIRST)
            .map(|affected| ui::RemovedLine {
                name: affected.name.as_str().into(),
                summary: affected.summary.as_str().into(),
            })
            .collect();
        let added = shown(simulated.added.len());
        self.0.borrow_mut().install = Install::Confirm { asked, simulated };
        let model = std::rc::Rc::clone(&self.0.borrow().removed_model);
        show(&model, removed);
        self.with_window(|window| {
            let updates = window.global::<ui::Updates>();
            updates.set_added(added);
            updates.set_removed_count(removed_count);
            updates.set_removed_more(removed_more);
            updates.set_removals_changed(running.confirmed);
            updates.set_install_step(ui::InstallStep::Confirm);
        });
    }

    fn show_progress(&self, progress: &Progress) {
        let too_late = {
            let mut state = self.0.borrow_mut();
            match &mut state.install {
                Install::Running(running) => {
                    running.hear(progress);
                    // A cancel taken says « annulation… » first; one refused
                    // or late never does.
                    running.was_cancellable
                        && !progress.cancellable
                        && progress.phase != Phase::Cancelling
                }
                _ => false,
            }
        };
        self.with_window(|window| {
            let updates = window.global::<ui::Updates>();
            updates.set_install_phase(match progress.phase {
                Phase::Preparing => ui::InstallPhase::Preparing,
                Phase::Waiting => ui::InstallPhase::Waiting,
                Phase::Authorizing => ui::InstallPhase::Authorizing,
                Phase::Downloading => ui::InstallPhase::Downloading,
                Phase::Installing => ui::InstallPhase::Installing,
                Phase::Cancelling => ui::InstallPhase::Cancelling,
            });
            updates.set_install_has_percentage(progress.percentage.is_some());
            updates.set_install_percentage(shown(
                progress
                    .percentage
                    .and_then(|percentage| usize::try_from(percentage).ok())
                    .unwrap_or_default(),
            ));
            updates.set_install_package(progress.package.clone().unwrap_or_default().into());
            updates.set_install_done(shown(progress.done));
            updates.set_install_total(shown(progress.total));
            updates.set_install_cancellable(progress.cancellable);
            updates.set_install_too_late(too_late);
            updates.set_install_has_bytes(progress.bytes.is_some());
            if let Some((done, total)) = progress.bytes {
                updates.set_install_bytes_done(size(done));
                updates.set_install_bytes_total(size(total));
            }
        });
    }

    /// The installation ended: the list is read again, then the outcome
    /// told.
    fn ended(&self, target: Target, ended: Ended) {
        let now = (self.0.borrow().seams.now)().as_second();
        self.verify(target, ended, Some(now));
    }

    /// The list is read again after `ended`, then the outcome told.
    fn verify(&self, target: Target, ended: Ended, ended_at: Option<i64>) {
        tracing::info!(
            ?ended,
            asked = ended_at.is_some(),
            "installation ended: the list read again"
        );
        self.0.borrow_mut().install = Install::Verifying {
            target,
            ended,
            ended_at,
        };
        self.with_window(|window| {
            window
                .global::<ui::Updates>()
                .set_install_step(ui::InstallStep::Verifying);
        });
        self.search(false);
    }

    /// Tells the outcome of the installation whose list was just read
    /// again.
    pub(super) fn tell_outcome(&self) {
        let install = std::mem::take(&mut self.0.borrow_mut().install);
        let Install::Verifying {
            target,
            ended,
            ended_at,
        } = install
        else {
            self.0.borrow_mut().install = install;
            return;
        };
        let (told, entry) = {
            let state = self.0.borrow();
            let system =
                (state.system_reading == ui::SourceState::Read).then_some(state.system.as_slice());
            let snaps = state.snaps.as_deref();
            let told = outcome(&target, &ended, system, snaps);
            let entry =
                ended_at.map(|time| record::entry(&target, &ended, &told, system, snaps, time));
            (told, entry)
        };
        let retriable = retriable(
            &target,
            &told,
            &self.0.borrow().system,
            self.0.borrow().snaps.as_deref(),
        );
        tracing::info!(
            ?told,
            verified = told.counts.is_some(),
            retriable,
            "installation's outcome"
        );
        let (counted, installed, left) = told.counts.map_or((false, 0, Vec::new()), |counts| {
            (true, counts.installed, counts.left)
        });
        let first_names = left
            .iter()
            .take(LEFT_NAMES_FIRST)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        self.with_window(|window| {
            let updates = window.global::<ui::Updates>();
            updates.set_install_step(ui::InstallStep::Idle);
            updates.set_result_end(told.end);
            updates.set_result_target(target.shown());
            updates.set_result_why(told.why.map_or(ui::InstallWhy::None, why_shown));
            updates.set_result_retriable(retriable);
            updates.set_result_counted(counted);
            updates.set_result_installed(shown(installed));
            updates.set_result_left(shown(left.len()));
            updates.set_result_left_names(first_names.into());
            updates.set_result_left_more(shown(left.len().saturating_sub(LEFT_NAMES_FIRST)));
            updates.set_result_restart(ended.system_restart);
            updates.set_result_unshown(ended.unshown_removals.join(", ").into());
            updates.set_result_unchecked(ended.removals_unchecked);
            updates.set_result_unrecorded(false);
            updates.set_result_shown(true);
        });
        if let Some(entry) = entry {
            self.record(entry);
        } else {
            tracing::info!("nothing asked of the system: no history line");
        }
    }

    /// Writes the line of an installation in the history, on a thread of
    /// its own (the history's lock and its sync to the disk never hold the
    /// window); the outcome says when it could not be.
    fn record(&self, entry: UpdateEntry) {
        trace_entry(&entry);
        let record = std::sync::Arc::clone(&self.0.borrow().seams.record);
        let (sender, answer) = mpsc::channel();
        let started = spawn(RECORD_THREAD, move || {
            told(&sender, record(&entry).is_ok());
        });
        if !started {
            self.recorded(false);
            return;
        }
        self.0.borrow_mut().recording = Some(answer);
        let weak = std::rc::Rc::downgrade(&self.0);
        self.0
            .borrow()
            .record_timer
            .start(slint::TimerMode::Repeated, READ_EVERY, move || {
                if let Some(state) = weak.upgrade() {
                    UpdatesScreen(state).take_recorded();
                }
            });
    }

    /// Says what writing the line came to, once it has; a writer gone
    /// without a word did not write it.
    fn take_recorded(&self) {
        let recorded = {
            let state = self.0.borrow();
            let Some(answer) = &state.recording else {
                state.record_timer.stop();
                return;
            };
            match answer.try_recv() {
                Ok(recorded) => recorded,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    tracing::error!("the history's writer ended without its answer");
                    false
                }
            }
        };
        self.recorded(recorded);
    }

    fn recorded(&self, recorded: bool) {
        {
            let mut state = self.0.borrow_mut();
            state.recording = None;
            state.record_timer.stop();
        }
        if recorded {
            tracing::info!("installation recorded");
            self.0.borrow().history.line_written();
        } else {
            tracing::warn!("installation not recorded: said");
        }

        self.with_window(|window| {
            window
                .global::<ui::Updates>()
                .set_result_unrecorded(!recorded);
        });
    }
}

fn trace_entry(entry: &UpdateEntry) {
    tracing::info!(
        source = ?entry.source,
        asked = entry.packages.len(),
        went = entry.packages.iter().filter(|package| package.done).count(),
        done = entry.done,
        reason = entry.reason.as_deref(),
        restart = entry.restart_required,
        added = entry.added_packages.len(),
        removed = entry.removed_packages.len(),
        "installation to record"
    );
}

/// Whether trying again has a purpose: something of `target` still waits in
/// the last reading, not held back by apt, and its failure is not one that
/// only the user can mend (dpkg cut short, an unsigned package).
pub(super) fn retriable(
    target: &Target,
    told: &Outcome,
    system: &[SystemUpdate],
    snaps: Option<&[SnapUpdate]>,
) -> bool {
    if matches!(told.why, Some(Why::Interrupted | Why::Unsigned))
        || told.end == ui::InstallEnd::Stopped
    {
        return false;
    }
    match target {
        // Once done, only what was asked and still waits is worth trying again.
        Target::System(_) => system.iter().any(|update| {
            update.kind != Kind::Blocked
                && told
                    .counts
                    .as_ref()
                    .is_none_or(|counts| counts.left.contains(&update.name))
        }),
        Target::Snaps(asked) => {
            snaps.is_some_and(|read| asked.iter().any(|tried| waits(tried, read)))
        }
    }
}

pub(crate) const fn why_shown(why: Why) -> ui::InstallWhy {
    match why {
        Why::Busy => ui::InstallWhy::Busy,
        Why::Interrupted => ui::InstallWhy::Interrupted,
        Why::Offline => ui::InstallWhy::Offline,
        Why::NoSpace => ui::InstallWhy::NoSpace,
        Why::Refused => ui::InstallWhy::Refused,
        Why::Changed => ui::InstallWhy::Changed,
        Why::AppsOpen => ui::InstallWhy::AppsOpen,
        Why::Unsigned => ui::InstallWhy::Unsigned,
        Why::Unanswered => ui::InstallWhy::Unanswered,
        Why::Broken => ui::InstallWhy::Broken,
    }
}
