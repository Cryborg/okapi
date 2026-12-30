//! The trash screen: every trash of the user's read by
//! `okapi_tools::trash_bin` on a thread of its own each time the page shows,
//! what they hold with its search, order and boxes (`rows`), and what is
//! checked put back where it was, or the entry with the focus in a folder the
//! user chooses, on a thread of its own too: both may wait for a cleaning of
//! a trash to end. An entry is restored only by its
//! identifier in the report kept (invariant 1), and a box follows its entry,
//! never its line. Nothing is ever deleted here.

mod rows;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use okapi_tools::trash_bin::{
    BinItemId, BinReport, Places, ReadError, RestoreReceipt, RestoreResult, read, restore,
    restore_into,
};
use slint::{ComponentHandle as _, ModelRc, VecModel};

use crate::disk_usage::READ_EVERY;
use crate::folder_chooser::{ChooseFolder, Chosen, choose_folder};
use crate::shown::{DEFAULT_ROOM, shown};
use crate::sorting::Sorting;
use crate::ui;
use rows::{Entry, Outcomes, Sort, View};

type ReadTrashes = Arc<dyn Fn() -> Result<BinReport, ReadError> + Send + Sync>;
type Restore = Arc<dyn Fn(&BinReport, &[BinItemId]) -> RestoreReceipt + Send + Sync>;
type RestoreInto = Arc<dyn Fn(&BinReport, BinItemId, &Path) -> RestoreResult + Send + Sync>;

/// How the screen reads the trashes and restores what they hold: the
/// system's, or a test's.
#[derive(Clone)]
pub struct TrashBinSeams {
    pub home: Option<PathBuf>,
    pub read: ReadTrashes,
    pub restore: Restore,
    pub restore_into: RestoreInto,
    pub choose_folder: ChooseFolder,
    pub now: fn() -> Timestamp,
    pub zone: TimeZone,
}

impl std::fmt::Debug for TrashBinSeams {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TrashBinSeams")
            .field("home", &self.home)
            .finish_non_exhaustive()
    }
}

impl TrashBinSeams {
    /// The trashes of the session, whose home folder is `home`.
    pub fn system(home: Option<PathBuf>) -> Self {
        Self {
            home,
            // The volumes and the mounts as they are at each reading.
            read: Arc::new(|| read(&Places::of_the_session()?)),
            restore: Arc::new(restore),
            restore_into: Arc::new(restore_into),
            choose_folder: Rc::new(choose_folder),
            now: Timestamp::now,
            zone: crate::dashboard::system_zone(),
        }
    }
}

/// Seams reading no trash, for the other screens' tests.
#[cfg(test)]
pub fn inert() -> TrashBinSeams {
    TrashBinSeams {
        home: None,
        read: Arc::new(|| Err(ReadError::NoDataFolder)),
        restore: Arc::new(restore),
        restore_into: Arc::new(restore_into),
        choose_folder: Rc::new(|_, done| done(Chosen::Unavailable)),
        now: Timestamp::now,
        zone: TimeZone::UTC,
    }
}

/// What a reading brings back.
struct Found {
    report: BinReport,
    /// The home folder where it really is, as the origins are.
    home: Option<PathBuf>,
}

fn find(home: Option<PathBuf>, read: &ReadTrashes) -> Result<Found, ReadError> {
    let report = read()?;
    let home = home.map(|home| {
        home.canonicalize().unwrap_or_else(|error| {
            tracing::warn!(?home, %error, "home folder not resolved: folders shown whole");
            home
        })
    });
    Ok(Found { report, home })
}

struct State {
    window: slint::Weak<ui::AppWindow>,
    seams: TrashBinSeams,
    reading: Option<Receiver<Result<Found, ReadError>>>,
    restoring: Option<Receiver<Outcomes>>,
    /// The folder chooser is open for an entry of `report`, which stays.
    choosing: bool,
    /// The last reading, which alone knows the identifiers of `entries`.
    report: Option<Arc<BinReport>>,
    /// Those of the report not restored since, in its order.
    entries: Vec<Entry>,
    sort: Sort,
    /// The rank of the entry each line shows.
    lines: Vec<usize>,
    /// The characters a line's folder may take.
    room: usize,
    row_model: Rc<VecModel<ui::TrashBinRow>>,
    /// Whether the page shows.
    on_page: bool,
    /// What the last restoration did was told while another page showed.
    unseen: bool,
    timer: slint::Timer,
}

