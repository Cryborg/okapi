//! The disk health screen: what each disk says of itself
//! (`okapi_tools::disk_health`), read on a thread each time the page shows.
//! What was read before stays shown until the new reading is there.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, SystemTime};

use okapi_store::HiddenDiskAlert;
use okapi_tools::disk_health::{
    self, Disk, DiskHealthError, DiskKind, FailingReason, Health, UnknownReason, WatchReason,
};
use slint::{ComponentHandle as _, ModelRc, VecModel};

use crate::dashboard::naming;
use crate::shown::{short_size, show, shown, size};
use crate::ui;

const READER_NAME: &str = "okapi-disk-health-read";
/// How often the window looks for what the thread read, while it reads.
const ANSWER_EVERY: Duration = Duration::from_millis(50);

/// How often udisks2 reads the disks: the Home page asks no more often.
const READ_EVERY: Duration = Duration::from_mins(10);
/// Past several of these readings missed, as for a disk asleep, a state is
/// dated.
const OLD_AFTER: Duration = Duration::from_hours(1);
const SECONDS_PER_HOUR: u64 = 3600;
const HOURS_PER_DAY: u64 = 24;
const HOURS_PER_MONTH: u64 = 730;
const HOURS_PER_YEAR: u64 = 8760;

type Read = Arc<dyn Fn() -> Result<Vec<Disk>, DiskHealthError> + Send + Sync>;

/// The alerts the user hid, shared with what keeps them.
pub type HiddenAlerts = Rc<RefCell<BTreeSet<HiddenDiskAlert>>>;

/// How the screen reads the disks, and its clock: the machine's, or a
/// test's.
#[derive(Clone)]
pub struct DiskHealthSeams {
    pub read: Read,
    pub now: fn() -> SystemTime,
}

impl std::fmt::Debug for DiskHealthSeams {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DiskHealthSeams")
            .finish_non_exhaustive()
    }
}

impl DiskHealthSeams {
    pub fn system() -> Self {
        Self {
            read: Arc::new(disk_health::read),
            now: SystemTime::now,
        }
    }
}

struct State {
    window: slint::Weak<ui::AppWindow>,
    seams: DiskHealthSeams,
    reading: Option<Receiver<Result<Vec<Disk>, DiskHealthError>>>,
    /// When the last reading was asked for.
    read_at: Option<SystemTime>,
    lines: Rc<VecModel<ui::DiskHealthLine>>,
    /// The disks about to fail, as last read, hidden or not.
    failing: Vec<Failing>,
    /// The disks the Home page alerts about, those of [`State::shown`].
    alerts: Rc<VecModel<ui::DiskName>>,
    hidden: HiddenAlerts,
    /// Keeps the hidden alerts from one launch to the next.
    keep_hidden: Option<Rc<dyn Fn()>>,
    timer: slint::Timer,
}

struct Failing {
    name: ui::DiskName,
    alert: HiddenDiskAlert,
}

impl Failing {
    fn of(disk: &Disk) -> Option<Self> {
        let Health::Failing(reason) = disk.health else {
            return None;
        };
        Some(Self {
            name: name(disk),
            alert: HiddenDiskAlert {
                disk: disk.id.as_str().to_owned(),
                reason: reason.key().to_owned(),
            },
        })
    }
}

impl State {
    /// The alerts of the Home page, in its order.
    fn shown(&self) -> Vec<&Failing> {
        let hidden = self.hidden.borrow();
        self.failing
            .iter()
            .filter(|failing| !hidden.contains(&failing.alert))
            .collect()
    }

    fn show_alerts(&self) {
        let names = self
            .shown()
            .iter()
            .map(|failing| failing.name.clone())
            .collect();
        show(&self.alerts, names);
    }
}

/// The disk health screen, and its alerts on the Home page.
#[derive(Clone)]
pub struct DiskHealthScreen(Rc<RefCell<State>>);

impl std::fmt::Debug for DiskHealthScreen {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DiskHealthScreen")
            .finish_non_exhaustive()
    }
}

impl DiskHealthScreen {
    pub fn attach(window: &ui::AppWindow, seams: DiskHealthSeams) -> Self {
        let lines = Rc::new(VecModel::default());
        window
            .global::<ui::DiskHealth>()
            .set_disks(ModelRc::from(Rc::clone(&lines)));
        let alerts = Rc::new(VecModel::default());
        window
            .global::<ui::DiskHealth>()
            .set_alerts(ModelRc::from(Rc::clone(&alerts)));
        let screen = Self(Rc::new(RefCell::new(State {
            window: window.as_weak(),
            seams,
            reading: None,
            read_at: None,
            lines,
            failing: Vec::new(),
            alerts,
            hidden: HiddenAlerts::default(),
            keep_hidden: None,
            timer: slint::Timer::default(),
        })));
        let weak = Rc::downgrade(&screen.0);
        window.global::<ui::DiskHealth>().on_hide(move |index| {
            if let Some(state) = weak.upgrade() {
                Self(state).hide(index);
            }
        });
        screen
    }

