//! The startup screen: the programs started with the session
//! (`okapi_tools::startup`), read with their icons on a thread each time the
//! page shows, and turned off or on by what the list named them (never a
//! path). The turns asked are written one at a time, on a thread each: a
//! line turns once its file is written, and is left as it was with the
//! reason said otherwise. The list is read again after the last of them: a
//! reading still under way by then may tell what was before, and is dropped.
//!
//! With them, the services started with the computer, which Okapi never
//! turns: each shows the command that does, to copy. The list is read again
//! as the window comes back to the front, from the terminal it was run in.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::ErrorKind;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use okapi_rules::Language;
use okapi_tools::apps::icons::{self, IconPixels, IconRoots};
use okapi_tools::startup::services::{self, Service, ServicePlaces};
use okapi_tools::startup::{self, EntryKind, EntryName, Places, SetError, StartupEntry};
use slint::{ComponentHandle as _, Model as _, ModelRc, VecModel};

use crate::saving::LAST_WRITE_WAIT;
use crate::shown::{show, size};
use crate::sorting::by_name;
use crate::ui;

const READER_NAME: &str = "okapi-startup-read";
const WRITER_NAME: &str = "okapi-startup-set";
/// How often the window looks for what a thread said, while one works.
const ANSWER_EVERY: Duration = Duration::from_millis(50);

/// The programs listed; `None` when they cannot be read, which the engine
/// traces.
type List = Arc<dyn Fn(&Places) -> Option<Vec<StartupEntry>> + Send + Sync>;
/// The services listed, none when they cannot be told, which the engine
/// traces.
type Services = Arc<dyn Fn(&ServicePlaces) -> Vec<Service> + Send + Sync>;
type Set = Arc<dyn Fn(&Places, &EntryName, bool) -> Result<(), SetError> + Send + Sync>;

/// What the screen reads and writes of the machine: the session's, or a
/// test's.
#[derive(Clone)]
pub struct StartupSeams {
    pub places: Rc<dyn Fn(Language) -> Option<Places>>,
    pub list: List,
    pub services: Services,
    pub set: Set,
    pub icons: IconRoots,
}

impl std::fmt::Debug for StartupSeams {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StartupSeams")
            .finish_non_exhaustive()
    }
}

impl StartupSeams {
    pub fn system() -> Self {
        Self {
            places: Rc::new(Places::session),
            list: Arc::new(|places| startup::list(places).ok()),
            services: Arc::new(|places| services::list(places).unwrap_or_default()),
            set: Arc::new(startup::set),
            icons: IconRoots::system(),
        }
    }
}

/// A program read, and its icon when it has one.
type Program = (StartupEntry, Option<IconPixels>);

/// What a reading of the machine gave.
struct Read {
    programs: Vec<Program>,
    services: Vec<Service>,
}

/// A program of the list, as the engine names it and as it is shown.
struct Line {
    name: EntryName,
    shown: ui::StartupLine,
}

impl Line {
    fn of((entry, icon): Program) -> Self {
        Self {
            shown: ui::StartupLine {
                title: entry.title.into(),
                description: entry.description.into(),
                has_icon: icon.is_some(),
                icon: icon.as_ref().map(crate::apps::image).unwrap_or_default(),
                enabled: entry.enabled,
                editable: entry.editable,
                busy: false,
            },
            name: entry.name,
        }
    }
}

/// The command that turns `service` the other way, shown to copy and never
/// run (invariant 4): only the service's name comes from the system, and
/// [`services::ServiceName`] holds no other character than a command's own.
/// Its socket, which would start it, is turned with it.
fn command(service: &Service) -> String {
    let verb = if service.enabled { "disable" } else { "enable" };
    let name = service.name.as_str();
    if service.has_socket {
        format!("sudo systemctl {verb} {name} {}", service.name.socket())
    } else {
        format!("sudo systemctl {verb} {name}")
    }
}

fn service_line(service: Service) -> ui::StartupService {
    ui::StartupService {
        command: command(&service).into(),
        origin: service
            .package
            .as_deref()
            .unwrap_or(service.name.short())
            .into(),
        has_memory: service.memory.is_some(),
        memory: size(service.memory.unwrap_or_default()),
        enabled: service.enabled,
        title: service.title.into(),
    }
}

/// A program asked to turn.
#[derive(Clone)]
struct Turn {
    name: EntryName,
    title: slint::SharedString,
    on: bool,
}

