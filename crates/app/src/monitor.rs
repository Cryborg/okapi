//! The monitor: what the processor, the memory and the disks do, and the
//! applications using them. It only shows: nothing here closes a program
//! (invariant 4). The dashboard hands it the samples while its page is shown
//! (one sampler reads for both), and it keeps the curves, the order of the
//! list and the applications unfolded.
//!
//! The order does not move under the user's hand: for [`HOLD`] after the
//! pointer moved over the list, and as long as the keyboard is in it, the
//! figures change but the lines keep their place, one gone leaves its own
//! empty until a key is pressed.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::rc::Rc;
use std::time::Duration;

use okapi_tools::monitor::{
    ApplicationName, ApplicationUse, MemoryStatus, ProcessUse, Sample, Source, Throughput,
    Unavailable,
};
use slint::{ComponentHandle as _, ModelRc, VecModel};

use crate::curve::{CURVE_FULL_SCALE, CURVE_READINGS, PERCENT_PER_UNIT, curve, dashed};
use crate::shown::{part, show, shown, size};
use crate::sorting::{Column, Sorting, by_name};
use crate::ui;

/// What the page follows.
pub(crate) const SOURCES: [Source; 4] = [
    Source::Processor,
    Source::Memory,
    Source::Disks,
    Source::Processes,
];
/// How long the lines keep their place once the user moved.
const HOLD: Duration = Duration::from_secs(3);
/// The least the disks' curves are drawn against: at rest, they stay flat.
const LEAST_DISK_SCALE: u64 = 10_000_000;
const BYTES_PER_MEGABYTE: f64 = 1_000_000.0;
const TENTHS_PER_UNIT: i32 = 10;

impl Column for ui::MonitorSort {
    fn descending_first(self) -> bool {
        self != Self::Name
    }
}

/// The readings of a source over the last two minutes, oldest first.
#[derive(Debug)]
struct Track<T> {
    readings: VecDeque<T>,
    unavailable: bool,
}

impl<T> Default for Track<T> {
    fn default() -> Self {
        Self {
            readings: VecDeque::with_capacity(CURVE_READINGS),
            unavailable: false,
        }
    }
}

impl<T> Track<T> {
    /// Takes a reading in; `Ok(None)` is a first one, which measures nothing.
    fn take(&mut self, reading: Result<Option<T>, Unavailable>) {
        self.unavailable = reading.is_err();
        match reading {
            Ok(Some(reading)) => {
                if self.readings.len() == CURVE_READINGS {
                    self.readings.pop_front();
                }
                self.readings.push_back(reading);
            }
            Ok(None) => {}
            // The next point would no longer be two seconds after the last.
            Err(_) => self.readings.clear(),
        }
    }

    /// The last reading, or why there is none.
    fn last(&self) -> Result<&T, ui::ReadingState> {
        if self.unavailable {
            return Err(ui::ReadingState::Unavailable);
        }
        self.readings.back().ok_or(ui::ReadingState::Reading)
    }

    fn curve_of(&self, value: impl Fn(&T) -> f64) -> VecDeque<f64> {
        self.readings.iter().map(value).collect()
    }
}

/// An application's place in the list and, unfolded, its processes'.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    application: ApplicationName,
    processes: Vec<u32>,
}

/// What a line of the list is.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    application: ApplicationName,
    process: Option<u32>,
}

struct State {
    window: slint::Weak<ui::AppWindow>,
    processor: Track<f64>,
    memory: Track<MemoryStatus>,
    disks: Track<Throughput>,
    /// The last list measured; `None` before.
    applications: Option<Vec<ApplicationUse>>,
    list_unavailable: bool,
    sorting: Sorting<ui::MonitorSort>,
    unfolded: BTreeSet<ApplicationName>,
    order: Vec<Place>,
    lines: Vec<Line>,
    rows: Rc<VecModel<ui::MonitorRow>>,
    /// The lines keep their place.
    held: bool,
    hold: slint::Timer,
    /// The keyboard is in the list: the lines keep their place all along, or
    /// a screen reader would say its line again each time the sort moves it.
    keyboard: bool,
}

/// The monitor bound to its window.
#[derive(Clone)]
pub(crate) struct MonitorScreen(Rc<RefCell<State>>);

