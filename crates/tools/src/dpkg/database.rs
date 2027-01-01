//! The packages dpkg keeps (`/var/lib/dpkg`), read as files: which are
//! installed, their size, whether the system needs them, which came as
//! dependencies, and which install a file. Read only once
//! [`pending_updates`] says dpkg is not writing (its caller checks), but by
//! [`changed_since`], to which a file half written is a change.
//!
//! [`pending_updates`]: super::pending_updates

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, BufRead as _, BufReader};
use std::path::{Path, PathBuf};

/// The file of the dpkg folder that says what is installed.
pub(crate) const STATUS_FILE: &str = "status";
/// Where apt says which packages came in as dependencies.
pub const EXTENDED_STATES: &str = "/var/lib/apt/extended_states";
/// Where the launchers of the menu are installed.
const LAUNCHERS: &str = "/usr/share/applications/";
const LAUNCHER_SUFFIX: &str = ".desktop";
/// What dpkg says of a size: kibibytes.
const KIBIBYTE: u64 = 1024;
/// The states of a package whose files are all there.
const INSTALLED: [&str; 3] = ["installed", "triggers-pending", "triggers-awaited"];
/// The state of a package removed whose settings stay (`rc`).
const RESIDUAL: &str = "config-files";
/// The state of a package gone, settings and all.
const NOT_INSTALLED: &str = "not-installed";
/// What the user wants of a package they hold.
const HOLD: &str = "hold";

/// What names one package installed, and no other.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DebId {
    pub name: String,
    pub architecture: String,
    pub version: String,
}

/// One package installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebPackage {
    pub name: String,
    pub architecture: String,
    pub version: String,
    /// Its `Installed-Size`, an estimate, in bytes.
    pub installed_bytes: Option<u64>,
    /// Essential, protected (`Important` is its older name) or required: the
    /// system needs it.
    pub system: bool,
    pub priority: String,
    /// Without its archive area (`universe/metapackages`).
    pub section: String,
    /// What it asks for (`Pre-Depends`, `Depends`), by name: every choice of
    /// an alternative, no version.
    pub depends: Vec<String>,
    pub recommends: Vec<String>,
    pub suggests: Vec<String>,
    /// Kept as it is, by the user's order.
    pub held: bool,
    /// The other names it answers to.
    pub provides: Vec<String>,
}

impl DebPackage {
    #[must_use]
    pub fn id(&self) -> DebId {
        DebId {
            name: self.name.clone(),
            architecture: self.architecture.clone(),
            version: self.version.clone(),
        }
    }

    /// Whether it only gathers others.
    #[must_use]
    pub fn metapackage(&self) -> bool {
        self.section == "metapackages"
    }

    /// Whether `key` (a `.list` file's name: `name` or `name:arch`) is its.
    #[must_use]
    pub fn is_listed_as(&self, key: &str) -> bool {
        match key.split_once(':') {
            Some((name, architecture)) => name == self.name && architecture == self.architecture,
            None => key == self.name,
        }
    }
}

/// What a `status` file says of its packages, and how many of its paragraphs
/// could not be read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    pub installed: Vec<DebPackage>,
    pub unreadable: usize,
    /// Packages removed whose settings stay (`rc`: `config-files`), which
    /// only dpkg itself can purge, by name.
    pub residual: Vec<String>,
    /// Packages neither installed nor gone (unpacked, half-configured,
    /// half-installed...): their files may be there.
    pub unsettled: Vec<DebPackage>,
}

/// The fields of one paragraph, a field continued on the next lines kept to
/// its first.
fn fields(paragraph: &str) -> HashMap<&str, &str> {
    paragraph
        .lines()
        .filter(|line| !line.starts_with([' ', '\t']))
        .filter_map(|line| line.split_once(':'))
        .map(|(key, value)| (key.trim(), value.trim()))
        .collect()
}

fn paragraphs(text: &str) -> impl Iterator<Item = &str> {
    text.split("\n\n")
        .filter(|paragraph| !paragraph.trim().is_empty())
}

