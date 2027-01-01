//! The removal of the old kernels and of the packages no longer needed, by
//! `PackageKit`. Everything is read and simulated before anything is shown,
//! then again before anything is asked: only what was shown goes, and any
//! doubt keeps all. What went is read in dpkg's state, never in the end of
//! the transaction: it fails when another package, waiting before it, could
//! not be set up after.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use okapi_rules::Language;

use super::{DebUnread, Debs, activity, read};
use crate::apps::DebPlaces;
use crate::apps::kernels::OldKernel;
use crate::apps::old_versions::{OldKind, OldVersionId, OldVersionReport, Retired};
use crate::apps::system::{installed_once, why_packagekit};
use crate::apps::uninstall::{Why, same_architecture};
use crate::dpkg::Activity;
use crate::dpkg::database::{DebId, DebPackage, Status, changed_since};
use crate::packages::packagekit::{
    Package, PackageId, PackageKit, PackageKitError, Removed, Removing,
};

/// What dpkg, apt and `PackageKit` say and do: the system's, or a test's.
/// Never called to remove but by [`retire_debs`], which holds the guards.
pub trait DebService: Send + Sync {
    /// What dpkg and apt are doing.
    ///
    /// # Errors
    ///
    /// The system's error telling it.
    fn activity(&self) -> io::Result<Activity>;

    /// What could go, read now.
    ///
    /// # Errors
    ///
    /// Why it is not known.
    fn read(&self) -> Result<Debs, DebUnread>;

    /// The packages installed named as `names`.
    ///
    /// # Errors
    ///
    /// Why `PackageKit` does not say.
    fn resolve(&self, names: &[&str]) -> Result<Vec<Package>, PackageKitError>;

    /// What removing the packages `ids` would take away: nothing changes.
    ///
    /// # Errors
    ///
    /// Why `PackageKit` does not say, or that it would do more than remove.
    fn simulate(&self, ids: &[String]) -> Result<Vec<Package>, PackageKitError>;

    /// Removes the packages `ids`, cancelled if dpkg's state is no longer
    /// `known` once the rights are given; `waiting` hears when it starts or
    /// stops waiting for another program. Packages may have gone even when
    /// it did not end well.
    fn remove(&self, ids: &[String], known: &Status, waiting: &dyn Fn(bool)) -> Removed;
}

/// The system's files, and `PackageKit` joined at each request.
#[derive(Debug, Clone)]
pub struct SystemDebs {
    places: DebPlaces,
    locale: &'static str,
}

impl SystemDebs {
    /// The system's, the packages told in the session's language.
    #[must_use]
    pub fn session() -> Self {
        Self {
            places: DebPlaces::system(),
            locale: crate::packagekit_locale(Language::of_session(|name| std::env::var_os(name))),
        }
    }
}

impl DebService for SystemDebs {
    fn activity(&self) -> io::Result<Activity> {
        activity(&self.places)
    }

    fn read(&self) -> Result<Debs, DebUnread> {
        read(&self.places)
    }

    fn resolve(&self, names: &[&str]) -> Result<Vec<Package>, PackageKitError> {
        PackageKit::connect(self.locale)?.resolve(names, &|_| {})
    }

    fn simulate(&self, ids: &[String]) -> Result<Vec<Package>, PackageKitError> {
        PackageKit::connect(self.locale)?.simulate_remove(ids)
    }

    fn remove(&self, ids: &[String], known: &Status, waiting: &dyn Fn(bool)) -> Removed {
        let heard = |removing| {
            if let Removing::Waiting(now) = removing {
                waiting(now);
            }
        };
        let changed = || changed_since(&self.places.dpkg, known);
        match PackageKit::connect(self.locale) {
            Ok(packagekit) => {
                packagekit.remove_packages(ids, &changed, &heard, &AtomicBool::new(false))
            }
            Err(error) => Removed {
                taken: Vec::new(),
                ended: Err(error),
            },
        }
    }
}

/// A package that goes, apart from those of a kernel asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoingPackage {
    pub id: DebId,
    /// As its package says, when it does.
    pub bytes: Option<u64>,
    /// What asked for it; `None` for one that only goes with another.
    pub asked: Option<OldVersionId>,
}

