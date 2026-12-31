//! The programs started with the session: read from the `autostart` files of
//! freedesktop's specification, the user's and the system's, and from those
//! the snaps keep in their own folders, and turned off or on by the key
//! `Hidden` of the user's file. Nothing is run, nothing is deleted, and a
//! file of the system is never written: the user's copy wins over it. The
//! services started with the computer are only listed ([`services`]).

mod edit;
mod files;
mod judgement;
pub mod services;
mod session;
mod snaps;
#[cfg(test)]
mod tests;
mod unit;

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Instant;

use okapi_platform::DesktopEntry;
use okapi_rules::Language;
use thiserror::Error;

use judgement::Refusal;
use services::ServicePlaces;
pub use snaps::SnapPlaces;

/// How an `autostart` file ends.
const DESKTOP_SUFFIX: &str = ".desktop";

/// Where the files are, and what the session judges them by.
#[derive(Debug, Clone)]
pub struct Places {
    /// The user's `autostart` folder, the only one written to beside the
    /// snaps'.
    pub user: PathBuf,
    /// The system's, the most important first.
    pub system: Vec<PathBuf>,
    /// `None` where no snap is looked for.
    pub snaps: Option<SnapPlaces>,
    /// `XDG_CURRENT_DESKTOP`, most specific first.
    pub desktops: Vec<String>,
    /// The folders of `PATH`, where a program named without one is.
    pub programs: Vec<PathBuf>,
    pub language: Language,
    pub services: ServicePlaces,
}

impl Places {
    /// This session's; `None` when the user's folder is unknown.
    #[must_use]
    pub fn session(language: Language) -> Option<Self> {
        let directories = okapi_platform::autostart_directories()?;
        Some(Self {
            user: directories.user,
            system: directories.system,
            snaps: SnapPlaces::session(),
            desktops: okapi_platform::desktop_session().desktops,
            programs: std::env::var_os("PATH")
                .map(|path| std::env::split_paths(&path).collect())
                .unwrap_or_default(),
            language,
            services: ServicePlaces::system(),
        })
    }
}

/// Which entry of the list: given by [`list`] alone, never a path.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EntryName {
    /// The snap whose folder holds the file; `None` for the session's.
    snap: Option<String>,
    file: String,
}

/// Whose an entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Program,
    /// The system gives it and keeps it from the menus.
    SystemComponent,
}

/// A program that starts with the session, or would once turned on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartupEntry {
    pub name: EntryName,
    /// The program's name, in the language asked when the file has it.
    pub title: String,
    /// What the file says of it, else its command as written.
    pub description: String,
    /// A name in the icon theme, or a path.
    pub icon: Option<String>,
    pub enabled: bool,
    /// Whether [`set`] may turn it off or on: not when the user put a link
    /// there.
    pub editable: bool,
    pub kind: EntryKind,
}

impl StartupEntry {
    fn new(name: EntryName, entry: DesktopEntry, enabled: bool) -> Self {
        Self {
            title: entry
                .name
                .as_deref()
                .map(crate::one_line)
                .unwrap_or_default(),
            description: entry
                .comment
                .or(entry.exec)
                .as_deref()
                .map(crate::one_line)
                .unwrap_or_default(),
            icon: entry.icon,
            name,
            enabled,
            editable: true,
            kind: EntryKind::Program,
        }
    }
}

/// The list cannot be read: one without what a folder holds would hide what
/// starts.
#[derive(Debug, Error)]
#[error("`{}` cannot be read: {error}", path.display())]
pub struct StartupError {
    pub path: PathBuf,
    #[source]
    pub error: io::Error,
}

/// An entry was left as it was.
#[derive(Debug, Error)]
pub enum SetError {
    /// It is no longer in the list, or its file changed meanwhile: the list
    /// is to be read again.
    #[error("the entry changed since it was listed")]
    Changed,
    /// The file, or the folder it is in, is a link: never written through,
    /// nor replaced.
    #[error("the file or its folder is a link")]
    Linked,
    /// The user has a file of that name which their session does not take:
    /// never written over unless it is off itself.
    #[error("the user's file is not the one the session takes")]
    Overridden,
    /// The file as it would be written does not say what was asked.
    #[error("the file once written would not say what was asked")]
    Unverified,
    #[error("`{}` cannot be written: {error}", path.display())]
    Unwritable {
        path: PathBuf,
        #[source]
        error: io::Error,
    },
}