impl MonitorScreen {
    pub(crate) fn attach(window: &ui::AppWindow) -> Self {
        let rows = Rc::new(VecModel::default());
        let monitor = window.global::<ui::Monitor>();
        monitor.set_rows(ModelRc::from(Rc::clone(&rows)));
        monitor.set_curve_span(shown(CURVE_READINGS - 1));
        monitor.set_curve_scale(CURVE_FULL_SCALE);
        let screen = Self(Rc::new(RefCell::new(State {
            window: window.as_weak(),
            processor: Track::default(),
            memory: Track::default(),
            disks: Track::default(),
            applications: None,
            list_unavailable: false,
            sorting: Sorting::by(ui::MonitorSort::Processor),
            unfolded: BTreeSet::new(),
            order: Vec::new(),
            lines: Vec::new(),
            rows,
            held: false,
            hold: slint::Timer::default(),
            keyboard: false,
        })));
        monitor.on_sort_by(screen.calling(Self::sort_by));
        monitor.on_toggle(screen.calling(|screen, index| screen.unfold(index, None)));
        monitor.on_unfold(screen.calling(|screen, index| screen.unfold(index, Some(true))));
        monitor.on_fold(screen.calling(|screen, index| screen.unfold(index, Some(false))));
        let touched = screen.calling(|screen, ()| screen.touched());
        monitor.on_touched(move || touched(()));
        let keyed = screen.calling(|screen, ()| screen.keyed());
        monitor.on_keyed(move || keyed(()));
        monitor.on_keyboard_moved(screen.calling(Self::keyboard_moved));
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

    /// The page is shown: what was read before is no longer what is.
    pub(crate) fn shown(&self) {
        {
            let mut state = self.0.borrow_mut();
            state.processor = Track::default();
            state.memory = Track::default();
            state.disks = Track::default();
            state.applications = None;
            state.list_unavailable = false;
            state.order.clear();
            state.lines.clear();
            state.held = false;
            state.hold.stop();
            state.keyboard = false;
            show(&state.rows, Vec::new());
            if let Some(window) = state.window.upgrade() {
                window.global::<ui::Monitor>().set_current(0);
            }
        }
        self.show_cards();
        self.show_list();
    }

    /// Takes in what the sampler read.
    pub(crate) fn take(&self, sample: Sample) {
        let mut state = self.0.borrow_mut();
        match sample {
            Sample::Processor(reading) => {
                state.processor.take(reading.map(|reading| reading.usage));
            }
            Sample::Memory(reading) => {
                state
                    .memory
                    .take(reading.map(|reading| Some(reading.status)));
            }
            Sample::Disks(reading) => {
                state.disks.take(reading.map(|reading| reading.throughput));
            }
            Sample::Processes(reading) => {
                state.list_unavailable = reading.is_err();
                // A first reading measures no processor: the list waits for
                // the next, or keeps the last one measured.
                if let Ok(reading) = reading
                    && reading
                        .applications
                        .iter()
                        .any(|application| application.processor.is_some())
                {
                    state.applications = Some(reading.applications);
                }
                drop(state);
                self.show_list();
                return;
            }
            // Asked for by another page, just before this one.
            Sample::System(_) | Sample::Volumes(_) => return,
        }
        drop(state);
        self.show_cards();
    }

    /// The keyboard came into the list, or left it. The lines are held a
    /// while longer then: sorted at once, they would move under the click
    /// that took over from the keyboard.
    fn keyboard_moved(&self, inside: bool) {
        self.0.borrow_mut().keyboard = inside;
        self.touched();
    }

    /// The user pressed a key in the list. The lines of what is gone go
    /// first: held as long as the keyboard stays, they would pile up, and
    /// have nothing to say.
    fn keyed(&self) {
        self.touched();
        self.0.borrow_mut().drop_gone();
        self.show_list();
    }

    /// The user moved over the list, or pressed a key in it: the lines keep
    /// their place for a while.
    fn touched(&self) {
        let mut state = self.0.borrow_mut();
        // Nothing to keep in place before the first figures.
        if state.applications.is_none() {
            return;
        }
        state.held = true;
        let released = self.calling(|screen, ()| {
            screen.0.borrow_mut().held = false;
            screen.show_list();
        });
        state
            .hold
            .start(slint::TimerMode::SingleShot, HOLD, move || released(()));
    }

    fn sort_by(&self, column: ui::MonitorSort) {
        {
            let mut state = self.0.borrow_mut();
            state.sorting = state.sorting.clicked(column);
            let Sorting { column, descending } = state.sorting;
            tracing::info!(?column, descending, "monitor sorted");
            // Sorted now, held or not.
            state.order.clear();
        }
        self.show_list();
    }

    /// Unfolds the application of the line at `index` (or folds it, or turns
    /// it), a process's being its application's.
    fn unfold(&self, index: i32, unfolded: Option<bool>) {
        self.touched();
        {
            let mut state = self.0.borrow_mut();
            let Some(line) = usize::try_from(index)
                .ok()
                .and_then(|index| state.lines.get(index))
                .cloned()
            else {
                return;
            };
            let application = line.application;
            if unfolded.unwrap_or_else(|| !state.unfolded.contains(&application)) {
                if foldable(
                    state.applications.as_deref().unwrap_or_default(),
                    &application,
                ) {
                    state.unfolded.insert(application);
                }
            } else {
                state.unfolded.remove(&application);
            }
        }
        self.show_list();
    }

    fn show_cards(&self) {
        let state = self.0.borrow();
        let Some(window) = state.window.upgrade() else {
            return;
        };
        let monitor = window.global::<ui::Monitor>();
        monitor.set_processor(processor(&state.processor));
        monitor.set_memory(memory(&state.memory));
        monitor.set_disks(disks(
            &state.disks,
            f64::from(monitor.get_plot_width()),
            f64::from(monitor.get_plot_height()),
        ));
    }

    /// Shows the list, sorted again unless its lines are held.
    fn show_list(&self) {
        let mut state = self.0.borrow_mut();
        let state = &mut *state;
        let Some(window) = state.window.upgrade() else {
            return;
        };
        let monitor = window.global::<ui::Monitor>();
        monitor.set_sort(state.sorting.column);
        monitor.set_descending(state.sorting.descending);
        monitor.set_list(if state.list_unavailable {
            ui::ReadingState::Unavailable
        } else if state.applications.is_none() {
            ui::ReadingState::Reading
        } else {
            ui::ReadingState::Read
        });
        if state.list_unavailable {
            // The list went with the keyboard in it, and does not say so.
            state.keyboard = false;
        }
        let Some(applications) = &state.applications else {
            return;
        };
        let current = usize::try_from(monitor.get_current())
            .ok()
            .and_then(|index| state.lines.get(index))
            .cloned();
        if !state.held && !state.keyboard {
            state.order.clear();
            // Down to one process, it would unfold by itself at its second.
            state.unfolded.retain(|name| foldable(applications, name));
        }
        state.order = placed(applications, &state.order, state.sorting, &state.unfolded);
        let (lines, rows) = rows(applications, &state.order, &state.unfolded);
        state.lines = lines;
        show(&state.rows, rows);
        // The keyboard stays on its line, or on the application of a process
        // folded or gone.
        if let Some(current) = current {
            let at = |line: &Line| state.lines.iter().position(|other| other == line);
            let index = at(&current).or_else(|| {
                at(&Line {
                    process: None,
                    ..current
                })
            });
            let index = index.unwrap_or_else(|| {
                usize::try_from(monitor.get_current())
                    .unwrap_or_default()
                    .min(state.lines.len().saturating_sub(1))
            });
            monitor.set_current(shown(index));
        }
    }
}

impl State {
    /// Takes the lines of the applications and processes gone out of the
    /// order held. An application left with one process of those held lists
    /// those it has now, or folds.
    fn drop_gone(&mut self) {
        let applications = self.applications.as_deref().unwrap_or_default();
        self.order.retain_mut(|place| {
            let found = applications
                .iter()
                .find(|application| application.name == place.application);
            if let Some(application) = found {
                place.processes.retain(|&pid| {
                    application
                        .processes
                        .iter()
                        .any(|process| process.pid == pid)
                });
                if place.processes.len() == 1 {
                    place.processes.clear();
                }
            }
            found.is_some()
        });
        self.unfolded.retain(|name| foldable(applications, name));
    }
}

/// Whether the application called `name` has processes to list below it.
fn foldable(applications: &[ApplicationUse], name: &ApplicationName) -> bool {
    applications
        .iter()
        .any(|application| application.name == *name && application.processes.len() > 1)
}

/// The places of `applications` and of the processes of those `unfolded`:
/// the ones `held` first, whether still there or not, then the other
/// applications, as `sorting` says.
fn placed(
    applications: &[ApplicationUse],
    held: &[Place],
    sorting: Sorting<ui::MonitorSort>,
    unfolded: &BTreeSet<ApplicationName>,
) -> Vec<Place> {
    let mut sorted: Vec<&ApplicationUse> = applications.iter().collect();
    sorted.sort_by(|left, right| {
        compared(
            sorting,
            (left.processor, left.memory_bytes, named(&left.name)),
            (right.processor, right.memory_bytes, named(&right.name)),
        )
        .then_with(|| left.name.cmp(&right.name))
    });
    let mut names: Vec<ApplicationName> =
        held.iter().map(|place| place.application.clone()).collect();
    for application in sorted {
        if !names.contains(&application.name) {
            names.push(application.name.clone());
        }
    }
    names
        .into_iter()
        .map(|name| {
            let processes = if unfolded.contains(&name) {
                let mut processes: Vec<&ProcessUse> = applications
                    .iter()
                    .find(|application| application.name == name)
                    .map(|application| application.processes.iter().collect())
                    .unwrap_or_default();
                processes.sort_by(|left, right| {
                    compared(
                        sorting,
                        (left.processor, left.memory_bytes, &left.name),
                        (right.processor, right.memory_bytes, &right.name),
                    )
                    .then_with(|| left.pid.cmp(&right.pid))
                });
                let held_processes = held
                    .iter()
                    .find(|place| place.application == name)
                    .map(|place| place.processes.clone())
                    .unwrap_or_default();
                // A new one would push down every line below: it waits.
                if held_processes.is_empty() {
                    processes.iter().map(|process| process.pid).collect()
                } else {
                    held_processes
                }
            } else {
                Vec::new()
            };
            Place {
                application: name,
                processes,
            }
        })
        .collect()
}

/// Two lines (processor, memory, name) by the column sorted, then by the
/// processor, the memory and the name. The processor as it is shown: what
/// tells two lines at « 0,1 % » apart is not seen.
fn compared(
    sorting: Sorting<ui::MonitorSort>,
    left: (Option<f64>, u64, &str),
    right: (Option<f64>, u64, &str),
) -> Ordering {
    let processor = tenths_shown(left.0).cmp(&tenths_shown(right.0));
    let memory = left.1.cmp(&right.1);
    let name = by_name(left.2, right.2);
    let first = sorting.directed(match sorting.column {
        ui::MonitorSort::Name => name,
        ui::MonitorSort::Processor => processor,
        ui::MonitorSort::Memory => memory,
    });
    first
        .then(processor.reverse())
        .then(memory.reverse())
        .then(name)
}

/// The lines at `places` and what each shows.
fn rows(
    applications: &[ApplicationUse],
    places: &[Place],
    unfolded: &BTreeSet<ApplicationName>,
) -> (Vec<Line>, Vec<ui::MonitorRow>) {
    let applications: HashMap<&ApplicationName, &ApplicationUse> = applications
        .iter()
        .map(|application| (&application.name, application))
        .collect();
    let mut lines = Vec::new();
    let mut rows = Vec::new();
    let mut processes_before = 0;
    for place in places {
        let application = applications.get(&place.application);
        // One left alone is not worth a line of its own, unless others just
        // left theirs.
        let open = unfolded.contains(&place.application) && place.processes.len() > 1;
        lines.push(Line {
            application: place.application.clone(),
            process: None,
        });
        rows.push(application.map_or_else(
            || ui::MonitorRow {
                gone: true,
                unfolded: open,
                processes_before: shown(processes_before),
                ..ui::MonitorRow::default()
            },
            |application| ui::MonitorRow {
                name: named(&application.name).into(),
                processes: shown(application.processes.len()),
                unfolded: open,
                processor: percent(application.processor),
                memory: size(application.memory_bytes),
                processes_before: shown(processes_before),
                ..ui::MonitorRow::default()
            },
        ));
        if !open {
            continue;
        }
        for pid in &place.processes {
            let process = application
                .and_then(|application| application.processes.iter().find(|one| one.pid == *pid));
            lines.push(Line {
                application: place.application.clone(),
                process: Some(*pid),
            });
            let base = ui::MonitorRow {
                process: true,
                gone: process.is_none(),
                processes_before: shown(processes_before),
                ..ui::MonitorRow::default()
            };
            rows.push(process.map_or(base.clone(), |process| ui::MonitorRow {
                name: process.name.clone().into(),
                pid: shown(process.pid),
                processor: percent(process.processor),
                memory: size(process.memory_bytes),
                ..base
            }));
            processes_before += 1;
        }
    }
    (lines, rows)
}

fn named(name: &ApplicationName) -> &str {
    match name {
        ApplicationName::Desktop(name) | ApplicationName::Process(name) => name,
    }
}

/// `value`, at least 0, with one decimal below 10 and none above.
fn decimal(value: f64) -> ui::Decimal {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a percent, or megabytes a second: far below i32::MAX"
    )]
    let rounded = |value: f64| value.round() as i32;
    let tenths = rounded(value * f64::from(TENTHS_PER_UNIT));
    if tenths < TENTHS_PER_UNIT * TENTHS_PER_UNIT {
        ui::Decimal {
            whole: tenths / TENTHS_PER_UNIT,
            tenths: tenths % TENTHS_PER_UNIT,
            has_tenths: tenths > 0,
        }
    } else {
        ui::Decimal {
            whole: rounded(value),
            tenths: 0,
            has_tenths: false,
        }
    }
}