    pub fn hidden_alerts(&self) -> HiddenAlerts {
        Rc::clone(&self.0.borrow().hidden)
    }

    /// Calls `keep` each time the user hides an alert.
    pub fn when_hidden(&self, keep: Rc<dyn Fn()>) {
        self.0.borrow_mut().keep_hidden = Some(keep);
    }

    fn hide(&self, index: i32) {
        let keep = {
            let state = self.0.borrow();
            let shown = state.shown();
            let Some(failing) = usize::try_from(index)
                .ok()
                .and_then(|index| shown.get(index))
            else {
                tracing::warn!(index, "no disk alert there to hide");
                return;
            };
            let alert = failing.alert.clone();
            tracing::info!(reason = alert.reason, "disk alert hidden");
            state.hidden.borrow_mut().insert(alert);
            state.show_alerts();
            state.keep_hidden.clone()
        };
        if let Some(keep) = keep {
            keep();
        }
    }

    pub fn page_shown(&self, page: ui::Page) {
        match page {
            ui::Page::DiskHealth => self.read(),
            ui::Page::Home => self.read_if_due(),
            _ => {}
        }
    }

    /// Reads the disks unless they were read less than [`READ_EVERY`] ago.
    pub fn read_if_due(&self) {
        let due = {
            let state = self.0.borrow();
            state
                .read_at
                // In the future for a clock set back: due.
                .and_then(|at| (state.seams.now)().duration_since(at).ok())
                .is_none_or(|age| age >= READ_EVERY)
        };
        if due {
            self.read();
        }
    }

    fn say(&self, reading: ui::DiskHealthReading) {
        let window = self.0.borrow().window.upgrade();
        if let Some(window) = window {
            window.global::<ui::DiskHealth>().set_reading(reading);
        }
    }

    /// Reads the disks on a thread, unless one reads them already.
    fn read(&self) {
        if self.0.borrow().reading.is_some() {
            return;
        }
        let known = self.0.borrow().window.upgrade().is_some_and(|window| {
            window.global::<ui::DiskHealth>().get_reading() == ui::DiskHealthReading::Read
        });
        if !known {
            self.say(ui::DiskHealthReading::Reading);
        }
        let read = Arc::clone(&self.0.borrow().seams.read);
        let (sender, receiver) = mpsc::channel();
        let spawned = thread::Builder::new()
            .name(READER_NAME.to_owned())
            .spawn(move || {
                if sender.send(read()).is_err() {
                    tracing::debug!("health of the disks read for a screen gone");
                }
            });
        if let Err(error) = spawned {
            tracing::error!(%error, "no thread to read the health of the disks");
            self.say(ui::DiskHealthReading::Unreadable);
            return;
        }
        let mut state = self.0.borrow_mut();
        state.read_at = Some((state.seams.now)());
        state.reading = Some(receiver);
        let weak = Rc::downgrade(&self.0);
        state
            .timer
            .start(slint::TimerMode::Repeated, ANSWER_EVERY, move || {
                if let Some(state) = weak.upgrade() {
                    Self(state).take();
                }
            });
    }

    fn take(&self) {
        let read = {
            let state = self.0.borrow();
            let Some(reading) = &state.reading else {
                state.timer.stop();
                return;
            };
            match reading.try_recv() {
                Err(TryRecvError::Empty) => return,
                Ok(Ok(disks)) => Ok(disks),
                // Traced where they were read.
                Ok(Err(DiskHealthError::Absent)) => Err(ui::DiskHealthReading::Absent),
                Ok(Err(_)) => Err(ui::DiskHealthReading::Unreadable),
                Err(TryRecvError::Disconnected) => {
                    tracing::error!("the reading of the disks' health ended without a word");
                    Err(ui::DiskHealthReading::Unreadable)
                }
            }
        };
        let outcome = {
            let mut state = self.0.borrow_mut();
            state.reading = None;
            state.timer.stop();
            // What failed says nothing of the disks: an alert stays.
            let (disks, outcome) = match read {
                Ok(disks) => {
                    state.failing = disks.iter().filter_map(Failing::of).collect();
                    state.show_alerts();
                    (disks, ui::DiskHealthReading::Read)
                }
                Err(outcome) => (Vec::new(), outcome),
            };
            let now = (state.seams.now)();
            show(
                &state.lines,
                disks.iter().map(|disk| line(disk, now)).collect(),
            );
            outcome
        };
        self.say(outcome);
    }
}

