//! The Home page: the widgets of the layout kept (or the default one) in a
//! grid, fed by the dashboard's sampler while the page is shown, and the
//! summary of the last analysis the cleaner kept.

mod catalog;
mod editing;
mod layout;

use std::cell::RefCell;
use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use okapi_store::{
    DashboardLayout, DashboardWidget, History, LastAnalysis, LastCleaning, WidgetSize,
};
use okapi_tools::monitor::{
    ApplicationName, Applications, Command, MemoryStatus, ProcessorReading, Sample, Source,
    SystemReading, Unavailable, Volume, VolumeKind, VolumeName, VolumeSpace, nearly_full,
};
use slint::{ComponentHandle as _, Model as _, ModelRc, VecModel};

use crate::curve::{CURVE_FULL_SCALE, CURVE_READINGS, PERCENT_PER_UNIT, curve};
use crate::dates::{self, Day};
use crate::monitor::{self, MonitorScreen};
use crate::saving::{LastWrite, Saver};
use crate::shown::{show, shown, size};
use crate::ui;
use catalog::WidgetKind;
use editing::{Removed, Widgets};
use layout::{MAX_COLUMNS, place, shown as widgets_shown};

/// The thread that writes the layout.
const SAVER_NAME: &str = "okapi-dashboard-save";

/// Writes a layout; whether it is kept (the store traces why not).
pub type Write = crate::saving::Write<DashboardLayout>;

/// How long a note of what was just done stays (a widget removed, an
/// application uninstalled), unless it is held.
pub(crate) const TOAST_SHOWN_FOR: Duration = Duration::from_secs(8);
/// How often the readings sent are taken in: the fastest source reads
/// every two seconds.
const TAKE_SAMPLES_EVERY: Duration = Duration::from_millis(500);
/// The curve's scale while every percent said fits under it; beyond, the
/// whole of it.
const CURVE_LOW_SCALE: i32 = 50;
/// A use (0 to 1) in percents; a load average in hundredths.
const HUNDREDTHS_PER_UNIT: i32 = 100;
/// The volumes the small Disques widget names, the fullest first.
const FULLEST_SHOWN: usize = 2;
const PERCENT: u128 = 100;
const SECONDS_PER_DAY: u64 = 86_400;
const SECONDS_PER_HOUR: u64 = 3600;
const SECONDS_PER_MINUTE: u64 = 60;

/// What the page reads and whom it tells what to read.
pub struct DashboardSeams {
    /// Where the layout is kept; none when no directory is known.
    pub config_directory: Option<PathBuf>,
    /// Where the summary of the last analysis is kept (the cleaner's own).
    pub state_directory: Option<PathBuf>,
    /// The zone instants are said in.
    pub zone: TimeZone,
    /// The clock instants are said from (today, yesterday).
    pub now: fn() -> Timestamp,
    /// Where the commands go: the sampler, in the application.
    pub commands: Box<dyn Fn(Command)>,
    /// What it reads; cut off, every reading is unavailable.
    pub samples: Receiver<Sample>,
    /// How the layout is kept; none when there is nowhere to keep it.
    pub save: Option<Write>,
}

impl std::fmt::Debug for DashboardSeams {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DashboardSeams")
            .field("config_directory", &self.config_directory)
            .field("state_directory", &self.state_directory)
            .finish_non_exhaustive()
    }
}

/// The summary of the last analysis, as the page knows it.
#[derive(Debug, Clone, Copy)]
enum Summary {
    Missing,
    Kept {
        summary: LastAnalysis,
        made: Made,
    },
    /// Unreadable, or where it is kept unknown.
    Unreadable,
}

/// Where a summary kept comes from.
#[derive(Debug, Clone, Copy)]
enum Made {
    /// An analysis of this session: nothing came after it unseen.
    ThisSession,
    /// An earlier launch, and whether the history says a cleaning came
    /// since.
    Earlier { outdated: bool },
}

/// The cleanings of this session after the summary: what they freed when
/// their receipts say (none as soon as a thread died), and when, for one
/// alone.
#[derive(Debug, Clone, Copy)]
struct Cleaned {
    freed: Option<u64>,
    at: Option<i64>,
}

/// What the sampler is told to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reading {
    Layout,
    VolumesAlone,
    Monitor,
}

struct State {
    window: slint::Weak<ui::AppWindow>,
    seams: DashboardSeams,
    summary: Summary,
    cleaned: Option<Cleaned>,
    /// The last cleaning the history keeps, read as the page is shown and
    /// after a cleaning of this session; none when there is none, or it
    /// cannot be read or said.
    last_cleaning: Option<LastCleaning>,
    system: Option<SystemReading>,
    volumes: Option<Result<Vec<Volume>, Unavailable>>,
    memory: Option<Result<MemoryStatus, Unavailable>>,
    /// The last list read: they are read less often than the memory.
    applications: Option<Result<Applications, Unavailable>>,
    rows: Rows,
    /// The widgets shown, in order, each at its size.
    widgets: Widgets,
    /// One row a widget, for as long as it is there: Slint keeps its
    /// element, and the focus in it.
    cells: Rc<VecModel<ui::WidgetCell>>,
    watched: BTreeSet<Source>,
    /// What the sampler is told to read: the layout's sources, the volumes
    /// alone for the disk usage screen, or the monitor's.
    reading: Reading,
    /// Given every sample while the sampler reads for it.
    monitor: MonitorScreen,
    /// In the Personnaliser mode.
    editing: bool,
    /// None when the layout cannot be kept.
    saver: Option<Saver<DashboardLayout>>,
    banners: LayoutBanners,
    /// The generation of the last focus asked for.
    focus_asked: i32,
    /// The last widget removed, while "Annuler" may put it back.
    removed: Option<Removed>,
    /// Hides the note of that removal.
    toast_timer: slint::Timer,
    /// The note has the pointer or the focus: it waits.
    toast_held: bool,
    /// A widget picked up, and where it would go.
    moving: Option<Moving>,
    processor: Option<Result<ProcessorReading, Unavailable>>,
    /// The last uses, oldest first, between 0 and 1.
    uses: VecDeque<f64>,
    /// The readings no longer reach the page.
    lost: bool,
    timer: slint::Timer,
    /// Reads what waits for an update, when it was not lately: the updates
    /// screen's own search, the widget's source.
    read_updates: Option<Rc<dyn Fn()>>,
}

/// A widget picked up: from where, and where it is shown to go.
#[derive(Debug, Clone, Copy)]
struct Moving {
    from: usize,
    to: usize,
    by_pointer: bool,
}

/// What the page says of the layout kept.
#[derive(Debug, Default)]
struct LayoutBanners {
    /// The file of the layout kept, when it could not be read at launch,
    /// named for the user to repair it. The default one is shown and no
    /// change is kept this session, as it would replace that file with the
    /// layout shown (D-10); the next launch reads it again.
    unreadable: Option<PathBuf>,
    /// The last change could not be kept.
    save_failed: bool,
}

/// The lines the widgets list, kept from one reading to the next: Slint
/// keeps a line's element while its row changes in place.
#[derive(Default)]
struct Rows {
    volumes: Rc<VecModel<ui::VolumeShown>>,
    fullest: Rc<VecModel<ui::VolumeShown>>,
    applications: Rc<VecModel<ui::ApplicationShown>>,
}

/// The Home page bound to its window.
#[derive(Clone)]
pub struct DashboardScreen(Rc<RefCell<State>>);

