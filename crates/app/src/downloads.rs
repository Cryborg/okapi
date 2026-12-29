//! The downloads screen: the downloads folder (`folder`) read by
//! `okapi_tools::downloads` on a thread of its own as the page shows, what
//! was left alone in it with its age, order and boxes (`rows`), the
//! confirmation, the move to the trash on a thread of its own, its receipt.
//! A download goes only by its identifier in the report kept (invariant 1),
//! and a box follows its download, never its line;
//! `okapi_tools::downloads::trash` checks each again just before
//! (invariant 7).

mod folder;
mod rows;

use std::cell::RefCell;
use std::io;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, SystemTime};

use okapi_platform::Trash;
use okapi_rules::Language;
use okapi_tools::downloads::{
    Download, DownloadId, DownloadsReport, DownloadsSearch, MIN_AGE, Outcome, SearchError,
    SearchOptions, TrashReceipt,
};
use slint::{ComponentHandle as _, ModelRc, VecModel};

use crate::disk_usage::READ_EVERY;
use crate::file_manager::{Calls, OpenRequest};
use crate::shown::{from_home, shown, size};
use crate::sorting::Sorting;
use crate::ui;
use crate::user_files::{
    OpenTrash, ReadExclusions, SearchSeams, chosen, resolve, settings_paths, totals,
};
use folder::{Unfound, find_folder};
use rows::{AGES, FIRST_AGE, Facts, Sort};

/// How long a reading lasts before it can be stopped: most end sooner, and
/// the button would only flash.
const STOP_AFTER: Duration = Duration::from_secs(1);

/// The folder opened: its reading under way.
struct Opened {
    search: DownloadsSearch,
    /// The trash, when it opened: which disk it takes from.
    bin: Option<Trash>,
    /// The folder as shown.
    folder: String,
}

/// Why the folder was not opened.
enum Unopened {
    Refused(ui::ToolRefusal),
    /// Said by the state alone.
    Folder(ui::DownloadsState),
}

impl From<Unfound> for Unopened {
    fn from(unfound: Unfound) -> Self {
        let (path, error) = match &unfound {
            Unfound::Absent(path) | Unfound::HoldsHome(path) => (Some(path), None),
            Unfound::Unreadable { path, error } => (Some(path), Some(error)),
            Unfound::Homeless | Unfound::Undeclared => (None, None),
        };
        tracing::warn!(
            cause = unfound.key(),
            ?path,
            ?error,
            "no downloads folder to read"
        );
        Self::Folder(match unfound {
            Unfound::Homeless
            | Unfound::Undeclared
            | Unfound::Absent(_)
            | Unfound::HoldsHome(_) => ui::DownloadsState::NoFolder,
            Unfound::Unreadable { .. } => ui::DownloadsState::Unreadable,
        })
    }
}

impl From<SearchError> for Unopened {
    fn from(error: SearchError) -> Self {
        tracing::warn!(%error, "reading of the downloads folder not started");
        match error {
            SearchError::Thread(_) => Self::Refused(ui::ToolRefusal::Thread),
            // Gone since it was found.
            SearchError::Root { error, .. } if error.kind() == io::ErrorKind::NotFound => {
                Self::Folder(ui::DownloadsState::NoFolder)
            }
            SearchError::NoRoot | SearchError::Root { .. } => {
                Self::Folder(ui::DownloadsState::Unreadable)
            }
        }
    }
}

/// Finds and opens the downloads folder, on the reading's first thread:
/// nothing read when an exclusion is refused.
fn open_folder(
    seams: &ReadingSeams,
    exclusions: Vec<PathBuf>,
    now: SystemTime,
) -> Result<Opened, Unopened> {
    let found = find_folder(seams.home.as_deref(), &seams.folders)?;
    let exclusions = resolve(exclusions).map_err(Unopened::Refused)?;
    let bin = (seams.trash)()
        .inspect_err(|error| tracing::warn!(%error, "trash not opened: its disk unknown"))
        .ok();
    let options = SearchOptions {
        min_age: MIN_AGE,
        now,
        exclusions,
    };
    Ok(Opened {
        search: DownloadsSearch::start(&found.folder, options)?,
        bin,
        folder: from_home(&found.folder, Some(&found.home)),
    })
}

