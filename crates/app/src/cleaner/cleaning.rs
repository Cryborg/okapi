//! Cleaning what the user checked in the results: a confirmation, the
//! cleaning on its own thread, which writes the history line itself before
//! it reports, and the receipt.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, SystemTime};

use okapi_engine::{
    BrowserLock, Cancel, CleanPass, CleanReceipt, CleanResult, ItemId, KeepReason, Progress,
    ScanItem, ScanOptions, ScanReport, Stop,
};
use okapi_helper::{Operation, OutcomeAnswer, Reply, ReplyError};
use okapi_rules::{RuleSet, TemplateVariables};
use okapi_store::{
    AdminReason, AdminRecord, History, HistoryEntry, HistoryOutcome, Opened, OperationEnd, seconds,
};
use slint::ComponentHandle as _;

use super::docker::{self, Pruning, operation_shown};
use super::{
    CleanerEvent, CleanerScreen, Inputs, Problem, Running, Task, options, problem, rights,
    settings_problem, stop_shown,
};
use crate::elevation::{ElevationFailure, ElevationStep};
use crate::receipt::{Ending, Kept, LineKind, OutcomeFacts, Receipt, ReceiptLine};
use crate::results::Preselection;
use crate::shown::{show, shown, size};
use crate::ui;

/// What a cleaning takes: identifiers of the report kept, and only them
/// (invariant 1), with the rules, variables and options built as it starts;
/// and the request of root's part, which names the rules' targets of the
/// groups that need the administrator, never a path.
#[derive(Debug)]
pub struct CleanJob {
    pub report: Arc<ScanReport>,
    pub ids: Vec<ItemId>,
    pub rules: Arc<RuleSet>,
    pub variables: TemplateVariables,
    pub options: ScanOptions,
    pub admin: Option<Vec<u8>>,
}

/// What root's part of a cleaning gave.
pub type AdminDone = Result<Reply, ElevationFailure>;

/// What became of the history line of a cleaning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryWrite {
    Recorded,
    Failed,
    /// No history could be opened (without a deletion log asked for).
    Unavailable,
}

/// A cleaning's receipt, root's part, Docker's prune, and its history line.
#[derive(Debug)]
pub struct Cleaned {
    receipt: CleanReceipt,
    admin: Option<AdminDone>,
    docker: Option<Pruning>,
    history: HistoryWrite,
}

/// The cleaning under way, as its progress tells it.
#[derive(Debug, Default)]
struct CleanView {
    /// Root's part under way: its question, then its work.
    rights: Option<ElevationStep>,
    /// Root's part over: whether it was done to its end.
    admin_done: Option<bool>,
    /// The cleaning asks Docker to prune, once the user's part is over.
    had_docker: bool,
    /// Docker was asked to prune.
    docker_asked: bool,
    /// How far each pass of the user's part went: entries done, of all.
    check: Option<(usize, usize)>,
    remove: Option<(usize, usize)>,
    freed: u64,
    /// The user cancelled: the passes stay where they were then, the
    /// entries left after it never counted as gone through.
    cancel_asked: bool,
}

impl CleanView {
    /// The view of a cleaning yet to start, which asks Docker to prune
    /// when `had_docker`.
    fn new(had_docker: bool) -> Self {
        Self {
            had_docker,
            ..Self::default()
        }
    }

    /// Every entry went through the check.
    fn check_over(&self) -> bool {
        self.remove.is_some() || matches!(self.check, Some((done, total)) if done == total)
    }

    /// The steps as they stand: root's part if the cleaning has one, the
    /// two passes over the user's `entries` if any, Docker's prune if asked
    /// for, then the history line.
    fn steps(&self, had_admin: bool, entries: usize) -> Vec<ui::CleanStep> {
        let pass = |kind, reached: Option<(usize, usize)>, over: bool| {
            let (done, total) = reached.unwrap_or((0, entries));
            let state = match reached {
                None => ui::RowState::Waiting,
                Some(_) if over || done == total => ui::RowState::Done,
                Some(_) => ui::RowState::Running,
            };
            clean_step(kind, state, done, total)
        };
        let mut steps = Vec::new();
        if had_admin {
            let state = match self.admin_done {
                None => ui::RowState::Running,
                Some(true) => ui::RowState::Done,
                Some(false) => ui::RowState::NotDone,
            };
            steps.push(clean_step(ui::CleanStepKind::Admin, state, 0, 0));
        }
        if entries > 0 {
            steps.push(pass(
                ui::CleanStepKind::Check,
                self.check,
                self.check_over(),
            ));
            steps.push(pass(ui::CleanStepKind::Remove, self.remove, false));
        }
        if self.had_docker {
            let state = if self.docker_asked {
                ui::RowState::Running
            } else {
                ui::RowState::Waiting
            };
            steps.push(clean_step(ui::CleanStepKind::Docker, state, 0, 0));
        }
        steps.push(clean_step(
            ui::CleanStepKind::History,
            ui::RowState::Waiting,
            0,
            0,
        ));
        steps
    }

    /// The steps once the cleaning is over (`ended`, none when its thread
    /// died): each done to its end, or not done.
    fn ended_steps(
        &self,
        had_admin: bool,
        entries: usize,
        ended: Option<Ended>,
    ) -> Vec<ui::CleanStep> {
        let mut steps = self.steps(had_admin, entries);
        let Some(ended) = ended else {
            // What it had not finished is not done.
            for step in &mut steps {
                if step.state != ui::RowState::Done {
                    step.state = ui::RowState::NotDone;
                }
            }
            return steps;
        };
        let Ended {
            admin_done,
            user,
            docker_done,
            recorded,
        } = ended;
        for step in &mut steps {
            let done = match step.kind {
                ui::CleanStepKind::Admin => admin_done,
                ui::CleanStepKind::Check => match user {
                    UserEnd::Whole => true,
                    UserEnd::Cancelled => self.cancel_asked && self.check_over(),
                    UserEnd::Stopped => false,
                },
                ui::CleanStepKind::Remove => user == UserEnd::Whole,
                ui::CleanStepKind::Docker => docker_done,
                ui::CleanStepKind::History => recorded,
            };
            if done {
                // Done to its end, whatever the view held when cancelled
                // too late.
                step.done = step.total;
            }
            step.state = if done {
                ui::RowState::Done
            } else {
                ui::RowState::NotDone
            };
        }
        steps
    }
}

