//! The services started with the computer that were added to the
//! distribution: read from their files, dpkg's, the installer's record and the
//! kernel's, systemd is asked nothing. What the distribution came with is never
//! listed, and when that cannot be told ([`Untold`]), nothing is.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::time::Instant;

use flate2::read::GzDecoder;
use okapi_platform::read_regular_capped;
use thiserror::Error;

use super::{StartupError, names_in, text_names, unit};
use crate::dpkg::{self, base, database};

const SERVICE_SUFFIX: &str = ".service";
const SOCKET_SUFFIX: &str = ".socket";
/// The folders of links to what a unit starts with it.
const LINK_FOLDERS: [&str; 2] = [".wants", ".requires"];
/// snapd starts and stops its own.
const SNAP_PREFIX: &str = "snap.";
/// systemd's own parts, which a distribution may package apart: without
/// `systemd-resolved`, no name is found on the network.
const SYSTEMD_PREFIX: &str = "systemd-";
const CONFIGURED: &str = "/etc/systemd/system";
const GIVEN: &str = "/usr/lib/systemd/system";
/// The folders of the services as packages name them, the last one from
/// before `/lib` led to `/usr/lib`.
const PACKAGED: [&str; 3] = [CONFIGURED, GIVEN, "/lib/systemd/system"];
/// dpkg's status as the installer left it: Ubuntu's former installer and
/// Mint's, then Debian's.
const INSTALLER_RECORDS: [&str; 2] = [
    "/var/log/installer/initial-status.gz",
    "/var/log/installer/status",
];
const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];
/// The most read of an installer's record, gzipped then not.
const RECORD_LIMIT: usize = 64 * 1024 * 1024;
/// The package every system dpkg installed has.
const DPKG: &str = "dpkg";
/// The most read of a service's file, or of one of its memory's.
const FILE_LIMIT: usize = 1024 * 1024;

/// Where the services are, and what tells who gave them.
#[derive(Debug, Clone)]
pub struct ServicePlaces {
    /// The administrator's, which wins over `given`.
    pub configured: PathBuf,
    /// The packages'.
    pub given: PathBuf,
    pub dpkg: PathBuf,
    /// The control group of the system's services.
    pub running: PathBuf,
    /// Where an installer may have left dpkg's status.
    pub installer_records: Vec<PathBuf>,
}

impl ServicePlaces {
    /// This system's.
    #[must_use]
    pub fn system() -> Self {
        Self {
            configured: PathBuf::from(CONFIGURED),
            given: PathBuf::from(GIVEN),
            dpkg: PathBuf::from(dpkg::DPKG_DIRECTORY),
            running: PathBuf::from("/sys/fs/cgroup/system.slice"),
            installer_records: INSTALLER_RECORDS.map(PathBuf::from).to_vec(),
        }
    }
}

/// The name of a service, safe in a command: letters without accents,
/// digits, `_`, `.` and `-`, not first.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ServiceName(String);

impl ServiceName {
    fn checked(name: &str) -> Result<Self, Left> {
        if name.contains('@') {
            return Err(Left::Template);
        }
        if name.starts_with(SNAP_PREFIX) {
            return Err(Left::Snap);
        }
        if name.starts_with(SYSTEMD_PREFIX) {
            return Err(Left::Systemd);
        }
        let safe = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-');
        if name.starts_with('-') || !name.bytes().all(safe) {
            return Err(Left::UnsafeName);
        }
        Ok(Self(name.to_owned()))
    }

    /// `mysql.service`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// `mysql`.
    #[must_use]
    pub fn short(&self) -> &str {
        self.0.strip_suffix(SERVICE_SUFFIX).unwrap_or(&self.0)
    }

    /// `mysql.socket`, as safe.
    #[must_use]
    pub fn socket(&self) -> String {
        format!("{}{SOCKET_SUFFIX}", self.short())
    }
}

/// A service added to the distribution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    pub name: ServiceName,
    /// What its file calls it.
    pub title: String,
    /// `None` for one no package gave.
    pub package: Option<String>,
    /// Its memory now, swapped out included, in bytes; `None` when unknown.
    pub memory: Option<u64>,
    /// Whether it has a socket of its name that can be turned: they are
    /// turned together, one left on would start the service.
    pub has_socket: bool,
    /// Whether it, or its socket, starts with the computer.
    pub enabled: bool,
}

