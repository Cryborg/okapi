//! The protection screen: the programs the network reaches, the firewall and
//! the SSH server (`okapi_tools::protection`), read on a thread each time the page shows,
//! beside what the updates screen knows. What was read before stays shown
//! until the new reading is there.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::Duration;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use okapi_rules::Language;
use okapi_tools::protection::{
    self, Access, Firewall, Name, Protection, Ssh, SshAdvice, SystemSources,
};
use slint::{ComponentHandle as _, ModelRc, SharedString, VecModel};

use crate::dates::{MINUTES_EVERY, minutes_since};
use crate::shown::{show, shown};
use crate::ui;
use crate::updates::UpdatesScreen;

const READER_NAME: &str = "okapi-protection-read";
/// How often the window looks for what the thread read, while it reads.
const ANSWER_EVERY: Duration = Duration::from_millis(50);

const ALLOW_SSH: &str = "sudo ufw allow ssh";
const TURN_UFW_ON: &str = "sudo ufw enable";
const SAY_UFW: &str = "sudo ufw status";
const LIST_RULES: &str = "sudo nft list ruleset";
const SAY_SSH: &str = "sudo sshd -T";

type Read = Arc<dyn Fn(Language) -> Protection + Send + Sync>;

/// How the screen reads the machine, and its clock: the system's, or a
/// test's.
#[derive(Clone)]
pub struct ProtectionSeams {
    pub read: Read,
    pub now: fn() -> Timestamp,
    pub zone: TimeZone,
}

impl std::fmt::Debug for ProtectionSeams {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ProtectionSeams")
            .finish_non_exhaustive()
    }
}

impl ProtectionSeams {
    pub fn system() -> Self {
        Self {
            read: Arc::new(|language| protection::read(&SystemSources(language))),
            now: Timestamp::now,
            zone: crate::dashboard::system_zone(),
        }
    }
}

struct State {
    window: slint::Weak<ui::AppWindow>,
    seams: ProtectionSeams,
    language: Language,
    updates: UpdatesScreen,
    reading: Option<Receiver<Protection>>,
    read_at: Option<Timestamp>,
    commands: Rc<VecModel<SharedString>>,
    from_network: Rc<VecModel<ui::AccessLine>>,
    local: Rc<VecModel<ui::AccessLine>>,
    answer_timer: slint::Timer,
    minutes_timer: slint::Timer,
}

/// The protection screen.
#[derive(Clone)]
pub struct ProtectionScreen(Rc<RefCell<State>>);

impl std::fmt::Debug for ProtectionScreen {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ProtectionScreen")
            .finish_non_exhaustive()
    }
}

impl ProtectionScreen {
    pub fn attach(
        window: &ui::AppWindow,
        seams: ProtectionSeams,
        updates: &UpdatesScreen,
        language: Language,
    ) -> Self {
        let screen = Self(Rc::new(RefCell::new(State {
            window: window.as_weak(),
            seams,
            language,
            updates: updates.clone(),
            reading: None,
            read_at: None,
            commands: Rc::default(),
            from_network: Rc::default(),
            local: Rc::default(),
            answer_timer: slint::Timer::default(),
            minutes_timer: slint::Timer::default(),
        })));
        let global = window.global::<ui::Protection>();
        {
            let state = screen.0.borrow();
            global.set_commands(ModelRc::from(Rc::clone(&state.commands)));
            global.set_from_network(ModelRc::from(Rc::clone(&state.from_network)));
            global.set_local(ModelRc::from(Rc::clone(&state.local)));
        }
        let weak = Rc::downgrade(&screen.0);
        global.on_check_again(move || {
            if let Some(state) = weak.upgrade() {
                Self(state).check_again();
            }
        });
        // Asked only: Slint does not say whether the system's clipboard got
        // it.
        global.on_command_copied(|command| tracing::info!(%command, "copy of a command asked"));
        screen
    }

    /// Reads each time the page shows; the updates screen follows it too.
    pub fn page_shown(&self, page: ui::Page) {
        if page == ui::Page::Protection {
            tracing::info!("protection opened");
            self.read();
            self.show_moment();
            self.watch_minutes();
        } else {
            self.0.borrow().minutes_timer.stop();
        }
    }

    fn check_again(&self) {
        tracing::info!("protection checked again");
        let updates = self.0.borrow().updates.clone();
        updates.check_again();
        self.read();
    }