impl std::fmt::Debug for DashboardScreen {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DashboardScreen")
            .finish_non_exhaustive()
    }
}

impl DashboardScreen {
    /// Binds the page to `window`: the layout and the summary read, the
    /// sampler told what to follow, and paused unless the page is shown.
    pub fn attach(window: &ui::AppWindow, seams: DashboardSeams) -> Self {
        let dashboard = window.global::<ui::Dashboard>();
        let (widgets, unreadable) = read_layout(seams.config_directory.as_deref());
        let (cells, rows) = placed(&widgets);
        let cells = Rc::new(VecModel::from(cells));
        dashboard.set_cells(ModelRc::from(Rc::clone(&cells)));
        dashboard.set_rows(ModelRc::from(Rc::new(VecModel::from(rows))));
        show_list_around(&dashboard, &widgets);
        dashboard.set_curve_span(shown(CURVE_READINGS - 1));

        let watched = sources(&widgets);
        tracing::info!(widgets = ?widgets, sources = ?watched, "dashboard attached");
        (seams.commands)(Command::Watch(watched.clone()));
        let mut seams = seams;
        let saver = seams.save.take().and_then(|write| {
            Saver::start(SAVER_NAME, write)
                .inspect_err(|error| {
                    tracing::error!(%error, "dashboard layout writer not started: changes not kept");
                })
                .ok()
        });

        let summary = read_summary(seams.state_directory.as_deref());
        let screen = Self(Rc::new(RefCell::new(State {
            window: window.as_weak(),
            seams,
            summary,
            cleaned: None,
            last_cleaning: None,
            system: None,
            volumes: None,
            memory: None,
            applications: None,
            rows: Rows::default(),
            widgets,
            cells,
            watched,
            reading: Reading::Layout,
            monitor: MonitorScreen::attach(window),
            editing: false,
            saver,
            banners: LayoutBanners {
                unreadable,
                save_failed: false,
            },
            focus_asked: 0,
            removed: None,
            toast_timer: slint::Timer::default(),
            toast_held: false,
            moving: None,
            processor: None,
            uses: VecDeque::with_capacity(CURVE_READINGS),
            lost: false,
            timer: slint::Timer::default(),
            read_updates: None,
        })));
        let weak = Rc::downgrade(&screen.0);
        screen
            .0
            .borrow()
            .timer
            .start(slint::TimerMode::Repeated, TAKE_SAMPLES_EVERY, move || {
                if let Some(state) = weak.upgrade() {
                    Self(state).take_samples();
                }
            });
        screen.bind(&dashboard);
        screen.page_shown(window.get_page());
        screen
    }