/// The trash screen.
#[derive(Clone)]
pub struct TrashBinScreen(Rc<RefCell<State>>);

impl std::fmt::Debug for TrashBinScreen {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TrashBinScreen")
            .finish_non_exhaustive()
    }
}

impl TrashBinScreen {
    pub fn attach(window: &ui::AppWindow, seams: TrashBinSeams) -> Self {
        let state = State {
            window: window.as_weak(),
            seams,
            reading: None,
            restoring: None,
            choosing: false,
            report: None,
            entries: Vec::new(),
            sort: Sorting::by(ui::TrashBinSort::Deleted),
            lines: Vec::new(),
            room: DEFAULT_ROOM,
            row_model: Rc::new(VecModel::default()),
            on_page: false,
            unseen: false,
            timer: slint::Timer::default(),
        };
        let page = window.global::<ui::TrashBin>();
        page.set_rows(ModelRc::from(Rc::clone(&state.row_model)));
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
        page.on_toggle_all(on(Self::toggle_all));
        page.on_searched(on(Self::searched));
        page.on_restore(on(Self::restore));
        page.on_restore_into(on(Self::restore_into));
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
        page.on_path_room(with_index(Self::path_room));
        let weak = Rc::downgrade(&screen.0);
        page.on_sort_by(move |column| {
            if let Some(state) = weak.upgrade() {
                Self(state).sort_by(column);
            }
        });
        screen
    }