/// The names in a field that lists packages (`a (>= 1) | b:any, c`).
fn names(field: Option<&&str>) -> impl Iterator<Item = String> {
    field
        .copied()
        .unwrap_or_default()
        .split([',', '|'])
        .filter_map(|package| package.trim().split([' ', '(', ':']).next())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

/// The packages the dpkg folder `dpkg` says are installed, its `status`
/// read as bytes: a field that is not UTF-8 (a maintainer's name in
/// Latin-1) costs no package, whose name is ASCII.
///
/// # Errors
///
/// The system's error reading the file.
pub fn read_status(dpkg: &Path) -> io::Result<Status> {
    let bytes = fs::read(dpkg.join(STATUS_FILE))?;
    Ok(parse_status(&String::from_utf8_lossy(&bytes)))
}

/// Whether what dpkg says now is no longer `known`, or cannot be read: a
/// doubt is a change.
#[must_use]
pub fn changed_since(dpkg: &Path, known: &Status) -> bool {
    let now = match read_status(dpkg) {
        Ok(now) => now,
        Err(error) => {
            tracing::warn!(%error, "dpkg's status unreadable: taken as changed");
            return true;
        }
    };
    if now == *known {
        return false;
    }
    let ids = |status: &Status| -> HashSet<DebId> {
        status.installed.iter().map(DebPackage::id).collect()
    };
    let (before, after) = (ids(known), ids(&now));
    tracing::warn!(
        arrived = ?after.difference(&before).collect::<Vec<_>>(),
        left = ?before.difference(&after).collect::<Vec<_>>(),
        unsettled = ?now.unsettled.iter().map(|package| &package.name).collect::<Vec<_>>(),
        "the packages changed since they were read"
    );
    true
}

/// The packages `text` (a dpkg `status` file) says are installed.
#[must_use]
pub fn parse_status(text: &str) -> Status {
    let mut status = Status::default();
    for (index, paragraph) in paragraphs(text).enumerate() {
        let fields = fields(paragraph);
        let (Some(name), Some(state), Some(architecture)) = (
            fields.get("Package"),
            fields.get("Status"),
            fields.get("Architecture"),
        ) else {
            tracing::debug!(
                paragraph = index,
                "dpkg paragraph without its package, state or architecture"
            );
            status.unreadable += 1;
            continue;
        };
        // `want flag state`: only the state says it is there, its triggers
        // run or not.
        let mut words = state.split_whitespace();
        let held = words.next() == Some(HOLD);
        let state = words.nth(1);
        let packages = match state {
            Some(RESIDUAL) => {
                status.residual.push((*name).to_owned());
                continue;
            }
            Some(NOT_INSTALLED) => continue,
            Some(state) if INSTALLED.contains(&state) => &mut status.installed,
            _ => &mut status.unsettled,
        };
        let installed_bytes = fields.get("Installed-Size").and_then(|size| {
            let bytes = size
                .parse::<u64>()
                .ok()
                .map(|kib| kib.saturating_mul(KIBIBYTE));
            if bytes.is_none() {
                tracing::debug!(package = name, size, "dpkg size unreadable");
            }
            bytes
        });
        let yes = |field| fields.get(field) == Some(&"yes");
        let priority = fields.get("Priority").copied().unwrap_or_default();
        let section = fields.get("Section").copied().unwrap_or_default();
        packages.push(DebPackage {
            name: (*name).to_owned(),
            architecture: (*architecture).to_owned(),
            version: fields
                .get("Version")
                .copied()
                .unwrap_or_default()
                .to_owned(),
            installed_bytes,
            system: yes("Essential")
                || yes("Protected")
                || yes("Important")
                || priority == "required",
            priority: priority.to_owned(),
            section: section
                .rsplit_once('/')
                .map_or(section, |(_, section)| section)
                .to_owned(),
            depends: names(fields.get("Pre-Depends"))
                .chain(names(fields.get("Depends")))
                .collect(),
            recommends: names(fields.get("Recommends")).collect(),
            suggests: names(fields.get("Suggests")).collect(),
            held,
            provides: names(fields.get("Provides")).collect(),
        });
    }
    status
}

/// The packages apt says came as dependencies (`extended_states`).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Automatic {
    /// By name and architecture.
    pairs: HashSet<(String, String)>,
    /// By name alone: apt files a package of every architecture (`all`)
    /// under the system's own.
    names: HashSet<String>,
}

