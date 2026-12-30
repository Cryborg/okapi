//! The kernels dpkg installed, by version: those that stay, and why, and the
//! old ones. A mistake here can leave a computer that no longer starts: the
//! one running, the newest, and two that can start always stay, and one
//! whose installation is not over is left as it is. Which came as
//! dependencies is not looked at: apt leaves those marked as asked for.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;

use crate::dpkg::database::{DebId, DebPackage, Status};
use crate::packages::deb_version;

/// What the packages of a kernel are named from.
pub(crate) const PREFIX: &str = "linux-";
/// What the packages of an image are named from, the longest first.
const IMAGES: [&str; 2] = ["linux-image-unsigned-", "linux-image-"];
/// How the packages for debuggers end: no kernel to start.
const DEBUG_SUFFIXES: [&str; 2] = ["-dbg", "-dbgsym"];
/// How Debian ends the headers the flavours of a version share.
const COMMON_SUFFIX: &str = "-common";
/// How many kernels that can start stay: the one running and a spare, or
/// two when the one running is not dpkg's.
const COMPLETE_KEPT: usize = 2;

/// A kernel that may go, with all its packages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OldKernel {
    /// As `uname -r` gives it (`7.0.0-44-generic`).
    pub version: String,
    /// Shorter, unless another kernel would be shown the same.
    pub shown: String,
    pub packages: Vec<DebId>,
    /// An estimate: what its packages say, and its `initrd`.
    pub bytes: u64,
}

/// A kernel that stays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptKernel {
    pub shown: String,
    pub reason: Kept,
}

/// Why a kernel stays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kept {
    Running,
    Newest,
    /// A package that is not its own asks for it by name.
    NeededBy(String),
    /// The user told apt to hold it.
    Held,
    /// It can start, should the others fail to.
    Fallback,
}

/// The kernels installed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Kernels {
    /// The oldest first.
    pub offered: Vec<OldKernel>,
    /// The newest first.
    pub kept: Vec<KeptKernel>,
    /// The packages of `versions`, by name.
    pub(crate) reserved: BTreeSet<String>,
    /// The kernels there, wholly installed or not, and the one running,
    /// known to dpkg or not.
    pub(crate) versions: BTreeSet<String>,
}

/// One kernel whose image is installed.
struct Kernel<'a> {
    version: &'a str,
    shown: &'a str,
    /// Those that no other kernel there may need.
    packages: Vec<&'a DebPackage>,
    image_bytes: u64,
    initrd_bytes: u64,
    /// Its image and its `initrd` are there: it can start.
    complete: bool,
    kept: Option<Kept>,
}

/// The kernels of `status`, `running` being the version of the one running
/// (nothing is offered without it) and `boot` where their files are.
#[must_use]
pub fn kernels(status: &Status, running: Option<&str>, boot: &Path) -> Kernels {
    let half = image_versions(&status.unsettled);
    for version in &half {
        tracing::warn!(version, "kernel not wholly installed: left as it is");
    }
    let whole: BTreeSet<&str> = &image_versions(&status.installed) - &half;
    let versions: BTreeSet<&str> = whole.iter().chain(&half).copied().chain(running).collect();

    let mut kernels: Vec<Kernel<'_>> = whole
        .iter()
        .map(|version| Kernel::read(version, &status.installed, &versions, boot))
        .collect();
    kernels.sort_by(|first, second| deb_version::compare(second.version, first.version));
    keep(&mut kernels, &status.installed, running);
    let complete_kept = complete_kept(&kernels);

    let mut found = Kernels {
        reserved: status
            .installed
            .iter()
            .filter(|package| {
                versions
                    .iter()
                    .any(|version| belongs(&package.name, version))
            })
            .map(|package| package.name.clone())
            .collect(),
        versions: versions.iter().map(|&version| version.to_owned()).collect(),
        ..Kernels::default()
    };
    for kernel in &kernels {
        kernel.trace();
        if let Some(reason) = kernel.kept.clone() {
            found.kept.push(KeptKernel {
                shown: kernel.shown.to_owned(),
                reason,
            });
        }
    }
    if running.is_none() {
        tracing::warn!("no old kernel offered: the one running is not known");
    } else if complete_kept < COMPLETE_KEPT {
        tracing::warn!(
            complete_kept,
            "no old kernel offered: too few that can start"
        );
    } else {
        found.offered = kernels
            .iter()
            .rev()
            .filter(|kernel| kernel.kept.is_none() && kernel.is_told_apart())
            .map(Kernel::offered)
            .collect();
    }
    found
}