/// What a cleaning that ended says of its steps.
#[derive(Debug, Clone, Copy)]
struct Ended {
    /// Root's part was done to its end.
    admin_done: bool,
    user: UserEnd,
    /// Docker's prune ran to its end.
    docker_done: bool,
    /// The history line is written.
    recorded: bool,
}

/// How the user's part of a cleaning ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UserEnd {
    /// Every entry went through both passes.
    Whole,
    /// Entries were left by a cancellation.
    Cancelled,
    /// It stopped before it touched anything.
    Stopped,
}

impl Ended {
    fn of(cleaned: &Cleaned) -> Self {
        let receipt = &cleaned.receipt;
        let user = if !receipt.stops().is_empty() {
            UserEnd::Stopped
        } else if receipt
            .outcomes()
            .iter()
            .any(|outcome| outcome.result() == CleanResult::Kept(KeepReason::Cancelled))
        {
            UserEnd::Cancelled
        } else {
            UserEnd::Whole
        };
        Self {
            admin_done: cleaned.admin.as_ref().is_some_and(admin_done),
            user,
            docker_done: cleaned.docker.as_ref().is_some_and(Pruning::is_done),
            recorded: cleaned.history == HistoryWrite::Recorded,
        }
    }
}

fn clean_step(
    kind: ui::CleanStepKind,
    state: ui::RowState,
    done: usize,
    total: usize,
) -> ui::CleanStep {
    ui::CleanStep {
        kind,
        state,
        done: shown(done),
        total: shown(total),
    }
}

/// A cleaning under way. The screen never gives it up: a removal cut short
/// would leave no history line (only the window closing with the user
/// insisting, or the event loop ending, leaves it).
pub(super) struct Cleaning {
    pub(super) running: Running<Result<Cleaned, Problem>>,
    steps: Receiver<ElevationStep>,
    /// Root's part over: whether it was done to its end.
    admin_ended: Receiver<bool>,
    /// Docker was asked to prune.
    docker_asked: Receiver<()>,
    view: CleanView,
    report: Arc<ScanReport>,
    /// It had a part of root's.
    had_admin: bool,
    /// The entries of the user's part.
    entries: usize,
    /// The user asked for every entry in the history.
    deletion_log: bool,
    /// The window asked to close: it hides once the receipt is in.
    close_when_done: bool,
    /// The exclusions of the settings it started with, which its thread
    /// resolves.
    exclusions: Vec<PathBuf>,
}

impl Cleaning {
    /// Takes in what the cleaning's thread said since the last look.
    fn take_progress(&mut self) {
        let view = &mut self.view;
        if let Some(step) = self.steps.try_iter().last()
            && view.admin_done.is_none()
        {
            view.rights = Some(step);
        }
        if self.docker_asked.try_iter().last().is_some() {
            view.docker_asked = true;
        }
        if let Some(done) = self.admin_ended.try_iter().last() {
            view.admin_done = Some(done);
            view.rights = None;
        }
        for progress in self.running.progress.try_iter() {
            if let Progress::Cleaning {
                pass,
                done,
                total,
                removed_bytes,
            } = progress
            {
                // The user's part: root's is over.
                view.rights = None;
                if view.cancel_asked || self.running.cancel.is_cancelled() {
                    // Cancelled, by the user or by a "no" to the question:
                    // the entries left run through as cancelled.
                    continue;
                }
                match pass {
                    CleanPass::Check => view.check = Some((done, total)),
                    CleanPass::Remove => {
                        view.remove = Some((done, total));
                        view.freed = removed_bytes;
                    }
                }
            }
        }
    }

    /// Cancels the cleaning, its passes held where they stand now. Whether
    /// it was the first time.
    fn cancel(&mut self) -> bool {
        let first = !self.running.cancel.is_cancelled();
        if first {
            self.take_progress();
            self.view.cancel_asked = true;
            tracing::info!(check = ?self.view.check, remove = ?self.view.remove, admin_done = ?self.view.admin_done, "where the cleaning stood when cancelled");
        }
        self.running.cancel.cancel();
        first
    }
}

/// The confirmation open: what it shows, of which report. The user's part
/// (`groups`, `entries`) and root's (its targets and entries) apart:
/// root's entries are never identifiers of this report to remove.
pub(super) struct Confirming {
    report: Arc<ScanReport>,
    groups: BTreeSet<usize>,
    entries: usize,
    admin_targets: BTreeSet<String>,
    admin_entries: usize,
    /// Docker's socket, when its prune is confirmed.
    docker: Option<PathBuf>,
}

impl Confirming {
    pub(super) fn report(&self) -> &ScanReport {
        &self.report
    }

    /// The identifiers of the entries confirmed.
    pub(super) fn ids(&self) -> Vec<ItemId> {
        let groups = self.report.groups();
        self.groups
            .iter()
            .filter_map(|index| {
                let group = groups.get(*index);
                if group.is_none() {
                    // A line of the results that is no group of the report
                    // (a daemon's operation) never reaches the engine
                    // (invariant 1).
                    tracing::error!(index, "a group confirmed outside the report: left out");
                }
                group
            })
            .flat_map(|group| group.items().iter().map(ScanItem::id))
            .collect()
    }

    /// Whether a group confirmed still waits for `lock`.
    pub(super) fn carries(&self, lock: &BrowserLock) -> bool {
        let groups = self.report.groups();
        self.groups.iter().any(|index| {
            groups
                .get(*index)
                .is_some_and(|group| group.locks().contains(lock))
        })
    }

