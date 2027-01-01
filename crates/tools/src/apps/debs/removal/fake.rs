//! dpkg and `PackageKit`, for the tests of what asks them: each answer is
//! made from dpkg's state, those given in advance first.

use std::collections::{BTreeSet, VecDeque};
use std::sync::Mutex;

use super::*;
use crate::apps::debs::OrphanPackage;
use crate::apps::kernels::Kernels;
use crate::dpkg::database::{parse_status, status_text};
use crate::packages::packagekit::info;

/// Two old kernels, a library and a tool that uses it, no longer needed,
/// and an application.
pub(crate) const INSTALLED: [&str; 7] = [
    "linux-image-7.0.0-42-generic|Version: 42|Installed-Size: 1",
    "linux-modules-7.0.0-42-generic|Version: 42|Installed-Size: 1",
    "linux-image-7.0.0-44-generic|Version: 44|Installed-Size: 1",
    "linux-modules-7.0.0-44-generic|Version: 44|Installed-Size: 1",
    "old-lib|Version: 1|Installed-Size: 4",
    "old-tool|Version: 1|Installed-Size: 8",
    "app|Version: 1|Installed-Size: 2",
];

/// What could go of `packages` (as `status_text` takes them): the kernels
/// but none kept, and those named `old-*`.
pub(crate) fn debs_of(packages: &[&str]) -> Debs {
    let status = parse_status(&status_text(packages));
    let offered = ["7.0.0-42", "7.0.0-44"]
        .into_iter()
        .filter_map(|shown| {
            let version = format!("{shown}-generic");
            let packages: Vec<DebId> = status
                .installed
                .iter()
                .filter(|package| package.name.ends_with(&version))
                .map(DebPackage::id)
                .collect();
            (!packages.is_empty()).then(|| OldKernel {
                version,
                shown: shown.to_owned(),
                packages,
                bytes: 100,
            })
        })
        .collect();
    Debs {
        kernels: Kernels {
            offered,
            ..Kernels::default()
        },
        orphans: status
            .installed
            .iter()
            .filter(|package| package.name.starts_with("old-"))
            .map(|package| OrphanPackage {
                id: package.id(),
                bytes: package.installed_bytes,
                summary: String::new(),
            })
            .collect(),
        boot: None,
        status,
    }
}

/// [`INSTALLED`] without the packages whose name holds one of `gone`.
pub(crate) fn without(gone: &[&str]) -> Vec<&'static str> {
    INSTALLED
        .into_iter()
        .filter(|package| !gone.iter().any(|gone| package.contains(gone)))
        .collect()
}

pub(crate) fn package(info: u32, name: &str, version: &str) -> Package {
    Package {
        info,
        id: format!("{name};{version};amd64;installed:ubuntu"),
        summary: format!("What {name} is"),
    }
}

pub(crate) struct Fake {
    pub(crate) activities: Mutex<VecDeque<io::Result<Activity>>>,
    /// The last one is read again and again.
    pub(crate) reads: Mutex<VecDeque<Result<Debs, DebUnread>>>,
    pub(crate) resolved: Mutex<VecDeque<Result<Vec<Package>, PackageKitError>>>,
    pub(crate) simulated: Mutex<VecDeque<Result<Vec<Package>, PackageKitError>>>,
    pub(crate) transaction: Mutex<Option<PackageKitError>>,
    /// What the transaction says it removed.
    pub(crate) taken: Mutex<Vec<String>>,
    /// dpkg's state, as last read.
    known: Mutex<Status>,
    pub(crate) names_asked: Mutex<Vec<Vec<String>>>,
    pub(crate) removed: Mutex<Vec<Vec<String>>>,
}

impl Fake {
    pub(crate) fn new(packages: &[&str]) -> Self {
        Self {
            activities: Mutex::default(),
            reads: Mutex::new([Ok(debs_of(packages))].into()),
            resolved: Mutex::default(),
            simulated: Mutex::default(),
            transaction: Mutex::default(),
            taken: Mutex::default(),
            known: Mutex::default(),
            names_asked: Mutex::default(),
            removed: Mutex::default(),
        }
    }

    /// Reads `read` once the reads before it were made.
    pub(crate) fn then(self, read: Result<Debs, DebUnread>) -> Self {
        self.reads.lock().unwrap().push_back(read);
        self
    }

    pub(crate) fn simulates(self, answer: Result<Vec<Package>, PackageKitError>) -> Self {
        self.simulated.lock().unwrap().push_back(answer);
        self
    }

    pub(crate) fn fails(self, error: PackageKitError) -> Self {
        *self.transaction.lock().unwrap() = Some(error);
        self
    }

    pub(crate) fn takes(self, packages: &[(&str, &str)]) -> Self {
        *self.taken.lock().unwrap() = packages
            .iter()
            .map(|(name, version)| package(info::REMOVING, name, version).id)
            .collect();
        self
    }

    pub(crate) fn times_removed(&self) -> usize {
        self.removed.lock().unwrap().len()
    }
}

impl DebService for Fake {
    fn activity(&self) -> io::Result<Activity> {
        let next = self.activities.lock().unwrap().pop_front();
        next.unwrap_or(Ok(Activity::Idle))
    }

    fn read(&self) -> Result<Debs, DebUnread> {
        let mut reads = self.reads.lock().unwrap();
        let read = if reads.len() > 1 {
            reads.pop_front().unwrap()
        } else {
            reads[0].clone()
        };
        if let Ok(debs) = &read {
            *self.known.lock().unwrap() = debs.status.clone();
        }
        read
    }

    /// Each package twice, as `PackageKit` may say it; no name is refused,
    /// as it does.
    fn resolve(&self, names: &[&str]) -> Result<Vec<Package>, PackageKitError> {
        let asked = names.iter().map(|&name| name.to_owned()).collect();
        self.names_asked.lock().unwrap().push(asked);
        if names.is_empty() {
            return Err(PackageKitError::Ended { exit: 2 });
        }
        if let Some(answer) = self.resolved.lock().unwrap().pop_front() {
            return answer;
        }
        let wanted: BTreeSet<&str> = names.iter().copied().collect();
        let known = self.known.lock().unwrap();
        Ok(known
            .installed
            .iter()
            .filter(|installed| wanted.contains(installed.name.as_str()))
            .flat_map(|installed| {
                let told = package(info::INSTALLED, &installed.name, &installed.version);
                [told.clone(), told]
            })
            .collect())
    }

    fn simulate(&self, ids: &[String]) -> Result<Vec<Package>, PackageKitError> {
        if let Some(answer) = self.simulated.lock().unwrap().pop_front() {
            return answer;
        }
        Ok(ids
            .iter()
            .map(|id| Package {
                info: info::REMOVING,
                id: id.clone(),
                summary: String::new(),
            })
            .collect())
    }

    fn remove(&self, ids: &[String], known: &Status, waiting: &dyn Fn(bool)) -> Removed {
        assert_eq!(*known, *self.known.lock().unwrap(), "as last checked");
        self.removed.lock().unwrap().push(ids.to_vec());
        waiting(true);
        waiting(false);
        Removed {
            taken: self.taken.lock().unwrap().clone(),
            ended: self.transaction.lock().unwrap().take().map_or(Ok(()), Err),
        }
    }
}
