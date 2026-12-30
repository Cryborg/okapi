//! The reading of every trash of the user's: nothing is created nor changed.

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use okapi_engine::{VolumeTrashFolder, volume_trashes};
use okapi_platform::{
    EntryStatus, EntryType, FileIdentity, InformationRefusal, Mount, MountList, TrashContents,
    Unreached, files_folder, home_trash,
};

use super::origin::{Origin, Resolver, named};
use super::report::{BinReport, Content, Entry, Said};
use crate::file_kind::FileKind;

/// Why no trash could be read.
#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    /// Nothing says where the user's data is.
    #[error("the folder of the user's data is unknown")]
    NoDataFolder,
    /// Without the whole table of mounts, no origin can be judged.
    #[error("the table of mounts cannot be read: {0}")]
    Mounts(io::Error),
    /// The trash of the home folder is there and cannot be read.
    #[error("the trash of the home folder cannot be read: {0}")]
    Home(Unreached),
}

/// Where the trashes are, and what their entries are read against, as they
/// were when it was made: made again for each reading, or a share mounted
/// meanwhile would be taken for a folder and read.
#[derive(Debug)]
pub struct Places {
    /// The user's data folder, as the session says it.
    data: PathBuf,
    volumes: Vec<VolumeTrashFolder>,
    mounts: Vec<Mount>,
    /// The time zone a deletion date is written in.
    zone: TimeZone,
}

impl Places {
    /// Those of this session. It reads the volumes: never called on the
    /// interface's thread.
    ///
    /// # Errors
    ///
    /// [`ReadError::NoDataFolder`] or [`ReadError::Mounts`].
    pub fn of_the_session() -> Result<Self, ReadError> {
        let data = okapi_platform::data_home().ok_or_else(|| {
            tracing::warn!("no data folder: no trash read");
            ReadError::NoDataFolder
        })?;
        Self::new(
            data,
            volume_trashes(okapi_platform::effective_user()),
            okapi_platform::mounts(),
            TimeZone::system(),
        )
    }

    /// Those given, of the session or of a test.
    ///
    /// # Errors
    ///
    /// [`ReadError::Mounts`].
    pub fn new(
        data: PathBuf,
        volumes: Vec<VolumeTrashFolder>,
        mounts: io::Result<MountList>,
        zone: TimeZone,
    ) -> Result<Self, ReadError> {
        let mounts = mounts
            .and_then(|list| {
                // The mount not understood may be the one an origin is on.
                if list.malformed > 0 {
                    tracing::warn!(lines = list.malformed, "mounts partly unreadable");
                    Err(io::ErrorKind::InvalidData.into())
                } else {
                    Ok(list.mounts)
                }
            })
            .map_err(|error| {
                tracing::warn!(%error, code = error.raw_os_error(), "mounts not read whole: no trash read");
                ReadError::Mounts(error)
            })?;
        Ok(Self {
            data,
            volumes,
            mounts,
            zone,
        })
    }
}

/// A trash to read.
struct Bin {
    /// What a relative origin starts from: a real path.
    base: PathBuf,
    files: PathBuf,
    contents: TrashContents,
    /// Those of its entries.
    names: Vec<OsString>,
}

/// Reads every trash of `places`. It reads the disk: never called on the
/// interface's thread.
///
/// # Errors
///
/// Why the trash of the home folder cannot be read; that of a volume is only
/// passed over, and traced.
pub fn read(places: &Places) -> Result<BinReport, ReadError> {
    let _span = tracing::info_span!("trash_bin", operation = "read").entered();
    let started = Instant::now();
    let bins = bins(places)?;
    let mut entries = Vec::new();
    for bin in &bins {
        read_bin(bin, places, &mut entries);
    }
    let from =
        |origin: fn(&Origin) -> bool| entries.iter().filter(|entry| origin(&entry.origin)).count();
    tracing::info!(
        trashes = bins.len(),
        entries = entries.len(),
        unknown = from(|origin| *origin == Origin::Unknown),
        other_disk = from(|origin| matches!(origin, Origin::OtherDisk(_))),
        elapsed = ?started.elapsed(),
        "trashes read"
    );
    Ok(BinReport::new(entries, places.data.clone()))
}