/// What the reading's thread takes of the seams.
struct ReadingSeams {
    home: Option<PathBuf>,
    folders: crate::user_files::ReadFolders,
    trash: OpenTrash,
}

/// Moves the downloads `ids` of `search`'s report to the trash, on the
/// move's thread: its exclusions resolved first, then the trash opened;
/// nothing moved when either fails.
fn move_to_trash(
    search: &DownloadsSearch,
    ids: &[DownloadId],
    exclusions: Vec<PathBuf>,
    trash: &OpenTrash,
) -> Result<TrashReceipt, ui::ToolRefusal> {
    let exclusions = resolve(exclusions)?;
    let Some(report) = search.report() else {
        tracing::error!("no report to move downloads of: nothing moved");
        return Err(ui::ToolRefusal::Trash);
    };
    let bin = trash().map_err(|error| {
        tracing::error!(%error, "trash not opened: nothing moved");
        ui::ToolRefusal::Trash
    })?;
    Ok(okapi_tools::downloads::trash(
        report,
        ids,
        &bin,
        &exclusions,
    ))
}

/// The reading shown, and what it holds.
enum Reading {
    /// None, or one stopped, failed or given up.
    Idle,
    /// The folder being found and opened on a thread.
    Opening(Receiver<Result<Opened, Unopened>>),
    Running {
        search: Arc<DownloadsSearch>,
        bin: Option<Trash>,
    },
    /// Complete: its report shown.
    Shown(Arc<DownloadsSearch>),
}

/// A move to the trash on its way: its receipt to come, and the reading
/// whose report names its downloads.
struct Moving {
    receiver: Receiver<Result<TrashReceipt, ui::ToolRefusal>>,
    search: Arc<DownloadsSearch>,
}

struct State {
    window: slint::Weak<ui::AppWindow>,
    seams: SearchSeams,
    exclusions: ReadExclusions,
    language: Language,
    reading: Reading,
    /// When the folder was read: what ages are counted from.
    read_at: SystemTime,
    /// What the screen reads of each download of the report shown, and
    /// whether its box is checked, by its rank in the report.
    downloads: Vec<Facts>,
    checked: Vec<bool>,
    /// The age set, by its rank in [`AGES`].
    age: usize,
    sort: Sort,
    /// The rank of the download each line shows.
    lines: Vec<usize>,
    /// The ranks the confirmation open names: what goes when it is
    /// confirmed, nothing else chosen meanwhile.
    confirming: Option<Vec<usize>>,
    moving: Option<Moving>,
    calls: Calls,
    row_model: Rc<VecModel<ui::DownloadRow>>,
    confirmed_model: Rc<VecModel<ui::ChosenDownload>>,
    kept_model: Rc<VecModel<ui::KeptDownload>>,
    timer: slint::Timer,
    stop_timer: slint::Timer,
}

impl State {
    /// The reading whose report is shown, if one is complete.
    fn shown(&self) -> Option<Arc<DownloadsSearch>> {
        match &self.reading {
            Reading::Shown(search) => Some(Arc::clone(search)),
            _ => None,
        }
    }

    /// What the download at `rank` takes on disk.
    fn on_disk(&self, rank: usize) -> Option<u64> {
        self.downloads.get(rank).map(|download| download.on_disk)
    }
}

/// The downloads screen.
#[derive(Clone)]
pub struct DownloadsScreen(Rc<RefCell<State>>);

impl std::fmt::Debug for DownloadsScreen {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DownloadsScreen")
            .finish_non_exhaustive()
    }
}