/// All that would go, every check passed (only [`look`] builds it), and the
/// only thing [`retire_debs`] removes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebCheck {
    kernels: Vec<(OldVersionId, OldKernel)>,
    packages: Vec<GoingPackage>,
    /// Every package that goes, those of the kernels too, as `PackageKit`
    /// names it.
    removal_ids: Vec<String>,
}

impl DebCheck {
    /// The kernels asked that go, whole.
    #[must_use]
    pub fn kernels(&self) -> &[(OldVersionId, OldKernel)] {
        &self.kernels
    }

    /// The other packages that go.
    #[must_use]
    pub fn packages(&self) -> &[GoingPackage] {
        &self.packages
    }

    fn going(&self) -> BTreeSet<&DebId> {
        self.kernels
            .iter()
            .flat_map(|(_, kernel)| &kernel.packages)
            .chain(self.packages.iter().map(|package| &package.id))
            .collect()
    }

    fn asked(&self) -> Asked {
        Asked {
            kernels: self.kernels.clone(),
            packages: self
                .packages
                .iter()
                .filter_map(|package| Some((package.asked?, package.id.clone())))
                .collect(),
        }
    }
}

/// The name of a Debian package, safe in a command: lowercase letters
/// without accents, digits, `+`, `-` and `.`, a letter or a digit first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageName(String);