/// What [`set`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Done {
    /// It was already as asked: nothing written.
    Already,
    /// The user's own file was written.
    Edited,
    /// The system's file was copied to the user's folder.
    Copied,
    /// It was, over a file of the user's that was off and passed over: what
    /// that one said is lost.
    Replaced,
}

/// The files left out of the list, counted by reason.
#[derive(Debug, Default)]
struct Refused(BTreeMap<Refusal, usize>);

impl Refused {
    fn count(&mut self, name: &EntryName, refusal: Refusal) {
        tracing::debug!(?name, reason = ?refusal, "left out of the list");
        *self.0.entry(refusal).or_default() += 1;
    }
}

/// The programs that start with the session, or would once turned on, in the
/// order of their files' names. What the session starts by its own means, or
/// would not start here, is left out and traced.
///
/// # Errors
///
/// [`StartupError`] when a folder that exists cannot be listed. A snap's own
/// folder that cannot be read is only traced: a snap may put anything there.
pub fn list(places: &Places) -> Result<Vec<StartupEntry>, StartupError> {
    let _span = tracing::info_span!("startup").entered();
    let started = Instant::now();
    let mut refused = Refused::default();
    let listed = session::list(places, &mut refused).and_then(|mut entries| {
        match &places.snaps {
            Some(snaps) if entries.iter().any(snaps::starts_them) => {
                entries.extend(snaps::list(places, snaps, &mut refused)?);
            }
            _ => tracing::info!("snaps not looked at: nothing starts them"),
        }
        Ok(entries)
    });
    match &listed {
        Ok(entries) => {
            let count = |wanted: fn(&&StartupEntry) -> bool| entries.iter().filter(wanted).count();
            tracing::info!(
                programs = count(|entry| entry.kind == EntryKind::Program),
                components = count(|entry| entry.kind == EntryKind::SystemComponent),
                disabled = count(|entry| !entry.enabled),
                left_out = ?refused.0,
                desktops = ?places.desktops,
                path = ?places.programs,
                duration_ms = started.elapsed().as_millis(),
                "programs started with the session listed"
            );
        }
        Err(StartupError { path, error }) => {
            tracing::warn!(path = %path.display(), %error, code = error.raw_os_error(), "folder unreadable");
        }
    }
    listed
}

/// Turns the entry `name` on or off, from the next session on: judged again
/// first, and nothing is written when it is already as asked.
///
/// # Errors
///
/// [`SetError`]: the entry is then as it was.
pub fn set(places: &Places, name: &EntryName, enabled: bool) -> Result<(), SetError> {
    let _span = tracing::info_span!("startup").entered();
    let done = match (&name.snap, &places.snaps) {
        (None, _) => session::set(places, &name.file, enabled),
        (Some(snap), Some(snaps)) => snaps::set(places, snaps, snap, &name.file, enabled),
        (Some(_), None) => Err(SetError::Changed),
    };
    match &done {
        Ok(done) => tracing::info!(?name, enabled, ?done, "program turned on or off"),
        Err(SetError::Unwritable { path, error }) => {
            tracing::error!(?name, enabled, path = %path.display(), %error, code = error.raw_os_error(), "program not turned on or off");
        }
        Err(error @ SetError::Unverified) => {
            tracing::error!(?name, enabled, %error, "program not turned on or off");
        }
        Err(error) => tracing::warn!(?name, enabled, %error, "program not turned on or off"),
    }
    done.map(|_| ())
}

/// The names of `autostart` files among `names`, in order.
fn desktop_files(names: Vec<std::ffi::OsString>) -> std::collections::BTreeSet<String> {
    text_names(names)
        .filter(|name| name.ends_with(DESKTOP_SUFFIX))
        .collect()
}

/// `names` as text; one that is not UTF-8 is left out and traced.
fn text_names(names: Vec<std::ffi::OsString>) -> impl Iterator<Item = String> {
    names.into_iter().filter_map(|name| {
        name.into_string()
            .inspect_err(|name| tracing::debug!(?name, "a name not in UTF-8 left out"))
            .ok()
    })
}

/// The names in the folder at `path`, none when there is no such folder.
fn names_in(path: &Path) -> Result<Vec<std::ffi::OsString>, StartupError> {
    let failed = |error| StartupError {
        path: path.to_owned(),
        error,
    };
    match std::fs::read_dir(path) {
        Ok(entries) => entries
            .map(|entry| entry.map(|entry| entry.file_name()).map_err(failed))
            .collect(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(failed(error)),
    }
}