    fn with_global(&self, act: impl FnOnce(&ui::Protection<'_>)) {
        let window = self.0.borrow().window.upgrade();
        if let Some(window) = window {
            act(&window.global::<ui::Protection>());
        }
    }

    /// Reads on a thread, unless one reads already.
    fn read(&self) {
        if self.0.borrow().reading.is_some() {
            return;
        }
        let (read, language) = {
            let state = self.0.borrow();
            (Arc::clone(&state.seams.read), state.language)
        };
        let (sender, receiver) = mpsc::channel();
        let spawned = thread::Builder::new()
            .name(READER_NAME.to_owned())
            .spawn(move || {
                if sender.send(read(language)).is_err() {
                    tracing::debug!("protection read for a screen gone");
                }
            });
        if let Err(error) = spawned {
            tracing::error!(%error, "no thread to read the protection");
            self.show(&Protection::UNREAD);
            return;
        }
        self.with_global(|global| global.set_reading(true));
        let mut state = self.0.borrow_mut();
        state.reading = Some(receiver);
        let weak = Rc::downgrade(&self.0);
        state
            .answer_timer
            .start(slint::TimerMode::Repeated, ANSWER_EVERY, move || {
                if let Some(state) = weak.upgrade() {
                    Self(state).take();
                }
            });
    }

    fn take(&self) {
        let protection = {
            let state = self.0.borrow();
            let Some(reading) = &state.reading else {
                state.answer_timer.stop();
                return;
            };
            match reading.try_recv() {
                Err(TryRecvError::Empty) => return,
                Ok(protection) => protection,
                Err(TryRecvError::Disconnected) => {
                    tracing::error!("the reading of the protection ended without a word");
                    Protection::UNREAD
                }
            }
        };
        self.show(&protection);
    }

    /// Shows what a reading over came to.
    fn show(&self, protection: &Protection) {
        let (now, automatic) = {
            let mut state = self.0.borrow_mut();
            state.reading = None;
            state.answer_timer.stop();
            let now = (state.seams.now)();
            state.read_at = Some(now);
            show(
                &state.commands,
                commands(protection.firewall)
                    .iter()
                    .map(|command| SharedString::from(*command))
                    .collect(),
            );
            let (from_network, local): (Vec<_>, Vec<_>) = protection
                .accesses
                .iter()
                .flatten()
                .partition(|access| access.from_network);
            let lines = |accesses: Vec<&Access>| {
                accesses
                    .into_iter()
                    .map(|access| line(access, protection.ufw_installed))
                    .collect()
            };
            show(&state.from_network, lines(from_network));
            show(&state.local, lines(local));
            let automatic = protection
                .automatic
                .map(|at| crate::dashboard::moment_of_time(at, now, &state.seams.zone));
            (now, automatic)
        };
        tracing::debug!(%now, "protection shown");
        self.with_global(|global| {
            global.set_firewall(firewall_shown(protection.firewall));
            global.set_filtered(protection.firewall.may_filter());
            global.set_own_ssh_port(
                protection.firewall == Firewall::UfwOffExposed(SshAdvice::OwnPort),
            );
            show_ssh(global, &protection.ssh);
            global.set_accesses_read(protection.accesses.is_some());
            global.set_has_automatic(automatic.is_some());
            global.set_automatic(automatic.unwrap_or_default());
            global.set_reading(false);
            global.set_has_read(true);
        });
        self.show_moment();
    }

    fn watch_minutes(&self) {
        let weak = Rc::downgrade(&self.0);
        self.0
            .borrow()
            .minutes_timer
            .start(slint::TimerMode::Repeated, MINUTES_EVERY, move || {
                if let Some(state) = weak.upgrade() {
                    Self(state).show_moment();
                }
            });
    }

    /// Says again how long ago the last reading was.
    fn show_moment(&self) {
        let said = {
            let state = self.0.borrow();
            let now = (state.seams.now)();
            state.read_at.and_then(|at| {
                let moment = crate::dashboard::moment(at.as_second(), now, &state.seams.zone)?;
                Some((shown(minutes_since(at, now)), moment))
            })
        };
        if let Some((minutes, at)) = said {
            self.with_global(|global| {
                global.set_minutes(minutes);
                global.set_read_at(at);
            });
        }
    }
}

/// What the user may run about `firewall`, shown to copy (invariant 4).
const fn commands(firewall: Firewall) -> &'static [&'static str] {
    match firewall {
        Firewall::UfwUnread => &[SAY_UFW],
        Firewall::RulesUnread => &[LIST_RULES],
        // The access of whoever is connected first: turned on, ufw cuts it.
        Firewall::UfwOffExposed(SshAdvice::Allow) => &[ALLOW_SSH, TURN_UFW_ON],
        Firewall::UfwOffExposed(SshAdvice::None | SshAdvice::OwnPort) => &[TURN_UFW_ON],
        Firewall::Unread
        | Firewall::Firewalld
        | Firewall::UfwOn
        | Firewall::UfwOpen
        | Firewall::NoneFound
        | Firewall::FirewalldOff
        | Firewall::UfwOffUnknown
        | Firewall::UfwOff => &[],
    }
}