    /// Leaves out of this cleaning the groups that empty a cache of the
    /// browser of `lock`: what is confirmed is then what is left. The entries
    /// left, root's part included, Docker's prune counted as one (a browser's
    /// cache is never one of theirs).
    pub(super) fn leave_out(&mut self, lock: &BrowserLock) -> usize {
        let groups = self.report.groups();
        self.groups.retain(|index| {
            groups
                .get(*index)
                .is_some_and(|group| !group.locks().contains(lock))
        });
        self.entries = self
            .groups
            .iter()
            .filter_map(|index| groups.get(*index))
            .map(|group| group.items().len())
            .sum();
        self.entries + self.admin_entries + usize::from(self.docker.is_some())
    }
}

/// What a cleaning's job takes but its options, built from the settings
/// `inputs` on its thread: resolving the exclusions may wait on a mount that
/// stopped answering.
struct PendingJob {
    report: Arc<ScanReport>,
    ids: Vec<ItemId>,
    rules: Arc<RuleSet>,
    admin: Option<RootPart>,
    inputs: Inputs,
}

/// Root's part of a cleaning, as confirmed: its request is built on the
/// cleaning's thread, which reads which exclusions may touch its targets.
struct RootPart {
    /// The age and exclusions root's scan unlocked the groups with.
    granted: rights::Granted,
    /// Every target of the results held (those only root may read
    /// included), as root's scan was asked for them.
    targets: BTreeSet<String>,
    /// The targets of the groups confirmed.
    confirmed: BTreeSet<String>,
}

impl RootPart {
    /// Its request line, if the settings `inputs` read now still give the
    /// age and exclusions its scan unlocked with (and every exclusion can
    /// still be located): root never removes what the settings came to
    /// protect since.
    fn line(&self, inputs: &Inputs) -> Result<Vec<u8>, Problem> {
        let granted = &self.granted;
        let now = rights::Granted::of(inputs, &self.targets)?;
        if &now != granted {
            tracing::warn!(
                ?granted,
                ?now,
                "settings changed since the rights were obtained: nothing removed"
            );
            return Err(Problem::RightsChanged);
        }
        let line = granted
            .line(Operation::Clean, &self.confirmed)
            .ok_or(Problem::Start)?;
        tracing::info!(targets = ?self.confirmed, ?granted, "root's part of the cleaning");
        Ok(line)
    }
}

impl PendingJob {
    /// The job, its options and root's request built now: on the cleaning's
    /// thread, before anything is asked of root or removed. An exclusion
    /// refused is said before settings changed since the rights.
    fn build(self) -> Result<CleanJob, Problem> {
        let options = options(&self.inputs, SystemTime::now(), BTreeSet::new())?;
        tracing::info!(?options, "cleaning options built");
        let admin = self.admin.map(|part| part.line(&self.inputs)).transpose()?;
        Ok(CleanJob {
            report: self.report,
            ids: self.ids,
            rules: self.rules,
            variables: self.inputs.variables,
            options,
            admin,
        })
    }
}

/// A cleaning ready to start: its job, the history it writes to, and whether
/// the user asked for a deletion log.
struct Prepared {
    job: PendingJob,
    history: Option<History>,
    /// Read from the settings before they go into `job`, whose `build`
    /// consumes them: the thread still needs it for the history.
    deletion_log: bool,
    /// Docker's socket, when its prune is confirmed.
    docker: Option<PathBuf>,
}

/// Asks Docker on `socket` to prune its build cache, never under
/// `min_age`, once the user's part of the cleaning is over: never once it
/// is cancelled; `asked` told when Docker is.
fn prune_last(
    socket: &Path,
    prune: &docker::Prune,
    min_age: Duration,
    cancel: &Cancel,
    asked: &mpsc::Sender<()>,
) -> Pruning {
    if cancel.is_cancelled() {
        tracing::info!("cleaning cancelled before Docker's prune: not asked");
        return Pruning::NotAsked;
    }
    // The history line, and the deletion log asked for, wait for Docker's
    // answer: said, in case the process dies meanwhile.
    tracing::info!(
        ?socket,
        ?min_age,
        "Docker asked to prune: the history line waits for it"
    );
    if asked.send(()).is_err() {
        tracing::debug!("Docker's prune not shown: the screen is gone");
    }
    match prune(socket, min_age, &|| cancel.is_cancelled()) {
        Ok(pruned) => Pruning::Pruned(pruned),
        Err(error) => Pruning::Failed(error),
    }
}

/// What root's part gave the cleaning: what became of each of its entries,
/// and why it was not done to its end, if it was not (none when it
/// was). A cancellation leaves entries: never done to its end, what
/// it removed before is in its outcomes. A run whose end is unknown may have
/// removed entries: said so. Root is only asked for groups its scan offered
/// without a word: one it says something about now (withheld, or walked
/// only in part) changed since, and was not cleaned whole.
fn admin_part(admin: &AdminDone) -> (&[OutcomeAnswer], Option<AdminReason>) {
    match admin {
        Ok(Reply::Answer(answer)) => {
            let outcomes = answer.outcomes().unwrap_or_default();
            let stops = answer.stops();
            let reason = if stops.iter().any(|stop| stop != Stop::Cancelled.key()) {
                Some(AdminReason::Stopped)
            } else if !stops.is_empty() {
                Some(AdminReason::Cancelled)
            } else if answer
                .issues()
                .iter()
                .any(|issue| !issue.targets().is_empty())
            {
                // A stop is an issue of no target, said by the stops.
                Some(AdminReason::Changed)
            } else {
                None
            };
            (outcomes, reason)
        }
        Ok(Reply::Refused(refusal)) => (&[], Some(rights::refusal_reason(refusal))),
        Err(failure) if rights::ran_to_an_unknown_end(failure) => (&[], Some(AdminReason::Unknown)),
        Err(failure) => (&[], Some(rights::reason_of(failure))),
    }
}

