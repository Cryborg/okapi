//! The security fixes in the lists apt downloaded (`/var/lib/apt/lists`),
//! read and never written. An archive is one of security by what its
//! `Release` file says, as PackageKit's apt backend judges it.

use std::fs::{self, File};
use std::io::{self, BufRead as _, BufReader};
use std::path::Path;

/// Where apt keeps the lists it downloaded.
pub const LISTS: &str = "/var/lib/apt/lists";
/// How the names of an archive's `Release` file end, after what all the
/// names of its files start with.
pub(super) const RELEASES: [&str; 2] = ["InRelease", "Release"];
const PACKAGES: &str = "_Packages";
/// How the name of a list kept compressed goes on (`_Packages.lz4`,
/// `Acquire::GzipIndexes`).
const PACKAGES_COMPRESSED: &str = "_Packages.";
/// What a `Release` file says of an archive of security.
const SECURITY_SUITE: &str = "-security";
const SECURITY_LABEL: &str = "Debian-Security";

/// A version of a package that an archive of security offers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SecurityFix {
    pub name: String,
    pub version: String,
    pub arch: String,
}

/// The versions of the packages `names` in the archives of security of
/// `lists`. What one file does not say is traced and the others still read:
/// a fix may then be missing, never invented. No `lists`, no apt: no fix.
///
/// # Errors
/// The folder that could not be read.
pub fn security_fixes(lists: &Path, names: &[&str]) -> io::Result<Vec<SecurityFix>> {
    let entries = match fs::read_dir(lists) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut listed: Vec<String> = Vec::new();
    for entry in entries {
        // A name apt did not write is none of its lists.
        listed.extend(entry?.file_name().into_string().ok());
    }
    let archives: Vec<&str> = listed
        .iter()
        .filter_map(|file| {
            let archive = RELEASES.iter().find_map(|end| file.strip_suffix(end))?;
            let release = lists.join(file);
            is_security(&release)
                .inspect_err(|error| {
                    tracing::warn!(path = %release.display(), %error, "release file not read");
                })
                .is_ok_and(|security| security)
                .then_some(archive)
        })
        .collect();
    tracing::debug!(?archives, "apt's archives of security");
    let mut fixes = Vec::new();
    for file in &listed {
        if !archives.iter().any(|archive| file.starts_with(archive)) {
            continue;
        }
        let list = lists.join(file);
        if file.ends_with(PACKAGES) {
            if let Err(error) = read_fixes(&list, names, &mut fixes) {
                tracing::warn!(path = %list.display(), %error, "security list not read");
            }
        } else if file.contains(PACKAGES_COMPRESSED) {
            tracing::warn!(path = %list.display(), "security list not read: compressed");
        }
    }
    Ok(fixes)
}

fn is_security(release: &Path) -> io::Result<bool> {
    let mut security = false;
    for_each_line(release, |line| {
        security |= match line.split_once(": ") {
            Some(("Suite", suite)) => suite.ends_with(SECURITY_SUITE),
            Some(("Label", label)) => label == SECURITY_LABEL,
            _ => false,
        };
    })?;
    Ok(security)
}

/// Adds to `fixes` the packages of `list` named in `names`: those read
/// before an error too.
fn read_fixes(list: &Path, names: &[&str], fixes: &mut Vec<SecurityFix>) -> io::Result<()> {
    let mut package = SecurityFix::default();
    let mut end_package = |package: SecurityFix| {
        if names.contains(&package.name.as_str()) {
            fixes.push(package);
        }
    };
    for_each_line(list, |line| match line.split_once(": ") {
        Some(("Package", name)) => name.clone_into(&mut package.name),
        Some(("Version", version)) => version.clone_into(&mut package.version),
        Some(("Architecture", arch)) => arch.clone_into(&mut package.arch),
        None if line.is_empty() => end_package(std::mem::take(&mut package)),
        _ => {}
    })?;
    // Nothing need follow the last one.
    end_package(package);
    Ok(())
}

/// Gives each line of `path` to `read`; one that is not UTF-8 is none of
/// the fields looked for.
fn for_each_line(path: &Path, mut read: impl FnMut(&str)) -> io::Result<()> {
    let mut file = BufReader::new(File::open(path)?);
    let mut line = Vec::new();
    while file.read_until(b'\n', &mut line)? > 0 {
        if let Ok(line) = std::str::from_utf8(&line) {
            read(line.trim_end());
        }
        line.clear();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RELEASE: &str = "Origin: Ubuntu\nLabel: Ubuntu\nSuite: ";

    fn package(name: &str, version: &str) -> String {
        format!("Package: {name}\nArchitecture: amd64\nVersion: {version}\nDescription: {name}\n")
    }

    fn fix(name: &str, version: &str) -> SecurityFix {
        SecurityFix {
            name: name.into(),
            version: version.into(),
            arch: "amd64".into(),
        }
    }

    fn lists(files: &[(&str, &str)]) -> tempfile::TempDir {
        let directory = tempfile::tempdir().unwrap();
        for (name, text) in files {
            fs::write(directory.path().join(name), text).unwrap();
        }
        directory
    }

    #[test]
    fn the_fixes_are_those_of_the_archives_of_security_alone() {
        // Catches an archive judged by its files' names, the list of
        // another one read, or a last package lost.
        let directory = lists(&[
            ("mirror_dists_r_InRelease", &format!("{RELEASE}resolute\n")),
            ("mirror_dists_r_main_Packages", &package("bash", "1")),
            (
                "mirror_dists_r-updates_InRelease",
                &format!("{RELEASE}resolute-updates\n"),
            ),
            (
                "mirror_dists_r-updates_main_Packages",
                &package("bash", "2"),
            ),
            (
                "mirror_dists_r-fixes_InRelease",
                &format!("{RELEASE}resolute-security\n"),
            ),
            (
                "mirror_dists_r-fixes_main_Packages",
                &format!(
                    "{}\n{}\n{}",
                    package("bash", "3"),
                    package("zsh", "4"),
                    package("curl", "5")
                ),
            ),
            (
                "mirror_dists_r-fixes_main_i18n_Translation-en",
                "Package: bash\nVersion: 9\n",
            ),
            // Debian's, detached signature.
            (
                "debian_dists_d_Release",
                "Suite: stable\nLabel: Debian-Security\n",
            ),
            ("debian_dists_d_main_Packages", &package("curl", "6")),
        ]);
        let mut fixes = security_fixes(directory.path(), &["bash", "curl"]).unwrap();
        fixes.sort_by(|first, second| first.version.cmp(&second.version));
        assert_eq!(
            fixes,
            [fix("bash", "3"), fix("curl", "5"), fix("curl", "6")]
        );
    }

    #[test]
    fn a_list_that_cannot_be_read_hides_no_other() {
        let directory = lists(&[
            ("a_InRelease", "Suite: r-security\n"),
            ("a_main_Packages.lz4", "compressed"),
            ("b_InRelease", "Suite: r-security\n"),
            ("b_main_Packages", &package("bash", "2")),
        ]);
        // Reading a folder as a file fails.
        fs::create_dir(directory.path().join("a_universe_Packages")).unwrap();
        fs::create_dir(directory.path().join("c_InRelease")).unwrap();
        assert_eq!(
            security_fixes(directory.path(), &["bash"]).unwrap(),
            [fix("bash", "2")]
        );
        let no_apt = directory.path().join("absent");
        assert_eq!(security_fixes(&no_apt, &["bash"]).unwrap(), []);
        let no_folder = directory.path().join("b_InRelease");
        assert!(security_fixes(&no_folder, &["bash"]).is_err());
    }
}
