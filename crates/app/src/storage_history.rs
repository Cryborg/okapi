//! The storage history screen: how the space used moved from one reading to
//! the next, and the folders that did it (`okapi_store::StorageHistory`).
//! Nothing is read nor written before the user starts it. A reading is one
//! whole analysis of the home folder, asked here, due as Okapi starts, or made
//! by the disk usage screen, taken on a thread of its own.

mod plot;
#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::io;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use okapi_platform::Space;
use okapi_store::{
    Change, ChangedPart, KEPT_SHARE, LastReading, Period, READING_INTERVAL_DAYS, READING_LEVELS,
    Reading, RecordEnd, Recorded, StorageHistory,
};
use okapi_tools::disk_usage::{Extent, NodeId, Outcome, UsageScan, default_threads, shares_data};
use slint::{ComponentHandle as _, ModelRc, VecModel};

use crate::dashboard::{day_shown, system_zone};
use crate::dates::{date_of, day_number};
use crate::file_manager::{Calls, Open, OpenRequest, open_in_file_manager};
use crate::shown::{from_home, short_size, show, shown};
use crate::ui;
use crate::user_files::cut_name;

const READER_NAME: &str = "okapi-storage-reading";
/// How often the window looks for the end of a reading.
const ANSWER_EVERY: Duration = Duration::from_millis(50);
/// How often a reading under way looks whether it was stopped.
const STOP_EVERY: Duration = Duration::from_millis(100);
/// Nobody waits for the reading of the week: it leaves the machine to the
/// rest.
const WEEKLY_THREADS: NonZeroUsize = NonZeroUsize::MIN.saturating_add(1);
/// Followed for less than a month, every period shows the same.
const PERIODS_AFTER_DAYS: i32 = 30;
/// The periods offered, in the order the page shows them.
const PERIODS: [Period; 3] = [Period::Month, Period::Quarter, Period::Year];
/// From this many units on, the space of the disk is told without tenths.
const ROUND_FROM: i32 = 10;
const HALF_IN_TENTHS: i32 = 5;

type ReadSpace = Arc<dyn Fn(&Path) -> io::Result<Space> + Send + Sync>;
type ReadFilesystem = Arc<dyn Fn(&Path) -> io::Result<Option<String>> + Send + Sync>;

/// What the screen reads and asks of the machine: the system's, or a test's.
#[derive(Clone)]
pub struct StorageHistorySeams {
    pub home: Option<PathBuf>,
    /// Where the readings are kept.
    pub directory: Option<PathBuf>,
    pub space: ReadSpace,
    pub filesystem: ReadFilesystem,
    pub open: Open,
    pub now: fn() -> Timestamp,
    pub zone: TimeZone,
    pub threads: NonZeroUsize,
}

impl std::fmt::Debug for StorageHistorySeams {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StorageHistorySeams")
            .field("home", &self.home)
            .field("directory", &self.directory)
            .finish_non_exhaustive()
    }
}

impl StorageHistorySeams {
    pub fn system(home: Option<PathBuf>) -> Self {
        Self {
            home,
            directory: okapi_platform::state_directory(),
            space: Arc::new(okapi_platform::space),
            filesystem: Arc::new(okapi_platform::filesystem_of),
            open: Rc::new(open_in_file_manager),
            now: Timestamp::now,
            zone: system_zone(),
            threads: default_threads(),
        }
    }
}

/// Seams with nowhere to read nor to write, for the other screens' tests.
#[cfg(test)]
pub fn inert() -> StorageHistorySeams {
    StorageHistorySeams {
        home: None,
        directory: None,
        space: Arc::new(|_| Err(io::ErrorKind::Unsupported.into())),
        filesystem: Arc::new(|_| Ok(None)),
        open: Rc::new(|_, done| done(false)),
        now: Timestamp::now,
        zone: TimeZone::UTC,
        threads: NonZeroUsize::MIN,
    }
}

/// What a reading comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Trigger {
    /// The user, on this screen.
    Asked,
    /// Okapi, started a week or more after the last reading.
    Launch,
    /// An analysis of the home folder by the disk usage screen.
    DiskUsage,
}

