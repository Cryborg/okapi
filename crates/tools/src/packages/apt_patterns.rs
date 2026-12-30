//! The packages apt is told to keep though nothing asks for them
//! (`APT::NeverAutoRemove`), read from its settings (`/etc/apt`) and never
//! written: postgresql-common names there the server of a database that is
//! still there. Only that list is read, its comments dropped as apt's
//! `ReadConfigFile` drops them; a file that includes another, or that leaves
//! the list open, is an error. A pattern without the quotes apt's manual
//! asks for is not seen.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use regex::bytes::{RegexSet, RegexSetBuilder};
use thiserror::Error;

/// Where apt keeps its settings.
pub const SETTINGS: &str = "/etc/apt";
const MAIN_FILE: &str = "apt.conf";
const PARTS: &str = "apt.conf.d";
const PART_EXTENSION: &str = "conf";
/// The list, in lower case: apt compares its names whatever their case.
const LIST: &str = "neverautoremove";
const INCLUDE: &str = "#include";
/// The words a `#` starts that are no comment.
const DIRECTIVES: [&str; 3] = ["#clear", INCLUDE, "#x-apt-configure-index"];
const LINE_COMMENTS: [&str; 2] = ["//", "#"];
const COMMENT_START: &str = "/*";
const COMMENT_END: &str = "*/";

/// Why the packages apt keeps are not known.
#[derive(Debug, Error)]
pub enum PatternsError {
    #[error("`{}` cannot be read: {error}", path.display())]
    Unreadable {
        path: PathBuf,
        #[source]
        error: io::Error,
    },
    #[error("`{}` includes another file", path.display())]
    Includes { path: PathBuf },
    #[error("`{}` leaves a quote or its list of patterns open", path.display())]
    Unfinished { path: PathBuf },
    #[error("a pattern of `{}` is refused: {error}", path.display())]
    Refused {
        path: PathBuf,
        #[source]
        error: regex::Error,
    },
}

/// What a file of settings holds that is not followed.
#[derive(Debug, PartialEq, Eq)]
enum Unfollowed {
    Include,
    Unfinished,
}

/// The patterns of the names apt never calls useless, by the settings in
/// `etc_apt`: none without that folder.
///
/// # Errors
///
/// The file whose patterns are not all known.
pub fn kept_patterns(etc_apt: &Path) -> Result<RegexSet, PatternsError> {
    let mut patterns = Vec::new();
    for path in settings(etc_apt)? {
        let text = match fs::read(&path) {
            Ok(text) => text,
            Err(error) => return Err(PatternsError::Unreadable { path, error }),
        };
        let found = match patterns_in(&String::from_utf8_lossy(&text)) {
            Ok(found) => found,
            Err(Unfollowed::Include) => return Err(PatternsError::Includes { path }),
            Err(Unfollowed::Unfinished) => return Err(PatternsError::Unfinished { path }),
        };
        if let Err(error) = compiled(&found) {
            return Err(PatternsError::Refused { path, error });
        }
        for pattern in &found {
            tracing::debug!(path = %path.display(), pattern, "packages kept by apt's settings");
        }
        patterns.extend(found);
    }
    compiled(&patterns).map_err(|error| PatternsError::Refused {
        path: etc_apt.to_owned(),
        error,
    })
}

/// As apt compiles them: anywhere in the name, whatever the case.
fn compiled(patterns: &[String]) -> Result<RegexSet, regex::Error> {
    RegexSetBuilder::new(patterns)
        .case_insensitive(true)
        .unicode(false)
        .build()
}

/// The files of settings apt reads in `etc_apt`.
fn settings(etc_apt: &Path) -> Result<Vec<PathBuf>, PatternsError> {
    let unreadable = |path: &Path, error| PatternsError::Unreadable {
        path: path.to_owned(),
        error,
    };
    let parts = etc_apt.join(PARTS);
    let mut candidates = vec![etc_apt.join(MAIN_FILE)];
    match fs::read_dir(&parts) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.map_err(|error| unreadable(&parts, error))?;
                if is_read_by_apt(&entry.file_name()) {
                    candidates.push(entry.path());
                }
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(unreadable(&parts, error)),
    }
    let mut files = Vec::new();
    for path in candidates {
        match fs::metadata(&path) {
            Ok(metadata) if metadata.is_file() => files.push(path),
            // As apt does, a folder and a link to nothing are passed over.
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(unreadable(&path, error)),
        }
    }
    Ok(files)
}

/// Whether apt reads a file of this name in its folder of settings
/// (`GetListOfFilesInDir`).
fn is_read_by_apt(name: &OsStr) -> bool {
    name.to_str().is_some_and(|name| {
        !name.starts_with('.')
            && name
                .rsplit_once('.')
                .is_none_or(|(_, extension)| extension == PART_EXTENSION)
            && name.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b':' | b'.')
            })
    })
}