    /// What a callback of one value calls: `action` on the screen, while
    /// there is one.
    fn calling<T>(&self, action: impl Fn(&Self, T) + 'static) -> impl Fn(T) + 'static {
        let weak = Rc::downgrade(&self.0);
        move |value| {
            if let Some(state) = weak.upgrade() {
                action(&Self(state), value);
            }
        }
    }

    /// Binds the page's callbacks to the screen.
    fn bind(&self, dashboard: &ui::Dashboard<'_>) {
        dashboard.on_remove(self.calling(Self::remove));
        dashboard.on_add(self.calling(|screen, kind| screen.add(catalog_kind(kind))));
        let on_call = |action: fn(&Self)| {
            let weak = Rc::downgrade(&self.0);
            move || {
                if let Some(state) = weak.upgrade() {
                    action(&Self(state));
                }
            }
        };
        dashboard.on_reset(on_call(Self::reset));
        dashboard.on_put_down(on_call(Self::put_down));
        dashboard.on_cancel_move(self.calling(|screen, why| {
            screen.cancel_by_hand(match why {
                ui::MoveCancel::Escape => "escape",
                ui::MoveCancel::FocusLost => "focus lost",
                ui::MoveCancel::Pointer => "pointer press taken away",
                ui::MoveCancel::Outside => "let go out of the list",
            });
        }));
        let weak = Rc::downgrade(&self.0);
        dashboard.on_grab(move |row, by_pointer| {
            if let Some(state) = weak.upgrade() {
                Self(state).grab(row, by_pointer);
            }
        });
        dashboard.on_move_by(self.calling(Self::move_by));
        dashboard.on_move_to_end(self.calling(Self::move_to_end));
        let weak = Rc::downgrade(&self.0);
        dashboard.on_drag_to(move |column, row, columns| {
            if let Some(state) = weak.upgrade() {
                Self(state).drag_to(f64::from(column), f64::from(row), columns);
            }
        });
        dashboard.on_undo(on_call(Self::undo));
        dashboard.on_dismiss_toast(on_call(Self::close_toast));
        dashboard.on_toast_held(self.calling(Self::hold_toast));
        dashboard.on_focus_taken(self.calling(Self::focus_taken));
        dashboard.on_customize(self.calling(Self::customize));
        let weak = Rc::downgrade(&self.0);
        dashboard.on_resize(move |row, size| {
            if let Some(state) = weak.upgrade() {
                Self(state).resize(row, store_size(size));
            }
        });
    }

    /// Enters the Personnaliser mode, or leaves it (and the note of the
    /// last removal with it, and a move under way).
    fn customize(&self, on: bool) {
        if !on {
            self.cancel_move("mode left");
        }
        {
            let mut state = self.0.borrow_mut();
            if state.editing == on {
                return;
            }
            state.editing = on;
        }
        tracing::info!(editing = on, "dashboard customizing");
        if !on {
            self.dismiss_toast();
        }
        self.show();
    }

    /// Gives the widget of `row` the size `size`.
    fn resize(&self, row: i32, size: WidgetSize) {
        if self.is_moving("resize") {
            return;
        }
        let Ok(index) = usize::try_from(row) else {
            return;
        };
        let changed = editing::resize(&mut self.0.borrow_mut().widgets, index, size);
        if changed {
            let kind = self.0.borrow().widgets[index].0;
            tracing::info!(index, ?kind, ?size, "dashboard widget resized");
            self.dismiss_toast();
            self.edited();
        }
    }

    /// Removes the widget of `row`; the focus goes to the one after it,
    /// the one before when it was the last, the mode's button when none is
    /// left.
    fn remove(&self, row: i32) {
        if self.is_moving("remove") {
            return;
        }
        let Ok(index) = usize::try_from(row) else {
            return;
        };
        let removed = {
            let mut state = self.0.borrow_mut();
            let removed = editing::remove(&mut state.widgets, index);
            if removed.is_some() {
                state.cells.remove(index);
            }
            removed
        };
        let Some(removed) = removed else {
            return;
        };
        tracing::info!(?removed, "dashboard widget removed");
        self.edited();
        self.show_toast(removed);
        let left = self.0.borrow().widgets.len();
        if left == 0 {
            self.ask_focus(0, ui::FocusPart::EmptyAdd);
        } else {
            self.ask_focus(index.min(left - 1), ui::FocusPart::Widget);
        }
    }

    /// Adds `kind` at the end, in the mode, the focus on it.
    fn add(&self, kind: WidgetKind) {
        if self.is_moving("add") {
            return;
        }
        let added = {
            let mut state = self.0.borrow_mut();
            let added = editing::add(&mut state.widgets, kind);
            if added {
                let (cells, _) = placed(&state.widgets);
                if let Some(cell) = cells.last() {
                    state.cells.push(cell.clone());
                }
            }
            added
        };
        if !added {
            return;
        }
        tracing::info!(?kind, "dashboard widget added");
        self.dismiss_toast();
        self.customize(true);
        self.edited();
        let last = self.0.borrow().widgets.len() - 1;
        self.ask_focus(last, ui::FocusPart::Widget);
    }

    /// The default dashboard again.
    fn reset(&self) {
        if self.is_moving("reset") {
            return;
        }
        let reset = {
            let mut state = self.0.borrow_mut();
            let reset = editing::reset(&mut state.widgets);
            if reset {
                let (cells, _) = placed(&state.widgets);
                state.cells.set_vec(cells);
            }
            reset
        };
        if reset {
            tracing::info!("dashboard layout reset to the default one");
            self.dismiss_toast();
            self.edited();
        }
    }

    /// Puts the widget last removed back, at its place and size.
    fn undo(&self) {
        // Asked while a widget is picked up: that one goes back first.
        self.cancel_move("undo");
        let restored = {
            let mut state = self.0.borrow_mut();
            let Some(removed) = state.removed.take() else {
                return;
            };
            state.toast_timer.stop();
            // The note goes, and what held it with it.
            state.toast_held = false;
            let restored = editing::restore(&mut state.widgets, removed);
            if restored {
                let (cells, _) = placed(&state.widgets);
                let index = removed.index.min(state.cells.row_count());
                state.cells.insert(index, cells[index].clone());
            }
            restored.then_some(removed)
        };
        let Some(removed) = restored else {
            tracing::debug!("nothing to put back: the widget came back otherwise");
            self.show();
            return;
        };
        tracing::info!(?removed, "dashboard widget put back");
        self.edited();
        let index = removed.index.min(self.0.borrow().widgets.len() - 1);
        self.ask_focus(index, ui::FocusPart::Widget);
    }

    /// Shows the note of `removed`, for a while.
    fn show_toast(&self, removed: Removed) {
        self.0.borrow_mut().removed = Some(removed);
        let held = self.0.borrow().toast_held;
        self.hold_toast(held);
        self.show();
    }

    /// The toast held stays; let go, it goes after a while.
    fn hold_toast(&self, held: bool) {
        self.0.borrow_mut().toast_held = held;
        let state = self.0.borrow();
        if held || state.removed.is_none() {
            state.toast_timer.stop();
            return;
        }
        let weak = Rc::downgrade(&self.0);
        state
            .toast_timer
            .start(slint::TimerMode::SingleShot, TOAST_SHOWN_FOR, move || {
                if let Some(state) = weak.upgrade() {
                    Self(state).dismiss_toast();
                }
            });
    }

    /// The toast closed by its button: the focus it had goes to the mode's
    /// button.
    fn close_toast(&self) {
        self.dismiss_toast();
        self.ask_focus(0, ui::FocusPart::Customize);
    }

    /// Hides the toast: "Annuler" has nothing to put back any more.
    fn dismiss_toast(&self) {
        {
            let mut state = self.0.borrow_mut();
            if state.removed.take().is_none() {
                return;
            }
            state.toast_timer.stop();
            // The note goes, and what held it with it.
            state.toast_held = false;
        }
        self.show();
    }

    /// Whether a widget is picked up: the change asked is then refused,
    /// and traced.
    fn is_moving(&self, change: &'static str) -> bool {
        let moving = self.0.borrow().moving.is_some();
        if moving {
            tracing::debug!(change, "dashboard change refused: a widget is being moved");
        }
        moving
    }

    /// Picks up the widget of `row`, by the keyboard or the pointer.
    fn grab(&self, row: i32, by_pointer: bool) {
        let Ok(from) = usize::try_from(row) else {
            return;
        };
        {
            let mut state = self.0.borrow_mut();
            let refused = if !state.editing {
                Some("not in the Personnaliser mode")
            } else if state.moving.is_some() {
                Some("a widget is being moved")
            } else if from >= state.widgets.len() {
                Some("no such widget")
            } else {
                None
            };
            if let Some(reason) = refused {
                tracing::debug!(from, reason, "dashboard widget not picked up");
                return;
            }
            state.moving = Some(Moving {
                from,
                to: from,
                by_pointer,
            });
        }
        tracing::info!(from, by_pointer, "dashboard widget picked up");
        // Its grip keeps the keys while it moves; dragged, the page does:
        // out of the list's view, the grip would lose them.
        self.ask_focus(
            from,
            if by_pointer {
                ui::FocusPart::Page
            } else {
                ui::FocusPart::Widget
            },
        );
        self.preview();
    }

    /// Shows the widget picked up `step` places further (back when below 0).
    fn move_by(&self, step: i32) {
        let target = {
            let state = self.0.borrow();
            let Some(moving) = state.moving else {
                return;
            };
            let last = state.widgets.len().saturating_sub(1);
            let to = i64::try_from(moving.to).unwrap_or(i64::MAX) + i64::from(step);
            usize::try_from(to.max(0)).unwrap_or(0).min(last)
        };
        self.show_at(target);
    }

    /// Shows the widget picked up first, or last.
    fn move_to_end(&self, last: bool) {
        let target = if last {
            self.0.borrow().widgets.len().saturating_sub(1)
        } else {
            0
        };
        self.show_at(target);
    }

    /// Shows the widget dragged where its card's centre, at `column` and
    /// `row` of a grid of `columns`, puts it.
    fn drag_to(&self, column: f64, row: f64, columns: i32) {
        let target = {
            let state = self.0.borrow();
            let Some(moving) = state.moving else {
                return;
            };
            let columns = usize::try_from(columns).unwrap_or(1).clamp(1, MAX_COLUMNS);
            editing::drop_index(&state.widgets, moving.from, (column, row), columns)
        };
        self.show_at(target);
    }

    /// Shows the widget picked up at place `to`.
    fn show_at(&self, to: usize) {
        {
            let mut state = self.0.borrow_mut();
            let Some(moving) = state.moving.as_mut() else {
                return;
            };
            if moving.to == to {
                return;
            }
            moving.to = to;
        }
        self.preview();
    }

    /// Puts the widget picked up down where it is shown: written when it
    /// moved.
    fn put_down(&self) {
        let Some(moving) = self.0.borrow_mut().moving.take() else {
            return;
        };
        let moved = {
            let mut state = self.0.borrow_mut();
            let moved = editing::move_to(&mut state.widgets, moving.from, moving.to);
            // The row itself moves; its card is drawn anew, the focus asked
            // back below.
            if moved && let Some(cell) = state.cells.row_data(moving.from) {
                state.cells.remove(moving.from);
                state.cells.insert(moving.to, cell);
            }
            moved
        };
        let kind = self
            .0
            .borrow()
            .widgets
            .get(moving.to)
            .map(|(kind, _)| *kind);
        tracing::info!(
            from = moving.from,
            to = moving.to,
            ?kind,
            "dashboard widget put down"
        );
        if moved {
            self.dismiss_toast();
            self.edited();
        } else {
            self.reposition();
            self.show();
        }
        self.ask_focus(moving.to, ui::FocusPart::Widget);
    }

    /// Puts the widget picked up back where it was (`why`): nothing
    /// written. The move given up, when there was one.
    fn cancel_move(&self, why: &'static str) -> Option<Moving> {
        let moving = self.0.borrow_mut().moving.take()?;
        tracing::info!(from = moving.from, why, "dashboard move cancelled");
        self.reposition();
        self.show();
        Some(moving)
    }

    /// The move given up from the page (`why`): a widget dragged gives the
    /// keys back to its grip.
    fn cancel_by_hand(&self, why: &'static str) {
        if let Some(moving) = self.cancel_move(why)
            && moving.by_pointer
        {
            self.ask_focus(moving.from, ui::FocusPart::Widget);
        }
    }

    /// Shows the places of the list with the widget picked up where it
    /// would go, the list itself unchanged.
    fn preview(&self) {
        {
            let state = self.0.borrow();
            let Some(moving) = state.moving else {
                return;
            };
            let preview = editing::moved(&state.widgets, moving.from, moving.to);
            let (cells, _) = placed(&preview);
            for (row, (kind, _)) in state.widgets.iter().enumerate() {
                // A widget is shown once: its kind finds it in the preview.
                let at = preview.iter().position(|(shown, _)| shown == kind);
                if let (Some(at), Some(mut cell)) = (at, state.cells.row_data(row)) {
                    cell.places = cells[at].places.clone();
                    state.cells.set_row_data(row, cell);
                }
            }
            // The tile after the list, and the rows they fill, as they
            // would be.
            if let Some(window) = state.window.upgrade() {
                show_list_around(&window.global::<ui::Dashboard>(), &preview);
            }
        }
        self.show();
    }

    /// The window took the focus asked for as `generation`: asked no more.
    fn focus_taken(&self, generation: i32) {
        let state = self.0.borrow();
        if state.focus_asked != generation {
            return;
        }
        if let Some(window) = state.window.upgrade() {
            window
                .global::<ui::Dashboard>()
                .set_focus_request(ui::FocusRequest::default());
        }
    }

    /// Asks the window to put the focus on `part` of the widget of `row`.
    fn ask_focus(&self, row: usize, part: ui::FocusPart) {
        let mut state = self.0.borrow_mut();
        state.focus_asked = state.focus_asked.wrapping_add(1).max(1);
        if let Some(window) = state.window.upgrade() {
            window
                .global::<ui::Dashboard>()
                .set_focus_request(ui::FocusRequest {
                    row: shown(row),
                    part,
                    generation: state.focus_asked,
                });
        }
    }

    /// The places of the list shown again, the sizes each widget takes
    /// kept (the same model keeps their buttons, and the focus on one).
    fn reposition(&self) {
        let state = self.0.borrow();
        let (cells, rows) = placed(&state.widgets);
        for (index, mut cell) in cells.into_iter().enumerate() {
            if let Some(shown) = state.cells.row_data(index) {
                cell.accepted = shown.accepted;
            }
            state.cells.set_row_data(index, cell);
        }
        if let Some(window) = state.window.upgrade() {
            let dashboard = window.global::<ui::Dashboard>();
            dashboard.set_rows(ModelRc::from(Rc::new(VecModel::from(rows))));
            show_list_around(&dashboard, &state.widgets);
        }
    }

    /// After a change of the list: the places shown again, the sources
    /// followed again (the updates read if their widget came), the layout
    /// kept.
    fn edited(&self) {
        self.read_updates();
        self.reposition();
        {
            let mut state = self.0.borrow_mut();
            let watched = sources(&state.widgets);
            if watched != state.watched {
                forget_newly_watched(&mut state, &watched);
                (state.seams.commands)(Command::Watch(watched.clone()));
                state.watched = watched;
            }
            let layout = layout_of(&state.widgets);
            if state.banners.unreadable.is_some() {
                tracing::warn!(
                    "dashboard layout not kept: the one there, unreadable, would be replaced"
                );
            } else {
                match state.saver.as_ref().map(|saver| saver.save(layout)) {
                    Some(true) => {}
                    Some(false) => {
                        tracing::error!("dashboard layout writer gone: changes no longer kept");
                        state.saver = None;
                        state.banners.save_failed = true;
                    }
                    None => {
                        tracing::warn!("dashboard layout not kept: no writer");
                        state.banners.save_failed = true;
                    }
                }
            }
        }
        self.show();
    }

    /// Lets the last layout handed be written, as the window closes; the
    /// readings stop, as the process may outlive the window by minutes.
    pub fn shut_down(&self) {
        (self.0.borrow().seams.commands)(Command::Pause);
        if let Some(saver) = self.0.borrow_mut().saver.as_mut() {
            saver.shut_down();
        }
    }

    /// The volumes as last read; `None` before a first reading.
    pub fn volumes(&self) -> Option<Result<Vec<Volume>, Unavailable>> {
        self.0.borrow().volumes.clone()
    }

    /// Reads what waits for an update by `read` whenever the page shows the
    /// updates widget, and now if it does: the page shown at launch is never
    /// said shown again.
    pub fn read_updates_with(&self, read: Rc<dyn Fn()>) {
        self.0.borrow_mut().read_updates = Some(read);
        self.read_updates();
    }

    /// Reads what waits for an update, when the page shows its widget.
    fn read_updates(&self) {
        let read = {
            let state = self.0.borrow();
            let shown = state
                .widgets
                .iter()
                .any(|(kind, _)| *kind == WidgetKind::Updates)
                && state
                    .window
                    .upgrade()
                    .is_some_and(|window| window.get_page() == ui::Page::Home);
            state.read_updates.clone().filter(|_| shown)
        };
        if let Some(read) = read {
            tracing::debug!("updates asked for the dashboard");
            read();
        }
    }

    /// Follows the page shown: read while the Home page is; the volumes
    /// alone while the disk usage screen is; what the monitor shows while it
    /// is; nothing else.
    pub fn page_shown(&self, page: ui::Page) {
        if page == ui::Page::DiskUsage {
            tracing::info!("disk usage shown: volumes read alone");
            {
                let mut state = self.0.borrow_mut();
                state.reading = Reading::VolumesAlone;
                // A reading made before a pause is not the space now: the
                // analysis of a volume starts from it.
                state.volumes = None;
                (state.seams.commands)(Command::Watch(BTreeSet::from([Source::Volumes])));
                (state.seams.commands)(Command::Resume);
            }
            self.customize(false);
            self.dismiss_toast();
        } else if page == ui::Page::Monitor {
            tracing::info!("monitor shown: its readings alone");
            {
                let mut state = self.0.borrow_mut();
                state.reading = Reading::Monitor;
                // Read before: not what is now.
                while state.seams.samples.try_recv().is_ok() {}
                state.monitor.shown();
                (state.seams.commands)(Command::Watch(BTreeSet::from(monitor::SOURCES)));
                (state.seams.commands)(Command::Resume);
            }
            self.customize(false);
            self.dismiss_toast();
        } else if page == ui::Page::Home {
            tracing::info!("dashboard shown: readings resumed");
            {
                let mut state = self.0.borrow_mut();
                if state.reading != Reading::Layout {
                    state.reading = Reading::Layout;
                    (state.seams.commands)(Command::Watch(state.watched.clone()));
                }
            }
            // The readings before the pause would be joined to those after
            // as if two seconds apart: the curve starts again.
            self.0.borrow_mut().uses.clear();
            (self.0.borrow().seams.commands)(Command::Resume);
            self.judge_outdated();
            self.read_last_cleaning();
            self.show();
            self.read_updates();
        } else {
            tracing::info!(?page, "dashboard hidden: readings paused");
            (self.0.borrow().seams.commands)(Command::Pause);
            self.customize(false);
            self.dismiss_toast();
        }
    }

    /// An analysis of this session made `summary` (kept, or not when it
    /// could not be written: the page still says it).
    pub fn analysis_done(&self, summary: LastAnalysis) {
        {
            let mut state = self.0.borrow_mut();
            state.summary = Summary::Kept {
                summary,
                made: Made::ThisSession,
            };
            state.cleaned = None;
        }
        self.show();
    }

    /// A cleaning ended: the summary no longer says what is left, and the
    /// volumes changed. What the cleanings since the summary freed adds up,
    /// unknown as soon as one's is.
    pub fn cleaning_done(&self, freed: Option<u64>, at: i64) {
        {
            let mut state = self.0.borrow_mut();
            let freed = freed_since(state.cleaned, freed);
            // Two cleanings or more have no one time.
            let at = state.cleaned.is_none().then_some(at);
            state.cleaned = Some(Cleaned { freed, at });
            (state.seams.commands)(Command::RefreshVolumes);
        }
        // Its line is in the history by now: the next analysis must not
        // bring back the one before as the last.
        self.read_last_cleaning();
        self.show();
    }

    /// Reads the last cleaning the history keeps, whoever made it (this
    /// app or the CLI): one made while the page stays shown is seen the
    /// next time it is shown.
    fn read_last_cleaning(&self) {
        let mut state = self.0.borrow_mut();
        state.last_cleaning = state
            .seams
            .state_directory
            .as_deref()
            .and_then(last_cleaning);
    }

    /// Whether a cleaning came after a summary of an earlier launch, as the
    /// history says; unknown, the summary is said unreadable.
    fn judge_outdated(&self) {
        let mut state = self.0.borrow_mut();
        let (
            Summary::Kept {
                summary,
                made: Made::Earlier { .. },
            },
            Some(directory),
        ) = (state.summary, state.seams.state_directory.as_deref())
        else {
            return;
        };
        state.summary = match summary.outdated(directory) {
            Ok(outdated) => Summary::Kept {
                summary,
                made: Made::Earlier { outdated },
            },
            Err(error) => {
                tracing::warn!(%error, "whether the summary is outdated unknown: said unreadable");
                Summary::Unreadable
            }
        };
    }

    fn take_samples(&self) {
        let mut changed = false;
        {
            let mut state = self.0.borrow_mut();
            let before = state.banners.save_failed;
            match state.saver.as_ref().map(Saver::last_write) {
                None | Some(LastWrite::Nothing) => {}
                Some(LastWrite::Said(kept)) => {
                    state.banners.save_failed = !kept;
                    if !kept {
                        tracing::warn!("dashboard layout not kept: said");
                    }
                }
                Some(LastWrite::Gone) => {
                    tracing::error!("dashboard layout writer gone: changes no longer kept");
                    state.saver = None;
                    state.banners.save_failed = true;
                }
            }
            changed |= state.banners.save_failed != before;
            // Cut off, the channel is not read again; the layout's last write still is.
            while !state.lost {
                match state.seams.samples.try_recv() {
                    Ok(sample) if state.reading == Reading::Monitor => state.monitor.take(sample),
                    Ok(Sample::System(reading)) => {
                        state.system = Some(reading);
                        changed = true;
                    }
                    Ok(Sample::Volumes(volumes)) => {
                        state.volumes = Some(volumes);
                        changed = true;
                    }
                    Ok(Sample::Memory(reading)) => {
                        match reading {
                            Ok(reading) => {
                                state.memory = Some(Ok(reading.status));
                                if let Some(applications) = reading.applications {
                                    state.applications = Some(applications);
                                }
                            }
                            Err(unavailable) => state.memory = Some(Err(unavailable)),
                        }
                        changed = true;
                    }
                    Ok(Sample::Processor(reading)) => {
                        match reading {
                            Ok(ProcessorReading {
                                usage: Some(usage), ..
                            }) => {
                                if state.uses.len() == CURVE_READINGS {
                                    state.uses.pop_front();
                                }
                                state.uses.push_back(usage);
                            }
                            Ok(_) => {}
                            // The next point would no longer be two seconds
                            // after the one before: the curve starts again.
                            Err(_) => state.uses.clear(),
                        }
                        state.processor = Some(reading);
                        changed = true;
                    }
                    // The monitor's, read just before it was left.
                    Ok(Sample::Processes(_) | Sample::Disks(_)) => {}
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        tracing::error!("dashboard readings cut off: every widget unavailable");
                        state.lost = true;
                        changed = true;
                        break;
                    }
                }
            }
        }
        if changed {
            self.show();
        }
    }