impl Automatic {
    /// Whether `package` came as a dependency.
    #[must_use]
    pub fn brought(&self, package: &DebPackage) -> bool {
        if package.architecture == "all" {
            self.names.contains(&package.name)
        } else {
            self.pairs
                .contains(&(package.name.clone(), package.architecture.clone()))
        }
    }
}

/// The packages `text` (apt's `extended_states`) says came in as
/// dependencies.
#[must_use]
pub fn parse_automatic(text: &str) -> Automatic {
    let mut automatic = Automatic::default();
    for fields in paragraphs(text).map(fields) {
        if fields.get("Auto-Installed") != Some(&"1") {
            continue;
        }
        if let (Some(name), Some(architecture)) =
            (fields.get("Package"), fields.get("Architecture"))
        {
            automatic.names.insert((*name).to_owned());
            automatic
                .pairs
                .insert(((*name).to_owned(), (*architecture).to_owned()));
        }
    }
    automatic
}

/// The launchers of the menu each package installs, as [`installed_files`].
///
/// # Errors
///
/// The system's error listing `info/`.
pub fn launchers(dpkg: &Path) -> io::Result<(Vec<(String, PathBuf)>, usize)> {
    installed_files(dpkg, |file| {
        file.starts_with(LAUNCHERS) && file.ends_with(LAUNCHER_SUFFIX)
    })
}

/// The files `wanted` each package installs, by the name of its `.list` file
/// (`name` or `name:arch`), from the lists of `dpkg`'s `info/`; and how
/// many lists could not be read.
///
/// # Errors
///
/// The system's error listing `info/`.
pub fn installed_files(
    dpkg: &Path,
    wanted: impl Fn(&str) -> bool,
) -> io::Result<(Vec<(String, PathBuf)>, usize)> {
    let mut found = Vec::new();
    let mut unreadable = 0;
    for entry in fs::read_dir(dpkg.join("info"))? {
        let path = match entry {
            Ok(entry) => entry.path(),
            Err(error) => {
                tracing::warn!(%error, "dpkg list not listed");
                unreadable += 1;
                continue;
            }
        };
        let Some(key) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".list"))
        else {
            continue;
        };
        match listed(&path, &wanted) {
            Ok(files) => found.extend(files.into_iter().map(|file| (key.to_owned(), file))),
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "dpkg list unreadable");
                unreadable += 1;
            }
        }
    }
    Ok((found, unreadable))
}

/// The files `wanted` among those `list` names, read as bytes: a name of
/// another file that is not UTF-8 loses nothing.
fn listed(list: &Path, wanted: impl Fn(&str) -> bool) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for line in BufReader::new(fs::File::open(list)?).split(b'\n') {
        let line = line?;
        if let Ok(line) = std::str::from_utf8(&line)
            && wanted(line)
        {
            files.push(PathBuf::from(line));
        }
    }
    Ok(files)
}