/// Why no service is listed: those of the distribution could not be told
/// from the others.
#[derive(Debug, Error)]
pub enum Untold {
    #[error("dpkg did not install this system")]
    NotDpkgs,
    #[error("dpkg is writing: {0} updates pending")]
    Busy(usize),
    #[error("{0} paragraphs of dpkg's status are unreadable")]
    UnreadableParagraphs(usize),
    #[error("{0} of dpkg's lists are unreadable")]
    UnreadableLists(usize),
    #[error("packages half installed: {0:?}")]
    Unsettled(Vec<String>),
    #[error("the distribution's own package {0} is told as added")]
    WrongBase(&'static str),
    #[error("`{}` cannot be read: {error}", path.display())]
    Unreadable {
        path: PathBuf,
        #[source]
        error: io::Error,
    },
}

impl From<StartupError> for Untold {
    fn from(StartupError { path, error }: StartupError) -> Self {
        Self::Unreadable { path, error }
    }
}

/// Why a service is left out of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Left {
    Template,
    Snap,
    Systemd,
    UnsafeName,
    Distribution,
    /// A link (an alias, a mask) or a folder.
    NotAFile,
    Unreadable,
    NotInstallable,
    OneShot,
}

/// The services added to the distribution that stay running once started,
/// those turned off included, in the order of their names.
///
/// # Errors
///
/// [`Untold`]: one of the distribution's could have been listed.
pub fn list(places: &ServicePlaces) -> Result<Vec<Service>, Untold> {
    let _span = tracing::info_span!("startup").entered();
    let started = Instant::now();
    let listed = Providers::read(places).and_then(|providers| {
        let mut left_out = BTreeMap::<Left, usize>::new();
        let services = added(places, &providers, &mut left_out)?;
        tracing::info!(
            services = services.len(),
            disabled = services.iter().filter(|service| !service.enabled).count(),
            ?left_out,
            base = providers.base_size,
            recorded = providers.recorded,
            duration_ms = started.elapsed().as_millis(),
            "services started with the computer listed"
        );
        Ok(services)
    });
    match &listed {
        Err(reason @ Untold::NotDpkgs) => tracing::info!(%reason, "no service listed"),
        Err(reason) => tracing::warn!(%reason, "no service listed"),
        Ok(_) => {}
    }
    listed
}

/// Who gave the services that packages install.
struct Providers {
    /// The services of the distribution.
    base: BTreeSet<String>,
    /// The packages of the others, by service.
    added: HashMap<String, String>,
    base_size: usize,
    /// How many packages the installer's record names.
    recorded: usize,
}

impl Providers {
    fn read(places: &ServicePlaces) -> Result<Self, Untold> {
        let failed = |path: PathBuf| move |error| Untold::Unreadable { path, error };
        let pending =
            dpkg::pending_updates(&places.dpkg).map_err(failed(places.dpkg.join("updates")))?;
        if pending > 0 {
            return Err(Untold::Busy(pending));
        }
        let status = database::read_status(&places.dpkg)
            .map_err(failed(places.dpkg.join(database::STATUS_FILE)))?;
        if status.unreadable > 0 {
            return Err(Untold::UnreadableParagraphs(status.unreadable));
        }
        if !status.unsettled.is_empty() {
            return Err(Untold::Unsettled(
                status
                    .unsettled
                    .into_iter()
                    .map(|package| package.name)
                    .collect(),
            ));
        }
        if !status.installed.iter().any(|package| package.name == DPKG) {
            return Err(Untold::NotDpkgs);
        }
        let recorded = recorded(&places.installer_records);
        let base = base::base(&status.installed, &recorded).map_err(Untold::WrongBase)?;
        let (files, unreadable) =
            database::installed_files(&places.dpkg, |file| packaged_service(file).is_some())
                .map_err(failed(places.dpkg.join("info")))?;
        if unreadable > 0 {
            return Err(Untold::UnreadableLists(unreadable));
        }
        let mut providers = Self {
            base: BTreeSet::new(),
            added: HashMap::new(),
            base_size: base.len(),
            recorded: recorded.len(),
        };
        for (list, file) in files {
            let Some(service) = file.to_str().and_then(packaged_service) else {
                continue;
            };
            let package = list.split(':').next().unwrap_or(&list);
            if base.contains(package) {
                providers.base.insert(service.to_owned());
            } else {
                providers
                    .added
                    .insert(service.to_owned(), package.to_owned());
            }
        }
        Ok(providers)
    }
}

/// The names of the packages the installer put, by the `records` it left. A
/// base that lacks an unread one is left to its witnesses.
fn recorded(records: &[PathBuf]) -> BTreeSet<String> {
    let mut packages = BTreeSet::new();
    for path in records {
        match read_record(path) {
            Ok(text) => packages.extend(
                database::parse_status(&text)
                    .installed
                    .into_iter()
                    .map(|package| package.name),
            ),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::info!(path = %path.display(), %error, code = error.raw_os_error(), "installer's record unreadable");
            }
        }
    }
    packages
}

