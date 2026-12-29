//! The files of the snaps, each in its own folder (`~/snap/<name>/current/
//! .config/autostart`), which snapd starts with the session. The snap writes
//! there at will: no link it may have put there is followed.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::{fs, io};

use okapi_platform::{
    DesktopEntry, Directory, Unreached, desktop_entry_of, file_identity, reach_with,
    read_regular_capped,
};

use crate::snap_folders::{SNAP_DATA, SNAPS};

use super::edit::with_state;
use super::files::{self, Held, Opened};
use super::judgement::Refusal;
use super::{
    Done, EntryName, Places, Refused, SetError, StartupEntry, StartupError, desktop_files, names_in,
};

/// The session's own file that starts those of the snaps.
const SNAPS_STARTER: &str = "snap-userd-autostart.desktop";
/// The link snapd keeps to the revision in use, in the snap's folder and in
/// its data's.
const CURRENT: &str = "current";
/// Where a snap keeps its files, below its data of a revision.
const AUTOSTART: [&str; 2] = [".config", "autostart"];
/// What a snap says of itself, below its folder.
const DESCRIPTION: &str = "meta/snap.yaml";
/// Far beyond any `snap.yaml`.
const DESCRIPTION_LIMIT: usize = 1024 * 1024;
/// How an application of a snap names its file there.
const DECLARATION: &str = "autostart:";

/// Where the snaps are.
#[derive(Debug, Clone)]
pub struct SnapPlaces {
    /// The user's data of each (`~/snap`).
    pub data: PathBuf,
    /// The snaps themselves (`/snap`).
    pub mounted: PathBuf,
}

impl SnapPlaces {
    /// This session's; `None` when the home directory is unknown.
    #[must_use]
    pub fn session() -> Option<Self> {
        let home = okapi_platform::home_directory()?;
        Some(Self {
            data: home.join(SNAP_DATA),
            mounted: PathBuf::from(SNAPS),
        })
    }
}

/// Whether `entry` is what starts the files of the snaps, turned on.
pub(super) fn starts_them(entry: &StartupEntry) -> bool {
    entry.enabled && entry.name.snap.is_none() && entry.name.file == SNAPS_STARTER
}

pub(super) fn list(
    places: &Places,
    snaps: &SnapPlaces,
    refused: &mut Refused,
) -> Result<Vec<StartupEntry>, StartupError> {
    let mut names = names_in(&snaps.data)?;
    names.sort_unstable();
    let mut entries = Vec::new();
    for snap in names {
        let snap = match snap.into_string() {
            Ok(snap) => snap,
            Err(name) => {
                tracing::debug!(?name, "a name not in UTF-8 left out");
                continue;
            }
        };
        let folder = match autostart_folder(snaps, &snap) {
            Ok(Some(folder)) => folder,
            Ok(None) => continue,
            Err(error) => {
                tracing::warn!(path = %snaps.data.join(&snap).display(), %error, "a snap's folder not read");
                continue;
            }
        };
        let files = match folder.names() {
            Ok(names) => desktop_files(names),
            Err(error) => {
                tracing::warn!(path = %snaps.data.join(&snap).display(), %error, code = error.raw_os_error(), "a snap's folder not read");
                continue;
            }
        };
        if files.is_empty() {
            continue;
        }
        let declared = declared(snaps, &snap);
        for file in files {
            let name = EntryName {
                snap: Some(snap.clone()),
                file,
            };
            match judged(places, &declared, &folder, &name.file) {
                Ok((entry, _)) => {
                    let enabled = places.snapd_starts(&entry);
                    entries.push(StartupEntry::new(name, entry, enabled));
                }
                Err(refusal) => refused.count(&name, refusal),
            }
        }
    }
    Ok(entries)
}