    fn show(&self) {
        let state = self.0.borrow();
        let Some(window) = state.window.upgrade() else {
            return;
        };
        let now = (state.seams.now)();
        let dashboard = window.global::<ui::Dashboard>();
        dashboard.set_reclaimable(reclaimable(
            state.summary,
            state.cleaned,
            state.last_cleaning,
            now,
            &state.seams.zone,
        ));
        dashboard.set_system(system(state.system.as_ref()));
        dashboard.set_disks(disks(state.volumes.as_ref(), &state.rows));
        dashboard.set_memory(memory(
            state.memory.as_ref(),
            state.applications.as_ref(),
            &state.rows,
        ));
        dashboard.set_processor(processor(state.processor.as_ref(), &state.uses));
        dashboard.set_readings_lost(state.lost);
        dashboard.set_editing(state.editing);
        dashboard.set_moving(
            state
                .moving
                .map_or_else(ui::Moving::default, |moving| ui::Moving {
                    shown: true,
                    row: shown(moving.from),
                    to: shown(moving.to),
                    by_pointer: moving.by_pointer,
                }),
        );
        dashboard.set_save_failed(state.banners.save_failed);
        dashboard.set_unreadable_layout(
            state
                .banners
                .unreadable
                .as_deref()
                .map(|path| path.display().to_string().into())
                .unwrap_or_default(),
        );
        dashboard.set_toast(ui::Toast {
            shown: state.removed.is_some(),
            kind: state
                .removed
                .map_or(ui::WidgetKind::Reclaimable, |removed| {
                    widget_kind(removed.kind)
                }),
        });
    }
}