/// Whether root's part was done to its end: the one rule of the history
/// line, the steps and the receipt.
fn admin_done(admin: &AdminDone) -> bool {
    admin_part(admin).1.is_none()
}

/// What a cleaning gave, its line added to `history` first
/// ([`write_history`]).
fn recorded(
    history: Option<History>,
    receipt: CleanReceipt,
    admin: Option<AdminDone>,
    docker: Option<Pruning>,
    deletion_log: bool,
) -> Cleaned {
    let history = write_history(
        history,
        &receipt,
        admin.as_ref(),
        docker.as_ref(),
        deletion_log,
    );
    Cleaned {
        receipt,
        admin,
        docker,
        history,
    }
}

/// Adds the line of the cleaning to `history`, from the cleaning's thread:
/// the line is written before the screen stops waiting for it, unless the
/// user insists on closing. One line for both parts: root's entries first.
fn write_history(
    history: Option<History>,
    receipt: &CleanReceipt,
    admin: Option<&AdminDone>,
    docker: Option<&Pruning>,
    deletion_log: bool,
) -> HistoryWrite {
    // Said even when no history is kept.
    let admin = admin.map(|admin| {
        let (outcomes, reason) = admin_part(admin);
        if let Some(reason) = reason {
            tracing::warn!(
                ?reason,
                outcomes = outcomes.len(),
                "root's part of the cleaning not done to its end"
            );
        }
        (outcomes, reason)
    });
    let Some(mut history) = history else {
        return HistoryWrite::Unavailable;
    };
    let (admin_outcomes, admin_record) = admin.map_or((&[][..], None), |(outcomes, reason)| {
        let record = AdminRecord {
            done: reason.is_none(),
            reason,
        };
        (outcomes, Some(record))
    });
    let outcomes = admin_outcomes
        .iter()
        .map(|answered| {
            let outcome = answered.outcome();
            (outcome.clean_result_or_refused(), outcome.clone())
        })
        .chain(
            receipt
                .outcomes()
                .iter()
                .map(|outcome| (outcome.result(), HistoryOutcome::of(outcome))),
        )
        .collect();
    let stops = receipt
        .stops()
        .iter()
        .map(|stop| stop.key().to_owned())
        .collect();
    let entry = HistoryEntry::of_outcomes(
        stops,
        outcomes,
        admin_record,
        SystemTime::now(),
        deletion_log,
    )
    .with_operations(docker.map(Pruning::record).into_iter().collect());
    match history.record(&entry) {
        Ok(()) => HistoryWrite::Recorded,
        Err(error) => {
            tracing::error!(%error, deletion_log, "history not recorded");
            HistoryWrite::Failed
        }
    }
}

impl CleanerScreen {
    /// Opens the confirmation of the groups checked: what it shows is what a
    /// confirmed cleaning takes, of this very report.
    pub(super) fn clean(&self) {
        if self.is_settling("cleaning") || self.results_frozen("cleaning") {
            return;
        }
        let opened = {
            let mut state = self.0.borrow_mut();
            if state.task.is_some() {
                tracing::warn!("cleaning asked for while a task runs");
                return;
            }
            let Some(held) = &state.held else {
                tracing::warn!("cleaning asked for without results");
                return;
            };
            let results = &held.results;
            let groups = results.user_checked();
            let (admin, admin_targets) = results.admin_checked();
            let (entries, bytes) = results.selected();
            let docker = results.docker_checked();
            if entries == 0 && docker.is_none() {
                tracing::warn!("cleaning asked for without an entry");
                return;
            }
            tracing::info!(groups = groups.len(), admin = ?admin_targets, entries, bytes, ?docker, "cleaning to confirm");
            let confirming = Confirming {
                report: Arc::clone(&held.report),
                entries: results.entries_of(&groups),
                groups,
                admin_entries: results.entries_of(&admin),
                admin_targets,
                docker,
            };
            let opened = (
                entries,
                bytes,
                !admin.is_empty(),
                confirming.docker.is_some(),
                results.checks_any(Preselection::CacheReset),
                results.checks_any(Preselection::GoneForGood),
            );
            state.confirming = Some(confirming);
            opened
        };
        let (entries, bytes, admin, docker, cache_reset, trash) = opened;
        self.settle();
        self.with_window(|window, _| {
            let cleaner = window.global::<ui::Cleaner>();
            cleaner.set_understood(false);
            cleaner.set_confirm_entries(shown(entries));
            cleaner.set_confirm_size(size(bytes));
            cleaner.set_confirm_admin(admin);
            cleaner.set_confirm_docker(docker);
            cleaner.set_confirm_cache_reset(cache_reset);
            cleaner.set_confirm_trash(trash);
            cleaner.set_confirming(true);
        });
    }

    /// Closes the confirmation; the second click of a double click on its
    /// buttons never reaches the results below.
    fn close_confirmation(&self) {
        self.settle();
        self.with_window(|window, _| window.global::<ui::Cleaner>().set_confirming(false));
    }

    pub(super) fn cancel_confirmation(&self) {
        if self.is_settling("cancellation of the confirmation") {
            return;
        }
        if self.0.borrow_mut().confirming.take().is_some() {
            tracing::info!("cleaning not confirmed");
        }
        self.close_confirmation();
    }

    /// Whether a confirmation, or the question about an open browser, is
    /// open: the results are then frozen.
    pub(super) fn is_confirming(&self) -> bool {
        self.0.borrow().confirming.is_some() || self.is_asking()
    }