impl Trigger {
    /// The threads its reading runs on: `most`, unless nobody waits for it.
    const fn threads(self, most: NonZeroUsize) -> NonZeroUsize {
        match self {
            Self::Launch => WEEKLY_THREADS,
            Self::Asked | Self::DiskUsage => most,
        }
    }
}

/// What an analysis of the home folder found.
struct Analyzed {
    home: u64,
    folders: Vec<(PathBuf, u64)>,
}

impl Analyzed {
    /// Of `scan`, just ended whole.
    fn of(scan: &UsageScan) -> Option<Self> {
        let home = scan.view(NodeId::ROOT)?.directory.total.allocated;
        Some(Self {
            home,
            folders: scan.folders(READING_LEVELS),
        })
    }
}

/// How a reading ended.
enum End {
    Recorded(Recorded),
    /// Traced where it failed.
    Failed,
    /// Asked to stop: nothing written.
    Stopped,
}

/// A reading on its thread. Dropped, it stops.
struct Job {
    stopped: Arc<AtomicBool>,
    end: Receiver<End>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
    }
}

/// What a reading needs, away from the interface.
struct Reader {
    home: PathBuf,
    directory: PathBuf,
    space: ReadSpace,
    filesystem: ReadFilesystem,
    now: fn() -> Timestamp,
    zone: TimeZone,
    threads: NonZeroUsize,
    /// Held while the file changes.
    writing: Arc<Mutex<()>>,
    stopped: Arc<AtomicBool>,
}

impl Reader {
    /// Analyzes the home folder, unless `analyzed` already tells it, then
    /// adds the reading to the file.
    fn read(&self, analyzed: Option<Analyzed>) -> End {
        let started = Instant::now();
        let analyzed = match analyzed {
            Some(analyzed) => analyzed,
            None => match self.analyze() {
                Ok(analyzed) => analyzed,
                Err(end) => return end,
            },
        };
        // After the analysis: what the folders and the disk take is of the
        // same moment.
        let space = match (self.space)(&self.home) {
            Ok(space) => space,
            Err(error) => {
                tracing::warn!(%error, code = error.raw_os_error(), "space of the home folder unreadable: no reading");
                return End::Failed;
            }
        };
        let filesystem = (self.filesystem)(&self.home)
            .inspect_err(|error| tracing::warn!(%error, "filesystem of the home folder unknown"))
            .ok()
            .flatten();
        let adds_up = filesystem.as_deref().is_some_and(|name| !shares_data(name));
        let found = analyzed.folders.len();
        let reading = Reading::new(
            day_number((self.now)(), &self.zone),
            space,
            analyzed.home,
            adds_up,
            analyzed.folders,
        );
        let omitted = reading.omitted();

        let _writing = lock(&self.writing);
        // Within the lock: stopped before it, nothing is written after.
        if self.stopped.load(Ordering::Relaxed) {
            return Self::stopped();
        }
        match StorageHistory::record(&self.directory, reading) {
            Ok(recorded) => {
                tracing::info!(
                    elapsed = ?started.elapsed(),
                    folders = found,
                    omitted,
                    used = space.used,
                    available = space.available,
                    filesystem,
                    end = ?recorded.end,
                    "storage reading ended"
                );
                End::Recorded(recorded)
            }
            Err(error) => {
                tracing::warn!(%error, "storage reading not kept");
                End::Failed
            }
        }
    }

    fn analyze(&self) -> Result<Analyzed, End> {
        let scan = UsageScan::start(&self.home, self.threads, Extent::Disk).map_err(|error| {
            tracing::warn!(%error, home = %self.home.display(), "home folder not analyzed: no reading");
            End::Failed
        })?;
        let outcome = loop {
            if self.stopped.load(Ordering::Relaxed) {
                scan.cancel();
                return Err(Self::stopped());
            }
            if let Some(outcome) = scan.wait(STOP_EVERY) {
                break outcome;
            }
        };
        (outcome == Outcome::Complete)
            .then(|| Analyzed::of(&scan))
            .flatten()
            .ok_or_else(|| {
                tracing::warn!(?outcome, "home folder not analyzed whole: no reading");
                End::Failed
            })
    }