pub(super) fn set(
    places: &Places,
    snaps: &SnapPlaces,
    snap: &str,
    file: &str,
    enabled: bool,
) -> Result<Done, SetError> {
    let path = || {
        let [config, autostart] = AUTOSTART;
        let folder = snaps.data.join(snap).join(CURRENT);
        folder.join(config).join(autostart).join(file)
    };
    let folder = match autostart_folder(snaps, snap) {
        Ok(Some(folder)) => folder,
        Ok(None) => return Err(SetError::Changed),
        Err(Unreached::Changed) => return Err(SetError::Linked),
        Err(Unreached::Io(error)) => {
            return Err(SetError::Unwritable {
                path: path(),
                error,
            });
        }
    };
    let (entry, own) =
        judged(places, &declared(snaps, snap), &folder, file).map_err(|refusal| {
            tracing::debug!(
                snap,
                file,
                reason = ?refusal,
                "no longer in the list"
            );
            if refusal == Refusal::Link {
                SetError::Linked
            } else {
                SetError::Changed
            }
        })?;
    if places.snapd_starts(&entry) == enabled {
        return Ok(Done::Already);
    }
    let edited = with_state(
        &own.text,
        enabled,
        places.on_gnome() && entry.autostart.gnome_off,
    );
    if places.snapd_starts(&desktop_entry_of(&edited, places.language)) != enabled {
        return Err(SetError::Unverified);
    }
    files::write(&folder, file, &edited, Some(&own), &path())?;
    Ok(Done::Edited)
}

impl Places {
    /// Whether snapd starts `entry`, which it does not refuse: GNOME's key
    /// counts under GNOME alone.
    fn snapd_starts(&self, entry: &DesktopEntry) -> bool {
        !(entry.hidden || entry.autostart.gnome_off && self.on_gnome())
    }
}

/// The file `file` of a snap's `folder`, if snapd would start it once turned
/// on.
fn judged(
    places: &Places,
    declared: &BTreeSet<String>,
    folder: &Directory,
    file: &str,
) -> Result<(DesktopEntry, Opened), Refusal> {
    if !declared.contains(file) {
        return Err(Refusal::NotDeclared);
    }
    let own = match files::open(folder, file) {
        Held::File(own) => own,
        Held::Nothing => return Err(Refusal::Gone),
        Held::Link => {
            tracing::warn!(file, "a snap's autostart file is a link: not followed");
            return Err(Refusal::Link);
        }
        Held::Unreadable(error) => {
            tracing::warn!(file, %error, code = error.raw_os_error(), "a snap's autostart file unreadable");
            return Err(Refusal::Unreadable);
        }
    };
    let entry = desktop_entry_of(&own.text, places.language);
    places.snap_refusal(&entry).map_or(Ok((entry, own)), Err)
}

/// The folder where `snap` keeps its files, in the revision in use; `None`
/// when it has none.
///
/// # Errors
///
/// [`Unreached::Changed`] when a folder on the way is a link, or the system's
/// error, that of a `current` that leads out of the snap's folder too.
fn autostart_folder(snaps: &SnapPlaces, snap: &str) -> Result<Option<Directory>, Unreached> {
    let root = fs::canonicalize(&snaps.data)?;
    let Some(revision) = revision_in_use(&root.join(snap).join(CURRENT))? else {
        return Ok(None);
    };
    let identity = file_identity(&fs::symlink_metadata(&root)?).ok_or(Unreached::Changed)?;
    let [config, autostart] = AUTOSTART.map(OsStr::new);
    let below = [OsStr::new(snap), revision.as_os_str(), config, autostart];
    Ok(reach_with(&root, identity, &below, |_, _| true)?.map(|reached| reached.directory))
}

/// Where `current`, snapd's link, leads: the name of a revision beside it,
/// which [`reach_with`] refuses when it is anything else; `None` when there
/// is no such link.
fn revision_in_use(current: &Path) -> io::Result<Option<PathBuf>> {
    match fs::read_link(current) {
        Ok(revision) => Ok(Some(revision)),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound
                    | io::ErrorKind::NotADirectory
                    // Not a link.
                    | io::ErrorKind::InvalidInput
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// The files `snap` says its applications start by: snapd starts no other.
fn declared(snaps: &SnapPlaces, snap: &str) -> BTreeSet<String> {
    let path = snaps.mounted.join(snap).join(CURRENT).join(DESCRIPTION);
    match read_regular_capped(&path, DESCRIPTION_LIMIT) {
        Ok(bytes) => declarations(&String::from_utf8_lossy(&bytes)),
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, code = error.raw_os_error(), "a snap's description unreadable");
            BTreeSet::new()
        }
    }
}

/// The values of the `autostart` keys of `text`, a `snap.yaml`, each on a
/// line of its own as snapcraft writes them.
fn declarations(text: &str) -> BTreeSet<String> {
    text.lines()
        .filter_map(|line| line.trim().strip_prefix(DECLARATION))
        .map(|value| value.trim().to_owned())
        .collect()
}