/// What `widgets` need read; the system always, for the header.
fn sources(widgets: &[(WidgetKind, WidgetSize)]) -> BTreeSet<Source> {
    let mut watched: BTreeSet<Source> = widgets
        .iter()
        .flat_map(|(kind, size)| kind.sources(*size))
        .collect();
    watched.insert(Source::System);
    watched
}

/// Forgets what was read of the sources followed again: a reading from
/// before would be shown as now.
fn forget_newly_watched(state: &mut State, watched: &BTreeSet<Source>) {
    for source in watched.difference(&state.watched) {
        match source {
            Source::Volumes => state.volumes = None,
            Source::Memory => state.memory = None,
            Source::Applications => state.applications = None,
            Source::Processor => {
                state.processor = None;
                state.uses.clear();
            }
            Source::System => state.system = None,
            Source::Processes | Source::Disks => {}
        }
    }
}

/// What goes with the list in the mode: the tile after it, the widgets it
/// lacks.
fn show_list_around(dashboard: &ui::Dashboard<'_>, widgets: &[(WidgetKind, WidgetSize)]) {
    let (tile, rows) = tile_placed(widgets);
    dashboard.set_tile(ModelRc::from(Rc::new(VecModel::from(tile))));
    dashboard.set_rows_with_tile(ModelRc::from(Rc::new(VecModel::from(rows))));
    dashboard.set_addable(ModelRc::from(Rc::new(VecModel::from(addable(widgets)))));
}