    fn stopped() -> End {
        tracing::info!("storage reading stopped");
        End::Stopped
    }
}

fn lock(writing: &Mutex<()>) -> MutexGuard<'_, ()> {
    writing.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a line shows the curve of.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    Disk,
    Changed(ChangedPart),
}

struct Line {
    part: Part,
    /// One size for each of [`State::days`].
    series: Vec<Option<u64>>,
}

struct State {
    window: slint::Weak<ui::AppWindow>,
    seams: StorageHistorySeams,
    writing: Arc<Mutex<()>>,
    /// The readings, as their file is; `None` until the user starts them.
    history: Option<StorageHistory>,
    unreadable: bool,
    /// The reading asked here or due at launch, and the one of the disk usage
    /// screen, which nothing shows.
    asked: Option<Job>,
    overheard: Option<Job>,
    failed: bool,
    period: Period,
    chosen: Part,
    /// The days of the readings the lines are of.
    days: Vec<i32>,
    lines: Vec<Line>,
    /// The width and the height the curve is drawn in.
    area: (f32, f32),
    /// Where the points of the curve are, across.
    places: Vec<f32>,
    models: Models,
    calls: Calls,
    timer: slint::Timer,
}

#[derive(Default)]
struct Models {
    largest: Rc<VecModel<ui::LargestFolder>>,
    lines: Rc<VecModel<ui::StorageLine>>,
    marks: Rc<VecModel<ui::StorageMark>>,
    dates: Rc<VecModel<ui::StorageDate>>,
    gap_ends: Rc<VecModel<ui::StorageDot>>,
    points: Rc<VecModel<ui::StoragePoint>>,
}

/// The storage history screen.
#[derive(Clone)]
pub struct StorageHistoryScreen(Rc<RefCell<State>>);

impl std::fmt::Debug for StorageHistoryScreen {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StorageHistoryScreen")
            .finish_non_exhaustive()
    }
}

impl StorageHistoryScreen {
    pub fn attach(window: &ui::AppWindow, seams: StorageHistorySeams) -> Self {
        let models = Models::default();
        let shown = window.global::<ui::StorageHistory>();
        shown.set_largest(ModelRc::from(Rc::clone(&models.largest)));
        shown.set_lines(ModelRc::from(Rc::clone(&models.lines)));
        shown.set_marks(ModelRc::from(Rc::clone(&models.marks)));
        shown.set_dates(ModelRc::from(Rc::clone(&models.dates)));
        shown.set_gap_ends(ModelRc::from(Rc::clone(&models.gap_ends)));
        shown.set_points(ModelRc::from(Rc::clone(&models.points)));
        let screen = Self(Rc::new(RefCell::new(State {
            window: window.as_weak(),
            seams,
            writing: Arc::default(),
            history: None,
            unreadable: false,
            asked: None,
            overheard: None,
            failed: false,
            period: Period::Quarter,
            chosen: Part::Disk,
            days: Vec::new(),
            lines: Vec::new(),
            area: (0.0, 0.0),
            places: Vec::new(),
            models,
            calls: Calls::default(),
            timer: slint::Timer::default(),
        })));
        screen.hear(&shown);
        screen.load();
        screen.show();
        screen
    }

    fn hear(&self, shown: &ui::StorageHistory<'_>) {
        let weak = Rc::downgrade(&self.0);
        let on = |action: fn(&Self)| {
            let weak = weak.clone();
            move || {
                if let Some(state) = weak.upgrade() {
                    action(&Self(state));
                }
            }
        };
        shown.on_start(on(Self::start));
        shown.on_read(on(|screen| screen.read(Trigger::Asked)));
        shown.on_stop(on(Self::stop));
        shown.on_erase(on(Self::erase));
        shown.on_open_chosen(on(Self::open_chosen));
        let with_index = |action: fn(&Self, usize)| {
            let weak = weak.clone();
            move |index: i32| {
                if let (Some(state), Ok(index)) = (weak.upgrade(), usize::try_from(index)) {
                    action(&Self(state), index);
                }
            }
        };
        shown.on_choose_period(with_index(Self::choose_period));
        shown.on_choose(with_index(Self::choose));
        let sized = weak.clone();
        shown.on_plot_sized(move |width, height| {
            if let Some(state) = sized.upgrade() {
                Self(state).plot_sized(width, height);
            }
        });
        shown.on_point_at(move |x| {
            if let Some(state) = weak.upgrade() {
                Self(state).point_at(x);
            }
        });
    }