    fn with_window(&self, show: impl FnOnce(&ui::TrashBin<'_>)) {
        let window = self.0.borrow().window.upgrade();
        if let Some(window) = window {
            show(&window.global::<ui::TrashBin>());
        }
    }

    /// Follows the page shown: the trashes are read each time it shows,
    /// unless a box is checked, something is under way, or a restoration
    /// ended while another page showed.
    pub fn page_shown(&self, page: ui::Page) {
        let kept = {
            let mut state = self.0.borrow_mut();
            state.on_page = page == ui::Page::TrashBin;
            if !state.on_page {
                return;
            }
            std::mem::take(&mut state.unseen)
                || state.reading.is_some()
                || state.restoring.is_some()
                || state.choosing
                || state.entries.iter().any(|entry| entry.checked)
        };
        tracing::info!(read_again = !kept, "trash screen opened");
        if !kept {
            self.refresh();
        }
    }

    /// Reads the trashes again: the search and the order stay, the boxes do
    /// not (the identifiers are new).
    fn refresh(&self) {
        if self.restoring() || self.choosing() || self.0.borrow().reading.is_some() {
            return;
        }
        let (home, read) = {
            let mut state = self.0.borrow_mut();
            state.entries.clear();
            state.report = None;
            (state.seams.home.clone(), Arc::clone(&state.seams.read))
        };
        self.show_rows(None);
        self.with_window(|page| {
            page.set_told(false);
            page.set_state(ui::TrashBinState::Reading);
        });
        let (sender, receiver) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("okapi-trash-read".to_owned())
            .spawn(move || {
                // The screen gone: nothing was changed.
                let _ = sender.send(find(home, &read));
            });
        match spawned {
            Ok(_) => {
                self.0.borrow_mut().reading = Some(receiver);
                self.watch();
            }
            Err(error) => {
                tracing::error!(%error, "no thread to read the trashes");
                self.with_window(|page| page.set_state(ui::TrashBinState::Unreadable));
            }
        }
    }

    fn watch(&self) {
        let weak = Rc::downgrade(&self.0);
        self.0
            .borrow()
            .timer
            .start(slint::TimerMode::Repeated, READ_EVERY, move || {
                if let Some(state) = weak.upgrade() {
                    Self(state).look();
                }
            });
    }

    /// One look at the reading and the restoration. Nothing left to wait
    /// for, the timer rests.
    fn look(&self) {
        self.take_found();
        self.take_outcomes();
        let state = self.0.borrow();
        if state.reading.is_none() && state.restoring.is_none() {
            state.timer.stop();
        }
    }

    fn take_found(&self) {
        let taken = match self.0.borrow().reading.as_ref().map(Receiver::try_recv) {
            Some(Ok(found)) => Some(found),
            Some(Err(TryRecvError::Disconnected)) => None,
            Some(Err(TryRecvError::Empty)) | None => return,
        };
        self.0.borrow_mut().reading = None;
        let found = match taken {
            Some(Ok(found)) => found,
            unread => {
                if let Some(Err(error)) = unread {
                    tracing::warn!(%error, "trashes not read");
                } else {
                    tracing::error!("the thread reading the trashes ended without word");
                }
                self.with_window(|page| page.set_state(ui::TrashBinState::Unreadable));
                return;
            }
        };
        {
            let mut state = self.0.borrow_mut();
            state.entries = found
                .report
                .items()
                .iter()
                .map(|item| Entry::of(item, found.home.as_deref()))
                .collect();
            state.report = Some(Arc::new(found.report));
        }
        // The lines before the state: the page shows them at once.
        self.show_rows(None);
        self.show_listed();
    }

    /// The list, or that the trash is empty.
    fn show_listed(&self) {
        let shows = if self.0.borrow().entries.is_empty() {
            ui::TrashBinState::Empty
        } else {
            ui::TrashBinState::Read
        };
        self.with_window(|page| page.set_state(shows));
    }

    /// The rank of the entry of the line with the focus.
    fn focused(&self) -> Option<usize> {
        let mut current = None;
        self.with_window(|page| current = usize::try_from(page.get_current()).ok());
        self.0.borrow().lines.get(current?).copied()
    }

    /// The lines as the search and the order leave them, and what is
    /// chosen; the focus on the entry `focused`, the first line when none
    /// shows it.
    fn show_rows(&self, focused: Option<usize>) {
        let mut search = String::new();
        self.with_window(|page| search = page.get_search().into());
        let (rows, model) = {
            let mut state = self.0.borrow_mut();
            state.lines = rows::visible(&state.entries, &search, state.sort);
            let view = View {
                room: state.room,
                // One instant for every line: none says today, another
                // yesterday.
                now: (state.seams.now)(),
                zone: &state.seams.zone,
            };
            let rows = rows::lines(&state.entries, &state.lines, &view);
            (rows, Rc::clone(&state.row_model))
        };
        crate::shown::show(&model, rows);
        let state = self.0.borrow();
        let at = focused.and_then(|rank| state.lines.iter().position(|&line| line == rank));
        let listed: Vec<&Entry> = state
            .lines
            .iter()
            .map(|&rank| &state.entries[rank])
            .filter(|entry| entry.restorable)
            .collect();
        let checked = listed.iter().filter(|entry| entry.checked).count();
        let chosen = state.entries.iter().filter(|entry| entry.checked).count();
        let (checkable, sort) = (listed.len(), state.sort);
        drop(state);
        self.with_window(|page| {
            page.set_sort(sort.column);
            page.set_descending(sort.descending);
            page.set_current(shown(at.unwrap_or(0)));
            page.set_checkable(checkable > 0);
            page.set_some_checked(checked > 0);
            page.set_all_checked(checkable > 0 && checked == checkable);
            page.set_chosen(shown(chosen));
            page.set_chosen_hidden(shown(chosen - checked));
        });
    }

    /// Whether a restoration runs: what goes is already taken, no choice
    /// changes.
    fn restoring(&self) -> bool {
        self.0.borrow().restoring.is_some()
    }

    fn choosing(&self) -> bool {
        self.0.borrow().choosing
    }

    /// Changes the list as `change` does, the focus kept on its entry.
    fn arrange(&self, change: impl FnOnce(&mut State)) {
        if self.restoring() {
            tracing::debug!("a restoration runs: the list stays as it is");
            return;
        }
        let focused = self.focused();
        change(&mut self.0.borrow_mut());
        self.show_rows(focused);
    }

    fn toggle(&self, index: usize) {
        self.arrange(|state| {
            let Some(&rank) = state.lines.get(index) else {
                tracing::warn!(index, "no entry on this line: no box changes");
                return;
            };
            let entry = &mut state.entries[rank];
            if entry.restorable {
                entry.checked = !entry.checked;
            }
        });
    }

    /// Checks every line shown that can be, or unchecks them once all are.
    fn toggle_all(&self) {
        self.arrange(|state| {
            let State { lines, entries, .. } = state;
            let check = lines
                .iter()
                .any(|&rank| entries[rank].restorable && !entries[rank].checked);
            for &rank in lines.iter() {
                entries[rank].checked = check && entries[rank].restorable;
            }
            tracing::info!(
                check,
                lines = lines.len(),
                "every line shown checked or not"
            );
        });
    }

    fn sort_by(&self, column: ui::TrashBinSort) {
        self.arrange(|state| {
            state.sort = state.sort.clicked(column);
            tracing::info!(sort = ?state.sort, "order of the trash changed");
        });
    }

    fn searched(&self) {
        self.arrange(|_| {});
        // Never the text searched.
        tracing::debug!(lines = self.0.borrow().lines.len(), "trash searched");
    }

    fn path_room(&self, room: usize) {
        if self.0.borrow().room == room {
            return;
        }
        self.0.borrow_mut().room = room;
        let focused = self.focused();
        self.show_rows(focused);
    }

    /// Puts what is checked back where it was, on a thread of its own: it
    /// may wait for a cleaning of a trash to end.
    fn restore(&self) {
        if self.restoring() || self.choosing() {
            return;
        }
        let (report, ids, restore) = {
            let state = self.0.borrow();
            let ids: Vec<BinItemId> = state
                .entries
                .iter()
                .filter(|entry| entry.checked)
                .map(|entry| entry.id)
                .collect();
            let Some(report) = state.report.clone().filter(|_| !ids.is_empty()) else {
                tracing::warn!("nothing checked: nothing restored");
                return;
            };
            (report, ids, Arc::clone(&state.seams.restore))
        };
        tracing::info!(entries = ids.len(), "restoration asked");
        self.run(move || rows::outcomes(&restore(&report, &ids)));
    }

    /// Puts the entry with the focus in a folder the user chooses: the same
    /// entry whatever changes in the list meanwhile.
    fn restore_into(&self) {
        if self.restoring() || self.choosing() {
            return;
        }
        let asked = self.focused().and_then(|rank| {
            let state = self.0.borrow();
            Some((state.report.clone()?, state.entries.get(rank)?.id))
        });
        let Some((report, id)) = asked else {
            tracing::warn!("no entry with the focus: no folder asked for");
            return;
        };
        let choose = Rc::clone(&self.0.borrow().seams.choose_folder);
        self.0.borrow_mut().choosing = true;
        let mut title = String::new();
        self.with_window(|page| {
            page.set_placing(true);
            title = page.get_chooser_title().into();
        });
        tracing::info!("folder asked for an entry of the trash");
        let screen = self.clone();
        choose(
            title,
            Box::new(move |chosen| {
                screen.0.borrow_mut().choosing = false;
                match chosen {
                    Chosen::Folder(folder) => {
                        let restore_into = Arc::clone(&screen.0.borrow().seams.restore_into);
                        screen.run(move || {
                            rows::outcome_there(id, restore_into(&report, id, &folder))
                        });
                    }
                    Chosen::Cancelled => screen.with_window(|page| page.set_placing(false)),
                    Chosen::Unavailable => {
                        screen
                            .show_outcomes(&Outcomes::from([(id, Some(ui::TrashBinWhy::Chooser))]));
                        screen.with_window(|page| page.set_placing(false));
                    }
                }
            }),
        );
    }

    /// Runs `restoration` on a thread of its own.
    fn run(&self, restoration: impl FnOnce() -> Outcomes + Send + 'static) {
        let (sender, receiver) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("okapi-trash-restore".to_owned())
            .spawn(move || {
                // The screen gone: the restoration ended all the same, each
                // entry traced where it was restored or kept.
                let _ = sender.send(restoration());
            });
        match spawned {
            Ok(_) => {
                self.0.borrow_mut().restoring = Some(receiver);
                self.with_window(|page| {
                    page.set_told(false);
                    page.set_restoring(true);
                });
                self.watch();
            }
            Err(error) => {
                tracing::error!(%error, "no thread to restore from the trash");
                self.with_window(|page| page.set_placing(false));
                self.tell(0, 0);
            }
        }
    }

    fn take_outcomes(&self) {
        let received = match self.0.borrow().restoring.as_ref().map(Receiver::try_recv) {
            Some(Ok(outcomes)) => Some(outcomes),
            Some(Err(TryRecvError::Disconnected)) => None,
            Some(Err(TryRecvError::Empty)) | None => return,
        };
        self.0.borrow_mut().restoring = None;
        let ended = |page: &ui::TrashBin<'_>| {
            page.set_restoring(false);
            page.set_placing(false);
        };
        if let Some(outcomes) = received {
            self.show_outcomes(&outcomes);
            self.with_window(ended);
        } else {
            // Some may be back already: the trashes say it.
            tracing::error!("the thread restoring from the trash ended without word");
            self.with_window(ended);
            self.refresh();
        }
    }