    /// The cleaning of `confirmed`, from the settings read now (its options
    /// are built from them on its thread), its history opened before
    /// anything is removed.
    fn prepare_cleaning(&self, confirmed: &Confirming) -> Result<Prepared, Problem> {
        let state = self.0.borrow();
        let rules = state.rules.as_ref().ok_or(Problem::Rules)?;
        let inputs = (state.seams.read)()?;
        // Only what needs no I/O is checked here: an exclusion is met, and
        // said, on the task's thread.
        if let Some(problem) = settings_problem(&inputs, SystemTime::now()) {
            return Err(problem);
        }
        let history = match History::open_for_cleaning(
            inputs.state_directory.as_deref(),
            inputs.deletion_log,
        ) {
            Ok(Opened::Open(history)) => Some(history),
            Ok(Opened::Unavailable(_)) => None,
            Err(_) => return Err(Problem::History),
        };
        let ids = confirmed.ids();
        if ids.len() != confirmed.entries {
            tracing::error!(
                ids = ids.len(),
                confirmed = confirmed.entries,
                "the cleaning would not take what was confirmed: nothing removed"
            );
            return Err(Problem::Start);
        }
        // Root's part, with the age and exclusions its scan unlocked with,
        // checked on the cleaning's thread against the settings read now.
        let admin = if confirmed.admin_targets.is_empty() {
            None
        } else {
            let Some((held, granted)) = state
                .held
                .as_ref()
                .and_then(|held| Some((held, held.granted.clone()?)))
            else {
                tracing::error!(
                    "groups that need the administrator confirmed without the rights: nothing removed"
                );
                return Err(Problem::Start);
            };
            Some(RootPart {
                granted,
                targets: held.results.helper_targets(),
                confirmed: confirmed.admin_targets.clone(),
            })
        };
        let deletion_log = inputs.deletion_log;
        Ok(Prepared {
            job: PendingJob {
                report: Arc::clone(&confirmed.report),
                ids,
                rules: Arc::clone(rules),
                admin,
                inputs,
            },
            history,
            deletion_log,
            docker: confirmed.docker.clone(),
        })
    }

    /// Starts the cleaning confirmed, of the report the confirmation showed.
    pub(super) fn confirm_delete(&self) {
        if self.is_settling("deletion") {
            return;
        }
        let understood = self
            .0
            .borrow()
            .window
            .upgrade()
            .is_some_and(|window| window.global::<ui::Cleaner>().get_understood());
        if !understood {
            tracing::warn!("deletion asked for before it is said understood");
            return;
        }
        let Some(confirmed) = self.0.borrow_mut().confirming.take() else {
            return;
        };
        self.close_confirmation();
        self.ask_about_browsers(confirmed);
    }

    /// Starts the cleaning `confirmed`, if its report is still the one held
    /// and nothing runs.
    pub(super) fn launch(&self, confirmed: &Confirming) {
        let fit = {
            let state = self.0.borrow();
            state.task.is_none()
                && state
                    .held
                    .as_ref()
                    .is_some_and(|held| Arc::ptr_eq(&held.report, &confirmed.report))
        };
        if !fit {
            tracing::error!(
                "confirmation of another report, or while a task runs: nothing removed"
            );
            return;
        }
        let started = self
            .prepare_cleaning(confirmed)
            .and_then(|prepared| self.start_cleaning(prepared));
        if let Err(found) = started {
            tracing::warn!(problem = ?found, "cleaning cannot start: nothing removed");
            self.with_window(|window, _| {
                window
                    .global::<ui::Cleaner>()
                    .set_problem(problem(Some(found)));
            });
        }
    }

    /// Runs the cleaning `prepared` on its thread, which writes the history
    /// line before it reports.
    fn start_cleaning(&self, prepared: Prepared) -> Result<(), Problem> {
        let Prepared {
            job,
            history,
            deletion_log,
            docker,
        } = prepared;
        tracing::info!(
            ids = job.ids.len(),
            admin = job.admin.is_some(),
            history = history.is_some(),
            deletion_log,
            ?docker,
            "cleaning started"
        );
        let report = Arc::clone(&job.report);
        let had_admin = job.admin.is_some();
        let clean = Arc::clone(&self.0.borrow().seams.clean);
        let elevate = Arc::clone(&self.0.borrow().seams.elevate);
        let prune = Arc::clone(&self.0.borrow().seams.docker.prune);
        let had_docker = docker.is_some();
        let entries = job.ids.len();
        let exclusions = job.inputs.exclusions.clone();
        let (step_sender, steps) = mpsc::channel();
        let (admin_sender, admin_ended) = mpsc::channel();
        let (docker_sender, docker_asked) = mpsc::channel();
        let running = Running::start(
            "okapi-cleaning",
            tracing::info_span!("cleaning"),
            move |cancel, progress| {
                // Its options first: refused, nothing is asked of root nor
                // removed, and no history line is written.
                let job = job.build()?;
                // Root's part first: the system's question, if it comes,
                // comes before anything is removed; never asked once
                // cancelled.
                let admin = job.admin.clone().map(|line| {
                    if cancel.is_cancelled() {
                        tracing::info!("cleaning cancelled before root's part: not asked");
                        return Err(ElevationFailure::Cancelled);
                    }
                    elevate(Operation::Clean, line, &cancel, &step_sender)
                });
                if let Some(admin) = &admin {
                    let done = admin_done(admin);
                    if admin_sender.send(done).is_err() {
                        tracing::debug!("end of root's part not shown: the screen is gone");
                    }
                }
                if matches!(
                    admin,
                    Some(Err(ElevationFailure::Reply(ReplyError::Dismissed)))
                ) {
                    // A "no" to the question: nothing of the user's either.
                    tracing::info!("authentication dismissed: the whole cleaning is cancelled");
                    cancel.cancel();
                }
                let receipt = clean(&job, cancel.clone(), progress);
                // Docker's prune last: what the user's part removes is
                // known before the daemon, which may take minutes, works.
                let docker = docker.map(|socket| {
                    let min_age = job.options.min_age();
                    prune_last(&socket, &prune, min_age, &cancel, &docker_sender)
                });
                Ok(recorded(history, receipt, admin, docker, deletion_log))
            },
        )
        .map_err(|error| {
            tracing::error!(%error, "cleaning thread not started: nothing removed");
            Problem::Start
        })?;
        self.forget_refused_exclusions();
        self.with_window(|window, _| window.global::<ui::Cleaner>().set_problem(problem(None)));
        self.0.borrow_mut().task = Some(Task::Cleaning(Cleaning {
            running,
            steps,
            admin_ended,
            docker_asked,
            view: CleanView::new(had_docker),
            report,
            deletion_log,
            close_when_done: false,
            had_admin,
            entries,
            exclusions,
        }));
        self.settle();
        self.with_window(|window, state| {
            show(
                &state.step_model,
                CleanView::new(had_docker).steps(had_admin, entries),
            );
            let cleaner = window.global::<ui::Cleaner>();
            cleaner.set_clean_cancel_asked(false);
            cleaner.set_freed(size(0));
            cleaner.set_freed_unknown(false);
            cleaner.set_pruning(false);
            cleaner.set_step(ui::CleanerStep::Cleaning);
        });
        self.watch_task();
        Ok(())
    }