    pub fn page_shown(&self, page: ui::Page) {
        if page != ui::Page::StorageHistory {
            return;
        }
        self.with_shown(|shown| {
            shown.set_erase_failed(false);
            shown.set_open_refused(false);
        });
        // A date of another year may have become one.
        self.show();
    }

    /// Takes `scan`, a whole analysis of the home folder that just ended, as
    /// a reading, when the user follows the disk. It is read at once: its
    /// folders may be analyzed again later, one by one.
    pub fn home_analyzed(&self, scan: &UsageScan) {
        if self.0.borrow().history.is_none() {
            return;
        }
        let Some(analyzed) = Analyzed::of(scan) else {
            tracing::warn!("home folder analyzed without a root: no reading");
            return;
        };
        let job = self.spawn(Trigger::DiskUsage, Some(analyzed));
        self.0.borrow_mut().overheard = job;
    }

    /// Takes the reading of the week, when the user follows the disk and it is
    /// due.
    pub fn read_if_due(&self) {
        let due = {
            let state = self.0.borrow();
            let Some(history) = &state.history else {
                tracing::debug!(
                    unreadable = state.unreadable,
                    "no weekly reading without readings to follow"
                );
                return;
            };
            let today = day_number((state.seams.now)(), &state.seams.zone);
            let due = history.is_due(today);
            tracing::info!(
                age_days = history.last().map(|last| today.saturating_sub(last.day)),
                readings = history.len(),
                due,
                "weekly reading decided"
            );
            due
        };
        if due {
            self.read(Trigger::Launch);
        }
    }

    /// Stops the readings under way, without waiting for them.
    pub fn shut_down(&self) {
        let mut state = self.0.borrow_mut();
        state.asked = None;
        state.overheard = None;
    }