/// The trashes of `places`, each once: two mounts may show the same.
fn bins(places: &Places) -> Result<Vec<Bin>, ReadError> {
    let mut seen = BTreeSet::new();
    let mut bins = Vec::new();
    // Before that of the home folder, which a link may make one of them: a
    // relative origin written there starts from the top of the volume.
    for volume in &places.volumes {
        let files = &volume.files;
        if !seen.insert(volume.identity) {
            tracing::debug!(files = ?files, "trash of a volume seen by another mount: read once");
            continue;
        }
        match opened(volume.mount_point.clone(), files.clone()) {
            Ok(Some(bin)) => bins.push(bin),
            Ok(None) => tracing::info!(files = ?files, "trash of a volume gone: not read"),
            Err(error) => {
                tracing::warn!(files = ?files, %error, code = error.code(), "trash of a volume unreadable: not read");
            }
        }
    }
    let home = home_bin(&places.data).map_err(|error| {
        tracing::warn!(data = ?places.data, %error, code = error.code(), "trash of the home folder unreadable");
        ReadError::Home(error)
    })?;
    if let Some((home, identity)) = home
        && seen.insert(identity)
    {
        bins.push(home);
    }
    Ok(bins)
}

/// The trash of the home folder below the data folder `data`, with the
/// identity of its `files` folder; `None` when there is none. Its path may
/// hold links (`/home` itself is one on some systems): resolved first,
/// nothing after follows one.
fn home_bin(data: &Path) -> Result<Option<(Bin, FileIdentity)>, Unreached> {
    let Some(base) = canonical(data)? else {
        return Ok(None);
    };
    let Some(trash) = canonical(&home_trash(&base))? else {
        return Ok(None);
    };
    let Some(bin) = opened(base, files_folder(&trash))? else {
        return Ok(None);
    };
    let identity = bin.contents.status()?.identity;
    Ok(Some((bin, identity)))
}

/// The real path of `path`, `None` when it is not there.
pub(super) fn canonical(path: &Path) -> io::Result<Option<PathBuf>> {
    match fs::canonicalize(path) {
        Ok(path) => Ok(Some(path)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// The trash whose `files` folder is `files`, its names read; `None` when
/// there is none.
fn opened(base: PathBuf, files: PathBuf) -> Result<Option<Bin>, Unreached> {
    let Some(contents) = TrashContents::open(&files)? else {
        return Ok(None);
    };
    let names = contents.names()?;
    Ok(Some(Bin {
        base,
        files,
        contents,
        names,
    }))
}

/// Reads the entries of `bin` into `entries`. What the system refuses to read
/// is said once for the whole trash, by its last error: a disk that fails
/// would say it for each.
fn read_bin(bin: &Bin, places: &Places, entries: &mut Vec<Entry>) {
    let mut refused: Vec<io::Error> = Vec::new();
    let mut resolver = Resolver::new(&bin.base, &bin.files, &places.mounts, named);
    for trashed in &bin.names {
        let status = match bin.contents.status_of(trashed) {
            Ok(status) => status,
            Err(error) => {
                tracing::debug!(files = ?bin.files, ?trashed, %error, "entry gone or unreadable: not listed");
                if error.kind() != io::ErrorKind::NotFound {
                    refused.push(error);
                }
                continue;
            }
        };
        let information = match bin.contents.information(trashed) {
            Ok(information) => Some(information),
            Err(refusal) => {
                tracing::debug!(files = ?bin.files, ?trashed, reason = %refusal, "entry whose information says nothing");
                if let InformationRefusal::Io(error) = refusal {
                    refused.push(error);
                }
                None
            }
        };
        let written = information
            .as_ref()
            .and_then(|information| information.origin.as_deref());
        let origin = written.map_or(Origin::Unknown, |written| resolver.origin(written));
        let name = written.and_then(Path::file_name).unwrap_or(trashed);
        entries.push(Entry {
            name: name.to_os_string(),
            origin,
            deleted: information
                .as_ref()
                .and_then(|information| information.date)
                .and_then(|date| in_zone(date, &places.zone)),
            content: content(&status, name),
            files: bin.files.clone(),
            trashed: trashed.clone(),
            said: information.map(Said::from),
        });
    }
    if let Some(error) = refused.last() {
        tracing::warn!(files = ?bin.files, entries = refused.len(), %error, code = error.raw_os_error(), "entries of a trash, or what they say, unreadable");
    }
}

/// What the entry `status` read is, once named `name`.
fn content(status: &EntryStatus, name: &OsStr) -> Content {
    match status.kind {
        EntryType::Directory => Content::Folder,
        EntryType::Link => Content::Link,
        EntryType::File | EntryType::Other => Content::File {
            kind: FileKind::of(Path::new(name)),
            bytes: status.size,
        },
    }
}

/// The instant of `date`, a local time read as if it were universal, in
/// `zone`; `None` out of the calendar's bounds.
fn in_zone(date: SystemTime, zone: &TimeZone) -> Option<SystemTime> {
    let written = Timestamp::try_from(date)
        .ok()?
        .to_zoned(TimeZone::UTC)
        .datetime();
    let local = written.to_zoned(zone.clone()).ok()?;
    Some(local.timestamp().into())
}