/// A share of the processor (0 to 1) in percents; not measured, nothing.
fn percent(share: Option<f64>) -> ui::Decimal {
    decimal(share.unwrap_or_default() * PERCENT_PER_UNIT)
}

fn tenths_shown(share: Option<f64>) -> i32 {
    let shown = percent(share);
    shown.whole * TENTHS_PER_UNIT + shown.tenths
}

fn megabytes(bytes: u64) -> ui::Decimal {
    #[expect(
        clippy::cast_precision_loss,
        reason = "shown in tenths of a megabyte at most"
    )]
    let bytes = bytes as f64;
    decimal(bytes / BYTES_PER_MEGABYTE)
}

fn processor(track: &Track<f64>) -> ui::MonitorProcessor {
    let usage = match track.last() {
        Ok(usage) => *usage,
        Err(state) => {
            return ui::MonitorProcessor {
                state,
                ..ui::MonitorProcessor::default()
            };
        }
    };
    let (line, area) = curve(&track.readings, CURVE_FULL_SCALE);
    ui::MonitorProcessor {
        state: ui::ReadingState::Read,
        percent: percent(Some(usage)),
        line: line.into(),
        area: area.into(),
    }
}

fn memory(track: &Track<MemoryStatus>) -> ui::MonitorMemory {
    let status = match track.last() {
        Ok(status) => status,
        Err(state) => {
            return ui::MonitorMemory {
                state,
                ..ui::MonitorMemory::default()
            };
        }
    };
    let used = |status: &MemoryStatus| status.total.saturating_sub(status.available);
    let swap_used = status.swap_total.saturating_sub(status.swap_free);
    let shares = track.curve_of(|status| f64::from(part(used(status), status.total)));
    let (line, area) = curve(&shares, CURVE_FULL_SCALE);
    ui::MonitorMemory {
        state: ui::ReadingState::Read,
        used: size(used(status)),
        total: size(status.total),
        swapping: swap_used > 0,
        swap_used: size(swap_used),
        line: line.into(),
        area: area.into(),
    }
}

/// Both curves against the same scale: the highest rate of the two minutes.
fn disks(track: &Track<Throughput>, plot_width: f64, plot_height: f64) -> ui::MonitorDisks {
    let last = match track.last() {
        Ok(last) => last,
        Err(state) => {
            return ui::MonitorDisks {
                state,
                ..ui::MonitorDisks::default()
            };
        }
    };
    let scale = track
        .readings
        .iter()
        .map(|rate| rate.read_per_second.max(rate.written_per_second))
        .fold(LEAST_DISK_SCALE, u64::max);
    let read = track.curve_of(|rate| f64::from(part(rate.read_per_second, scale)));
    let written = track.curve_of(|rate| f64::from(part(rate.written_per_second, scale)));
    ui::MonitorDisks {
        state: ui::ReadingState::Read,
        read: megabytes(last.read_per_second),
        written: megabytes(last.written_per_second),
        read_line: curve(&read, CURVE_FULL_SCALE).0.into(),
        written_line: dashed(&written, plot_width, plot_height).into(),
    }
}

#[cfg(test)]
mod tests;