    fn with_shown(&self, tell: impl FnOnce(&ui::StorageHistory<'_>)) {
        let window = self.0.borrow().window.upgrade();
        if let Some(window) = window {
            tell(&window.global::<ui::StorageHistory>());
        }
    }

    /// Reads the file, as it is now.
    fn load(&self) {
        let mut state = self.0.borrow_mut();
        let (Some(directory), Some(_)) = (&state.seams.directory, &state.seams.home) else {
            tracing::warn!(
                directory = ?state.seams.directory,
                home = ?state.seams.home,
                "storage readings without a folder to keep them, or to read"
            );
            state.unreadable = true;
            return;
        };
        let loaded = StorageHistory::load(directory);
        state.unreadable = loaded.is_err();
        state.history = loaded.unwrap_or_else(|error| {
            tracing::warn!(%error, "storage readings unreadable");
            None
        });
    }

    fn start(&self) {
        let started = {
            let state = self.0.borrow();
            let Some(directory) = &state.seams.directory else {
                return;
            };
            StorageHistory::start(directory)
        };
        match started {
            Ok(history) => {
                tracing::info!("storage readings started");
                self.0.borrow_mut().history = Some(history);
                self.read(Trigger::Asked);
            }
            Err(error) => {
                tracing::warn!(%error, "storage readings not started");
                self.0.borrow_mut().failed = true;
                self.show();
            }
        }
    }

    /// Takes the reading the page shows, unless one is under way.
    fn read(&self, trigger: Trigger) {
        if self.0.borrow().asked.is_some() {
            return;
        }
        let job = self.spawn(trigger, None);
        {
            let mut state = self.0.borrow_mut();
            state.failed = job.is_none();
            state.asked = job;
        }
        self.with_shown(|shown| shown.set_erase_failed(false));
        self.show();
    }

    /// Takes a reading on a thread; `None`, traced, when none starts.
    fn spawn(&self, trigger: Trigger, analyzed: Option<Analyzed>) -> Option<Job> {
        let threads = trigger.threads(self.0.borrow().seams.threads);
        let stopped = Arc::new(AtomicBool::new(false));
        let reader = {
            let state = self.0.borrow();
            Reader {
                home: state.seams.home.clone()?,
                directory: state.seams.directory.clone()?,
                space: Arc::clone(&state.seams.space),
                filesystem: Arc::clone(&state.seams.filesystem),
                now: state.seams.now,
                zone: state.seams.zone.clone(),
                threads,
                writing: Arc::clone(&state.writing),
                stopped: Arc::clone(&stopped),
            }
        };
        let (sender, end) = mpsc::channel();
        let spawned = thread::Builder::new()
            .name(READER_NAME.to_owned())
            .spawn(move || {
                let _reading = tracing::info_span!("storage_reading", ?trigger, threads).entered();
                tracing::info!("storage reading started");
                if sender.send(reader.read(analyzed)).is_err() {
                    tracing::debug!("storage reading ended with nobody to hear it");
                }
            });
        if let Err(error) = spawned {
            tracing::error!(%error, "no thread to take a storage reading");
            return None;
        }
        let weak = Rc::downgrade(&self.0);
        self.0
            .borrow()
            .timer
            .start(slint::TimerMode::Repeated, ANSWER_EVERY, move || {
                if let Some(state) = weak.upgrade() {
                    Self(state).take_ends();
                }
            });
        Some(Job { stopped, end })
    }

    fn take_ends(&self) {
        let (asked, overheard) = {
            let mut state = self.0.borrow_mut();
            let asked = ended(&mut state.asked);
            let overheard = ended(&mut state.overheard);
            if state.asked.is_none() && state.overheard.is_none() {
                state.timer.stop();
            }
            (asked, overheard)
        };
        if asked.is_none() && overheard.is_none() {
            return;
        }
        if let Some(end) = overheard {
            // Nothing says it on this page: neither does its failure. One
            // that worked takes away the failure of the one before.
            if self.recorded(&end) {
                self.0.borrow_mut().failed = false;
            }
        }
        if let Some(end) = asked {
            let failed = !self.recorded(&end);
            self.0.borrow_mut().failed = failed;
        }
        self.show();
    }

    /// Takes the history a reading ended with; whether it came to something.
    fn recorded(&self, end: &End) -> bool {
        match end {
            End::Recorded(Recorded { end, .. }) => {
                if *end == RecordEnd::ClockWrong {
                    tracing::warn!("storage reading refused: several are dated in the future");
                }
                // Read again: another reading may have been written since.
                self.load();
                *end != RecordEnd::ClockWrong
            }
            End::Stopped => true,
            End::Failed => false,
        }
    }

    /// Stops the reading asked: the first one takes the consent with it.
    fn stop(&self) {
        if self.0.borrow_mut().asked.take().is_none() {
            return;
        }
        let first = {
            let state = self.0.borrow();
            state.history.as_ref().is_none_or(StorageHistory::is_empty)
        };
        if first {
            self.erase();
            return;
        }
        let writing = Arc::clone(&self.0.borrow().writing);
        {
            // It may have been written just before it was stopped.
            let _writing = lock(&writing);
            self.load();
        }
        self.show();
    }

    fn erase(&self) {
        let erased = {
            let mut state = self.0.borrow_mut();
            state.asked = None;
            state.overheard = None;
            let _writing = lock(&state.writing);
            state
                .seams
                .directory
                .as_deref()
                .is_some_and(|directory| StorageHistory::erase(directory).is_ok())
        };
        if erased {
            let mut state = self.0.borrow_mut();
            state.history = None;
            state.unreadable = false;
            state.failed = false;
            state.period = Period::Quarter;
            state.chosen = Part::Disk;
        }
        self.with_shown(|shown| {
            shown.set_confirming(false);
            shown.set_erase_failed(!erased);
        });
        self.show();
    }

    fn choose_period(&self, index: usize) {
        let Some(period) = PERIODS.get(index) else {
            tracing::warn!(index, "no such period");
            return;
        };
        self.0.borrow_mut().period = *period;
        self.show();
    }

    fn choose(&self, index: usize) {
        let another = {
            let mut state = self.0.borrow_mut();
            let Some(part) = state.lines.get(index).map(|line| line.part.clone()) else {
                tracing::warn!(index, "no such line of the storage history");
                return;
            };
            let another = state.chosen != part;
            state.chosen = part;
            another
        };
        if another {
            // Its answer would speak of another line.
            self.0.borrow().calls.forget();
            self.with_shown(|shown| shown.set_opening(false));
        }
        self.with_shown(|shown| shown.set_open_refused(false));
        self.show_chosen();
    }

    /// Opens the folder of the line chosen in the file manager.
    fn open_chosen(&self) {
        let (calls, open, path) = {
            let state = self.0.borrow();
            let Some(path) = state.folder_of(&state.chosen) else {
                return;
            };
            (state.calls.clone(), Rc::clone(&state.seams.open), path)
        };
        if calls.awaiting() {
            return;
        }
        // Said first: the answer may come at once, and say a refusal.
        self.with_shown(|shown| {
            shown.set_opening(true);
            shown.set_open_refused(false);
        });
        let request = OpenRequest {
            path,
            folder: true,
            expected: None,
        };
        let weak = Rc::downgrade(&self.0);
        calls.ask(&open, &request, move |opened| {
            if let Some(state) = weak.upgrade() {
                Self(state).with_shown(|shown| {
                    shown.set_opening(false);
                    shown.set_open_refused(opened == Some(false));
                });
            }
        });
    }

    fn plot_sized(&self, width: f32, height: f32) {
        self.0.borrow_mut().area = (width, height);
        self.show_curve();
    }

    /// Shows the reading the closest to `x`.
    fn point_at(&self, x: f32) {
        let nearest = {
            let state = self.0.borrow();
            let distance = |place: &f32| (place - x).abs();
            state
                .places
                .iter()
                .enumerate()
                .min_by(|(_, one), (_, other)| distance(one).total_cmp(&distance(other)))
                .map(|(index, _)| index)
        };
        if let Some(index) = nearest {
            self.with_shown(|global| global.set_pointed(shown(index)));
        }
    }

    /// Shows the step, then the last reading and what changed.
    fn show(&self) {
        let state = self.0.borrow();
        let last = state.history.as_ref().and_then(StorageHistory::last);
        let step = if state.unreadable {
            ui::StorageStep::Unreadable
        } else if last.is_some() {
            ui::StorageStep::Followed
        } else if state.asked.is_some() {
            ui::StorageStep::Starting
        } else {
            ui::StorageStep::Start
        };
        let reading = if state.asked.is_some() {
            ui::StorageReading::Running
        } else if state.failed {
            ui::StorageReading::Failed
        } else {
            ui::StorageReading::Idle
        };
        let readings = state.history.as_ref().map_or(0, StorageHistory::len);
        drop(state);
        if let Some(last) = last {
            self.show_readings(last);
        }
        self.with_shown(|global| {
            global.set_reading(reading);
            global.set_readings(shown(readings));
            // Last: the page reads what is above as it appears.
            global.set_step(step);
        });
    }

    fn show_readings(&self, last: LastReading) {
        let mut state = self.0.borrow_mut();
        let today = day_number((state.seams.now)(), &state.seams.zone);
        let day = |number| said(number, today);
        let Some(history) = &state.history else {
            return;
        };
        let first = history.readings().next().map_or(last.day, |(day, _)| day);
        let largest = history
            .largest_folders()
            .into_iter()
            .map(|(name, size)| ui::LargestFolder {
                name: name.into(),
                size: short_size(size),
            })
            .collect();
        show(&state.models.largest, largest);
        let changes = history.changes(state.period);
        let compared = changes.is_some();
        let since = changes.as_ref().map_or(last.day, |changes| changes.since);
        let (readings, disk, listed) = changes.map_or_else(
            || (vec![(last.day, last.space.used)], 0, Vec::new()),
            |changes| (changes.readings, changes.disk, changes.lines),
        );

        let mut rows = vec![disk_line(disk, last.space.used)];
        rows.extend(listed.iter().map(|change| state.line(change, last)));
        state.days = readings.iter().map(|(day, _)| *day).collect();
        state.lines = vec![Line {
            part: Part::Disk,
            series: readings.iter().map(|(_, used)| Some(*used)).collect(),
        }];
        state.lines.extend(listed.into_iter().map(|change| Line {
            part: Part::Changed(change.what),
            series: change.series,
        }));
        if !state.lines.iter().any(|line| line.part == state.chosen) {
            state.chosen = Part::Disk;
        }
        let lines = Rc::clone(&state.models.lines);
        let period = PERIODS.iter().position(|period| *period == state.period);
        drop(state);

        // Before the lines: fewer of them, none is chosen beyond the last.
        self.with_shown(|global| global.set_chosen(0));
        show(&lines, rows);
        self.with_shown(|global| {
            global.set_read_on(day(last.day));
            global.set_free(round_size(last.space.available));
            global.set_total(round_size(last.space.total));
            global.set_compared(compared);
            global.set_since(day(since));
            global.set_next(day(last.day.saturating_add(READING_INTERVAL_DAYS)));
            global.set_periods_offered(last.day.saturating_sub(first) >= PERIODS_AFTER_DAYS);
            global.set_period(shown(period.unwrap_or_default()));
        });
        self.show_chosen();
    }

    fn show_chosen(&self) {
        let chosen = {
            let state = self.0.borrow();
            state
                .lines
                .iter()
                .position(|line| line.part == state.chosen)
        };
        self.with_shown(|global| {
            let chosen = shown(chosen.unwrap_or_default());
            global.set_chosen(chosen);
            global.set_current(chosen);
        });
        self.show_curve();
    }

    /// Draws the curve of the line chosen in the room the page has.
    fn show_curve(&self) {
        let mut state = self.0.borrow_mut();
        let Some(last) = state.history.as_ref().and_then(StorageHistory::last) else {
            return;
        };
        let Some(line) = state.lines.iter().find(|line| line.part == state.chosen) else {
            return;
        };
        let disk = line.part == Part::Disk;
        let readings: Vec<(i32, Option<u64>)> = state
            .days
            .iter()
            .copied()
            .zip(line.series.iter().copied())
            .collect();
        let series = plot::Series {
            readings: &readings,
            volume: last.space.total,
            full: disk.then(|| last.space.used.saturating_add(last.space.available)),
        };
        let (width, height) = state.area;
        let plot = plot::plot(series, width.into(), height.into());
        let today = day_number((state.seams.now)(), &state.seams.zone);
        state.places = plot.points.iter().map(|point| pixels(point.x)).collect();
        let models = &state.models;
        let marks = plot.marks.iter().map(|(size, y)| ui::StorageMark {
            size: short_size(*size),
            y: pixels(*y),
        });
        show(&models.marks, marks.collect());
        let dates = plot.dates.iter().map(|(day, x)| ui::StorageDate {
            day: said(*day, today),
            x: pixels(*x),
        });
        show(&models.dates, dates.collect());
        let ends = plot.gap_ends.iter().map(|(x, y)| ui::StorageDot {
            x: pixels(*x),
            y: pixels(*y),
        });
        show(&models.gap_ends, ends.collect());
        let points = plot.points.iter().map(|point| ui::StoragePoint {
            day: said(point.day, today),
            size: if disk {
                round_size(point.size)
            } else {
                short_size(point.size)
            },
            x: pixels(point.x),
            y: pixels(point.y),
        });
        let points = points.collect();
        let model = Rc::clone(&models.points);
        drop(state);
        self.with_shown(|global| {
            // Of another curve.
            global.set_pointed(-1);
            show(&model, points);
            global.set_line(plot.line.into());
            global.set_gaps(plot.gaps.into());
            global.set_full_shown(plot.full.is_some());
            global.set_full_y(plot.full.map(pixels).unwrap_or_default());
        });
    }
}

/// The end of the reading of `job`, which goes with it; `None` while it runs,
/// or without one.
fn ended(job: &mut Option<Job>) -> Option<End> {
    let end = match job.as_ref()?.end.try_recv() {
        Err(TryRecvError::Empty) => return None,
        Ok(end) => end,
        Err(TryRecvError::Disconnected) => {
            tracing::error!("a storage reading ended without a word");
            End::Failed
        }
    };
    *job = None;
    Some(end)
}

impl State {
    /// The folder `part` is about.
    fn folder_of(&self, part: &Part) -> Option<PathBuf> {
        let home = self.seams.home.as_ref()?;
        match part {
            Part::Changed(ChangedPart::Folder(folder) | ChangedPart::RestOfFolder(folder)) => {
                Some(home.join(folder))
            }
            Part::Changed(ChangedPart::RestOfHome) => Some(home.clone()),
            Part::Disk | Part::Changed(ChangedPart::RestOfDisk) => None,
        }
    }

