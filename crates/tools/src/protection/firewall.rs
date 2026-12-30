//! What the firewall in front of the computer does, as far as anyone may
//! read: its rules are the administrator's alone. Without them, only ufw
//! enabled, running and refusing by default is good.

use std::collections::BTreeSet;

use okapi_platform::{ListeningSocket, Reach};

use super::access::is_published;
use super::{Sources, Units};
use crate::packages::systemd_system::{Unit, UnitName};

const UFW: &str = "ufw.service";
const FIREWALLD: &str = "firewalld.service";
/// The services that load rules only the administrator reads.
const RULES: [&str; 3] = [
    "nftables.service",
    "netfilter-persistent.service",
    "iptables.service",
];
/// Every name of the SSH server: as a service, or started by its socket.
const SSH: [&str; 4] = ["ssh.service", "sshd.service", "ssh.socket", "sshd.socket"];
/// Every unit the firewall is judged by.
pub(super) const UNITS: [&str; 9] = [
    UFW, FIREWALLD, RULES[0], RULES[1], RULES[2], SSH[0], SSH[1], SSH[2], SSH[3],
];
const SSH_PORT: u16 = 22;

/// What to do for the SSH server before ufw is turned on, which may cut off
/// whoever is connected from afar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SshAdvice {
    /// No SSH server.
    None,
    /// It listens on its usual port: `ufw allow ssh` keeps it reached.
    Allow,
    /// It may listen on another port, which only the user knows.
    OwnPort,
}

/// What the firewall is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Firewall {
    /// systemd did not answer.
    Unread,
    Firewalld,
    UfwOn,
    /// ufw runs, and lets in whatever no rule refuses.
    UfwOpen,
    /// ufw is there, its state not read or not understood.
    UfwUnread,
    /// Rules are loaded by a service, read by the administrator alone.
    RulesUnread,
    NoneFound,
    FirewalldOff,
    /// ufw is off, the programs it would filter not known.
    UfwOffUnknown,
    /// ufw is off, before at least a program it would filter.
    UfwOffExposed(SshAdvice),
    /// ufw is off, and would filter nothing.
    UfwOff,
}

impl Firewall {
    /// Whether some firewall runs, and may refuse part of what listens: not
    /// ufw letting everything in.
    #[must_use]
    pub const fn may_filter(self) -> bool {
        matches!(self, Self::Firewalld | Self::UfwOn | Self::RulesUnread)
    }
}

fn unit<'a>(units: &'a Units, name: &'static str) -> Option<&'a Unit> {
    units.get(&UnitName::fixed(name))
}

fn is_active(units: &Units, name: &'static str) -> bool {
    unit(units, name).is_some_and(Unit::is_active)
}

pub(super) fn ufw_installed(units: &Units) -> bool {
    unit(units, UFW).is_some_and(Unit::is_installed)
}

/// Whether the SSH server runs, or its socket would start it.
pub(super) fn ssh_may_run(units: &Units) -> bool {
    SSH.iter()
        .any(|name| unit(units, name).is_some_and(Unit::may_run))
}

/// The firewall, `sockets` being what listens when it was read.
pub(super) fn read(
    sources: &dyn Sources,
    units: Option<&Units>,
    sockets: Option<&[ListeningSocket]>,
) -> Firewall {
    let Some(units) = units else {
        return Firewall::Unread;
    };
    for name in UNITS {
        let unit = unit(units, name);
        tracing::debug!(name, load = ?unit.map(|unit| &unit.load), active = ?unit.map(|unit| &unit.active), "unit of the firewall");
    }
    if is_active(units, FIREWALLD) {
        return Firewall::Firewalld;
    }
    let ufw = ufw_installed(units);
    if ufw {
        match enabled(sources) {
            Some(true) if is_active(units, UFW) => {
                return match lets_in(sources) {
                    Some(false) => Firewall::UfwOn,
                    Some(true) => Firewall::UfwOpen,
                    None => Firewall::UfwUnread,
                };
            }
            Some(false) => {}
            Some(true) | None => return Firewall::UfwUnread,
        }
    }
    if RULES.iter().any(|name| is_active(units, name)) {
        return Firewall::RulesUnread;
    }
    if !ufw {
        return if unit(units, FIREWALLD).is_some_and(Unit::is_installed) {
            Firewall::FirewalldOff
        } else {
            Firewall::NoneFound
        };
    }
    let Some(sockets) = sockets else {
        return Firewall::UfwOffUnknown;
    };
    if sockets
        .iter()
        .any(|socket| socket.reach == Reach::Network && !is_published(socket))
    {
        Firewall::UfwOffExposed(ssh_advice(units, sockets))
    } else {
        Firewall::UfwOff
    }
}

