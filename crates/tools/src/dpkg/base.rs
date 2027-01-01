//! The packages the distribution came with, told from those added since:
//! what its installer put, its own gathering packages and those every system
//! has, with what they ask for.

use std::collections::{BTreeSet, HashMap, HashSet};

use super::database::DebPackage;

/// The priorities of what a system has without anything asked for (`required`
/// is [`DebPackage::system`]).
pub(crate) const DEFAULT_PRIORITIES: [&str; 2] = ["important", "standard"];
/// The section of the packages an installer picks a kind of system by.
const TASKS: &str = "tasks";
const KERNEL_IMAGES: &str = "linux-image";
/// Packages every desktop of the distribution comes with: one of them found
/// added since tells the base is wrong (its gathering package was removed).
const WITNESSES: [&str; 3] = ["network-manager", "udisks2", "snapd"];

/// The names of the packages among `installed` that the distribution came
/// with, those `recorded` by its installer included.
///
/// # Errors
///
/// The name of a package every such system comes with that they leave out:
/// they are not all told.
pub fn base<'a>(
    installed: &'a [DebPackage],
    recorded: &BTreeSet<String>,
) -> Result<HashSet<&'a str>, &'static str> {
    let base = reached(
        installed,
        |package| is_root(package) || recorded.contains(&package.name),
        |package| package.depends.iter().chain(&package.recommends),
    );
    let missing = WITNESSES.into_iter().find(|witness| {
        !base.contains(witness) && installed.iter().any(|package| package.name == *witness)
    });
    missing.map_or(Ok(base), Err)
}

fn is_root(package: &DebPackage) -> bool {
    package.system
        || package.metapackage()
        || package.section == TASKS
        || DEFAULT_PRIORITIES.contains(&package.priority.as_str())
        || package.name.starts_with(KERNEL_IMAGES)
}

/// The names of the packages among `installed` that `is_root`, and of those
/// reached from them by the names each one `follows`: its own, or one it
/// provides, whatever its architecture.
#[must_use]
pub fn reached<'a, Names>(
    installed: &'a [DebPackage],
    is_root: impl Fn(&DebPackage) -> bool,
    follows: impl Fn(&'a DebPackage) -> Names,
) -> HashSet<&'a str>
where
    Names: Iterator<Item = &'a String>,
{
    let mut answering: HashMap<&str, Vec<usize>> = HashMap::new();
    for (index, package) in installed.iter().enumerate() {
        for name in std::iter::once(&package.name).chain(&package.provides) {
            answering.entry(name).or_default().push(index);
        }
    }
    let mut waiting: Vec<usize> = (0..installed.len())
        .filter(|&index| is_root(&installed[index]))
        .collect();
    let mut seen: HashSet<usize> = waiting.iter().copied().collect();
    while let Some(index) = waiting.pop() {
        for name in follows(&installed[index]) {
            for &next in answering.get(name.as_str()).into_iter().flatten() {
                if seen.insert(next) {
                    waiting.push(next);
                }
            }
        }
    }
    seen.into_iter()
        .map(|index| installed[index].name.as_str())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::database::{parse_status, status_text};
    use super::*;

    fn installed(packages: &[&str]) -> Vec<DebPackage> {
        parse_status(&status_text(packages)).installed
    }

    fn sorted(packages: &[&str]) -> Vec<String> {
        let installed = installed(packages);
        let mut names: Vec<String> = base(&installed, &BTreeSet::new())
            .unwrap()
            .into_iter()
            .map(str::to_owned)
            .collect();
        names.sort();
        names
    }

    #[test]
    fn each_kind_of_root_alone_keeps_what_it_asks_for() {
        for root in [
            "root|Essential: yes",
            "root|Priority: required",
            "root|Priority: important",
            "root|Priority: standard",
            "root|Section: metapackages",
            "root|Section: universe/metapackages",
            "root|Section: tasks",
            "linux-image-7.0.0-48-generic|Section: kernel",
        ] {
            let name = root.split('|').next().unwrap();
            let with_needs = format!("{root}|Pre-Depends: a|Depends: b|Recommends: c");
            let mut expected = vec!["a", "b", "c", name];
            expected.sort_unstable();
            assert_eq!(
                sorted(&[&with_needs, "a", "b", "c", "alone|Priority: optional"]),
                expected,
                "{root}"
            );
        }
    }

    #[test]
    fn what_is_asked_for_is_followed_to_its_end_by_other_names_too() {
        assert_eq!(
            sorted(&[
                "desktop|Section: metapackages|Depends: network, loop",
                "wpasupplicant|Provides: network|Recommends: deep",
                "loop|Depends: desktop",
                "deep",
            ]),
            ["deep", "desktop", "loop", "wpasupplicant"]
        );
    }

    #[test]
    fn what_was_added_since_is_left_out_with_what_it_brought() {
        assert_eq!(
            sorted(&[
                "ubuntu-desktop|Section: metapackages|Depends: gdm3|Suggests: suggested",
                "gdm3|Priority: optional",
                "suggested|Priority: optional",
                "mysql-server|Section: database|Depends: mysql-server-8.0",
                "mysql-server-8.0|Section: database",
            ]),
            ["gdm3", "ubuntu-desktop"]
        );
    }

    #[test]
    fn a_base_without_the_desktop_is_told_by_what_it_misses() {
        let whole = installed(&[
            "ubuntu-desktop-minimal|Section: metapackages|Depends: network-manager, udisks2",
            "network-manager",
            "udisks2",
        ]);
        assert_eq!(
            base(&whole, &BTreeSet::new()).map(|base| base.len()),
            Ok(3),
            "no snapd: fine"
        );
        let orphaned = installed(&["network-manager", "udisks2"]);
        assert_eq!(base(&orphaned, &BTreeSet::new()), Err("network-manager"));
    }

    #[test]
    fn what_the_installer_put_is_the_distribution_s_with_what_it_asks_for_now() {
        // Linux Mint's gathering packages are in no section of theirs.
        let installed = installed(&[
            "mint-meta-cinnamon|Section: admin",
            "network-manager|Depends: wpasupplicant",
            "wpasupplicant",
            "docker.io",
        ]);
        let recorded = ["mint-meta-cinnamon", "network-manager", "removed-since"]
            .map(str::to_owned)
            .into();
        assert_eq!(
            base(&installed, &recorded),
            Ok(["mint-meta-cinnamon", "network-manager", "wpasupplicant"].into())
        );
    }
}