/// `widgets` as the store keeps them.
fn layout_of(widgets: &[(WidgetKind, WidgetSize)]) -> DashboardLayout {
    DashboardLayout {
        widgets: widgets
            .iter()
            .map(|(kind, size)| DashboardWidget {
                kind: kind.name().to_owned(),
                size: *size,
            })
            .collect(),
    }
}

/// The zone of this machine; unknown, UTC, said.
pub fn system_zone() -> TimeZone {
    TimeZone::try_system().unwrap_or_else(|error| {
        tracing::warn!(%error, "time zone unknown: instants said in UTC");
        TimeZone::UTC
    })
}

/// The widgets of the layout kept in `directory`, and its file when it could
/// not be read (the default one then shown).
fn read_layout(directory: Option<&Path>) -> (Vec<(WidgetKind, WidgetSize)>, Option<PathBuf>) {
    let Some(directory) = directory else {
        tracing::warn!("no configuration directory: the default dashboard is shown");
        return (widgets_shown(None), None);
    };
    match DashboardLayout::load(directory) {
        Ok(loaded) => (widgets_shown(loaded.as_ref()), None),
        Err(error) => {
            let path = DashboardLayout::path(directory);
            tracing::warn!(%error, path = %path.display(), "dashboard layout unreadable: the default one is shown, no change kept");
            (widgets_shown(None), Some(path))
        }
    }
}

/// The last cleaning the history of `directory` keeps; none, traced, when
/// it cannot be read or is dated out of any date.
fn last_cleaning(directory: &Path) -> Option<LastCleaning> {
    match History::last_cleaning(directory) {
        // Dropped here, said once: kept, `moment` would say it at every
        // reading shown.
        Ok(Some(last)) if Timestamp::from_second(last.time).is_err() => {
            tracing::warn!(?last, "last cleaning dated out of any date");
            None
        }
        Ok(last) => last,
        Err(error) => {
            tracing::warn!(%error, "last cleaning unknown");
            None
        }
    }
}

/// The summary kept in `directory`.
fn read_summary(directory: Option<&Path>) -> Summary {
    let Some(directory) = directory else {
        tracing::warn!("no state directory: no summary of the last analysis");
        return Summary::Unreadable;
    };
    match LastAnalysis::load(directory) {
        Ok(None) => Summary::Missing,
        Ok(Some(summary)) if Timestamp::from_second(summary.time).is_err() => {
            tracing::warn!(
                ?summary,
                "summary of the last analysis dated out of any date"
            );
            Summary::Unreadable
        }
        Ok(Some(summary)) => {
            tracing::info!(?summary, "summary of the last analysis read");
            // Whether it is outdated is judged as the page is shown.
            Summary::Kept {
                summary,
                made: Made::Earlier { outdated: false },
            }
        }
        Err(error) => {
            tracing::warn!(%error, "summary of the last analysis unreadable");
            Summary::Unreadable
        }
    }
}

fn cell_place(cell: &layout::Cell) -> ui::CellPlace {
    ui::CellPlace {
        column: shown(cell.column),
        row: shown(cell.row),
        width: shown(cell.width),
        height: shown(cell.height),
    }
}

/// Where the tile "Ajouter un widget" sits after `widgets` (a small one
/// at their end) in 1 to [`MAX_COLUMNS`] columns, and the rows filled with
/// it.
fn tile_placed(widgets: &[(WidgetKind, WidgetSize)]) -> (Vec<ui::CellPlace>, Vec<i32>) {
    let mut sizes: Vec<WidgetSize> = widgets.iter().map(|(_, size)| *size).collect();
    sizes.push(WidgetSize::Small);
    (1..=MAX_COLUMNS)
        .map(|columns| {
            let (cells, rows) = place(&sizes, columns);
            let tile = cells.last().map(cell_place).unwrap_or_default();
            (tile, shown(rows))
        })
        .unzip()
}

/// The widgets that can be added to `widgets`, at the size they come at.
fn addable(widgets: &[(WidgetKind, WidgetSize)]) -> Vec<ui::AddableWidget> {
    WidgetKind::ALL
        .into_iter()
        .filter(|kind| widgets.iter().all(|(shown, _)| shown != kind))
        .map(|kind| ui::AddableWidget {
            kind: widget_kind(kind),
            size: widget_size(catalog::starting_size(kind)),
        })
        .collect()
}

/// The cells of `widgets`, each with its places in 1 to [`MAX_COLUMNS`]
/// columns, and the rows they fill in each.
fn placed(widgets: &[(WidgetKind, WidgetSize)]) -> (Vec<ui::WidgetCell>, Vec<i32>) {
    let sizes: Vec<WidgetSize> = widgets.iter().map(|(_, size)| *size).collect();
    let grids: Vec<(Vec<layout::Cell>, usize)> = (1..=MAX_COLUMNS)
        .map(|columns| place(&sizes, columns))
        .collect();
    let cells = widgets
        .iter()
        .enumerate()
        .map(|(index, (kind, size))| {
            let places: Vec<ui::CellPlace> = grids
                .iter()
                .map(|(cells, _)| cell_place(&cells[index]))
                .collect();
            let accepted: Vec<ui::WidgetSize> = WidgetSize::ALL
                .into_iter()
                .filter(|accepted| kind.accepts(*accepted))
                .map(widget_size)
                .collect();
            ui::WidgetCell {
                kind: widget_kind(*kind),
                size: widget_size(*size),
                accepted: ModelRc::from(Rc::new(VecModel::from(accepted))),
                places: ModelRc::from(Rc::new(VecModel::from(places))),
            }
        })
        .collect();
    let rows = grids.iter().map(|(_, rows)| shown(*rows)).collect();
    (cells, rows)
}

const fn catalog_kind(kind: ui::WidgetKind) -> WidgetKind {
    match kind {
        ui::WidgetKind::Reclaimable => WidgetKind::Reclaimable,
        ui::WidgetKind::Disks => WidgetKind::Disks,
        ui::WidgetKind::Memory => WidgetKind::Memory,
        ui::WidgetKind::Processor => WidgetKind::Processor,
        ui::WidgetKind::System => WidgetKind::System,
        ui::WidgetKind::Updates => WidgetKind::Updates,
        ui::WidgetKind::Folders => WidgetKind::Folders,
    }
}

const fn widget_kind(kind: WidgetKind) -> ui::WidgetKind {
    match kind {
        WidgetKind::Reclaimable => ui::WidgetKind::Reclaimable,
        WidgetKind::Disks => ui::WidgetKind::Disks,
        WidgetKind::Memory => ui::WidgetKind::Memory,
        WidgetKind::Processor => ui::WidgetKind::Processor,
        WidgetKind::System => ui::WidgetKind::System,
        WidgetKind::Updates => ui::WidgetKind::Updates,
        WidgetKind::Folders => ui::WidgetKind::Folders,
    }
}

const fn store_size(size: ui::WidgetSize) -> WidgetSize {
    match size {
        ui::WidgetSize::Small => WidgetSize::Small,
        ui::WidgetSize::Wide => WidgetSize::Wide,
        ui::WidgetSize::Tall => WidgetSize::Tall,
        ui::WidgetSize::Large => WidgetSize::Large,
        ui::WidgetSize::Full => WidgetSize::Full,
    }
}

