//! How the computer stands towards the network: the programs it can reach
//! ([`access`]), the firewall in front of them ([`firewall`]), how one signs
//! in to its SSH server ([`ssh`]), and when the system last installed updates
//! by itself. Read without a password, never changed. What was not read is
//! unknown, never good.

mod access;
mod firewall;
mod ssh;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read as _};
use std::path::Path;
use std::time::{Instant, SystemTime};

use okapi_platform::{ListeningSocket, Reach};
use okapi_rules::Language;

pub use access::{Access, Name};
pub use firewall::{Firewall, SshAdvice};
pub use ssh::{Logins, Reason, Setting, SettingsError, Ssh};

use crate::packages::apt;
use crate::packages::systemd_system::{MOST_UNITS, System, SystemError, Unit, UnitName};

const UFW_SETTINGS: &str = "/etc/ufw/ufw.conf";
const UFW_DEFAULTS: &str = "/etc/default/ufw";
const SSH_SETTINGS: &str = "/etc/ssh";
const SSH_SERVERS: [&str; 2] = ["/usr/sbin/sshd", "/usr/bin/sshd"];
const AUTOMATIC_STAMP: &str = "unattended-upgrades-stamp";
/// The most read of a file of settings.
const SETTINGS_LIMIT: u64 = 64 * 1024;

/// What is read of the machine: its own, or a test's.
pub trait Sources: Send + Sync {
    /// # Errors
    /// The kernel's refusal.
    fn sockets(&self) -> io::Result<Vec<ListeningSocket>>;
    /// The names of the user's processes behind sockets, by inode.
    ///
    /// # Errors
    /// `/proc` not listed.
    fn owners(&self, inodes: &BTreeSet<u64>) -> io::Result<BTreeMap<u64, String>>;
    /// What systemd says of each of `names`, in their order.
    ///
    /// # Errors
    /// Its refusal, or no answer.
    fn units(&self, names: &[UnitName]) -> Result<Vec<Unit>, SystemError>;
    /// The text of `ufw.conf`: whether ufw is enabled.
    ///
    /// # Errors
    /// The file not read.
    fn ufw_settings(&self) -> io::Result<String>;
    /// The text of ufw's defaults: what it does without a rule.
    ///
    /// # Errors
    /// The file not read.
    fn ufw_defaults(&self) -> io::Result<String>;
    /// Whether an SSH server is installed.
    fn ssh_installed(&self) -> bool;
    /// How one signs in to the SSH server, by its settings.
    ///
    /// # Errors
    /// Settings not read whole, or not understood.
    fn ssh_logins(&self) -> Result<Logins, SettingsError>;
    /// When the system last installed updates by itself, if it ever did.
    ///
    /// # Errors
    /// The stamp not read.
    fn automatic(&self) -> io::Result<Option<SystemTime>>;
    /// The name of the application of a `.desktop` identifier.
    ///
    /// # Errors
    /// Its file not read.
    fn application(&self, identifier: &str) -> io::Result<Option<String>>;
}

/// This machine, the applications named in a language.
#[derive(Debug, Clone, Copy)]
pub struct SystemSources(pub Language);

impl Sources for SystemSources {
    fn sockets(&self) -> io::Result<Vec<ListeningSocket>> {
        okapi_platform::listening_sockets()
    }

    fn owners(&self, inodes: &BTreeSet<u64>) -> io::Result<BTreeMap<u64, String>> {
        okapi_platform::socket_owners(inodes)
    }

    fn units(&self, names: &[UnitName]) -> Result<Vec<Unit>, SystemError> {
        System::connect()?.units(names)
    }

    fn ufw_settings(&self) -> io::Result<String> {
        settings(Path::new(UFW_SETTINGS))
    }

    fn ufw_defaults(&self) -> io::Result<String> {
        settings(Path::new(UFW_DEFAULTS))
    }

    fn ssh_installed(&self) -> bool {
        SSH_SERVERS.iter().any(|path| {
            Path::new(path)
                .try_exists()
                .inspect_err(|error| tracing::warn!(path, %error, "SSH server not looked for"))
                .unwrap_or(false)
        })
    }

    fn ssh_logins(&self) -> Result<Logins, SettingsError> {
        ssh::logins(Path::new(SSH_SETTINGS))
    }

    fn automatic(&self) -> io::Result<Option<SystemTime>> {
        automatic_in(Path::new(apt::PERIODIC))
    }

    fn application(&self, identifier: &str) -> io::Result<Option<String>> {
        okapi_platform::application_name(identifier, self.0)
    }
}