    fn line(&self, change: &Change, last: LastReading) -> ui::StorageLine {
        let path = self.folder_of(&Part::Changed(change.what.clone()));
        let part = match change.what {
            ChangedPart::Folder(_) => ui::StoragePart::Folder,
            ChangedPart::RestOfFolder(_) => ui::StoragePart::RestOfFolder,
            ChangedPart::RestOfHome => ui::StoragePart::RestOfHome,
            ChangedPart::RestOfDisk => ui::StoragePart::RestOfDisk,
        };
        let named = matches!(
            change.what,
            ChangedPart::Folder(_) | ChangedPart::RestOfFolder(_)
        );
        let (name, place) = path
            .as_deref()
            .filter(|_| named)
            .and_then(|path| Some((path.file_name()?.to_str()?, path.parent()?)))
            .map(|(name, holder)| {
                let place = from_home(holder, self.seams.home.as_deref());
                (cut_name(name), place.into())
            })
            .unwrap_or_default();
        let today = change.today;
        // Too small to be kept, or gone: only the disk tells.
        let there = |path: PathBuf| today.is_some() || path.is_dir();
        ui::StorageLine {
            part,
            name,
            place,
            change: way(change.change),
            changed_by: short_size(change.change.unsigned_abs()),
            today: short_size(today.unwrap_or(last.space.total / KEPT_SHARE)),
            today_below: today.is_none(),
            openable: cfg!(target_os = "linux") && path.is_some_and(there),
        }
    }
}

fn disk_line(change: i64, used: u64) -> ui::StorageLine {
    ui::StorageLine {
        part: ui::StoragePart::Disk,
        change: way(change),
        changed_by: round_size(change.unsigned_abs()),
        today: round_size(used),
        ..ui::StorageLine::default()
    }
}

const fn way(change: i64) -> ui::StorageChange {
    match change {
        0 => ui::StorageChange::Same,
        1.. => ui::StorageChange::Grew,
        _ => ui::StorageChange::Shrank,
    }
}

/// `bytes` of a whole disk: rounded from [`ROUND_FROM`] units on.
fn round_size(bytes: u64) -> ui::Size {
    let size = short_size(bytes);
    if size.whole < ROUND_FROM {
        return size;
    }
    ui::Size {
        whole: size.whole + i32::from(size.tenths >= HALF_IN_TENTHS),
        tenths: 0,
        has_tenths: false,
        ..size
    }
}

/// The day `number` by its date, as the page says it at `today`; none, traced,
/// when no date holds it.
fn said(number: i32, today: i32) -> ui::Moment {
    date_of(number, today).map_or_else(
        || {
            tracing::warn!(number, "a day no date holds");
            ui::Moment::default()
        },
        day_shown,
    )
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "a place in the window: precision beyond f32 is never shown"
)]
const fn pixels(place: f64) -> f32 {
    place as f32
}