impl DownloadsScreen {
    pub fn attach(
        window: &ui::AppWindow,
        seams: SearchSeams,
        exclusions: ReadExclusions,
        language: Language,
    ) -> Self {
        let state = State {
            window: window.as_weak(),
            seams,
            exclusions,
            language,
            reading: Reading::Idle,
            read_at: SystemTime::UNIX_EPOCH,
            downloads: Vec::new(),
            checked: Vec::new(),
            age: FIRST_AGE,
            sort: Sorting::by(ui::DownloadsSort::Changed),
            lines: Vec::new(),
            confirming: None,
            moving: None,
            calls: Calls::default(),
            row_model: Rc::new(VecModel::default()),
            confirmed_model: Rc::new(VecModel::default()),
            kept_model: Rc::new(VecModel::default()),
            timer: slint::Timer::default(),
            stop_timer: slint::Timer::default(),
        };
        let page = window.global::<ui::Downloads>();
        page.set_rows(ModelRc::from(Rc::clone(&state.row_model)));
        page.set_confirmed(ModelRc::from(Rc::clone(&state.confirmed_model)));
        page.set_kept(ModelRc::from(Rc::clone(&state.kept_model)));
        page.set_ages(shown(AGES.len()));
        page.set_age(shown(state.age));
        page.set_sort(state.sort.column);
        page.set_descending(state.sort.descending);
        let screen = Self(Rc::new(RefCell::new(state)));
        let weak = Rc::downgrade(&screen.0);
        let on = move |action: fn(&Self)| {
            let weak = weak.clone();
            move || {
                if let Some(state) = weak.upgrade() {
                    action(&Self(state));
                }
            }
        };
        page.on_refresh(on(Self::refresh));
        page.on_stop(on(Self::stop));
        page.on_open_folder(on(Self::open_folder));
        page.on_deselect_all(on(Self::deselect_all));
        page.on_trash(on(Self::ask_confirmation));
        page.on_cancel_confirmation(on(Self::cancel_confirmation));
        page.on_confirm(on(Self::confirm));
        let weak = Rc::downgrade(&screen.0);
        let with_index = move |action: fn(&Self, usize)| {
            let weak = weak.clone();
            move |index: i32| {
                if let (Some(state), Ok(index)) = (weak.upgrade(), usize::try_from(index)) {
                    action(&Self(state), index);
                }
            }
        };
        page.on_toggle(with_index(Self::toggle));
        page.on_open(with_index(Self::open));
        page.on_filter_age(with_index(Self::filter_age));
        let weak = Rc::downgrade(&screen.0);
        page.on_sort_by(move |column| {
            if let Some(state) = weak.upgrade() {
                Self(state).sort_by(column);
            }
        });
        screen
    }