const fn widget_size(size: WidgetSize) -> ui::WidgetSize {
    match size {
        WidgetSize::Small => ui::WidgetSize::Small,
        WidgetSize::Wide => ui::WidgetSize::Wide,
        WidgetSize::Tall => ui::WidgetSize::Tall,
        WidgetSize::Large => ui::WidgetSize::Large,
        WidgetSize::Full => ui::WidgetSize::Full,
    }
}

/// The instant `at` (a file's date) as the window says it at `now`: a date
/// that cannot be said is a default moment.
pub(crate) fn moment_of_time(
    at: std::time::SystemTime,
    now: Timestamp,
    zone: &TimeZone,
) -> ui::Moment {
    Timestamp::try_from(at)
        .inspect_err(|error| tracing::debug!(%error, "a date of a file beyond what a date holds"))
        .ok()
        .and_then(|at| moment(at.as_second(), now, zone))
        .unwrap_or_default()
}

/// The instant `seconds` as the window says it at `now`; none, traced, for
/// seconds no date holds.
pub(crate) fn moment(seconds: i64, now: Timestamp, zone: &TimeZone) -> Option<ui::Moment> {
    let Some(moment) = dates::moment(seconds, now, zone) else {
        tracing::warn!(seconds, "an instant no date holds");
        return None;
    };
    Some(ui::Moment {
        hour: moment.hour.into(),
        minute: moment.minute.into(),
        ..day_shown(moment.day)
    })
}

/// `day` as the window says it, without an hour.
pub(crate) fn day_shown(day: Day) -> ui::Moment {
    let (day, day_of_month, month, year) = match day {
        Day::Today => (ui::DayKind::Today, 0, 0, None),
        Day::Yesterday => (ui::DayKind::Yesterday, 0, 0, None),
        Day::On { day, month, year } => (ui::DayKind::Other, day, month, year),
    };
    ui::Moment {
        day,
        day_of_month: day_of_month.into(),
        month: month.into(),
        year: year.map_or(0, i32::from),
        ..ui::Moment::default()
    }
}

/// What Récupérable says of `summary` at `now` in `zone`: a cleaning of
/// this session first, then the summary, outdated when the history says a
/// cleaning came since, with the last cleaning the history keeps unless one
/// of this session says it.
fn reclaimable(
    summary: Summary,
    cleaned: Option<Cleaned>,
    last_cleaning: Option<LastCleaning>,
    now: Timestamp,
    zone: &TimeZone,
) -> ui::Reclaimable {
    let mut shown_state = ui::Reclaimable::default();
    if let Some(cleaned) = cleaned {
        shown_state.state = ui::ReclaimableState::Cleaned;
        let freed = said_freed(cleaned.freed);
        shown_state.freed_known = freed.is_some();
        shown_state.freed = size(freed.unwrap_or_default());
        if let Some(at) = cleaned.at.and_then(|at| moment(at, now, zone)) {
            shown_state.cleaned_at_known = true;
            shown_state.cleaned_at = at;
        }
        // The last cleaning is said already.
        return shown_state;
    }
    if let Some(last) = last_cleaning
        && let Some(at) = moment(last.time, now, zone)
    {
        let freed = said_freed(last.freed);
        shown_state.last_cleaning_known = true;
        shown_state.last_cleaning_at = at;
        shown_state.last_cleaning_freed_known = freed.is_some();
        shown_state.last_cleaning_freed = size(freed.unwrap_or_default());
    }
    let Summary::Kept { summary, made } = summary else {
        shown_state.state = if matches!(summary, Summary::Missing) {
            ui::ReclaimableState::None
        } else {
            ui::ReclaimableState::Unavailable
        };
        return shown_state;
    };
    let Some(at) = moment(summary.time, now, zone) else {
        shown_state.state = ui::ReclaimableState::Unavailable;
        return shown_state;
    };
    shown_state.size = size(summary.reclaimable_bytes);
    shown_state.entries = shown(summary.entries);
    shown_state.at = at;
    shown_state.state = match made {
        Made::ThisSession => ui::ReclaimableState::Current,
        Made::Earlier { outdated: true } => ui::ReclaimableState::Cleaned,
        Made::Earlier { outdated: false } => ui::ReclaimableState::Estimate,
    };
    shown_state
}

/// What a cleaning that freed `freed` is said to have freed: no amount when
/// nothing it knows of was freed.
fn said_freed(freed: Option<u64>) -> Option<u64> {
    freed.filter(|bytes| *bytes > 0)
}

/// What the cleanings since the summary freed, `freed` by the last one
/// after those `before`: unknown as soon as one's is.
fn freed_since(before: Option<Cleaned>, freed: Option<u64>) -> Option<u64> {
    match before {
        None => freed,
        Some(before) => before
            .freed
            .zip(freed)
            .map(|(before, last)| before.saturating_add(last)),
    }
}

/// How a desktop is written: `X-Cinnamon` is Cinnamon.
fn desktop_name(desktop: &str) -> String {
    desktop.strip_prefix("X-").unwrap_or(desktop).to_owned()
}

/// `part` of `whole`, in whole percents rounded down (0 for nothing): a
/// volume at 89,6 % says 89 %, never 90 % without its "nearly full" badge.
fn percent(part: u64, whole: u64) -> i32 {
    if whole == 0 {
        return 0;
    }
    shown(u128::from(part) * PERCENT / u128::from(whole))
}

/// What a reading says before its value: not read yet, or unreadable.
fn reading<T>(read: Option<&Result<T, Unavailable>>) -> Result<&T, ui::ReadingState> {
    match read {
        None => Err(ui::ReadingState::Reading),
        Some(Err(_)) => Err(ui::ReadingState::Unavailable),
        Some(Ok(value)) => Ok(value),
    }
}

/// How a volume is named: by the interface's words, or by its own.
pub(crate) fn naming(name: &VolumeName) -> (ui::VolumeNaming, String) {
    match name {
        VolumeName::System => (ui::VolumeNaming::System, String::new()),
        VolumeName::Home => (ui::VolumeNaming::Home, String::new()),
        VolumeName::Pool(name)
        | VolumeName::Source(name)
        | VolumeName::Label(name)
        | VolumeName::Folder(name) => (ui::VolumeNaming::Own, name.clone()),
        VolumeName::MountPoint(path) => (ui::VolumeNaming::Own, path.display().to_string()),
    }
}

/// What a volume shows, here and on the disk usage screen.
pub(crate) fn volume(volume: &Volume) -> ui::VolumeShown {
    let (naming, name) = naming(&volume.name);
    let (space, known) = match volume.space {
        VolumeSpace::Known(space) => (ui::SpaceState::Known, Some(space)),
        VolumeSpace::NotResponding => (ui::SpaceState::NotResponding, None),
        VolumeSpace::Failed(_) => (ui::SpaceState::Failed, None),
    };
    let space_of = known.unwrap_or_default();
    ui::VolumeShown {
        naming,
        name: name.into(),
        mount_point: volume.mount_point.display().to_string().into(),
        filesystem: volume.filesystem.clone().into(),
        place: match volume.kind {
            VolumeKind::Local => ui::VolumePlace::Local,
            VolumeKind::Removable => ui::VolumePlace::Removable,
            VolumeKind::Network => ui::VolumePlace::Network,
        },
        space,
        free: size(space_of.available),
        total: size(space_of.total),
        used: size(space_of.used),
        percent: percent(space_of.used, space_of.total),
        nearly_full: known.as_ref().is_some_and(nearly_full),
    }
}