/// What stands in quotes in the lists `NeverAutoRemove` of `text`: up to the
/// end of the block, or of the value alone.
fn patterns_in(text: &str) -> Result<Vec<String>, Unfollowed> {
    let mut patterns = Vec::new();
    // Within the list, how many blocks deep.
    let mut depth: Option<usize> = None;
    let mut commented = false;
    for line in text.lines() {
        let line = without_comments(line, &mut commented);
        if ends_in_quotes(&line) {
            return Err(Unfollowed::Unfinished);
        }
        for (index, piece) in line.split('"').enumerate() {
            let quoted = index % 2 == 1;
            if quoted {
                if depth.is_some() {
                    patterns.push(piece.to_owned());
                }
                continue;
            }
            if piece.contains(INCLUDE) {
                return Err(Unfollowed::Include);
            }
            for part in piece.split_inclusive(['{', '}', ';']) {
                if depth.is_none() && part.to_ascii_lowercase().contains(LIST) {
                    depth = Some(0);
                }
                depth = match (depth, part.chars().next_back()) {
                    (Some(depth), Some('{')) => Some(depth + 1),
                    (Some(0), Some(';')) | (Some(0 | 1), Some('}')) => None,
                    (Some(depth), Some('}')) => Some(depth - 1),
                    (depth, _) => depth,
                };
            }
        }
    }
    if depth.is_some() {
        return Err(Unfollowed::Unfinished);
    }
    Ok(patterns)
}

/// `line` without its comments, `commented` saying whether one started on a
/// line before goes on.
fn without_comments(mut line: &str, commented: &mut bool) -> String {
    if *commented {
        let Some((_, rest)) = line.split_once(COMMENT_END) else {
            return String::new();
        };
        line = rest;
        *commented = false;
    }
    for mark in LINE_COMMENTS {
        if let Some(start) = find_unquoted(line, mark) {
            line = &line[..start];
        }
    }
    let mut kept = String::new();
    while let Some(start) = find_unquoted(line, COMMENT_START) {
        kept.push_str(&line[..start]);
        let Some((_, rest)) = line[start + COMMENT_START.len()..].split_once(COMMENT_END) else {
            *commented = true;
            return kept;
        };
        line = rest;
    }
    kept + line
}

/// Where `mark` first starts a comment in `line`: out of quotes, and no
/// directive.
fn find_unquoted(line: &str, mark: &str) -> Option<usize> {
    line.match_indices(mark)
        .map(|(start, _)| start)
        .find(|&start| {
            !ends_in_quotes(&line[..start])
                && !DIRECTIVES
                    .iter()
                    .any(|directive| line[start..].starts_with(directive))
        })
}

