//! The packages no longer needed and the old kernels, read from what dpkg,
//! apt and the kernel say, and never written. All or nothing: a file not
//! read, or not whole, may be the one that says a package still serves.

#[cfg(target_os = "linux")]
pub mod removal;

use std::collections::{BTreeSet, HashSet};
use std::fmt::Display;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use okapi_platform::Space;

use super::kernels::{Kernels, kernels};
use super::orphans::{Roots, asked_by, orphans};
use super::{DebPlaces, DebState, deb_state};
use crate::dpkg::{
    self, Activity, database,
    database::{DebId, Status},
};
use crate::packages::apt_patterns;

const RUNNING_KERNEL: &str = "/proc/sys/kernel/osrelease";
const BOOT: &str = "/boot";
/// The folders whose files the computer may need to start: what the kernels
/// load, what they start from, and what builds their `initrd` or starts
/// them. Those of `/usr` count the same.
const BOOT_FOLDERS: [&str; 6] = [
    "/lib/firmware/",
    "/boot/",
    "/share/initramfs-tools/",
    "/lib/dracut/modules.d/",
    "/lib/grub/",
    "/lib/shim/",
];
/// Where the modules of each kernel are, by its version.
const MODULES: &str = "/lib/modules/";
/// Where the sources of the modules DKMS builds are, and what tells them:
/// without them, every kernel loses the module.
const SOURCES: &str = "/src/";
const DKMS_SETTINGS: &str = "/dkms.conf";

/// Why the packages were not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DebUnread {
    /// No dpkg here.
    Absent,
    /// dpkg or apt is at work: read again later.
    Busy,
    /// dpkg was cut short: it must finish first.
    Interrupted,
    Failed(String),
}

/// What could go of the packages installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Debs {
    pub kernels: Kernels,
    pub orphans: Vec<OrphanPackage>,
    /// The space of `/boot`, when it is a file system of its own.
    pub boot: Option<Space>,
    /// dpkg's state, all this comes from.
    pub(crate) status: Status,
}

/// A package nothing needs any more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrphanPackage {
    pub id: DebId,
    /// As its package says, when it does.
    pub bytes: Option<u64>,
    /// What it is, in a line, when it is told: dpkg's state does not say it
    /// in the user's language.
    pub summary: String,
}

/// The packages no longer needed and the old kernels of `places`.
///
/// # Errors
///
/// Why they are not known: nothing may be offered.
pub fn read(places: &DebPlaces) -> Result<Debs, DebUnread> {
    let _span = tracing::info_span!("unneeded_packages").entered();
    let started = Instant::now();
    let DebState {
        status,
        automatic,
        launchers,
        unreadable_lists,
    } = deb_state(places).map_err(|unread| match unread {
        DebUnread::Busy => busy_or_cut_short(places),
        unread => unread,
    })?;
    if status.unreadable > 0 {
        return Err(refused(format!(
            "{} paragraphs of dpkg's status are unreadable",
            status.unreadable
        )));
    }
    complete(unreadable_lists)?;
    let automatic =
        automatic.ok_or_else(|| refused("apt does not say what came as a dependency"))?;
    let patterns =
        apt_patterns::kept_patterns(&places.under(apt_patterns::SETTINGS)).map_err(refused)?;

    let running = running_kernel(&places.under(RUNNING_KERNEL));
    tracing::info!(version = running, "kernel running");
    let boot = places.under(BOOT);
    let kernels = kernels(&status, running.as_deref(), &boot);

    let (boot_files, unreadable_lists) = database::installed_files(&places.dpkg, |file| {
        may_serve_the_start(file, &kernels.versions)
    })
    .map_err(refused)?;
    complete(unreadable_lists)?;
    let roots = Roots {
        automatic: &automatic,
        patterns: &patterns,
        kernels: &kernels.reserved,
        launchers: lists(&launchers),
        boot_files: lists(&boot_files),
        asked: status
            .unsettled
            .iter()
            .flat_map(asked_by)
            .map(String::as_str)
            .collect(),
    };
    // Its packages could not be told from those of a kernel gone.
    let orphans: Vec<OrphanPackage> = if running.is_some() {
        orphans(&status.installed, &roots)
            .into_iter()
            .map(|package| OrphanPackage {
                id: package.id(),
                bytes: package.installed_bytes,
                summary: String::new(),
            })
            .collect()
    } else {
        Vec::new()
    };
    for orphan in &orphans {
        tracing::debug!(package = ?orphan.id, bytes = orphan.bytes, "package no longer needed");
    }
    tracing::info!(
        installed = status.installed.len(),
        unsettled = status.unsettled.len(),
        automatic = status
            .installed
            .iter()
            .filter(|package| automatic.brought(package))
            .count(),
        patterns = patterns.len(),
        roots = ?roots.count(&status.installed),
        orphans = orphans.len(),
        orphan_bytes = orphans.iter().filter_map(|orphan| orphan.bytes).sum::<u64>(),
        old_kernels = kernels.offered.len(),
        elapsed = ?started.elapsed(),
        "packages no longer needed looked for"
    );
    Ok(Debs {
        kernels,
        orphans,
        boot: own_space(&boot, &places.root),
        status,
    })
}

