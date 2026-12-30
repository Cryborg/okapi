//! The packages nothing needs any more: brought as dependencies, and asked
//! for by none that stays. As `apt autoremove` tells them, but with more
//! roots, each for a package it would have taken wrongly; names alone are
//! followed, never versions, which can only keep one too many.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use regex::bytes::RegexSet;

use super::kernels;
use crate::dpkg::base::{DEFAULT_PRIORITIES, reached};
use crate::dpkg::database::{Automatic, DebPackage};

/// Why a package stays, whether another asks for it or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Root {
    /// It did not come as a dependency.
    Manual,
    System,
    Priority,
    Held,
    /// apt is told to keep it.
    Pattern,
    Metapackage,
    /// It is of a kernel that is there.
    Kernel,
    /// The computer may need one of its files to start.
    Boot,
    Launcher,
    /// One whose installation is not over asks for it.
    AskedByUnsettled,
}

/// What tells the roots.
pub(super) struct Roots<'a> {
    pub automatic: &'a Automatic,
    pub patterns: &'a RegexSet,
    /// The packages of the kernels that are there.
    pub kernels: &'a BTreeSet<String>,
    /// The names of dpkg's lists (`name` or `name:arch`) that have a launcher.
    pub launchers: HashSet<&'a str>,
    /// Those that have a file the computer may need to start.
    pub boot_files: HashSet<&'a str>,
    /// Every name asked for by a package whose installation is not over.
    pub asked: HashSet<&'a str>,
}

impl Roots<'_> {
    /// Why `package` stays whatever asks for it: the first reason that
    /// holds.
    fn of(&self, package: &DebPackage) -> Option<Root> {
        let name = package.name.as_str();
        let list = format!("{name}:{}", package.architecture);
        let listed = |lists: &HashSet<&str>| lists.contains(name) || lists.contains(list.as_str());
        let reasons = [
            (Root::Manual, !self.automatic.brought(package)),
            (Root::System, package.system),
            (
                Root::Priority,
                DEFAULT_PRIORITIES.contains(&package.priority.as_str()),
            ),
            (Root::Held, package.held),
            (Root::Pattern, self.patterns.is_match(name.as_bytes())),
            (Root::Metapackage, gathers_others(package)),
            (Root::Kernel, self.kernels.contains(name)),
            (Root::Boot, listed(&self.boot_files)),
            (Root::Launcher, listed(&self.launchers)),
            (
                Root::AskedByUnsettled,
                std::iter::once(name)
                    .chain(package.provides.iter().map(String::as_str))
                    .any(|name| self.asked.contains(name)),
            ),
        ];
        reasons
            .into_iter()
            .find_map(|(root, holds)| holds.then_some(root))
    }

    /// How many of `installed` stay for each reason.
    pub(super) fn count(&self, installed: &[DebPackage]) -> BTreeMap<Root, usize> {
        let mut counts = BTreeMap::new();
        for root in installed.iter().filter_map(|package| self.of(package)) {
            *counts.entry(root).or_default() += 1;
        }
        counts
    }
}

/// Whether `package` only gathers others. Those that bring the next kernels
/// are not always in the section of metapackages (`linux-generic-hwe-26.04`
/// is in `kernel`): they are known by their name, without a version.
fn gathers_others(package: &DebPackage) -> bool {
    package.metapackage()
        || package.name.starts_with(kernels::PREFIX) && !kernels::bears_version(&package.name)
}

/// Every name `package` asks for, however weakly.
pub(super) fn asked_by(package: &DebPackage) -> impl Iterator<Item = &String> {
    package
        .depends
        .iter()
        .chain(&package.recommends)
        .chain(&package.suggests)
}

/// The packages of `installed` that no root is or asks for, one through the
/// other.
pub(super) fn orphans<'a>(installed: &'a [DebPackage], roots: &Roots<'_>) -> Vec<&'a DebPackage> {
    let needed = reached(installed, |package| roots.of(package).is_some(), asked_by);
    installed
        .iter()
        .filter(|package| !needed.contains(package.name.as_str()))
        .collect()
}

#[cfg(test)]
mod tests;