fn ends_in_quotes(text: &str) -> bool {
    text.matches('"').count() % 2 == 1
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    /// Ubuntu's `01autoremove`, whole.
    const UBUNTU: &str = r#"APT
{
  NeverAutoRemove
  {
	"^firmware-linux.*";
	"^linux-firmware$";
	"^linux-image-[a-z0-9]*$";
	"^linux-image-[a-z0-9]*-[a-z0-9]*$";
  };

  VersionedKernelPackages
  {
	# kernels
	"linux-.*";
	"kfreebsd-.*";
	"gnumach-.*";
	# (out-of-tree) modules
	".*-modules";
	".*-kernel";
  };

  Never-MarkAuto-Sections
  {
	"metapackages";
	"tasks";
  };

  Move-Autobit-Sections
  {
	"oldlibs";
  };
};
"#;
    /// What `pg_updateaptconfig` writes.
    const POSTGRESQL: &str = r#"// DO NOT EDIT!
// File maintained by /usr/share/postgresql-common/pg_updateaptconfig.
//
// Mark all PostgreSQL packages as NeverAutoRemove for which PostgreSQL
// clusters exist. This is especially important when the "postgresql" meta
// package changes its dependencies to a new version

APT
{
  NeverAutoRemove
  {
    "^postgresql.*-16";
  };
};
"#;

    fn settings_of(files: &[(&str, &str)]) -> tempfile::TempDir {
        let etc_apt = tempfile::tempdir().unwrap();
        fs::create_dir(etc_apt.path().join(PARTS)).unwrap();
        for (name, text) in files {
            fs::write(etc_apt.path().join(name), text).unwrap();
        }
        etc_apt
    }

    #[test]
    fn the_list_alone_is_read_of_what_ubuntu_and_postgresql_write() {
        assert_eq!(
            patterns_in(UBUNTU).unwrap(),
            [
                "^firmware-linux.*",
                "^linux-firmware$",
                "^linux-image-[a-z0-9]*$",
                "^linux-image-[a-z0-9]*-[a-z0-9]*$",
            ]
        );
        let etc_apt = settings_of(&[
            ("apt.conf.d/01autoremove", UBUNTU),
            ("apt.conf.d/02autoremove-postgresql", POSTGRESQL),
        ]);
        let kept = kept_patterns(etc_apt.path()).unwrap();
        for name in ["linux-firmware", "postgresql-client-16", "PostgreSQL-16"] {
            assert!(kept.is_match(name.as_bytes()), "{name}");
        }
        for name in ["linux-headers-7.0.0-44", "dkms-modules", "postgresql-17"] {
            assert!(!kept.is_match(name.as_bytes()), "{name}");
        }
    }

    #[test]
    fn each_way_to_write_the_list_is_read() {
        for (text, expected) in [
            (r#"APT::NeverAutoRemove:: "a";"#, vec!["a"]),
            (r#"apt::neverautoremove { "a"; "b"; };"#, vec!["a", "b"]),
            (r#"APT { NeverAutoRemove "a" } Other "b";"#, vec!["a"]),
            (
                r#"APT { NeverAutoRemove { "a"; Of { "b"; }; "c"; }; Other { "d"; }; };"#,
                vec!["a", "b", "c"],
            ),
            ("APT::NeverAutoRemove::\n\"a\"\n;\n\"b\";", vec!["a"]),
            ("#clear APT::NeverAutoRemove;\nOther \"a\";", vec![]),
            (r#"Other "NeverAutoRemove { a"; More "b";"#, vec![]),
        ] {
            assert_eq!(patterns_in(text).unwrap(), expected, "{text}");
        }
    }

    #[test]
    fn a_comment_starts_out_of_quotes_alone() {
        for (text, expected) in [
            (
                r##"Dir "/*"; Url "http://a"; Color "#fff"; APT::NeverAutoRemove { "a"; };"##,
                vec!["a"],
            ),
            (
                "APT::NeverAutoRemove { // \"a\";\n# \"b\";\n\"c\"; /* \"d\";\n\"e\"; */ \"f\"; };",
                vec!["c", "f"],
            ),
            ("/* APT::NeverAutoRemove { \"a\";\n}; */", vec![]),
            (
                r#"APT::NeverAutoRemove { "a"; /* b */ "c"; /**/ "d"; };"#,
                vec!["a", "c", "d"],
            ),
        ] {
            assert_eq!(patterns_in(text).unwrap(), expected, "{text}");
        }
    }

    #[test]
    fn what_could_hide_a_pattern_is_an_error() {
        for (text, expected) in [
            ("#include \"/etc/other\";", Unfollowed::Include),
            ("APT::NeverAutoRemove { \"a\";", Unfollowed::Unfinished),
            ("APT::NeverAutoRemove { \"a };", Unfollowed::Unfinished),
            ("APT::NeverAutoRemove", Unfollowed::Unfinished),
        ] {
            assert_eq!(patterns_in(text), Err(expected), "{text}");
        }
        assert_eq!(patterns_in("# #include \"a\";"), Ok(vec![]), "commented");

        let refused = settings_of(&[("apt.conf", "APT::NeverAutoRemove:: \"a(\";")]);
        assert!(matches!(
            kept_patterns(refused.path()),
            Err(PatternsError::Refused { path, .. }) if path.ends_with(MAIN_FILE)
        ));
        let unreadable = settings_of(&[]);
        let link = unreadable.path().join("apt.conf.d/50loop.conf");
        symlink(&link, &link).unwrap();
        assert!(matches!(
            kept_patterns(unreadable.path()),
            Err(PatternsError::Unreadable { path, .. }) if path == link
        ));
    }

    #[test]
    fn the_files_apt_reads_are_read_and_no_other() {
        let list = |name: &str| format!("APT::NeverAutoRemove:: \"^{name}$\";");
        let etc_apt = settings_of(&[
            ("apt.conf", &list("main")),
            ("apt.conf.d/50part", &list("part")),
            ("apt.conf.d/50part.conf", &list("extension")),
            ("apt.conf.d/50part.dpkg-old", &list("old")),
            ("apt.conf.d/50part~", &list("backup")),
            ("apt.conf.d/.50part.conf", &list("hidden")),
        ]);
        let parts = etc_apt.path().join(PARTS);
        fs::create_dir(parts.join("folder")).unwrap();
        symlink("nowhere", parts.join("link")).unwrap();
        let kept = kept_patterns(etc_apt.path()).unwrap();
        for name in ["main", "part", "extension"] {
            assert!(kept.is_match(name.as_bytes()), "{name}");
        }
        for name in ["old", "backup", "hidden"] {
            assert!(!kept.is_match(name.as_bytes()), "{name}");
        }
        let absent = kept_patterns(&etc_apt.path().join("none")).unwrap();
        assert!(absent.is_empty());
    }
}