const fn firewall_shown(firewall: Firewall) -> ui::FirewallShown {
    match firewall {
        Firewall::Unread => ui::FirewallShown::Unread,
        Firewall::Firewalld => ui::FirewallShown::Firewalld,
        Firewall::UfwOn => ui::FirewallShown::UfwOn,
        Firewall::UfwOpen => ui::FirewallShown::UfwOpen,
        Firewall::UfwUnread => ui::FirewallShown::UfwUnread,
        Firewall::RulesUnread => ui::FirewallShown::RulesUnread,
        Firewall::NoneFound => ui::FirewallShown::NoneFound,
        Firewall::FirewalldOff => ui::FirewallShown::FirewalldOff,
        Firewall::UfwOffUnknown => ui::FirewallShown::UfwOffUnknown,
        Firewall::UfwOffExposed(_) => ui::FirewallShown::UfwOffExposed,
        Firewall::UfwOff => ui::FirewallShown::UfwOff,
    }
}

fn show_ssh(global: &ui::Protection<'_>, ssh: &Ssh) {
    let (setting, file, line) = match ssh {
        Ssh::Varies(setting)
        | Ssh::Combined(setting)
        | Ssh::EmptyPassword(setting)
        | Ssh::RootPassword(setting) => (
            setting.text.as_str().into(),
            setting.file.display().to_string().into(),
            shown(setting.line),
        ),
        Ssh::Absent
        | Ssh::Unread
        | Ssh::Stopped
        | Ssh::Refused
        | Ssh::Unreadable
        | Ssh::Password
        | Ssh::KeyOnly => Default::default(),
    };
    global.set_ssh(ssh_shown(ssh));
    global.set_ssh_setting(setting);
    global.set_ssh_file(file);
    global.set_ssh_line(line);
    global.set_ssh_command(ssh_command(ssh).unwrap_or_default().into());
}

/// What the user may run about the SSH server, shown to copy (invariant 4).
const fn ssh_command(ssh: &Ssh) -> Option<&'static str> {
    match ssh {
        Ssh::Refused | Ssh::Unreadable => Some(SAY_SSH),
        // Asked without an account, sshd leaves its blocks out: its answer
        // would be wrong where they matter.
        Ssh::Varies(_)
        | Ssh::Absent
        | Ssh::Unread
        | Ssh::Stopped
        | Ssh::Combined(_)
        | Ssh::EmptyPassword(_)
        | Ssh::RootPassword(_)
        | Ssh::Password
        | Ssh::KeyOnly => None,
    }
}

const fn ssh_shown(ssh: &Ssh) -> ui::SshShown {
    match ssh {
        Ssh::Absent => ui::SshShown::Absent,
        Ssh::Unread => ui::SshShown::Unread,
        Ssh::Stopped => ui::SshShown::Stopped,
        Ssh::Refused => ui::SshShown::Refused,
        Ssh::Unreadable => ui::SshShown::Unreadable,
        Ssh::Varies(_) => ui::SshShown::Varies,
        Ssh::Combined(_) => ui::SshShown::Combined,
        Ssh::EmptyPassword(_) => ui::SshShown::EmptyPassword,
        Ssh::RootPassword(_) => ui::SshShown::RootPassword,
        Ssh::Password => ui::SshShown::Password,
        Ssh::KeyOnly => ui::SshShown::KeyOnly,
    }
}

fn line(access: &Access, ufw_installed: bool) -> ui::AccessLine {
    let (kind, name, detail) = match &access.name {
        Name::Service { title, unit } => (ui::AccessKind::Service, Some(title), unit.as_ref()),
        Name::Docker { .. } => (ui::AccessKind::Docker, None, None),
        Name::Program { name, application } => {
            (ui::AccessKind::Program, Some(name), application.as_ref())
        }
        Name::Unknown => (ui::AccessKind::Unknown, None, None),
    };
    let text = |text: Option<&String>| text.map(SharedString::from).unwrap_or_default();
    ui::AccessLine {
        kind,
        name: text(name),
        detail: text(detail),
        ports: access
            .ports
            .iter()
            .map(u16::to_string)
            .collect::<Vec<_>>()
            .join(", ")
            .into(),
        port_count: shown(access.ports.len()),
        unfiltered: ufw_installed
            && access.from_network
            && access.name == Name::Docker { published: true },
    }
}

#[cfg(test)]
pub mod tests;