struct State {
    window: slint::Weak<ui::AppWindow>,
    seams: StartupSeams,
    places: Option<Places>,
    on_page: bool,
    reading: Option<Receiver<Option<Read>>>,
    /// The reading under way may tell what was before a turn, or was asked
    /// again.
    stale: bool,
    /// The first is the one being written.
    turns: VecDeque<Turn>,
    writing: Option<Receiver<Result<(), SetError>>>,
    /// The component whose turning off waits for a yes.
    confirming: Option<Turn>,
    programs: Vec<Line>,
    components: Vec<Line>,
    programs_model: Rc<VecModel<ui::StartupLine>>,
    components_model: Rc<VecModel<ui::StartupLine>>,
    services_model: Rc<VecModel<ui::StartupService>>,
    timer: slint::Timer,
}

impl State {
    /// The lines of `lines` as shown, those asked to turn busy.
    fn shown(&self, lines: &[Line]) -> Vec<ui::StartupLine> {
        lines
            .iter()
            .map(|line| ui::StartupLine {
                busy: self.turns.iter().any(|turn| turn.name == line.name),
                ..line.shown.clone()
            })
            .collect()
    }

    fn show_lines(&self) {
        show(&self.programs_model, self.shown(&self.programs));
        show(&self.components_model, self.shown(&self.components));
    }
}

/// The startup screen.
#[derive(Clone)]
pub struct StartupScreen(Rc<RefCell<State>>);

impl std::fmt::Debug for StartupScreen {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StartupScreen")
            .finish_non_exhaustive()
    }
}

impl StartupScreen {
    pub fn attach(window: &ui::AppWindow, seams: StartupSeams, language: Language) -> Self {
        let state = State {
            window: window.as_weak(),
            places: (seams.places)(language),
            seams,
            on_page: false,
            reading: None,
            stale: false,
            turns: VecDeque::new(),
            writing: None,
            confirming: None,
            programs: Vec::new(),
            components: Vec::new(),
            programs_model: Rc::new(VecModel::default()),
            components_model: Rc::new(VecModel::default()),
            services_model: Rc::new(VecModel::default()),
            timer: slint::Timer::default(),
        };
        let global = window.global::<ui::Startup>();
        global.set_programs(ModelRc::from(Rc::clone(&state.programs_model)));
        global.set_components(ModelRc::from(Rc::clone(&state.components_model)));
        global.set_services(ModelRc::from(Rc::clone(&state.services_model)));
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
        global.on_confirm(on(Self::confirm));
        global.on_cancel(on(Self::cancel));
        global.on_retry(on(Self::read));
        let weak = Rc::downgrade(&screen.0);
        global.on_toggle(move |component, index| {
            if let Some(state) = weak.upgrade() {
                Self(state).toggle(component, index);
            }
        });
        let weak = Rc::downgrade(&screen.0);
        global.on_command_copied(move |index| {
            if let Some(state) = weak.upgrade() {
                Self(state).command_copied(index);
            }
        });
        screen
    }

    /// Reads the list each time the page shows; once left, what it said of a
    /// refusal is over.
    pub fn page_shown(&self, page: ui::Page) {
        let on_page = page == ui::Page::Startup;
        self.0.borrow_mut().on_page = on_page;
        if on_page {
            self.read();
        } else {
            self.say_refused(None);
        }
    }

    /// The window came back to the front: a command copied may have been run
    /// meanwhile.
    pub fn window_back(&self) {
        if self.0.borrow().on_page {
            self.read();
        }
    }

    /// Traces that the command of the service at `index` was copied: asked
    /// only, Slint does not say whether the system's clipboard got it.
    fn command_copied(&self, index: i32) {
        let state = self.0.borrow();
        let copied = usize::try_from(index)
            .ok()
            .and_then(|index| state.services_model.row_data(index));
        if let Some(service) = copied {
            tracing::info!(command = %service.command, "copy of a service's command asked");
        } else {
            tracing::warn!(index, "a command copied from no service shown");
        }
    }