    /// Takes in the progress of the cleaning, then looks for its receipt.
    pub(super) fn watch_cleaning(&self) {
        let (result, steps, freed, rights, pruning) = {
            let mut state = self.0.borrow_mut();
            let Some(Task::Cleaning(cleaning)) = state.task.as_mut() else {
                return;
            };
            cleaning.take_progress();
            let view = &cleaning.view;
            (
                cleaning.running.result.try_recv(),
                view.steps(cleaning.had_admin, cleaning.entries),
                view.freed,
                view.rights,
                view.docker_asked,
            )
        };
        self.with_window(|window, state| {
            show(&state.step_model, steps);
            let cleaner = window.global::<ui::Cleaner>();
            cleaner.set_clean_rights(match rights {
                None => ui::RightsStep::Idle,
                Some(ElevationStep::Launched) => ui::RightsStep::Authenticating,
                Some(ElevationStep::Authenticated) => ui::RightsStep::Scanning,
            });
            cleaner.set_freed(size(freed));
            cleaner.set_pruning(pruning);
        });
        match result {
            Ok(Ok(cleaned)) => self.end_cleaning(Some(&cleaned)),
            Ok(Err(found)) => self.cleaning_refused(found),
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                let (had_admin, docker_asked) = match &self.0.borrow().task {
                    Some(Task::Cleaning(cleaning)) => {
                        (cleaning.had_admin, cleaning.view.docker_asked)
                    }
                    _ => (false, false),
                };
                tracing::error!(
                    had_admin,
                    docker_asked,
                    "cleaning thread ended without a receipt: its history line is not written, and root's part or Docker, if any, may have removed entries"
                );
                self.end_cleaning(None);
            }
        }
    }

    /// The cleaning refused on its thread for `found`, before root was asked
    /// or anything removed: back to the results, still held, the refusal
    /// said. A closing asked meanwhile goes on: nothing was done.
    fn cleaning_refused(&self, found: Problem) {
        if !matches!(self.0.borrow().task, Some(Task::Cleaning(_))) {
            tracing::error!("a cleaning refused that was not under way");
            return;
        }
        let Some(Task::Cleaning(cleaning)) = self.0.borrow_mut().task.take() else {
            return;
        };
        self.0.borrow().timer.stop();
        let close_when_done = cleaning.close_when_done;
        // Its cause is traced where it was met, on the thread.
        tracing::info!(problem = ?found, close_when_done, "cleaning refused on its thread: nothing removed");
        let rights_changed = found == Problem::RightsChanged;
        if rights_changed {
            // The groups root unlocked were measured with other settings:
            // they must be unlocked again before they can be checked.
            let mut state = self.0.borrow_mut();
            if let Some(held) = state
                .held
                .as_mut()
                .filter(|held| Arc::ptr_eq(&held.report, &cleaning.report))
            {
                held.results.relock();
                held.granted = None;
            } else {
                tracing::error!("rights changed for a report no longer held: nothing locked again");
            }
        }
        self.settle();
        self.set_step(ui::CleanerStep::Results);
        self.show_results();
        if rights_changed {
            // Said whatever was said before: root was locked again.
            self.with_window(|window, _| {
                let cleaner = window.global::<ui::Cleaner>();
                let shown = cleaner.get_problem();
                if shown != ui::SetupProblem::None {
                    tracing::warn!(replaced = ?shown, "rights changed said over another problem");
                }
                cleaner.set_problem(problem(Some(found)));
            });
        } else {
            self.say_refusal(found, cleaning.exclusions);
        }
        if close_when_done {
            self.close_as_asked();
        }
    }

    /// Shows the receipt of the cleaning, or that it was interrupted; the
    /// report it took its identifiers from goes.
    fn end_cleaning(&self, done: Option<&Cleaned>) {
        if !matches!(self.0.borrow().task, Some(Task::Cleaning(_))) {
            tracing::error!("a cleaning ended that was not under way");
            return;
        }
        let Some(Task::Cleaning(mut cleaning)) = self.0.borrow_mut().task.take() else {
            return;
        };
        {
            let mut state = self.0.borrow_mut();
            state.timer.stop();
            state.held = None;
        }
        self.settle();
        cleaning.take_progress();
        let steps =
            cleaning
                .view
                .ended_steps(cleaning.had_admin, cleaning.entries, done.map(Ended::of));
        tracing::info!(steps = ?steps.iter().map(|step| (step.kind, step.state)).collect::<Vec<_>>(), "steps of the cleaning");
        let receipt = done.map(|done| {
            (
                done,
                receipt_of(
                    &done.receipt,
                    &cleaning.report,
                    done.admin.as_ref(),
                    done.docker.as_ref(),
                ),
            )
        });
        if let Some((done, receipt)) = &receipt {
            tracing::info!(
                ending = ?receipt.ending,
                freed = ?receipt.freed,
                removed = receipt.removed,
                partial = receipt.partial,
                gone = receipt.gone,
                kept = receipt.kept,
                history = ?done.history,
                docker = ?done.docker.as_ref().map(|docker| docker.record().end),
                "cleaning ended"
            );
        }
        let recorded = receipt
            .as_ref()
            .is_some_and(|(done, _)| done.history == HistoryWrite::Recorded);
        let log_lost = cleaning.deletion_log && !recorded;
        if log_lost {
            tracing::error!("the deletion log asked for is not written");
        }
        let mut close = false;
        self.with_window(|window, state| {
            show(&state.step_model, steps);
            let shown_to = window.global::<ui::Cleaner>();
            shown_to.set_receipt_docker(docker_shown(
                receipt.as_ref().map(|(done, _)| *done),
                cleaning.view.docker_asked,
            ));
            if let Some((done, receipt)) = &receipt {
                show(
                    &state.stop_model,
                    done.receipt.stops().iter().filter_map(stop_shown).collect(),
                );
                show_receipt(&shown_to, &state.receipt_model, receipt);
                shown_to.set_receipt_rights(rights::problem_shown(
                    done.admin.as_ref().and_then(|admin| admin_part(admin).1),
                ));
                shown_to.set_history(match done.history {
                    HistoryWrite::Recorded => ui::HistoryState::Recorded,
                    HistoryWrite::Failed => ui::HistoryState::Failed,
                    HistoryWrite::Unavailable => ui::HistoryState::Unavailable,
                });
            } else {
                show(&state.receipt_model, Vec::new());
                show(&state.stop_model, Vec::new());
                // Its thread died: root's part, if any, may have removed entries.
                shown_to.set_receipt_rights(rights::problem_shown(
                    cleaning.had_admin.then_some(AdminReason::Unknown),
                ));
                shown_to.set_ending(ui::CleanEnding::Interrupted);
                shown_to.set_history(ui::HistoryState::NotWritten);
            }
            shown_to.set_deletion_log_lost(log_lost);
            shown_to.set_step(ui::CleanerStep::Receipt);
            if cleaning.close_when_done && log_lost {
                // What is lost must be read before the window goes.
                tracing::warn!("closing held back: the receipt says the deletion log is lost");
            } else if cleaning.close_when_done {
                close = true;
            }
        });
        if close {
            self.close_as_asked();
        }
        // Even when it freed nothing it knows of: root's part, or a thread
        // that died, may have removed entries.
        self.emit(CleanerEvent::CleaningDone {
            freed: receipt.as_ref().and_then(|(_, receipt)| receipt.freed),
            at: seconds(SystemTime::now()),
        });
    }

    /// The closing the user asked during the cleaning, asked again as the
    /// window's own button asks: every screen may still hold it (an
    /// uninstallation running), never hidden past them.
    fn close_as_asked(&self) {
        let window = self.0.borrow().window.upgrade();
        let Some(window) = window else {
            return;
        };
        match window
            .window()
            .dispatch_event_with_result(slint::platform::WindowEvent::CloseRequested)
        {
            Ok(slint::platform::WindowEventDispatchResult::Accepted) => {
                tracing::info!("receipt in: the window closes as asked");
            }
            Ok(held) => {
                tracing::info!(
                    ?held,
                    "receipt in: the closing asked is held by another screen"
                );
            }
            Err(error) => tracing::error!(%error, "window not closed"),
        }
    }

    /// Cancels the cleaning: what is not yet removed stays; the entry under
    /// way finishes.
    pub(super) fn cancel_cleaning(&self) {
        if self.is_settling("cancellation of the cleaning") {
            return;
        }
        let asked = {
            let mut state = self.0.borrow_mut();
            let Some(Task::Cleaning(cleaning)) = state.task.as_mut() else {
                return;
            };
            cleaning.cancel()
        };
        if asked {
            tracing::info!("cleaning cancelled by the user");
        }
        self.with_window(|window, _| {
            window.global::<ui::Cleaner>().set_clean_cancel_asked(true);
        });
    }

    /// Whether the window may close now: during a cleaning, it cancels,
    /// shows the cleaning and waits for the receipt, so that the history
    /// line is written; asked again, it closes.
    pub fn close_requested(&self) -> slint::CloseRequestResponse {
        // The second click of a double click on the close button is no
        // insistence.
        let settling = self.0.borrow().settling.running();
        if let Some(asking) = &self.0.borrow().asking {
            tracing::info!(
                closing = asking.is_closing(),
                "window closed at the question about a browser: nothing cleaned"
            );
        }
        let insisted = {
            let mut state = self.0.borrow_mut();
            let Some(Task::Cleaning(cleaning)) = state.task.as_mut() else {
                return slint::CloseRequestResponse::HideWindow;
            };
            let insisted = cleaning.close_when_done && !settling;
            cleaning.close_when_done = true;
            cleaning.cancel();
            insisted
        };
        if insisted {
            // Closing waits a little more: `shut_down` says whether the line
            // is written.
            tracing::warn!("closing insisted during a cleaning");
            return slint::CloseRequestResponse::HideWindow;
        }
        tracing::info!("closing asked during a cleaning: cancelled, waiting for its receipt");
        self.settle();
        self.with_window(|window, _| {
            window.set_page(ui::Page::Cleaner);
            window.global::<ui::Cleaner>().set_clean_cancel_asked(true);
        });
        slint::CloseRequestResponse::KeepWindowShown
    }

    /// Leaves the receipt: back to choosing.
    pub(super) fn finish(&self) {
        if self.is_settling("finish") {
            return;
        }
        self.back_to_choosing();
    }
}

