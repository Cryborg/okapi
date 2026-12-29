//! The programs that listen, a line each: named by their systemd unit, or by
//! their process and the application it runs in.

use std::collections::{BTreeMap, BTreeSet};

use okapi_platform::{ListeningSocket, Reach, SCOPE_SUFFIX};

use super::{Sources, Units};
use crate::one_line;
use crate::packages::systemd_system::UnitName;

/// Docker's daemon, as a package and as a snap: it holds the ports its
/// containers publish, which reach them before ufw's rules.
const DOCKER_DAEMONS: [&str; 2] = ["docker.service", "snap.docker.dockerd.service"];
const CONTAINER_PREFIX: &str = "docker-";

/// A program that listens, and its ports of one reach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Access {
    pub name: Name,
    /// In order, each once.
    pub ports: Vec<u16>,
    /// The network reaches it; otherwise this computer alone does, its
    /// virtual machines and containers included.
    pub from_network: bool,
}

/// What a program that listens is called. Every text is on one line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Name {
    /// A service of the system: how systemd describes it, and its unit when
    /// it says more.
    Service {
        title: String,
        unit: Option<String>,
    },
    /// Docker; `published`: a port ufw does not filter.
    Docker {
        published: bool,
    },
    /// A process of the user's, and the application it runs in.
    Program {
        name: String,
        application: Option<String>,
    },
    Unknown,
}

/// Which program holds a socket.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Holder {
    /// By its service, for a socket that starts one.
    Unit(UnitName),
    Docker {
        published: bool,
    },
    Program {
        name: String,
        desktop_id: Option<String>,
    },
    /// By its control group.
    Unknown(Option<String>),
}

impl Holder {
    fn of(socket: &ListeningSocket, owners: &BTreeMap<u64, String>) -> Self {
        if is_published(socket) {
            return Self::Docker { published: true };
        }
        let cgroup = socket.cgroup.as_deref();
        if let Some(unit) = cgroup.and_then(UnitName::of_cgroup) {
            return if is_container(&unit) {
                Self::Docker { published: false }
            } else {
                Self::Unit(unit.service())
            };
        }
        match owners.get(&socket.inode).map(|name| one_line(name)) {
            Some(name) if !name.is_empty() => Self::Program {
                name,
                desktop_id: cgroup.and_then(okapi_platform::desktop_id),
            },
            _ => Self::Unknown(socket.cgroup.clone()),
        }
    }

    fn name(&self, sources: &dyn Sources, units: &Units) -> Name {
        match self {
            Self::Unit(unit) => service_name(unit, units),
            Self::Docker { published } => Name::Docker {
                published: *published,
            },
            Self::Program { name, desktop_id } => Name::Program {
                name: name.clone(),
                application: desktop_id
                    .as_deref()
                    .and_then(|identifier| application(sources, identifier))
                    .filter(|application| !application.eq_ignore_ascii_case(name)),
            },
            Self::Unknown(_) => Name::Unknown,
        }
    }
}

/// Whether Docker publishes this port for a container: ufw does not filter
/// it.
pub(super) fn is_published(socket: &ListeningSocket) -> bool {
    socket
        .cgroup
        .as_deref()
        .and_then(UnitName::of_cgroup)
        .is_some_and(|unit| DOCKER_DAEMONS.contains(&unit.as_str()))
}

/// Whether `unit` is a container on the computer's own network.
fn is_container(unit: &UnitName) -> bool {
    unit.as_str().starts_with(CONTAINER_PREFIX) && unit.as_str().ends_with(SCOPE_SUFFIX)
}

fn service_name(service: &UnitName, units: &Units) -> Name {
    let short = service.short().to_owned();
    // A socket may have no service of its name: it says itself what it is.
    let described = units
        .get(service)
        .filter(|unit| unit.is_installed())
        .or_else(|| {
            units
                .iter()
                .find(|(name, unit)| name.service() == *service && unit.is_installed())
                .map(|(_, unit)| unit)
        })
        .map(|unit| one_line(&unit.description))
        .filter(|title| !title.is_empty() && *title != short && title != service.as_str());
    match described {
        Some(title) => Name::Service {
            title,
            unit: Some(short),
        },
        None => Name::Service {
            title: short,
            unit: None,
        },
    }
}

fn application(sources: &dyn Sources, identifier: &str) -> Option<String> {
    sources
        .application(identifier)
        .inspect_err(|error| tracing::debug!(identifier, %error, "application not named"))
        .ok()
        .flatten()
        .map(|name| one_line(&name))
        .filter(|name| !name.is_empty())
}

/// The programs behind `sockets`, a line each and for each reach: those the
/// network reaches first, then by name, the unknown last.
pub(super) fn accesses(
    sources: &dyn Sources,
    sockets: &[ListeningSocket],
    units: &Units,
) -> Vec<Access> {
    let without_unit: BTreeSet<u64> = sockets
        .iter()
        .filter(|socket| {
            socket
                .cgroup
                .as_deref()
                .and_then(UnitName::of_cgroup)
                .is_none()
        })
        .map(|socket| socket.inode)
        .collect();
    let owners = if without_unit.is_empty() {
        BTreeMap::new()
    } else {
        sources
            .owners(&without_unit)
            .inspect_err(|error| tracing::warn!(%error, "processes that listen not read"))
            .unwrap_or_default()
    };
    let mut ports = BTreeMap::<(bool, Holder), BTreeSet<u16>>::new();
    for socket in sockets {
        ports
            .entry((socket.reach == Reach::Network, Holder::of(socket, &owners)))
            .or_default()
            .insert(socket.port);
    }
    let mut accesses: Vec<Access> = ports
        .into_iter()
        .map(|((from_network, holder), ports)| Access {
            name: holder.name(sources, units),
            ports: ports.into_iter().collect(),
            from_network,
        })
        .collect();
    accesses.sort_by_cached_key(|access| {
        (
            !access.from_network,
            access.name == Name::Unknown,
            title(&access.name).to_lowercase(),
            access.ports.clone(),
        )
    });
    accesses
}

fn title(name: &Name) -> &str {
    match name {
        Name::Service { title, .. } => title,
        Name::Docker { .. } => "Docker",
        Name::Program { name, .. } => name,
        Name::Unknown => "",
    }
}
