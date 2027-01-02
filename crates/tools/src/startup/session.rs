//! The files the session itself reads: the user's folder, then the system's.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::{fs, io};

use okapi_platform::{
    DesktopEntry, Directory, create_private_directory, desktop_entry_of, open_for_reading,
    read_desktop_file,
};

use super::edit::with_state;
use super::files::{self, Held};
use super::judgement::Refusal;
use super::{
    Done, EntryKind, EntryName, Places, Refused, SetError, StartupEntry, StartupError,
    desktop_files, names_in,
};

pub(super) fn list(
    places: &Places,
    refused: &mut Refused,
) -> Result<Vec<StartupEntry>, StartupError> {
    let mut files = BTreeSet::new();
    for folder in folders(places) {
        files.extend(desktop_files(names_in(folder)?));
    }
    let folder_linked = is_link(&places.user);
    let mut entries = Vec::new();
    for file in files {
        let name = EntryName {
            snap: None,
            file: file.clone(),
        };
        match decide(places, &file) {
            Ok(Decided { entry, .. }) => {
                let kind = if entry.no_display && given_by_the_system(places, &file) {
                    EntryKind::SystemComponent
                } else {
                    EntryKind::Program
                };
                let enabled = places.starts(&entry);
                entries.push(StartupEntry {
                    kind,
                    editable: !folder_linked && !is_link(&places.user.join(&file)),
                    ..StartupEntry::new(name, entry, enabled)
                });
            }
            Err(refusal) => refused.count(&name, refusal),
        }
    }
    Ok(entries)
}

pub(super) fn set(places: &Places, file: &str, enabled: bool) -> Result<Done, SetError> {
    let decided = decide(places, file).map_err(|refusal| {
        tracing::debug!(file, reason = ?refusal, "no longer in the list");
        SetError::Changed
    })?;
    if places.starts(&decided.entry) == enabled {
        return Ok(Done::Already);
    }
    let directory = user_folder(&places.user)?;
    let (text, over) = match files::open(&directory, file) {
        Held::Link => return Err(SetError::Linked),
        Held::Nothing if decided.user => return Err(SetError::Changed),
        Held::Nothing => (decided.text, None),
        Held::File(own) if decided.user => (own.text.clone(), Some(own)),
        // Off by either key, and passed over: it starts nothing.
        Held::File(own) if !places.starts(&desktop_entry_of(&own.text, places.language)) => {
            (decided.text, Some(own))
        }
        Held::File(_) => return Err(SetError::Overridden),
        Held::Unreadable(error) => {
            tracing::warn!(file, %error, code = error.raw_os_error(), "the user's file unreadable: kept");
            return Err(SetError::Overridden);
        }
    };
    let gnome_off = desktop_entry_of(&text, places.language).autostart.gnome_off;
    let edited = with_state(&text, enabled, places.on_gnome_session() && gnome_off);
    let entry = desktop_entry_of(&edited, places.language);
    if !places.takes(&entry) || places.refusal(&entry).is_some() || places.starts(&entry) != enabled
    {
        return Err(SetError::Unverified);
    }
    files::write(
        &directory,
        file,
        &edited,
        over.as_ref(),
        &places.user.join(file),
    )?;
    Ok(match over {
        Some(_) if decided.user => Done::Edited,
        Some(_) => Done::Replaced,
        None => Done::Copied,
    })
}

impl Places {
    /// Whether the session stops at a file that says `entry`, rather than
    /// taking the next one of that name.
    fn takes(&self, entry: &DesktopEntry) -> bool {
        !self.on_gnome_session() || self.gnome_session_loads(entry)
    }

    /// Whether the session starts `entry`, which it takes and does not
    /// refuse.
    fn starts(&self, entry: &DesktopEntry) -> bool {
        !(entry.hidden || entry.autostart.gnome_off && self.on_gnome_session())
    }
}

/// The most important first.
fn folders(places: &Places) -> impl Iterator<Item = &PathBuf> {
    std::iter::once(&places.user).chain(&places.system)
}

/// The file the session takes among those of one name.
struct Decided {
    entry: DesktopEntry,
    text: String,
    /// Whether it is the user's.
    user: bool,
}

/// The file of the name `file` the session takes: the first one, or under
/// GNOME and Cinnamon the first it loads. What is not a file is passed over,
/// and by those two what the user may not read; any other content that cannot
/// be read stops the search: whether the session takes it cannot be told.
fn decide(places: &Places, file: &str) -> Result<Decided, Refusal> {
    let mut passed = None;
    for (rank, folder) in folders(places).enumerate() {
        let path = folder.join(file);
        if !is_file(&path) {
            continue;
        }
        let text = match open_for_reading(&path).and_then(read_desktop_file) {
            Ok(text) => text,
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, code = error.raw_os_error(), "autostart file unreadable");
                if places.on_gnome_session() && error.kind() == io::ErrorKind::PermissionDenied {
                    passed.get_or_insert(Refusal::Unreadable);
                    continue;
                }
                return Err(Refusal::Unreadable);
            }
        };
        let entry = desktop_entry_of(&text, places.language);
        let refusal = places.refusal(&entry);
        if !places.takes(&entry) {
            tracing::debug!(path = %path.display(), reason = ?refusal, "passed over by the session");
            passed = passed.or(refusal);
            continue;
        }
        return refusal.map_or(
            Ok(Decided {
                entry,
                text,
                user: rank == 0,
            }),
            Err,
        );
    }
    Err(passed.unwrap_or(Refusal::Gone))
}

/// Whether `path` leads to a regular file: every session passes over
/// anything else, a link that leads nowhere included.
fn is_file(path: &Path) -> bool {
    match fs::metadata(path) {
        Ok(metadata) => metadata.is_file(),
        Err(error) => {
            if error.kind() != io::ErrorKind::NotFound {
                tracing::warn!(path = %path.display(), %error, code = error.raw_os_error(), "autostart file out of reach");
            }
            false
        }
    }
}

fn given_by_the_system(places: &Places, file: &str) -> bool {
    places
        .system
        .iter()
        .any(|folder| fs::symlink_metadata(folder.join(file)).is_ok())
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_symlink())
}

/// The user's folder, created if there is none, never through a link.
fn user_folder(path: &Path) -> Result<Directory, SetError> {
    if is_link(path) {
        return Err(SetError::Linked);
    }
    let open = || {
        // Only then: it would change the rights of a folder that exists.
        if !path.try_exists()? {
            create_private_directory(path)?;
        }
        Directory::open(path)
    };
    open().map_err(|error| SetError::Unwritable {
        path: path.to_owned(),
        error,
    })
}