    /// What is back leaves the list, the line with the focus staying where it
    /// was; what stayed says why, the first of it with the focus, the search
    /// cleared when it hides some.
    fn show_outcomes(&self, outcomes: &Outcomes) {
        let focused = self.focused().map(|rank| self.0.borrow().entries[rank].id);
        let mut line = 0;
        self.with_window(|page| line = page.get_current());
        rows::settle(&mut self.0.borrow_mut().entries, outcomes);
        let stayed = |id: &BinItemId| matches!(outcomes.get(id), Some(Some(_)));
        let left = outcomes.keys().filter(|id| stayed(id)).count();
        let rank = {
            let state = self.0.borrow();
            state
                .entries
                .iter()
                .position(|entry| Some(entry.id) == focused)
        };
        self.show_rows(rank);
        if rank.is_none() {
            let last = self.0.borrow().lines.len().saturating_sub(1);
            self.with_window(|page| page.set_current(line.min(shown(last))));
        }
        if left > 0 {
            let lines_left = || -> Vec<usize> {
                let state = self.0.borrow();
                let ids = state.lines.iter().map(|&rank| state.entries[rank].id);
                ids.enumerate()
                    .filter(|(_, id)| stayed(id))
                    .map(|(line, _)| line)
                    .collect()
            };
            if lines_left().len() < left {
                self.with_window(|page| page.set_search("".into()));
                self.show_rows(None);
            }
            let first = lines_left().first().copied().unwrap_or(0);
            self.with_window(|page| page.set_current(shown(first)));
        }
        self.tell(outcomes.len() - left, left);
        self.show_listed();
    }

    fn tell(&self, restored: usize, left: usize) {
        {
            let mut state = self.0.borrow_mut();
            state.unseen = !state.on_page;
        }
        self.with_window(|page| {
            page.set_restored(shown(restored));
            page.set_left(shown(left));
            page.set_told(true);
        });
    }

    /// The window closes: a restoration is waited for a little.
    pub fn shut_down(&self) {
        let restoring = self.0.borrow_mut().restoring.take();
        if let Some(restoring) = restoring {
            crate::user_files::wait_at_closing(&restoring, "restoration");
        }
    }
}

// Windows on real folders: Linux only, as the reading's descriptors.
#[cfg(test)]
#[cfg(target_os = "linux")]
mod tests;