/// The receipt of a cleaning: `receipt` of the user's part, cleaned from
/// `report`, root's part and Docker's prune, if any. It ends cancelled when
/// the system's question was dismissed or the prune cancelled, stopped when
/// no part did anything.
fn receipt_of(
    receipt: &CleanReceipt,
    report: &ScanReport,
    admin: Option<&AdminDone>,
    docker: Option<&Pruning>,
) -> Receipt {
    let users = OutcomeFacts::all(receipt, report);
    if users
        .iter()
        .any(|fact| fact.result == CleanResult::Kept(KeepReason::UnknownItem))
    {
        tracing::error!("an identifier of another report reached the cleaning");
    }
    let (admin_outcomes, reason) = admin.map_or((&[][..], None), admin_part);
    let facts: Vec<OutcomeFacts> = admin_outcomes
        .iter()
        .map(OutcomeFacts::of_helper)
        .chain(users)
        .collect();
    // Stopped when nothing could be done: a part stopped or failed, and no
    // part touched anything. Root's part whose end is unknown may have
    // removed entries: never "nothing was touched".
    let unknown = reason == Some(AdminReason::Unknown);
    // What the prune did, as the history line keeps it: one that ended
    // unknown may have removed caches, and leaves what was freed unknown.
    let prune_end = docker.map(|docker| docker.record().end);
    let prune_unknown = prune_end.is_some_and(OperationEnd::leaves_freed_unknown);
    let may_have_pruned = prune_end.is_some_and(OperationEnd::may_have_removed);
    let failed = !receipt.stops().is_empty()
        || reason.is_some()
        || docker.is_some_and(|docker| !docker.is_done());
    let mut shown = Receipt::new(
        failed && !unknown && !may_have_pruned && facts.is_empty(),
        &facts,
    );
    shown.freed = shown
        .freed
        .map(|freed| freed.saturating_add(docker.map_or(0, Pruning::freed)))
        .filter(|_| !prune_unknown);
    // Root's part whose end is unknown: its outcomes unknown, whatever
    // Docker said.
    if unknown && facts.is_empty() {
        shown.ending = Ending::Interrupted;
    } else if !receipt.stops().is_empty() && facts.is_empty() {
        // The user's part stopped before it touched anything, as the
        // history line says, whatever Docker did after.
        shown.ending = Ending::Stopped;
    } else if matches!(
        reason,
        Some(AdminReason::Dismissed | AdminReason::Cancelled)
    ) || matches!(
        docker,
        Some(Pruning::NotAsked | Pruning::Failed(okapi_tools::docker::DockerError::Cancelled))
    ) {
        shown.ending = Ending::Cancelled;
    }
    shown
}