fn refused(reason: impl Display) -> DebUnread {
    let reason = reason.to_string();
    tracing::warn!(reason, "nothing told as no longer needed");
    DebUnread::Failed(reason)
}

/// Refuses lists of files that were not all read.
fn complete(unreadable_lists: usize) -> Result<(), DebUnread> {
    if unreadable_lists > 0 {
        return Err(refused(format!(
            "{unreadable_lists} of dpkg's lists are unreadable"
        )));
    }
    Ok(())
}

/// What dpkg and apt are doing.
fn activity(places: &DebPlaces) -> io::Result<Activity> {
    let lock_files = dpkg::LOCK_FILES.map(|file| places.under(file));
    let lock_files = lock_files.each_ref().map(PathBuf::as_path);
    dpkg::activity(&places.dpkg, &lock_files, &places.under(dpkg::PROC_LOCKS))
}

/// Which of the two a dpkg with updates left is.
fn busy_or_cut_short(places: &DebPlaces) -> DebUnread {
    match activity(places) {
        Ok(Activity::CutShort) => {
            tracing::warn!("dpkg was cut short: it must finish first");
            DebUnread::Interrupted
        }
        Ok(Activity::Idle | Activity::AtWork) => DebUnread::Busy,
        Err(error) => refused(error),
    }
}

/// The version of the kernel running, as `path` says it.
fn running_kernel(path: &Path) -> Option<String> {
    match fs::read_to_string(path) {
        Ok(version) => Some(version.trim().to_owned()).filter(|version| !version.is_empty()),
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "version of the kernel running unreadable");
            None
        }
    }
}

/// Whether the computer may need `file` to start one of the kernels
/// `versions`. Nothing in dpkg says so: a package of firmware that no other
/// asks for any more may be the one a module still loads.
fn may_serve_the_start(file: &str, versions: &BTreeSet<String>) -> bool {
    let file = file.strip_prefix("/usr").unwrap_or(file);
    BOOT_FOLDERS.iter().any(|folder| file.starts_with(folder))
        || file
            .strip_prefix(MODULES)
            .and_then(|rest| rest.split_once('/'))
            .is_some_and(|(version, _)| versions.contains(version))
        || file
            .strip_prefix(SOURCES)
            .and_then(|rest| rest.strip_suffix(DKMS_SETTINGS))
            .is_some_and(|module| !module.contains('/'))
}

/// The names of the lists that `files` come from.
fn lists(files: &[(String, PathBuf)]) -> HashSet<&str> {
    files.iter().map(|(list, _)| list.as_str()).collect()
}

/// The space of `boot`, unless it is on the same file system as `root`.
fn own_space(boot: &Path, root: &Path) -> Option<Space> {
    let space = || -> io::Result<Option<Space>> {
        if fs::metadata(boot)?.dev() == fs::metadata(root)?.dev() {
            return Ok(None);
        }
        okapi_platform::space(boot).map(Some)
    };
    space().unwrap_or_else(|error| {
        tracing::warn!(path = %boot.display(), %error, "space of the kernels unknown");
        None
    })
}

#[cfg(test)]
mod tests;
