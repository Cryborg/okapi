//! The disk health screen: what each disk says of itself
//! (`okapi_tools::disk_health`), read on a thread each time the page shows.
//! What was read before stays shown until the new reading is there.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, SystemTime};

use okapi_tools::disk_health::{
    self, Disk, DiskHealthError, FailingReason, Health, UnknownReason, WatchReason,
};
use slint::{ComponentHandle as _, ModelRc, VecModel};

use crate::shown::{show, shown, size};
use crate::ui;

const READER_NAME: &str = "okapi-disk-health-read";
/// How often the window looks for what the thread read, while it reads.
const ANSWER_EVERY: Duration = Duration::from_millis(50);

/// udisks2 reads the disks every ten minutes: a state older than this
/// missed several readings, as that of a disk asleep.
const OLD_AFTER: Duration = Duration::from_hours(1);
const SECONDS_PER_HOUR: u64 = 3600;
const HOURS_PER_DAY: u64 = 24;
const HOURS_PER_MONTH: u64 = 730;
const HOURS_PER_YEAR: u64 = 8760;

type Read = Arc<dyn Fn() -> Result<Vec<Disk>, DiskHealthError> + Send + Sync>;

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
    lines: Rc<VecModel<ui::DiskHealthLine>>,
    timer: slint::Timer,
}

/// The disk health screen.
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
        Self(Rc::new(RefCell::new(State {
            window: window.as_weak(),
            seams,
            reading: None,
            lines,
            timer: slint::Timer::default(),
        })))
    }

    pub fn page_shown(&self, page: ui::Page) {
        if page == ui::Page::DiskHealth {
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
        let (disks, outcome) = match read {
            Ok(disks) => (disks, ui::DiskHealthReading::Read),
            Err(outcome) => (Vec::new(), outcome),
        };
        {
            let mut state = self.0.borrow_mut();
            state.reading = None;
            state.timer.stop();
            let now = (state.seams.now)();
            show(
                &state.lines,
                disks.iter().map(|disk| line(disk, now)).collect(),
            );
        }
        self.say(outcome);
    }
}

fn line(disk: &Disk, now: SystemTime) -> ui::DiskHealthLine {
    let (state, reason) = state_and_reason(disk.health);
    let (powered_on, powered_on_unit) = in_whole_units(disk.facts.powered_on_hours.unwrap_or(0));
    ui::DiskHealthLine {
        model: disk.model.as_str().into(),
        size: disk.size.map(sold_size).unwrap_or_default(),
        has_size: disk.size.is_some(),
        state,
        reason,
        wear: shown(disk.facts.wear.unwrap_or(0)),
        powered_on: shown(powered_on),
        powered_on_unit,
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

/// A disk's size as it is sold: "500 Go", never "500,0 Go".
fn sold_size(bytes: u64) -> ui::Size {
    let size = size(bytes);
    ui::Size {
        has_tenths: size.tenths != 0,
        ..size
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