/// What the receipt says of Docker's prune: what `done` recorded of it; a
/// cleaning whose thread died (none done) may have pruned once Docker was
/// `asked`.
fn docker_shown(done: Option<&Cleaned>, asked: bool) -> ui::OperationShown {
    match done {
        Some(done) => done
            .docker
            .as_ref()
            .and_then(|docker| operation_shown(&docker.record()))
            .unwrap_or_default(),
        None => ui::OperationShown {
            end: if asked {
                ui::OperationEnd::Unknown
            } else {
                ui::OperationEnd::None
            },
            ..ui::OperationShown::default()
        },
    }
}

/// Shows `receipt` in the window.
fn show_receipt(
    cleaner: &ui::Cleaner<'_>,
    model: &slint::VecModel<ui::ReceiptLineShown>,
    receipt: &Receipt,
) {
    cleaner.set_ending(match receipt.ending {
        Ending::Done => ui::CleanEnding::Done,
        Ending::Cancelled => ui::CleanEnding::Cancelled,
        Ending::Stopped => ui::CleanEnding::Stopped,
        Ending::Interrupted => ui::CleanEnding::Interrupted,
    });
    cleaner.set_freed(size(receipt.freed.unwrap_or_default()));
    cleaner.set_freed_unknown(receipt.freed.is_none());
    cleaner.set_removed(shown(receipt.removed));
    cleaner.set_partial(shown(receipt.partial));
    cleaner.set_gone(shown(receipt.gone));
    cleaner.set_kept(shown(receipt.kept));
    show(model, receipt.lines.iter().map(line_shown).collect());
}

/// A line of a receipt as the window shows it, the cleaner's or the
/// history's.
pub(crate) fn line_shown(line: &ReceiptLine) -> ui::ReceiptLineShown {
    ui::ReceiptLineShown {
        kind: match line.kind {
            LineKind::Removed => ui::ReceiptKind::Removed,
            LineKind::Partial => ui::ReceiptKind::Partial,
            LineKind::Gone => ui::ReceiptKind::Gone,
            LineKind::Kept(Kept::Recent) => ui::ReceiptKind::Recent,
            LineKind::Kept(Kept::Changed) => ui::ReceiptKind::Changed,
            LineKind::Kept(Kept::Replaced) => ui::ReceiptKind::Replaced,
            LineKind::Kept(Kept::Excluded) => ui::ReceiptKind::Excluded,
            LineKind::Kept(Kept::Protected) => ui::ReceiptKind::Protected,
            LineKind::Kept(Kept::Denied) => ui::ReceiptKind::Denied,
            LineKind::Kept(Kept::Refused) => ui::ReceiptKind::Refused,
            LineKind::Kept(Kept::Cancelled) => ui::ReceiptKind::Cancelled,
            LineKind::Kept(Kept::BrowserOpen) => ui::ReceiptKind::BrowserOpen,
            LineKind::Kept(Kept::NoLongerChosen) => ui::ReceiptKind::NoLongerChosen,
            LineKind::Kept(Kept::Unknown) => ui::ReceiptKind::Unknown,
        },
        count: shown(line.count),
        sized: line.bytes.is_some(),
        size: size(line.bytes.unwrap_or_default()),
        paths: slint::ModelRc::new(slint::VecModel::from(
            line.paths
                .iter()
                .map(|(path, blocked)| ui::PathShown {
                    path: path.as_str().into(),
                    blocked: blocked.as_deref().unwrap_or_default().into(),
                })
                .collect::<Vec<_>>(),
        )),
        more: shown(line.more),
    }
}

#[cfg(test)]
mod tests;