    fn with_window(&self, show: impl FnOnce(&ui::Downloads<'_>)) {
        let window = self.0.borrow().window.upgrade();
        if let Some(window) = window {
            show(&window.global::<ui::Downloads>());
        }
    }

    /// The line with the focus.
    fn current(&self) -> Option<usize> {
        let window = self.0.borrow().window.upgrade()?;
        usize::try_from(window.global::<ui::Downloads>().get_current()).ok()
    }

    /// Follows the page shown: the folder is read as it shows, unless a
    /// list or a receipt is there, or something is under way. What showed
    /// no list may have changed since (an exclusion taken off in the
    /// settings).
    pub fn page_shown(&self, page: ui::Page) {
        if page != ui::Page::Downloads {
            return;
        }
        let receipt = {
            let window = self.0.borrow().window.upgrade();
            window.is_some_and(|window| {
                window.global::<ui::Downloads>().get_state() == ui::DownloadsState::Receipt
            })
        };
        let kept = {
            let state = self.0.borrow();
            matches!(state.reading, Reading::Opening(_) | Reading::Running { .. })
                || state.moving.is_some()
                || !state.downloads.is_empty()
        };
        if !receipt && !kept {
            self.refresh();
        }
    }

    /// Reads the folder again: the age and the order stay, the boxes do not
    /// (the identifiers are new).
    fn refresh(&self) {
        if !self.choosing() {
            return;
        }
        let read = Rc::clone(&self.0.borrow().exclusions);
        let exclusions = match settings_paths(&read) {
            Ok(paths) => paths,
            Err(refusal) if !self.0.borrow().downloads.is_empty() => {
                self.with_window(|page| page.set_refused(refusal));
                return;
            }
            Err(refusal) => {
                self.refuse(refusal);
                return;
            }
        };
        self.give_up();
        let (seams, now) = {
            let state = self.0.borrow();
            let seams = ReadingSeams {
                home: state.seams.home.clone(),
                folders: Arc::clone(&state.seams.folders),
                trash: Arc::clone(&state.seams.trash),
            };
            (seams, SystemTime::from((state.seams.now)()))
        };
        tracing::info!("downloads folder asked");
        let (sender, receiver) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("okapi-downloads-start".to_owned())
            .spawn(move || {
                // Given up, or the screen gone: the reading refused stops as
                // it is dropped.
                let _ = sender.send(open_folder(&seams, exclusions, now));
            });
        if let Err(error) = spawned {
            tracing::error!(%error, "downloads folder not read: no thread");
            self.refuse(ui::ToolRefusal::Thread);
            return;
        }
        {
            let mut state = self.0.borrow_mut();
            state.reading = Reading::Opening(receiver);
            state.read_at = now;
        }
        self.with_window(|page| {
            page.set_refused(ui::ToolRefusal::None);
            page.set_state(ui::DownloadsState::Reading);
        });
        self.watch();
        let weak = Rc::downgrade(&self.0);
        self.0
            .borrow()
            .stop_timer
            .start(slint::TimerMode::SingleShot, STOP_AFTER, move || {
                if let Some(state) = weak.upgrade() {
                    Self(state).with_window(|page| page.set_stoppable(true));
                }
            });
    }

    fn watch(&self) {
        let weak = Rc::downgrade(&self.0);
        self.0
            .borrow()
            .timer
            .start(slint::TimerMode::Repeated, READ_EVERY, move || {
                if let Some(state) = weak.upgrade() {
                    Self(state).read();
                }
            });
    }

    /// One look: the folder opened, its reading's end, the move to the
    /// trash. Nothing left to wait for, the timer rests.
    fn read(&self) {
        self.take_opened();
        self.follow_reading();
        self.take_receipt();
        let state = self.0.borrow();
        let waiting = matches!(state.reading, Reading::Opening(_) | Reading::Running { .. })
            || state.moving.is_some();
        if !waiting {
            state.timer.stop();
        }
    }

    /// Nothing to list, for the reason `state` says.
    fn show_unlisted(&self, state: ui::DownloadsState) {
        self.give_up();
        self.with_window(|page| page.set_state(state));
    }

    /// Nothing read, or nothing known any more, for `refusal`.
    fn refuse(&self, refusal: ui::ToolRefusal) {
        self.show_unlisted(ui::DownloadsState::Refused);
        self.with_window(|page| page.set_refused(refusal));
    }

    fn take_opened(&self) {
        let taken = {
            let state = self.0.borrow();
            let Reading::Opening(receiver) = &state.reading else {
                return;
            };
            match receiver.try_recv() {
                Ok(opened) => Some(opened),
                Err(TryRecvError::Disconnected) => None,
                Err(TryRecvError::Empty) => return,
            }
        };
        match taken {
            Some(Ok(opened)) => {
                self.0.borrow_mut().reading = Reading::Running {
                    search: Arc::new(opened.search),
                    bin: opened.bin,
                };
                self.with_window(|page| page.set_folder(opened.folder.into()));
            }
            // Traced where they were met.
            Some(Err(Unopened::Refused(refusal))) => self.refuse(refusal),
            Some(Err(Unopened::Folder(state))) => {
                self.with_window(|page| page.set_folder("".into()));
                self.show_unlisted(state);
            }
            None => {
                tracing::error!("the thread opening the downloads folder ended without word");
                self.refuse(ui::ToolRefusal::Thread);
            }
        }
    }

    fn follow_reading(&self) {
        let (search, outcome) = match &self.0.borrow().reading {
            Reading::Running { search, .. } => match search.wait(Duration::ZERO) {
                Some(outcome) => (Arc::clone(search), outcome),
                None => return,
            },
            _ => return,
        };
        match (outcome, search.report()) {
            (Outcome::Complete, Some(report)) => {
                tracing::info!(?outcome, "reading of the downloads folder ended");
                self.show_report(&search, report);
            }
            (Outcome::Complete, None) => {
                tracing::error!("downloads folder read without a report");
                self.show_unlisted(ui::DownloadsState::Unreadable);
            }
            (Outcome::Cancelled, _) => {
                tracing::info!(?outcome, "reading of the downloads folder ended");
                self.show_unlisted(ui::DownloadsState::Stopped);
            }
            (Outcome::Failed, _) => {
                tracing::warn!(?outcome, "reading of the downloads folder ended");
                self.show_unlisted(ui::DownloadsState::Unreadable);
            }
        }
    }

    /// The report shown, nothing checked, or why it lists nothing.
    fn show_report(&self, search: &Arc<DownloadsSearch>, report: &DownloadsReport) {
        let before = std::mem::replace(
            &mut self.0.borrow_mut().reading,
            Reading::Shown(Arc::clone(search)),
        );
        let bin = match before {
            Reading::Running { bin, .. } => bin,
            _ => None,
        };
        let shows = if report.excluded() {
            ui::DownloadsState::Excluded
        } else if bin.is_some_and(|bin| !report.lies_on(&bin)) {
            ui::DownloadsState::OtherDisk
        } else {
            ui::DownloadsState::Read
        };
        let downloads: Vec<Facts> = if shows == ui::DownloadsState::Read {
            report.downloads().iter().map(Facts::of).collect()
        } else {
            Vec::new()
        };
        tracing::info!(
            state = ?shows,
            downloads = downloads.len(),
            unlisted = ?report.unlisted(),
            "downloads shown, nothing checked"
        );
        let found = shown(downloads.len());
        {
            let mut state = self.0.borrow_mut();
            state.checked = vec![false; downloads.len()];
            state.downloads = downloads;
            state.stop_timer.stop();
        }
        // The lines before the state: the page shows them at once.
        self.show_rows();
        self.with_window(|page| {
            page.set_stoppable(false);
            page.set_found(found);
            page.set_current(0);
            page.set_state(shows);
        });
    }

    /// The lines as the age and the order leave them, and what is chosen;
    /// the focus kept on its download when it is still shown.
    fn show_rows(&self) {
        let current = self.current();
        let (rows, lines, listed, picked, focused) = {
            let state = self.0.borrow();
            let focused = current.and_then(|current| state.lines.get(current).copied());
            let age = AGES.get(state.age).copied().unwrap_or(MIN_AGE);
            let lines = rows::visible(&state.downloads, age, state.read_at, state.sort);
            // One instant for every line: none says today, another
            // yesterday.
            let now = (state.seams.now)();
            let rows = rows::lines(
                &state.downloads,
                &state.checked,
                &lines,
                state.language,
                |at| crate::dashboard::moment_of_time(at, now, &state.seams.zone),
            );
            let listed = totals(&lines, &lines, |rank| state.on_disk(rank));
            let picked = totals(&chosen(&state.checked), &lines, |rank| state.on_disk(rank));
            (rows, lines, listed, picked, focused)
        };
        let kept_focus = focused.and_then(|rank| lines.iter().position(|&line| line == rank));
        let model = Rc::clone(&self.0.borrow().row_model);
        crate::shown::show(&model, rows);
        let (age, sort) = {
            let mut state = self.0.borrow_mut();
            state.lines = lines;
            (state.age, state.sort)
        };
        self.with_window(|page| {
            page.set_age(shown(age));
            page.set_sort(sort.column);
            page.set_descending(sort.descending);
            page.set_rows_size(size(listed.bytes));
            page.set_current(shown(kept_focus.unwrap_or(0)));
            // A refusal of the file manager speaks of the download it was
            // asked for: another on the line, it is no more.
            if kept_focus.is_none() {
                page.set_open_refused(false);
            }
            page.set_chosen_size(size(picked.bytes));
            page.set_chosen(shown(picked.count));
            page.set_chosen_hidden(shown(picked.hidden));
        });
    }

    /// The rank of the download line `index` shows.
    fn rank_at(&self, index: usize) -> Option<usize> {
        self.0.borrow().lines.get(index).copied()
    }

    /// Whether the choices may change: never while the confirmation is open
    /// (what it names goes) nor during a move (what goes is already taken).
    fn choosing(&self) -> bool {
        let state = self.0.borrow();
        let free = state.moving.is_none() && state.confirming.is_none();
        if !free {
            tracing::debug!(
                moving = state.moving.is_some(),
                confirming = state.confirming.is_some(),
                "choices frozen"
            );
        }
        free
    }

    fn toggle(&self, index: usize) {
        if !self.choosing() {
            return;
        }
        let Some(rank) = self.rank_at(index) else {
            tracing::warn!(index, "no download on this line: no box changes");
            return;
        };
        if let Some(check) = self.0.borrow_mut().checked.get_mut(rank) {
            *check = !*check;
        }
        self.show_rows();
    }

    fn deselect_all(&self) {
        if !self.choosing() {
            return;
        }
        self.0.borrow_mut().checked.fill(false);
        tracing::info!("every download unchecked");
        self.show_rows();
    }

    /// Sets the age or the order as `change` does, and says what they show.
    fn arrange(&self, change: impl FnOnce(&mut State)) {
        if !self.choosing() {
            return;
        }
        change(&mut self.0.borrow_mut());
        self.show_rows();
        let state = self.0.borrow();
        tracing::info!(
            age = ?AGES.get(state.age),
            sort = ?state.sort,
            shown = state.lines.len(),
            downloads = state.downloads.len(),
            "age or order of the downloads changed"
        );
    }

    fn filter_age(&self, rank: usize) {
        if rank >= AGES.len() {
            tracing::warn!(rank, "no such age: the filter stays");
            return;
        }
        self.arrange(|state| state.age = rank);
    }

    fn sort_by(&self, column: ui::DownloadsSort) {
        self.arrange(|state| state.sort = state.sort.clicked(column));
    }

    /// Shows the download of line `index`, if it is still what was read: a
    /// file in its folder, a folder opened.
    fn open(&self, index: usize) {
        let Some(rank) = self.rank_at(index) else {
            tracing::warn!(index, "no download on this line: none shown");
            return;
        };
        let search = self.0.borrow().shown();
        let Some(download) = search
            .as_ref()
            .and_then(|search| search.report())
            .and_then(|report| report.downloads().get(rank))
        else {
            tracing::warn!(rank, "no download of this rank: none shown");
            return;
        };
        let request = OpenRequest {
            path: download.path().to_path_buf(),
            folder: matches!(
                download.content(),
                okapi_tools::downloads::Content::Folder { .. }
            ),
            expected: Some(download.identity()),
        };
        self.ask_file_manager(&request, Some(rank));
    }

    /// Opens the downloads folder itself, which the trash does not take
    /// from.
    fn open_folder(&self) {
        let search = self.0.borrow().shown();
        let Some(report) = search.as_ref().and_then(|search| search.report()) else {
            tracing::warn!("no folder read: none opened");
            return;
        };
        let request = OpenRequest {
            path: report.folder().to_path_buf(),
            folder: true,
            expected: None,
        };
        self.ask_file_manager(&request, None);
    }

    /// Asks the file manager to show `request`; a refusal is said on the
    /// download it was asked for only (`rank`), wherever the age or the
    /// order put it since.
    fn ask_file_manager(&self, request: &OpenRequest, rank: Option<usize>) {
        let (calls, open) = {
            let state = self.0.borrow();
            (state.calls.clone(), Rc::clone(&state.seams.open))
        };
        if calls.awaiting() {
            tracing::debug!("a call to the file manager already awaited: none asked");
            return;
        }
        // Said first: the answer may come at once, and say a refusal.
        self.with_window(|page| {
            page.set_opening(true);
            page.set_open_refused(false);
        });
        let weak = Rc::downgrade(&self.0);
        calls.ask(&open, request, move |opened| {
            if let Some(state) = weak.upgrade() {
                let screen = Self(state);
                let same = rank.is_none()
                    || screen.current().and_then(|current| screen.rank_at(current)) == rank;
                screen.with_window(|page| {
                    page.set_opening(false);
                    page.set_open_refused(same && opened == Some(false));
                });
            }
        });
    }

    /// The confirmation, naming what is chosen: that, and nothing else,
    /// goes when it is confirmed.
    fn ask_confirmation(&self) {
        if !self.choosing() {
            return;
        }
        let said = {
            let mut state = self.0.borrow_mut();
            let ranks = rows::largest_first(&state.downloads, chosen(&state.checked));
            if ranks.is_empty() {
                tracing::debug!("nothing checked: no confirmation asked");
                return;
            }
            tracing::info!(downloads = ranks.len(), "confirmation asked");
            let said = rows::confirmed(&state.downloads, &ranks, &state.lines);
            state.confirming = Some(ranks);
            said
        };
        let model = Rc::clone(&self.0.borrow().confirmed_model);
        crate::shown::show(&model, said.named);
        self.with_window(|page| {
            page.set_confirmed_more(shown(said.more));
            page.set_confirmed_more_hidden(shown(said.more_hidden));
            page.set_confirming(true);
        });
    }

    fn cancel_confirmation(&self) {
        tracing::info!("confirmation cancelled");
        self.0.borrow_mut().confirming = None;
        self.with_window(|page| page.set_confirming(false));
    }

    /// Moves the downloads the confirmation named to the trash on a thread
    /// of its own: each is read again there (invariant 7).
    fn confirm(&self) {
        self.with_window(|page| page.set_confirming(false));
        let Some(ranks) = self.0.borrow_mut().confirming.take() else {
            tracing::warn!("a confirmation never asked refused");
            return;
        };
        let Some(search) = self.0.borrow().shown() else {
            tracing::warn!("a confirmation without a list refused");
            return;
        };
        let read = Rc::clone(&self.0.borrow().exclusions);
        let exclusions = match settings_paths(&read) {
            Ok(paths) => paths,
            Err(refusal) => {
                self.with_window(|page| page.set_refused(refusal));
                return;
            }
        };
        let Some(report) = search.report() else {
            tracing::error!("a confirmation without its report: nothing moved");
            return;
        };
        let ids: Vec<DownloadId> = ranks
            .iter()
            .filter_map(|&rank| report.downloads().get(rank))
            .map(Download::id)
            .collect();
        let going = {
            let state = self.0.borrow();
            totals(&ranks, &state.lines, |rank| state.on_disk(rank))
        };
        tracing::info!(
            downloads = ids.len(),
            bytes = going.bytes,
            hidden_by_filter = going.hidden,
            "move to the trash confirmed"
        );
        let trash = Arc::clone(&self.0.borrow().seams.trash);
        let (sender, receiver) = mpsc::channel();
        let moved = Arc::clone(&search);
        let spawned = std::thread::Builder::new()
            .name("okapi-downloads-trash".to_owned())
            .spawn(move || {
                // The screen gone: the move ended all the same, each
                // download traced where it was moved or kept.
                let _ = sender.send(move_to_trash(&moved, &ids, exclusions, &trash));
            });
        match spawned {
            Ok(_) => {
                self.0.borrow_mut().moving = Some(Moving { receiver, search });
                self.with_window(|page| {
                    page.set_refused(ui::ToolRefusal::None);
                    page.set_trashing(true);
                });
                self.watch();
            }
            Err(error) => {
                tracing::error!(%error, "no thread to move downloads to the trash");
                self.with_window(|page| page.set_refused(ui::ToolRefusal::Thread));
            }
        }
    }

    fn take_receipt(&self) {
        let received = match &self.0.borrow().moving {
            Some(moving) => match moving.receiver.try_recv() {
                Ok(receipt) => Some(receipt),
                Err(TryRecvError::Disconnected) => None,
                Err(TryRecvError::Empty) => return,
            },
            None => return,
        };
        let Some(moving) = self.0.borrow_mut().moving.take() else {
            return;
        };
        self.with_window(|page| page.set_trashing(false));
        match received {
            Some(Ok(receipt)) => self.show_receipt(&moving.search, &receipt),
            // Traced where it was met: nothing moved.
            Some(Err(refusal)) => self.with_window(|page| page.set_refused(refusal)),
            // Some may be in the trash already: the report no longer says
            // what is where.
            None => {
                tracing::error!("the thread moving downloads ended without word");
                self.refuse(ui::ToolRefusal::Interrupted);
            }
        }
    }

    fn show_receipt(&self, search: &DownloadsSearch, receipt: &TrashReceipt) {
        let Some(report) = search.report() else {
            tracing::error!("a receipt without its report: nothing said");
            self.refuse(ui::ToolRefusal::Interrupted);
            return;
        };
        let said = rows::receipt(report, receipt);
        let at = {
            let state = self.0.borrow();
            let now = (state.seams.now)();
            crate::dashboard::moment(now.as_second(), now, &state.seams.zone).unwrap_or_default()
        };
        crate::shown::show(&self.0.borrow().kept_model, said.kept);
        self.with_window(|page| {
            page.set_trashed(shown(said.trashed));
            page.set_moved(shown(said.trashed + said.unchecked));
            page.set_moved_size(size(said.moved_bytes));
            page.set_trashed_at(at);
        });
        // What was read is no more: « Actualiser » reads it again.
        self.show_unlisted(ui::DownloadsState::Receipt);
    }

    /// Lets the reading go: it stops, its thread ends on its own.
    fn give_up(&self) {
        let calls = {
            let mut state = self.0.borrow_mut();
            match std::mem::replace(&mut state.reading, Reading::Idle) {
                Reading::Running { search, .. } | Reading::Shown(search) => search.cancel(),
                Reading::Opening(_) | Reading::Idle => {}
            }
            state.downloads.clear();
            state.checked.clear();
            state.confirming = None;
            state.stop_timer.stop();
            state.calls.clone()
        };
        calls.forget();
        self.show_rows();
        self.with_window(|page| {
            page.set_found(0);
            page.set_stoppable(false);
            page.set_opening(false);
            page.set_open_refused(false);
            page.set_confirming(false);
        });
    }

    fn stop(&self) {
        let search = match &self.0.borrow().reading {
            Reading::Opening(_) => None,
            Reading::Running { search, .. } => Some(Arc::clone(search)),
            Reading::Idle | Reading::Shown(_) => return,
        };
        tracing::info!(
            opened = search.is_some(),
            "reading of the downloads folder stopped by the user"
        );
        if let Some(search) = search {
            search.cancel();
            self.read();
        } else {
            self.show_unlisted(ui::DownloadsState::Stopped);
        }
    }

    /// The window closes: the reading stops; a move to the trash is waited
    /// for a little.
    pub fn shut_down(&self) {
        let moving = {
            let mut state = self.0.borrow_mut();
            if let Reading::Running { search, .. } | Reading::Shown(search) =
                std::mem::replace(&mut state.reading, Reading::Idle)
            {
                search.cancel();
            }
            state.moving.take()
        };
        if let Some(moving) = moving {
            crate::user_files::wait_at_closing(&moving.receiver, "downloads");
        }
    }
}

// Windows on real folders: Linux only, as the reading's descriptors.
#[cfg(test)]
#[cfg(target_os = "linux")]
mod tests;