    fn with_global(&self, act: impl FnOnce(&ui::Startup<'_>)) {
        let window = self.0.borrow().window.upgrade();
        if let Some(window) = window {
            act(&window.global::<ui::Startup>());
        }
    }

    /// Reads the list on a thread, unless turns are still to be written: it
    /// is read after them.
    fn read(&self) {
        {
            let mut state = self.0.borrow_mut();
            if !state.turns.is_empty() {
                return;
            }
            if state.reading.is_some() {
                state.stale = true;
                return;
            }
        }
        let started = self.start_reading();
        self.with_global(|global| {
            if !started {
                global.set_reading(ui::StartupReading::Unreadable);
            } else if global.get_reading() == ui::StartupReading::Unreadable {
                global.set_reading(ui::StartupReading::Reading);
            }
        });
        self.watch();
    }

    fn start_reading(&self) -> bool {
        let mut state = self.0.borrow_mut();
        let Some(places) = state.places.clone() else {
            tracing::warn!("no folder of the user's known: no program of the session to show");
            return false;
        };
        let list = Arc::clone(&state.seams.list);
        let services = Arc::clone(&state.seams.services);
        let roots = state.seams.icons.clone();
        let (sender, receiver) = mpsc::channel();
        let span = tracing::info_span!("startup_screen");
        let spawned = thread::Builder::new()
            .name(READER_NAME.to_owned())
            .spawn(move || {
                let _span = span.entered();
                let read = list(&places).map(|entries| Read {
                    programs: with_icons(entries, &roots),
                    services: by_title(services(&places.services)),
                });
                if sender.send(read).is_err() {
                    tracing::debug!("programs of the session read for a screen gone");
                }
            });
        if let Err(error) = spawned {
            tracing::error!(%error, "no thread to read the programs of the session");
            return false;
        }
        state.reading = Some(receiver);
        true
    }

    /// Looks for what the threads say, as long as one works.
    fn watch(&self) {
        let state = self.0.borrow();
        if state.timer.running() {
            return;
        }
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
        let written = self
            .0
            .borrow()
            .writing
            .as_ref()
            .map_or(Err(TryRecvError::Empty), Receiver::try_recv);
        match written {
            Ok(written) => self.written(written.map_err(|error| refusal(&error))),
            Err(TryRecvError::Disconnected) => {
                tracing::error!("a program's turn ended without a word");
                self.written(Err(ui::StartupRefusal::Unwritable));
            }
            Err(TryRecvError::Empty) => {}
        }
        let read = self
            .0
            .borrow()
            .reading
            .as_ref()
            .map_or(Err(TryRecvError::Empty), Receiver::try_recv);
        match read {
            Ok(read) => self.take_reading(read),
            Err(TryRecvError::Disconnected) => {
                tracing::error!("the reading of the session's programs ended without a word");
                self.take_reading(None);
            }
            Err(TryRecvError::Empty) => {}
        }
        let state = self.0.borrow();
        if state.writing.is_none() && state.reading.is_none() {
            state.timer.stop();
        }
    }

    fn take_reading(&self, read: Option<Read>) {
        let outdated = {
            let mut state = self.0.borrow_mut();
            state.reading = None;
            std::mem::take(&mut state.stale)
        };
        if outdated {
            tracing::debug!("programs of the session read before the last change: dropped");
            self.read();
            return;
        }
        let outcome = if read.is_some() {
            ui::StartupReading::Read
        } else {
            ui::StartupReading::Unreadable
        };
        {
            let mut state = self.0.borrow_mut();
            let (programs, services) = read
                .map(|read| (read.programs, read.services))
                .unwrap_or_default();
            let (components, programs): (Vec<_>, Vec<_>) = programs
                .into_iter()
                .partition(|(entry, _)| entry.kind == EntryKind::SystemComponent);
            state.components = components.into_iter().map(Line::of).collect();
            state.programs = programs.into_iter().map(Line::of).collect();
            tracing::debug!(
                programs = state.programs.len(),
                components = state.components.len(),
                services = services.len(),
                ?outcome,
                "programs of the session shown"
            );
            state.show_lines();
            show(
                &state.services_model,
                services.into_iter().map(service_line).collect(),
            );
        }
        self.with_global(|global| global.set_reading(outcome));
    }

    /// Turns the line at `index` the other way; a component is turned off
    /// only once confirmed.
    fn toggle(&self, component: bool, index: i32) {
        let turn = {
            let state = self.0.borrow();
            let lines = if component {
                &state.components
            } else {
                &state.programs
            };
            let Some(line) = usize::try_from(index)
                .ok()
                .and_then(|index| lines.get(index))
            else {
                tracing::warn!(component, index, "a program out of the list not turned");
                return;
            };
            let asked = state.turns.iter().any(|turn| turn.name == line.name);
            if !line.shown.editable || asked {
                tracing::debug!(program = ?line.name, asked, "a program that cannot turn now left as it is");
                return;
            }
            Turn {
                name: line.name.clone(),
                title: line.shown.title.clone(),
                on: !line.shown.enabled,
            }
        };
        self.say_refused(None);
        if component && !turn.on {
            tracing::info!(program = ?turn.name, "component of the system to turn off: asked first");
            self.with_global(|global| {
                global.set_confirming_title(turn.title.clone());
                global.set_confirming(true);
            });
            self.0.borrow_mut().confirming = Some(turn);
        } else {
            self.ask(turn);
        }
    }

    fn confirm(&self) {
        let turn = self.0.borrow_mut().confirming.take();
        self.with_global(|global| global.set_confirming(false));
        if let Some(turn) = turn {
            self.ask(turn);
        }
    }

    fn cancel(&self) {
        if let Some(turn) = self.0.borrow_mut().confirming.take() {
            tracing::info!(program = ?turn.name, "component of the system kept");
        }
        self.with_global(|global| global.set_confirming(false));
    }

    fn ask(&self, turn: Turn) {
        tracing::info!(program = ?turn.name, on = turn.on, "program of the session asked to turn");
        let idle = {
            let mut state = self.0.borrow_mut();
            state.turns.push_back(turn);
            state.show_lines();
            state.writing.is_none()
        };
        if idle {
            self.write_next();
        }
    }

    /// Writes the first turn asked; the list is read again when there is
    /// none left.
    fn write_next(&self) {
        let mut state = self.0.borrow_mut();
        let (Some(turn), Some(places)) = (state.turns.front().cloned(), state.places.clone())
        else {
            let on_page = state.on_page;
            drop(state);
            if on_page {
                self.read();
            }
            return;
        };
        let set = Arc::clone(&state.seams.set);
        let (sender, receiver) = mpsc::channel();
        let span = tracing::info_span!("startup_screen");
        let spawned = thread::Builder::new()
            .name(WRITER_NAME.to_owned())
            .spawn(move || {
                let _span = span.entered();
                if sender.send(set(&places, &turn.name, turn.on)).is_err() {
                    tracing::debug!("a program turned for a screen gone");
                }
            });
        match spawned {
            Ok(_) => {
                state.writing = Some(receiver);
                drop(state);
                self.watch();
            }
            Err(error) => {
                tracing::error!(%error, "no thread to turn a program of the session");
                drop(state);
                self.written(Err(ui::StartupRefusal::Unwritable));
            }
        }
    }

    /// The first turn asked is over: its line turned, or left as it was with
    /// the reason said.
    fn written(&self, written: Result<(), ui::StartupRefusal>) {
        let turn = {
            let mut state = self.0.borrow_mut();
            state.writing = None;
            let Some(turn) = state.turns.pop_front() else {
                return;
            };
            if written.is_ok() {
                let State {
                    programs,
                    components,
                    ..
                } = &mut *state;
                for line in programs.iter_mut().chain(components) {
                    if line.name == turn.name {
                        line.shown.enabled = turn.on;
                    }
                }
            }
            state.show_lines();
            turn
        };
        if let Err(refusal) = written {
            self.say_refused(Some((&turn, refusal)));
        }
        self.write_next();
    }

    fn say_refused(&self, refused: Option<(&Turn, ui::StartupRefusal)>) {
        self.with_global(|global| {
            if let Some((turn, refusal)) = refused {
                global.set_refused_title(turn.title.clone());
                global.set_refused_on(turn.on);
                global.set_refusal(refusal);
            } else {
                global.set_refusal(ui::StartupRefusal::None);
            }
        });
    }

    /// Lets the turns asked be written, and waits for them a little.
    pub fn shut_down(&self) {
        self.0.borrow_mut().on_page = false;
        let deadline = Instant::now() + LAST_WRITE_WAIT;
        loop {
            let written = {
                let state = self.0.borrow();
                let Some(writing) = &state.writing else {
                    return;
                };
                writing.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            };
            match written {
                Ok(written) => self.written(written.map_err(|error| refusal(&error))),
                Err(RecvTimeoutError::Disconnected) => {
                    self.written(Err(ui::StartupRefusal::Unwritable));
                }
                Err(RecvTimeoutError::Timeout) => {
                    let left = self.0.borrow().turns.len();
                    tracing::warn!(left, waited = ?LAST_WRITE_WAIT, "programs still being turned: abandoned");
                    return;
                }
            }
        }
    }
}

/// `entries` from A by their titles, each with its icon when it has one that
/// can be drawn.
fn with_icons(mut entries: Vec<StartupEntry>, roots: &IconRoots) -> Vec<Program> {
    entries.sort_by(|left, right| by_name(&left.title, &right.title));
    entries
        .into_iter()
        .map(|entry| {
            let icon = entry
                .icon
                .as_deref()
                .and_then(|icon| icons::find(icon, roots))
                // Why not is traced there.
                .and_then(|path| icons::load(&path).ok());
            (entry, icon)
        })
        .collect()
}

fn by_title(mut services: Vec<Service>) -> Vec<Service> {
    services.sort_by(|left, right| by_name(&left.title, &right.title));
    services
}

fn refusal(error: &SetError) -> ui::StartupRefusal {
    match error {
        SetError::Changed => ui::StartupRefusal::Changed,
        SetError::Linked => ui::StartupRefusal::Linked,
        SetError::Overridden => ui::StartupRefusal::Overridden,
        SetError::Unverified => ui::StartupRefusal::Unverified,
        SetError::Unwritable { error, .. } => match error.kind() {
            ErrorKind::StorageFull | ErrorKind::QuotaExceeded => ui::StartupRefusal::DiskFull,
            ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => {
                ui::StartupRefusal::NotPermitted
            }
            _ => ui::StartupRefusal::Unwritable,
        },
    }
}

#[cfg(test)]
pub mod tests;