/// The volumes read, in `rows`: every one, and the fullest whose space is
/// known (by the part used, an empty one at 0 %).
fn disks(volumes: Option<&Result<Vec<Volume>, Unavailable>>, rows: &Rows) -> ui::DisksShown {
    let volumes = match reading(volumes) {
        Ok(volumes) => volumes,
        Err(state) => {
            return ui::DisksShown {
                state,
                ..ui::DisksShown::default()
            };
        }
    };
    let mut fullest: Vec<(&Volume, u128, u128)> = volumes
        .iter()
        .filter_map(|volume| match volume.space {
            VolumeSpace::Known(space) => Some((
                volume,
                u128::from(space.used),
                u128::from(space.total.max(1)),
            )),
            _ => None,
        })
        .collect();
    // By the part used, compared without dividing: used × other total.
    fullest.sort_by(|(_, left_used, left_total), (_, right_used, right_total)| {
        (right_used * left_total).cmp(&(left_used * right_total))
    });
    fullest.truncate(FULLEST_SHOWN);
    // Every volume whose space is unknown is among the others.
    let others = volumes.len() - fullest.len();
    let not_responding = volumes
        .iter()
        .filter(|volume| volume.space == VolumeSpace::NotResponding)
        .count();
    show(&rows.volumes, volumes.iter().map(volume).collect());
    show(
        &rows.fullest,
        fullest
            .into_iter()
            .map(|(shown, ..)| volume(shown))
            .collect(),
    );
    ui::DisksShown {
        state: ui::ReadingState::Read,
        volumes: ModelRc::from(Rc::clone(&rows.volumes)),
        fullest: ModelRc::from(Rc::clone(&rows.fullest)),
        others: shown(others),
        others_not_responding: shown(not_responding),
    }
}

/// The memory read, its applications in `rows` (the last list read).
fn memory(
    status: Option<&Result<MemoryStatus, Unavailable>>,
    applications: Option<&Result<Applications, Unavailable>>,
    rows: &Rows,
) -> ui::MemoryShown {
    let status = match reading(status) {
        Ok(status) => status,
        Err(state) => {
            return ui::MemoryShown {
                state,
                ..ui::MemoryShown::default()
            };
        }
    };
    let used = status.total.saturating_sub(status.available);
    let swap_used = status.swap_total.saturating_sub(status.swap_free);
    let applications_state = match reading(applications) {
        Ok(applications) => {
            show(
                &rows.applications,
                applications
                    .top
                    .iter()
                    .map(|application| ui::ApplicationShown {
                        name: match &application.name {
                            ApplicationName::Desktop(name) | ApplicationName::Process(name) => {
                                name.clone().into()
                            }
                        },
                        size: size(application.memory_bytes),
                    })
                    .collect(),
            );
            ui::ReadingState::Read
        }
        Err(state) => state,
    };
    ui::MemoryShown {
        state: ui::ReadingState::Read,
        used: size(used),
        total: size(status.total),
        available: size(status.available),
        percent: percent(used, status.total),
        has_swap: status.swap_total > 0,
        swap_used: size(swap_used),
        swap_total: size(status.swap_total),
        swap_percent: percent(swap_used, status.swap_total),
        applications_state,
        applications: ModelRc::from(Rc::clone(&rows.applications)),
    }
}

/// A use between 0 and 1 in whole percents.
fn percent_of(usage: f64) -> i32 {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a use between 0 and 1 makes 0 to 100"
    )]
    let percent = (usage.clamp(0.0, 1.0) * PERCENT_PER_UNIT).round() as i32;
    percent
}

/// The load average in whole and hundredths.
fn load_parts(load: f64) -> (i32, i32) {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a load average in hundredths stays far below i32::MAX"
    )]
    let hundredths = (load.max(0.0) * f64::from(HUNDREDTHS_PER_UNIT)).round() as i32;
    (
        hundredths / HUNDREDTHS_PER_UNIT,
        hundredths % HUNDREDTHS_PER_UNIT,
    )
}

fn processor(
    read: Option<&Result<ProcessorReading, Unavailable>>,
    uses: &VecDeque<f64>,
) -> ui::ProcessorShown {
    let reading = match reading(read) {
        Ok(reading) => reading,
        Err(state) => {
            return ui::ProcessorShown {
                state,
                ..ui::ProcessorShown::default()
            };
        }
    };
    // The first reading measures nothing: no use until the second.
    let Some(last) = uses.back() else {
        return ui::ProcessorShown {
            state: ui::ReadingState::Reading,
            ..ui::ProcessorShown::default()
        };
    };
    let highest = percent_of(uses.iter().copied().fold(0.0, f64::max));
    let lowest = percent_of(uses.iter().copied().fold(1.0, f64::min));
    // On the percents said, so that the scale never contradicts them.
    let scale = if highest <= CURVE_LOW_SCALE {
        CURVE_LOW_SCALE
    } else {
        CURVE_FULL_SCALE
    };
    let (line, area) = curve(uses, scale);
    let (load_whole, load_hundredths) = reading.load_average.map_or((0, 0), load_parts);
    ui::ProcessorShown {
        state: ui::ReadingState::Read,
        percent: percent_of(*last),
        load_known: reading.load_average.is_some(),
        load_whole,
        load_hundredths,
        scale,
        line: line.into(),
        area: area.into(),
        filling: uses.len() < CURVE_READINGS,
        lowest,
        highest,
    }
}

/// How a session type is written: `wayland` is Wayland.
fn session_name(session: &str) -> String {
    match session {
        "wayland" => "Wayland".to_owned(),
        "x11" => "X11".to_owned(),
        other => other.to_owned(),
    }
}

fn system(reading: Option<&SystemReading>) -> ui::SystemShown {
    let Some(reading) = reading else {
        return ui::SystemShown {
            state: ui::ReadingState::Reading,
            ..ui::SystemShown::default()
        };
    };
    let nothing = reading.distribution.is_none()
        && reading.kernel.is_none()
        && reading.desktops.is_empty()
        && reading.session.is_none()
        && reading.uptime.is_none();
    let uptime = reading.uptime.map(|uptime| uptime.as_secs());
    ui::SystemShown {
        state: if nothing {
            ui::ReadingState::Unavailable
        } else {
            ui::ReadingState::Read
        },
        distribution: reading.distribution.clone().unwrap_or_default().into(),
        kernel: reading.kernel.clone().unwrap_or_default().into(),
        // The desktop itself is the least specific name (`ubuntu:GNOME`).
        desktop: reading
            .desktops
            .last()
            .map(|desktop| desktop_name(desktop))
            .unwrap_or_default()
            .into(),
        session: reading
            .session
            .as_deref()
            .map(session_name)
            .unwrap_or_default()
            .into(),
        uptime_known: uptime.is_some(),
        uptime_days: uptime.map_or(0, |seconds| shown(seconds / SECONDS_PER_DAY)),
        uptime_hours: uptime.map_or(0, |seconds| {
            shown(seconds % SECONDS_PER_DAY / SECONDS_PER_HOUR)
        }),
        uptime_minutes: uptime.map_or(0, |seconds| {
            shown(seconds % SECONDS_PER_HOUR / SECONDS_PER_MINUTE)
        }),
    }
}

#[cfg(test)]
pub mod tests;