/// A `status` file of `packages`, each `name|field|field...`: installed and
/// of `amd64`, unless a field says otherwise.
#[cfg(test)]
pub(crate) fn status_text(packages: &[&str]) -> String {
    let paragraphs: Vec<String> = packages
        .iter()
        .map(|package| {
            format!(
                "Status: install ok installed\nArchitecture: amd64\nPackage: {}\n",
                package.replace('|', "\n")
            )
        })
        .collect();
    paragraphs.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATUS: &str = "\
Package: gimp
Status: install ok installed
Priority: optional
Section: graphics
Installed-Size: 3
Architecture: amd64
Version: 3.0.4-1
Description: GNU Image Manipulation Program
 A long description,
 Status: not a field.

Package: removed-app
Status: deinstall ok config-files
Architecture: amd64
Version: 1.0
Installed-Size: 50

Package: base-files
Essential: yes
Status: install ok installed
Priority: required
Architecture: amd64
Version: 13
Installed-Size: 1

Package: half
Status: install reinstreq half-configured
Architecture: amd64
Installed-Size: 7

Package: libfoo
Status: install ok triggers-pending
Architecture: i386
Version: 2
Section: libs

Package: awaited
Status: install ok triggers-awaited
Architecture: amd64
Installed-Size: abc

Package: ubuntu-desktop-minimal
Status: hold ok installed
Section: universe/metapackages
Architecture: amd64
Version: 1.5
Installed-Size: 9

Architecture: amd64
Status: install ok installed

Package: nameless-arch
Status: install ok installed
Installed-Size: 1
";

    #[test]
    fn a_field_that_is_not_utf8_costs_no_package() {
        // Catches the file read as a string: one maintainer's name in
        // Latin-1 and no package is installed any more.
        let folder = tempfile::tempdir().unwrap();
        let mut status = b"Package: old\nStatus: install ok installed\nArchitecture: amd64\nMaintainer: Ren\xe9\n\n".to_vec();
        status.extend_from_slice(status_text(&["gimp"]).as_bytes());
        std::fs::write(folder.path().join(STATUS_FILE), status).unwrap();
        let names: Vec<String> = read_status(folder.path())
            .unwrap()
            .installed
            .into_iter()
            .map(|package| package.name)
            .collect();
        assert_eq!(names, ["old", "gimp"]);
        assert!(read_status(&folder.path().join("absent")).is_err());
    }

    #[test]
    fn only_what_is_installed_is_read_with_its_size_in_bytes() {
        let status = parse_status(STATUS);
        let names: Vec<&str> = status
            .installed
            .iter()
            .map(|package| package.name.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "gimp",
                "base-files",
                "libfoo",
                "awaited",
                "ubuntu-desktop-minimal"
            ]
        );
        assert_eq!(
            status.unreadable, 2,
            "the paragraphs without their package or architecture"
        );
        let gimp = &status.installed[0];
        assert_eq!(gimp.installed_bytes, Some(3 * 1024));
        assert_eq!(gimp.version, "3.0.4-1");
        assert!(!gimp.system && !gimp.metapackage());
        assert!(status.installed[1].system, "essential and required");
        assert!(
            parse_status(&status_text(&["e2fsprogs|Important: yes"])).installed[0].system,
            "all it bears on Ubuntu 26.04"
        );
        assert_eq!(status.installed[1].installed_bytes, Some(1024));
        assert_eq!(
            status.installed[3].installed_bytes, None,
            "a size unreadable"
        );
        let libfoo = &status.installed[2];
        assert_eq!(
            (libfoo.installed_bytes, libfoo.architecture.as_str()),
            (None, "i386")
        );
        let desktop = &status.installed[4];
        assert!(desktop.metapackage(), "in an archive area");
        assert!(desktop.held && !gimp.held);
        // Catches an `rc` package counted installed, or not counted, and
        // one half there taken for gone (its files may be there).
        assert_eq!(status.residual, ["removed-app"]);
        let [half] = status.unsettled.as_slice() else {
            panic!("one half there: {:?}", status.unsettled);
        };
        assert_eq!(
            (half.name.as_str(), half.installed_bytes),
            ("half", Some(7 * 1024))
        );
    }

    #[test]
    fn what_a_package_asks_for_and_answers_to_is_read_by_name() {
        let status = parse_status(
            "Package: a\nStatus: install ok installed\nArchitecture: all\n\
             Pre-Depends: init (>= 1.2)\nDepends: b (>= 2) | c:any, d(= 1),\n\
             Recommends: e\nSuggests: f\nProvides: g (= 3), h\n",
        );
        let package = &status.installed[0];
        assert_eq!(package.depends, ["init", "b", "c", "d"]);
        assert_eq!(package.recommends, ["e"]);
        assert_eq!(package.suggests, ["f"]);
        assert_eq!(package.provides, ["g", "h"]);
    }

    #[test]
    fn a_package_is_known_by_its_list_file() {
        let status = parse_status(STATUS);
        let libfoo = &status.installed[2];
        assert!(libfoo.is_listed_as("libfoo"));
        assert!(libfoo.is_listed_as("libfoo:i386"));
        assert!(!libfoo.is_listed_as("libfoo:amd64"));
        assert!(!libfoo.is_listed_as("libfoo2"));
    }

    #[test]
    fn the_packages_installed_as_dependencies_are_known() {
        let automatic = parse_automatic(
            "Package: libfoo\nArchitecture: i386\nAuto-Installed: 1\n\n\
             Package: gimp\nArchitecture: amd64\nAuto-Installed: 0\n\n\
             Package: orca\nArchitecture: amd64\nAuto-Installed: 1\n\n\
             Package: nameless-arch\nAuto-Installed: 1\n",
        );
        let package = |name: &str, architecture: &str| DebPackage {
            name: name.to_owned(),
            architecture: architecture.to_owned(),
            version: String::new(),
            installed_bytes: None,
            system: false,
            priority: String::new(),
            section: String::new(),
            depends: Vec::new(),
            recommends: Vec::new(),
            suggests: Vec::new(),
            held: false,
            provides: Vec::new(),
        };
        assert!(automatic.brought(&package("libfoo", "i386")));
        assert!(
            !automatic.brought(&package("libfoo", "amd64")),
            "another architecture"
        );
        assert!(!automatic.brought(&package("gimp", "amd64")));
        assert!(
            automatic.brought(&package("orca", "all")),
            "filed by apt under the system's architecture"
        );
        assert!(!automatic.brought(&package("nameless-arch", "all")));
    }

    #[test]
    fn the_launchers_of_each_package_are_found_in_its_list() {
        let dpkg = tempfile::tempdir().unwrap();
        let info = dpkg.path().join("info");
        fs::create_dir(&info).unwrap();
        fs::write(
            info.join("gimp.list"),
            "/.\n/usr/bin/gimp\n/usr/share/applications\n/usr/share/applications/gimp.desktop\n\
             /usr/share/doc/gimp.desktop\n",
        )
        .unwrap();
        fs::write(
            info.join("libfoo:i386.list"),
            b"/usr/share/\xff\xfe\n/usr/share/applications/foo.desktop\n",
        )
        .unwrap();
        fs::write(
            info.join("gimp.md5sums"),
            "/usr/share/applications/x.desktop\n",
        )
        .unwrap();
        fs::create_dir(info.join("broken.list")).unwrap();
        let (mut found, unreadable) = launchers(dpkg.path()).unwrap();
        found.sort();
        assert_eq!(
            found,
            [
                (
                    "gimp".to_owned(),
                    PathBuf::from("/usr/share/applications/gimp.desktop")
                ),
                (
                    "libfoo:i386".to_owned(),
                    PathBuf::from("/usr/share/applications/foo.desktop")
                ),
            ]
        );
        assert_eq!(unreadable, 1);
    }

    #[test]
    fn any_change_of_dpkg_s_state_is_seen_and_a_state_unread_is_one() {
        let dpkg = tempfile::tempdir().unwrap();
        let write = |packages: &[&str]| {
            fs::write(dpkg.path().join(STATUS_FILE), status_text(packages)).unwrap();
        };
        write(&["lib|Version: 1"]);
        let known = read_status(dpkg.path()).unwrap();
        assert!(!changed_since(dpkg.path(), &known));
        write(&["lib|Version: 1", "came|Version: 1|Depends: lib"]);
        assert!(changed_since(dpkg.path(), &known), "one arrived");
        write(&[
            "lib|Version: 1",
            "came|Version: 1|Status: install ok half-configured|Depends: lib",
        ]);
        assert!(changed_since(dpkg.path(), &known), "one being set up");
        fs::remove_file(dpkg.path().join(STATUS_FILE)).unwrap();
        assert!(changed_since(dpkg.path(), &known), "unread");
    }
}