impl PackageName {
    /// `name`, unless it holds any other character.
    #[must_use]
    pub fn checked(name: &str) -> Option<Self> {
        let plain = |byte: &u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
        let safe = |byte: u8| plain(&byte) || matches!(byte, b'+' | b'-' | b'.');
        (name.as_bytes().first().is_some_and(plain) && name.bytes().all(safe))
            .then(|| Self(name.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Why nothing may go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DebRefusal {
    /// None of what was asked is there to go any more.
    Nothing,
    /// The system would also remove these, which still serve.
    Useful(Vec<String>),
    /// Packages were left half installed: they must be repaired first, with
    /// the room that `kernels`, the packages of the kernels asked, would give.
    Unfinished {
        kernels: Vec<PackageName>,
    },
    /// dpkg was cut short: it must finish first.
    Interrupted,
    /// Another installation is at work.
    Busy,
    Failed(Why),
}

/// How a removal ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DebsEnded {
    /// Nothing was asked: what would go is no longer what was shown, or may
    /// no longer go.
    Changed(Result<DebCheck, DebRefusal>),
    Over(DebsOver),
}

/// What a removal asked for came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebsOver {
    /// What became of each old version asked.
    pub ends: Vec<(OldVersionId, Retired)>,
    /// The packages gone, of those shown apart from the kernels.
    pub gone: Vec<GoingPackage>,
    /// Those gone without having been shown, where `PackageKit` takes what
    /// came to depend on them meanwhile (Ubuntu 24.04, Debian 13).
    pub also: Vec<GoingPackage>,
    /// Something went, shown or not, or may have, and some of what was shown
    /// did not.
    pub halfway: bool,
}

/// What of the packages is asked to go.
#[derive(Debug, Default)]
struct Asked {
    kernels: Vec<(OldVersionId, OldKernel)>,
    packages: Vec<(OldVersionId, DebId)>,
}

impl Asked {
    fn ids(&self) -> impl Iterator<Item = &DebId> {
        self.kernels
            .iter()
            .flat_map(|(_, kernel)| &kernel.packages)
            .chain(self.packages.iter().map(|(_, id)| id))
    }

    /// Keeps the kernels and packages that hold, the others traced.
    ///
    /// # Errors
    ///
    /// [`DebRefusal::Nothing`] when none is left.
    fn retain(
        &mut self,
        kernel_holds: impl Fn(&OldKernel) -> bool,
        package_holds: impl Fn(&DebId) -> bool,
    ) -> Result<(), DebRefusal> {
        self.kernels.retain(|(_, kernel)| {
            let holds = kernel_holds(kernel);
            if !holds {
                tracing::warn!(
                    version = kernel.version,
                    "a kernel asked no longer as shown"
                );
            }
            holds
        });
        self.packages.retain(|(_, id)| {
            let holds = package_holds(id);
            if !holds {
                tracing::warn!(package = ?id, "a package asked no longer as shown");
            }
            holds
        });
        if self.kernels.is_empty() && self.packages.is_empty() {
            tracing::warn!("nothing asked is left to go");
            return Err(DebRefusal::Nothing);
        }
        Ok(())
    }
}

/// What a check found, and dpkg's state it was made on.
struct Looked {
    check: DebCheck,
    status: Status,
}

/// What would go with the kernels and packages of `ids` (its snaps and
/// runtimes passed over), read and simulated now. An identifier of another
/// report asks nothing at all (invariant 1); Okapi confined, a report has
/// none.
///
/// # Errors
///
/// Why nothing may go.
pub fn check_debs(
    report: &OldVersionReport,
    ids: &[OldVersionId],
    service: &dyn DebService,
) -> Result<DebCheck, DebRefusal> {
    let _span = tracing::info_span!("debs_check", asked = ids.len()).entered();
    let mut asked = Asked::default();
    for id in ids {
        let Some(version) = report.find(*id) else {
            tracing::warn!(
                ?id,
                "a package of another report asked for: nothing asked (invariant 1)"
            );
            return Err(DebRefusal::Failed(Why::Unclear));
        };
        match version.kind() {
            OldKind::Kernel(kernel) => asked.kernels.push((*id, kernel.clone())),
            OldKind::Package(package) => asked.packages.push((*id, package.id.clone())),
            OldKind::Revision(_) | OldKind::Runtime(_) => {}
        }
    }
    look(asked, service).map(|looked| looked.check)
}

/// Removes what `check` holds, once all of it is read and simulated again
/// and found the same; `waiting` hears when another program is waited for.
/// Never called on the interface's thread: polkit may wait for the user.
#[must_use]
pub fn retire_debs(
    check: &DebCheck,
    service: &dyn DebService,
    waiting: &dyn Fn(bool),
) -> DebsEnded {
    let _span = tracing::info_span!("debs_removal", packages = check.removal_ids.len()).entered();
    let looked = match look(check.asked(), service) {
        Ok(looked) if looked.check.going() == check.going() => looked,
        Ok(looked) => {
            tracing::warn!(shown = ?check.going(), now = ?looked.check.going(), "what would go changed since it was shown: nothing asked");
            return DebsEnded::Changed(Ok(looked.check));
        }
        Err(refusal) => return DebsEnded::Changed(Err(refusal)),
    };
    tracing::info!(ids = ?looked.check.removal_ids, "the removal asked");
    let started = Instant::now();
    let removed = service.remove(&looked.check.removal_ids, &looked.status, waiting);
    tracing::info!(elapsed = ?started.elapsed(), taken = ?removed.taken, error = ?removed.ended.as_ref().err(), "the removal's transaction ended");
    DebsEnded::Over(over(&looked, &removed, service))
}

/// Every check, in order: the first that fails says why.
fn look(mut asked: Asked, service: &dyn DebService) -> Result<Looked, DebRefusal> {
    let started = Instant::now();
    at_rest(service)?;
    let debs = service.read().map_err(|unread| {
        tracing::warn!(?unread, "the packages not read again: nothing may go");
        match unread {
            DebUnread::Busy => DebRefusal::Busy,
            DebUnread::Interrupted => DebRefusal::Interrupted,
            DebUnread::Absent | DebUnread::Failed(_) => DebRefusal::Failed(Why::Unclear),
        }
    })?;
    asked.retain(
        |kernel| {
            debs.kernels
                .offered
                .iter()
                .any(|now| now.version == kernel.version && now.packages == kernel.packages)
        },
        |id| debs.orphans.iter().any(|orphan| orphan.id == *id),
    )?;
    let mut names = named(&asked, service)?;
    asked.retain(
        |kernel| kernel.packages.iter().all(|id| names.contains_key(id)),
        |id| names.contains_key(id),
    )?;
    names.retain(|id, _| asked.ids().any(|asked| asked == id));
    let read_in = started.elapsed();
    let going = simulated(&asked, &mut names, &debs, service)?;
    let check = DebCheck {
        packages: debs
            .orphans
            .iter()
            .filter(|orphan| going.contains(&orphan.id))
            .map(|orphan| GoingPackage {
                id: orphan.id.clone(),
                bytes: orphan.bytes,
                asked: asked
                    .packages
                    .iter()
                    .find(|(_, id)| *id == orphan.id)
                    .map(|(asked, _)| *asked),
            })
            .collect(),
        kernels: asked.kernels,
        removal_ids: names.into_values().collect(),
    };
    tracing::info!(
        kernels = check.kernels.len(),
        packages = check.packages.len(),
        going = going.len(),
        bytes = check
            .kernels
            .iter()
            .map(|(_, kernel)| kernel.bytes)
            .chain(check.packages.iter().filter_map(|package| package.bytes))
            .fold(0, u64::saturating_add),
        ?read_in,
        elapsed = ?started.elapsed(),
        "what would go checked"
    );
    Ok(Looked {
        check,
        status: debs.status,
    })
}

/// Refuses while dpkg or apt works, or must finish.
fn at_rest(service: &dyn DebService) -> Result<(), DebRefusal> {
    match service.activity() {
        Ok(Activity::Idle) => Ok(()),
        Ok(Activity::AtWork) => {
            tracing::warn!("another installation is at work: nothing may go");
            Err(DebRefusal::Busy)
        }
        Ok(Activity::CutShort) => {
            tracing::warn!("dpkg was cut short: nothing may go");
            Err(DebRefusal::Interrupted)
        }
        Err(error) => {
            tracing::warn!(%error, "whether dpkg works unknown: nothing may go");
            Err(DebRefusal::Failed(Why::Unclear))
        }
    }
}

/// How `PackageKit` names each package of `asked`; one it does not have
/// installed at that version is left out.
fn named(asked: &Asked, service: &dyn DebService) -> Result<BTreeMap<DebId, String>, DebRefusal> {
    let names: BTreeSet<&str> = asked.ids().map(|id| id.name.as_str()).collect();
    let resolved = service
        .resolve(&names.into_iter().collect::<Vec<&str>>())
        .map_err(|error| refusal(&error))?;
    let mut found = BTreeMap::new();
    for id in asked.ids() {
        let of_its_name = resolved
            .iter()
            .filter(|package| {
                PackageId::parse(&package.id).is_none_or(|package| package.name == id.name)
            })
            .cloned()
            .collect();
        match installed_once(of_its_name, &id.name, &id.architecture) {
            Ok(name) if names_it(&name, id) => {
                found.insert(id.clone(), name);
            }
            Ok(name) => tracing::warn!(package = ?id, name, "installed at another version"),
            Err(Why::NotFound) => {}
            Err(why) => return Err(DebRefusal::Failed(why)),
        }
    }
    Ok(found)
}

/// What removing `asked` takes, simulated: its own packages, and at most the
/// other ones no longer needed, whose names join `names`.
fn simulated(
    asked: &Asked,
    names: &mut BTreeMap<DebId, String>,
    debs: &Debs,
    service: &dyn DebService,
) -> Result<BTreeSet<DebId>, DebRefusal> {
    let unsettled = &debs.status.unsettled;
    let ids: Vec<String> = names.values().cloned().collect();
    let simulated = service.simulate(&ids).map_err(|error| match error {
        PackageKitError::NotOnlyRemoving { .. } if !unsettled.is_empty() => {
            tracing::warn!(unsettled = ?names_of(unsettled), "an installation left unfinished: nothing may go");
            unfinished(asked)
        }
        error => refusal(&error),
    })?;
    let mut going = BTreeSet::new();
    let mut useful = BTreeSet::new();
    for package in simulated {
        let Some(parsed) = PackageId::parse(&package.id) else {
            tracing::warn!(id = package.id, "a package PackageKit names unreadably");
            return Err(DebRefusal::Failed(Why::Unclear));
        };
        let expected = asked
            .ids()
            .chain(debs.orphans.iter().map(|orphan| &orphan.id))
            .find(|id| names_it(&package.id, id))
            .cloned();
        if let Some(id) = expected {
            names.entry(id.clone()).or_insert(package.id);
            going.insert(id);
        } else {
            useful.insert(parsed.name.to_owned());
        }
    }
    if !useful.is_empty() {
        tracing::warn!(?useful, unsettled = ?names_of(unsettled), "packages that still serve would go too: nothing may go");
        return Err(
            if unsettled
                .iter()
                .any(|package| useful.contains(&package.name))
            {
                unfinished(asked)
            } else {
                DebRefusal::Useful(useful.into_iter().collect())
            },
        );
    }
    if let Some(left) = asked.ids().find(|id| !going.contains(*id)) {
        tracing::warn!(package = ?left, "a package asked would not go: nothing may go");
        return Err(DebRefusal::Failed(Why::Unclear));
    }
    Ok(going)
}

/// An installation left unfinished, `asked` having been asked.
fn unfinished(asked: &Asked) -> DebRefusal {
    let kernels = asked
        .kernels
        .iter()
        .flat_map(|(_, kernel)| &kernel.packages)
        .map(|id| {
            let name = PackageName::checked(&id.name);
            if name.is_none() {
                tracing::warn!(package = ?id, "a package name unsafe in a command");
            }
            name
        })
        .collect::<Option<Vec<PackageName>>>();
    kernels.map_or(DebRefusal::Failed(Why::Unclear), |kernels| {
        DebRefusal::Unfinished { kernels }
    })
}

/// Whether `name`, an identifier of `PackageKit`, is the package `id`.
fn names_it(name: &str, id: &DebId) -> bool {
    PackageId::parse(name).is_some_and(|name| {
        name.name == id.name
            && name.version == id.version
            && same_architecture(name.arch, &id.architecture)
    })
}

/// Why nothing may go, `PackageKit` having answered `error`.
fn refusal(error: &PackageKitError) -> DebRefusal {
    tracing::warn!(%error, "PackageKit did not say what would go: nothing may go");
    match why_packagekit(error) {
        Why::Busy => DebRefusal::Busy,
        why => DebRefusal::Failed(why),
    }
}

fn names_of(packages: &[DebPackage]) -> Vec<&str> {
    packages
        .iter()
        .map(|package| package.name.as_str())
        .collect()
}

/// What dpkg says of a package after its removal.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Left {
    /// Gone, its settings left or not.
    Gone,
    /// Neither installed nor gone: its last script failed.
    Unsettled,
    Installed,
}

impl Left {
    fn of(id: &DebId, status: &Status) -> Self {
        let listed = |packages: &[DebPackage]| {
            packages
                .iter()
                .any(|package| package.name == id.name && package.architecture == id.architecture)
        };
        if listed(&status.unsettled) {
            Self::Unsettled
        } else if listed(&status.installed) {
            Self::Installed
        } else {
            Self::Gone
        }
    }
}

/// The packages `taken` names, as `PackageKit` does, that are not among
/// `known`.
fn named_beside<'a>(
    taken: &'a [String],
    known: &'a [DebId],
) -> impl Iterator<Item = (DebId, Option<u64>)> + use<'a> {
    taken
        .iter()
        .filter_map(|id| {
            let parsed = PackageId::parse(id);
            if parsed.is_none() {
                tracing::warn!(id, "a package taken, its identifier unreadable");
            }
            parsed
        })
        .filter(|id| {
            !known.iter().any(|known| {
                known.name == id.name && same_architecture(&known.architecture, id.arch)
            })
        })
        .map(|id| {
            let id = DebId {
                name: id.name.to_owned(),
                architecture: id.arch.to_owned(),
                version: id.version.to_owned(),
            };
            (id, None)
        })
}