fn name(disk: &Disk) -> ui::DiskName {
    let mut name = ui::DiskName {
        model: disk.model.as_str().into(),
        ..ui::DiskName::default()
    };
    let mut others = Vec::new();
    for volume in &disk.volumes {
        match naming(volume) {
            (ui::VolumeNaming::System, _) => name.system = true,
            (ui::VolumeNaming::Home, _) => name.home = true,
            (ui::VolumeNaming::Own, own) => others.push(own),
        }
    }
    name.others = others.join(", ").into();
    name
}

fn line(disk: &Disk, now: SystemTime) -> ui::DiskHealthLine {
    let (state, reason) = state_and_reason(disk.health);
    let (powered_on, powered_on_unit) = in_whole_units(disk.facts.powered_on_hours.unwrap_or(0));
    ui::DiskHealthLine {
        name: name(disk),
        kind: match disk.kind {
            Some(DiskKind::NvmeSsd) => ui::DiskKind::NvmeSsd,
            Some(DiskKind::Ssd) => ui::DiskKind::Ssd,
            Some(DiskKind::HardDisk) => ui::DiskKind::HardDisk,
            None => ui::DiskKind::Unknown,
        },
        size: disk.size.map(short_size).unwrap_or_default(),
        has_size: disk.size.is_some(),
        state,
        reason,
        wear: shown(disk.facts.wear.unwrap_or(0)),
        written: disk.facts.written.map(size).unwrap_or_default(),
        has_written: disk.facts.written.is_some(),
        powered_on: shown(powered_on),
        powered_on_unit,
        power_cycles: shown(disk.facts.power_cycles.unwrap_or(0)),
        replaced_sectors: shown(disk.facts.replaced_sectors.unwrap_or(0)),
        read_errors: shown(disk.facts.read_errors.unwrap_or(0)),
        read_hours_ago: disk
            .read_at
            // In the future for a clock set back: no age to say.
            .and_then(|at| now.duration_since(at).ok())
            .filter(|age| *age > OLD_AFTER)
            .map_or(0, |age| shown(age.as_secs() / SECONDS_PER_HOUR)),
    }
}

fn state_and_reason(health: Health) -> (ui::DiskState, ui::DiskReason) {
    match health {
        Health::Failing(reason) => (
            ui::DiskState::Failing,
            match reason {
                FailingReason::Announced => ui::DiskReason::Announced,
                FailingReason::ReadOnly => ui::DiskReason::ReadOnly,
                FailingReason::EndOfLife => ui::DiskReason::EndOfLife,
                FailingReason::InternalErrors => ui::DiskReason::InternalErrors,
            },
        ),
        Health::Watch(reason) => (
            ui::DiskState::Watch,
            match reason {
                WatchReason::UnreadableData => ui::DiskReason::UnreadableData,
                WatchReason::PastPlannedLife => ui::DiskReason::PastPlannedLife,
                WatchReason::Problem => ui::DiskReason::Problem,
                WatchReason::SelfTestFailed => ui::DiskReason::SelfTestFailed,
                WatchReason::Temperature => ui::DiskReason::Temperature,
            },
        ),
        Health::Unknown(reason) => (
            ui::DiskState::Unknown,
            match reason {
                UnknownReason::NotGiven => ui::DiskReason::None,
                UnknownReason::TurnedOff => ui::DiskReason::TurnedOff,
                UnknownReason::NotAnswering => ui::DiskReason::NotAnswering,
                UnknownReason::Unread => ui::DiskReason::Unread,
            },
        ),
        Health::Fine => (ui::DiskState::Fine, ui::DiskReason::None),
    }
}

/// `hours` in the largest unit it fills once.
fn in_whole_units(hours: u64) -> (u64, ui::DurationUnit) {
    if hours >= HOURS_PER_YEAR {
        (hours / HOURS_PER_YEAR, ui::DurationUnit::Years)
    } else if hours >= HOURS_PER_MONTH {
        (hours / HOURS_PER_MONTH, ui::DurationUnit::Months)
    } else if hours >= HOURS_PER_DAY {
        (hours / HOURS_PER_DAY, ui::DurationUnit::Days)
    } else {
        (hours, ui::DurationUnit::Hours)
    }
}

#[cfg(test)]
pub mod tests;