/// The text of the file at `path`, a link followed as ufw and
/// sshd do.
fn settings(path: &Path) -> io::Result<String> {
    let file = okapi_platform::open_for_reading(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    let mut text = String::new();
    let read = file.take(SETTINGS_LIMIT + 1).read_to_string(&mut text)?;
    if u64::try_from(read).is_ok_and(|read| read <= SETTINGS_LIMIT) {
        Ok(text)
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "longer than settings are",
        ))
    }
}

fn automatic_in(periodic: &Path) -> io::Result<Option<SystemTime>> {
    match fs::symlink_metadata(periodic.join(AUTOMATIC_STAMP)) {
        Ok(metadata) => metadata.modified().map(Some),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// How the computer stands towards the network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Protection {
    /// The programs that listen, those the network reaches first; `None`
    /// when they could not be read.
    pub accesses: Option<Vec<Access>>,
    pub firewall: Firewall,
    pub ufw_installed: bool,
    pub ssh: Ssh,
    /// When the system last installed updates by itself, when known.
    pub automatic: Option<SystemTime>,
}

impl Protection {
    /// Nothing was read.
    pub const UNREAD: Self = Self {
        accesses: None,
        firewall: Firewall::Unread,
        ufw_installed: false,
        ssh: Ssh::Unread,
        automatic: None,
    };
}

/// The units known, by name.
type Units = BTreeMap<UnitName, Unit>;

/// Reads how the computer stands. It waits for the bus: call it from a
/// thread.
pub fn read(sources: &dyn Sources) -> Protection {
    let _span = tracing::info_span!("protection").entered();
    let started = Instant::now();
    let sockets = sources
        .sockets()
        .inspect_err(|error| tracing::warn!(%error, "ports listened to not read"))
        .ok();
    if let Some(sockets) = &sockets {
        let within = |reach| {
            sockets
                .iter()
                .filter(|socket| socket.reach == reach)
                .count()
        };
        tracing::info!(
            network = within(Reach::Network),
            virtual_bridge = within(Reach::VirtualBridge),
            loopback = within(Reach::Loopback),
            elapsed = ?started.elapsed(),
            "ports listened to read"
        );
        tracing::debug!(?sockets, "ports listened to");
    }
    let listened = sockets.as_deref().unwrap_or_default();
    let units = units(sources, listened);
    let firewall = firewall::read(sources, units.as_ref(), sockets.as_deref());
    let protection = Protection {
        accesses: sockets
            .as_deref()
            .map(|sockets| access::accesses(sources, sockets, &units.clone().unwrap_or_default())),
        firewall,
        ufw_installed: units.as_ref().is_some_and(firewall::ufw_installed),
        ssh: ssh::read(sources, units.as_ref()),
        automatic: sources
            .automatic()
            .inspect_err(|error| tracing::warn!(path = apt::PERIODIC, %error, "last automatic update not dated"))
            .ok()
            .flatten(),
    };
    tracing::info!(
        ?firewall,
        ufw_installed = protection.ufw_installed,
        ssh = ?protection.ssh,
        programs = protection.accesses.as_ref().map(Vec::len),
        unnamed = protection.accesses.as_ref().map(|accesses| {
            accesses
                .iter()
                .filter(|access| access.name == Name::Unknown)
                .count()
        }),
        automatic = ?protection.automatic,
        elapsed = ?started.elapsed(),
        "protection read"
    );
    protection
}

/// What systemd says of the firewalls, of the SSH server, and of the units
/// behind `sockets`; `None` when it does not answer.
fn units(sources: &dyn Sources, sockets: &[ListeningSocket]) -> Option<Units> {
    let fixed: Vec<UnitName> = firewall::UNITS.map(UnitName::fixed).into();
    let found: BTreeSet<UnitName> = sockets
        .iter()
        .filter_map(|socket| UnitName::of_cgroup(socket.cgroup.as_deref()?))
        .flat_map(|unit| [unit.service(), unit])
        .filter(|unit| !fixed.contains(unit))
        .collect();
    let all = fixed.len() + found.len();
    if all > MOST_UNITS {
        tracing::warn!(units = all, "too many units: some keep their bare name");
    }
    let names: Vec<UnitName> = fixed
        .iter()
        .cloned()
        .chain(found)
        .take(MOST_UNITS)
        .collect();
    let asked = |names: &[UnitName]| {
        sources
            .units(names)
            .inspect_err(|error| tracing::warn!(units = names.len(), %error, "units not read"))
            .map(|units| names.iter().cloned().zip(units).collect::<Units>())
    };
    match asked(&names) {
        Ok(units) => Some(units),
        // One name systemd refuses fails them all: the firewall's own are
        // sure. No answer at all is not waited for twice.
        Err(SystemError::Bus(zbus::Error::MethodError(..)) | SystemError::Mismatched { .. })
            if names.len() > fixed.len() =>
        {
            asked(&fixed).ok()
        }
        Err(_) => None,
    }
}

#[cfg(test)]
mod tests;