/// Whether ufw is enabled; `None` when its settings are not understood.
fn enabled(sources: &dyn Sources) -> Option<bool> {
    let text = sources
        .ufw_settings()
        .inspect_err(
            |error| tracing::warn!(path = super::UFW_SETTINGS, %error, "settings of ufw not read"),
        )
        .ok()?;
    let value = assigned(&text, "ENABLED");
    tracing::info!(?value, "ufw enabled by its settings");
    // As `ufw-init` compares it.
    match value? {
        "yes" | "YES" => Some(true),
        "no" | "NO" => Some(false),
        _ => None,
    }
}

/// Whether ufw lets in what no rule names; `None` when not understood.
fn lets_in(sources: &dyn Sources) -> Option<bool> {
    let text = sources
        .ufw_defaults()
        .inspect_err(
            |error| tracing::warn!(path = super::UFW_DEFAULTS, %error, "defaults of ufw not read"),
        )
        .ok()?;
    let value = assigned(&text, "DEFAULT_INPUT_POLICY");
    tracing::info!(?value, "what ufw does by default");
    match value? {
        "DROP" | "REJECT" => Some(false),
        "ACCEPT" => Some(true),
        _ => None,
    }
}

/// The value that a file of shell assignments leaves to `key`: its last,
/// without its quotes nor the comment that follows. `None` without one, or
/// when the last is more than a plain value.
fn assigned<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let last = text
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix(key)?.strip_prefix('='))
        .next_back()?;
    let quote = last.chars().next().filter(|first| "\"'".contains(*first));
    let (value, rest) = match quote {
        Some(quote) => last[quote.len_utf8()..].split_once(quote)?,
        None => last.split_at(last.find(char::is_whitespace).unwrap_or(last.len())),
    };
    let rest_is_comment = rest.is_empty()
        || rest.starts_with(char::is_whitespace)
            && (rest.trim().is_empty() || rest.trim_start().starts_with('#'));
    rest_is_comment.then_some(value)
}

fn ssh_advice(units: &Units, sockets: &[ListeningSocket]) -> SshAdvice {
    let ports: BTreeSet<u16> = sockets
        .iter()
        .filter(|socket| {
            socket
                .cgroup
                .as_deref()
                .and_then(UnitName::of_cgroup)
                .is_some_and(|unit| SSH.contains(&unit.as_str()))
        })
        .map(|socket| socket.port)
        .collect();
    let runs = !ports.is_empty() || ssh_may_run(units);
    let advice = if runs {
        if ports.iter().eq([&SSH_PORT]) {
            SshAdvice::Allow
        } else {
            SshAdvice::OwnPort
        }
    } else if sockets.iter().any(|socket| socket.port == SSH_PORT) {
        SshAdvice::Allow
    } else {
        SshAdvice::None
    };
    tracing::info!(runs, ?ports, ?advice, "SSH server, before a firewall");
    advice
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_is_the_last_one_the_shell_would_keep() {
        let value = |text| assigned(text, "ENABLED");
        for (text, expected) in [
            ("# ENABLED=no\nENABLED=yes\n", "yes"),
            ("ENABLED=no\nENABLED=yes", "yes"),
            ("ENABLED=\"yes\" # on", "yes"),
            ("ENABLED='no'\t\n", "no"),
            ("  ENABLED=yes   # since", "yes"),
            ("ENABLED=", ""),
        ] {
            assert_eq!(value(text), Some(expected), "{text}");
        }
        for text in [
            "",
            "NOT_ENABLED=yes",
            "ENABLED = yes",
            "ENABLED=\"yes",
            "ENABLED=\"y\"es",
            "ENABLED=yes no",
            "ENABLED=yes\nENABLED=no; ENABLED=yes",
        ] {
            assert_eq!(value(text), None, "{text}");
        }
    }
}