fn read_record(path: &Path) -> io::Result<String> {
    let mut bytes = read_regular_capped(path, RECORD_LIMIT)?;
    if bytes.starts_with(&GZIP_MAGIC) {
        let mut text = Vec::new();
        GzDecoder::new(bytes.as_slice())
            .take(RECORD_LIMIT as u64)
            .read_to_end(&mut text)?;
        bytes = text;
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The service a package's `file` is, if it is one.
fn packaged_service(file: &str) -> Option<&str> {
    let (folder, name) = file.rsplit_once('/')?;
    (PACKAGED.contains(&folder) && name.ends_with(SERVICE_SUFFIX)).then_some(name)
}

fn added(
    places: &ServicePlaces,
    providers: &Providers,
    left_out: &mut BTreeMap<Left, usize>,
) -> Result<Vec<Service>, Untold> {
    let configured = text_names(names_in(&places.configured)?).collect::<Vec<_>>();
    let links = links(&places.configured, &configured)?;
    // The administrator's file decides of a name both have.
    let mut folders: BTreeMap<String, &Path> = BTreeMap::new();
    for (folder, names) in [
        (
            &places.given,
            text_names(names_in(&places.given)?).collect(),
        ),
        (&places.configured, configured),
    ] {
        folders.extend(
            names
                .into_iter()
                .filter(|name| name.ends_with(SERVICE_SUFFIX) || name.ends_with(SOCKET_SUFFIX))
                .map(|name| (name, folder.as_path())),
        );
    }
    let mut services = Vec::new();
    for (name, folder) in &folders {
        if !name.ends_with(SERVICE_SUFFIX) {
            continue;
        }
        match judge(name, folder, providers) {
            Ok((name, unit)) => {
                let socket = name.socket();
                let has_socket = folders
                    .get(&socket)
                    .is_some_and(|folder| is_turnable(&folder.join(&socket)));
                services.push(Service {
                    title: unit.description.unwrap_or_else(|| name.short().to_owned()),
                    package: providers.added.get(name.as_str()).cloned(),
                    memory: memory(&places.running.join(name.as_str())),
                    has_socket,
                    enabled: links.contains(name.as_str()) || has_socket && links.contains(&socket),
                    name,
                });
            }
            Err(reason) => {
                tracing::debug!(name, ?reason, "service left out of the list");
                *left_out.entry(reason).or_default() += 1;
            }
        }
    }
    Ok(services)
}

fn judge(
    name: &str,
    folder: &Path,
    providers: &Providers,
) -> Result<(ServiceName, unit::Unit), Left> {
    let safe = ServiceName::checked(name)?;
    if providers.base.contains(name) {
        return Err(Left::Distribution);
    }
    let unit = read_unit(&folder.join(name))?;
    if !unit.installable {
        return Err(Left::NotInstallable);
    }
    if unit.one_shot {
        return Err(Left::OneShot);
    }
    Ok((safe, unit))
}

/// Whether the socket whose file is at `path` can be enabled.
fn is_turnable(path: &Path) -> bool {
    let left = match read_unit(path) {
        Ok(unit) if unit.installable => return true,
        Ok(_) => Left::NotInstallable,
        Err(reason) => reason,
    };
    tracing::debug!(path = %path.display(), reason = ?left, "socket left out of its service's command");
    false
}

/// The unit whose file is at `path`, a link never followed.
fn read_unit(path: &Path) -> Result<unit::Unit, Left> {
    let unreadable = |error: io::Error| {
        tracing::warn!(path = %path.display(), %error, code = error.raw_os_error(), "unit unreadable");
        Left::Unreadable
    };
    if !fs::symlink_metadata(path).map_err(unreadable)?.is_file() {
        return Err(Left::NotAFile);
    }
    let bytes = read_regular_capped(path, FILE_LIMIT).map_err(unreadable)?;
    Ok(unit::parse(&String::from_utf8_lossy(&bytes)))
}

/// The units enabled: those linked in a folder of links of `configured`,
/// which holds `names`.
fn links(configured: &Path, names: &[String]) -> Result<BTreeSet<String>, Untold> {
    let mut links = BTreeSet::new();
    for name in names {
        if LINK_FOLDERS.iter().any(|suffix| name.ends_with(suffix)) {
            links.extend(text_names(names_in(&configured.join(name))?));
        }
    }
    Ok(links)
}

/// The memory of the control group at `group`, what is swapped out
/// included and the kernel's caches left out.
fn memory(group: &Path) -> Option<u64> {
    let read = |file: &str| {
        let path = group.join(file);
        let failed = |error: &io::Error| {
            if error.kind() != io::ErrorKind::NotFound {
                tracing::debug!(path = %path.display(), %error, code = error.raw_os_error(), "memory of a service unreadable");
            }
        };
        let bytes = read_regular_capped(&path, FILE_LIMIT)
            .inspect_err(failed)
            .ok()?;
        String::from_utf8(bytes).ok()
    };
    let resident: u64 = read("memory.stat")?
        .lines()
        .find_map(|line| line.strip_prefix("anon "))?
        .trim()
        .parse()
        .ok()?;
    // Absent where the kernel does not count it.
    let swapped = read("memory.swap.current")
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(0);
    Some(resident.saturating_add(swapped))
}

#[cfg(test)]
mod tests;