/// Says of each of `kernels`, the newest first, why it stays, if it does.
fn keep(kernels: &mut [Kernel<'_>], installed: &[DebPackage], running: Option<&str>) {
    for (index, kernel) in kernels.iter_mut().enumerate() {
        kernel.kept = if Some(kernel.version) == running {
            Some(Kept::Running)
        } else if index == 0 {
            Some(Kept::Newest)
        } else if let Some(package) = kernel.needed_by(installed) {
            Some(Kept::NeededBy(package.name.clone()))
        } else if kernel.packages.iter().any(|package| package.held) {
            Some(Kept::Held)
        } else {
            None
        };
    }
    let missing = COMPLETE_KEPT.saturating_sub(complete_kept(kernels));
    kernels
        .iter_mut()
        .filter(|kernel| kernel.complete && kernel.kept.is_none())
        .take(missing)
        .for_each(|kernel| kernel.kept = Some(Kept::Fallback));
}

fn complete_kept(kernels: &[Kernel<'_>]) -> usize {
    kernels
        .iter()
        .filter(|kernel| kernel.complete && kernel.kept.is_some())
        .count()
}

impl<'a> Kernel<'a> {
    fn read(
        version: &'a str,
        installed: &'a [DebPackage],
        versions: &BTreeSet<&str>,
        boot: &Path,
    ) -> Self {
        let others = || versions.iter().filter(|&&other| other != version);
        let image_bytes = file_bytes(&boot.join(format!("vmlinuz-{version}")));
        let initrd_bytes = file_bytes(&boot.join(format!("initrd.img-{version}")));
        Self {
            version,
            shown: if others().any(|other| base(other) == base(version)) {
                version
            } else {
                base(version)
            },
            packages: installed
                .iter()
                .filter(|package| {
                    belongs(&package.name, version)
                        && !others().any(|other| belongs(&package.name, other))
                })
                .collect(),
            image_bytes,
            initrd_bytes,
            complete: image_bytes > 0 && initrd_bytes > 0,
            kept: None,
        }
    }

    /// A package of `installed`, not its own, that asks for one of its own
    /// by its exact name: `dkms` asks for `linux-headers`, which every
    /// version provides, and would keep them all.
    fn needed_by<'b>(&self, installed: &'b [DebPackage]) -> Option<&'b DebPackage> {
        let own = |name: &str| self.packages.iter().any(|package| package.name == name);
        installed.iter().find(|package| {
            !own(&package.name)
                && package
                    .depends
                    .iter()
                    .chain(&package.recommends)
                    .any(|name| own(name))
        })
    }

    /// Whether it is surely the kernel its image is named after, and no other
    /// may need that image: neither `6.12.0` beside `6.12.0-rc7`, nor
    /// Debian's `6.12.107+deb13-amd64-unsigned`, whose file in `/boot` bears
    /// another version, maybe the one running.
    fn is_told_apart(&self) -> bool {
        self.image_bytes > 0
            && self
                .packages
                .iter()
                .any(|package| image_version(&package.name) == Some(self.version))
    }

    fn bytes(&self) -> u64 {
        self.packages
            .iter()
            .filter_map(|package| package.installed_bytes)
            .fold(self.initrd_bytes, u64::saturating_add)
    }

    fn offered(&self) -> OldKernel {
        OldKernel {
            version: self.version.to_owned(),
            shown: self.shown.to_owned(),
            packages: self.packages.iter().map(|package| package.id()).collect(),
            bytes: self.bytes(),
        }
    }

    fn trace(&self) {
        let version = self.version;
        if !self.complete {
            tracing::warn!(
                version,
                image_bytes = self.image_bytes,
                initrd_bytes = self.initrd_bytes,
                "kernel without its image or its initrd: it cannot start"
            );
        }
        tracing::info!(
            version,
            packages = self.packages.len(),
            bytes = self.bytes(),
            complete = self.complete,
            kept = ?self.kept,
            told_apart = self.is_told_apart(),
            "kernel installed"
        );
        for package in &self.packages {
            tracing::debug!(version, package = package.name, "package of a kernel");
        }
    }
}

/// The size of the file at `path`: nothing when it is not there, or cannot
/// be told (traced).
fn file_bytes(path: &Path) -> u64 {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => metadata.len(),
        Ok(_) => 0,
        Err(error) => {
            if error.kind() != io::ErrorKind::NotFound {
                tracing::warn!(path = %path.display(), %error, "file of a kernel unreadable");
            }
            0
        }
    }
}

fn image_versions(packages: &[DebPackage]) -> BTreeSet<&str> {
    packages
        .iter()
        .filter_map(|package| image_version(&package.name))
        .collect()
}

/// The version of the kernel whose image the package `name` installs.
fn image_version(name: &str) -> Option<&str> {
    let version = IMAGES.iter().find_map(|image| name.strip_prefix(image))?;
    let (major, _) = version.split_once('.')?;
    (is_number(major)
        && !DEBUG_SUFFIXES
            .iter()
            .any(|suffix| version.ends_with(suffix)))
    .then_some(version)
}

/// What the flavours of a kernel share of its `version`: `7.0.0-42` of
/// `7.0.0-42-generic`, `6.12.90+deb13.1` of `6.12.90+deb13.1-amd64`, all of
/// `6.12.0`.
fn base(version: &str) -> &str {
    version
        .match_indices('-')
        .find(|(dash, _)| version[dash + 1..].starts_with(|next: char| next.is_ascii_alphabetic()))
        .map_or(version, |(dash, _)| &version[..dash])
}

/// Whether the package `name` is one of the kernel `version`: its own, or
/// one its flavours share.
fn belongs(name: &str, version: &str) -> bool {
    is_named(name, version)
        || is_named(
            name.strip_suffix(COMMON_SUFFIX).unwrap_or(name),
            base(version),
        )
}

/// Whether `name` is `linux-<something>-<version>`.
fn is_named(name: &str, version: &str) -> bool {
    name.strip_prefix(PREFIX)
        .and_then(|rest| rest.strip_suffix(version))
        .is_some_and(|kind| kind.len() > 1 && kind.ends_with('-'))
}

/// Whether `name` bears the version of a kernel: three numbers between dots
/// after a dash (`-7.0.0`), which `-26.04` is not.
pub(crate) fn bears_version(name: &str) -> bool {
    name.match_indices('-').any(|(dash, _)| {
        let mut numbers = name[dash + 1..].splitn(3, '.');
        numbers.next().is_some_and(is_number)
            && numbers.next().is_some_and(is_number)
            && numbers
                .next()
                .is_some_and(|last| last.starts_with(|first: char| first.is_ascii_digit()))
    })
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(test)]
mod tests;