/// The packages gone that the removal of `looked` did not name: by `after`,
/// those installed when it was checked, and those come since, which only
/// `PackageKit` names, among `taken`; without it, those `taken` names.
fn taken_unseen(looked: &Looked, taken: &[String], after: Option<&Status>) -> Vec<GoingPackage> {
    let shown = looked.check.going();
    let installed: Vec<DebId> = looked.status.installed.iter().map(DebPackage::id).collect();
    let gone: Vec<(DebId, Option<u64>)> = if let Some(after) = after {
        looked
            .status
            .installed
            .iter()
            .map(|package| (package.id(), package.installed_bytes))
            .chain(named_beside(taken, &installed))
            .filter(|(id, _)| !shown.contains(id) && Left::of(id, after) == Left::Gone)
            .collect()
    } else {
        let shown: Vec<DebId> = shown.into_iter().cloned().collect();
        named_beside(taken, &shown).collect()
    };
    let taken: Vec<GoingPackage> = gone
        .into_iter()
        .map(|(id, bytes)| GoingPackage {
            id,
            bytes,
            asked: None,
        })
        .collect();
    if !taken.is_empty() {
        tracing::warn!(?taken, "packages gone without having been shown");
    }
    taken
}

/// What the removal of `looked` came to, once `removed` ended.
fn over(looked: &Looked, removed: &Removed, service: &dyn DebService) -> DebsOver {
    let transaction = &removed.ended;
    let asked = looked.check.asked();
    let every = |retired: &Retired, halfway| DebsOver {
        ends: asked
            .kernels
            .iter()
            .map(|(id, _)| *id)
            .chain(asked.packages.iter().map(|(id, _)| *id))
            .map(|id| (id, retired.clone()))
            .collect(),
        gone: Vec::new(),
        also: Vec::new(),
        halfway,
    };
    let why = match transaction {
        Ok(()) => Why::Unclear,
        Err(error) if error.rights_refused() => {
            tracing::info!("the rights refused: nothing went");
            return every(&Retired::Failed(Why::NotAuthorized), false);
        }
        Err(error) => why_packagekit(error),
    };
    let cancelled = matches!(transaction, Err(PackageKitError::Changed));
    let after = match service.read() {
        Ok(debs) => debs.status,
        Err(unread) => {
            tracing::warn!(
                ?unread,
                "the packages not read after the removal: what went is unknown"
            );
            return DebsOver {
                also: taken_unseen(looked, &removed.taken, None),
                ..every(
                    &Retired::Failed(Why::Unclear),
                    !cancelled || !removed.taken.is_empty(),
                )
            };
        }
    };
    let left = |id: &DebId| Left::of(id, &after);
    let retired = |ids: &[DebId]| {
        let stayed: Vec<&DebId> = ids.iter().filter(|id| left(id) != Left::Gone).collect();
        if stayed.is_empty() {
            return Retired::Removed;
        }
        tracing::warn!(?stayed, ?why, "packages asked not gone");
        Retired::Failed(why.clone())
    };
    let ends: Vec<(OldVersionId, Retired)> = asked
        .kernels
        .iter()
        .map(|(id, kernel)| (*id, retired(&kernel.packages)))
        .chain(
            asked
                .packages
                .iter()
                .map(|(id, package)| (*id, retired(std::slice::from_ref(package)))),
        )
        .collect();
    let shown = looked.check.going();
    let also = if cancelled && removed.taken.is_empty() {
        // What is gone, another program took: that is why it was cancelled.
        Vec::new()
    } else {
        taken_unseen(looked, &removed.taken, Some(&after))
    };
    if !after.unsettled.is_empty() {
        tracing::warn!(unsettled = ?names_of(&after.unsettled), "packages neither installed nor gone after the removal");
    }
    let went: Vec<&str> = shown
        .iter()
        .filter(|id| left(id) == Left::Gone)
        .map(|id| id.name.as_str())
        .collect();
    if let Err(error) = transaction
        && went.len() == shown.len()
    {
        tracing::warn!(%error, "all went though the transaction failed");
    }
    tracing::info!(
        shown = shown.len(),
        ?went,
        also = also.len(),
        "the packages read after the removal"
    );
    DebsOver {
        ends,
        gone: looked
            .check
            .packages
            .iter()
            .filter(|package| left(&package.id) == Left::Gone)
            .cloned()
            .collect(),
        halfway: went.len() < shown.len()
            && (!also.is_empty() || shown.iter().any(|id| left(id) != Left::Installed)),
        also,
    }
}

#[cfg(test)]
pub(crate) mod fake;
#[cfg(test)]
mod tests;
