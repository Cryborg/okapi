//! Which folder the downloads screen reads: the one the session names its
//! downloads folder (`okapi_platform::personal_folders`), and none when it
//! names none: nothing is guessed.

use std::io;
use std::path::{Path, PathBuf};

use okapi_platform::PersonalKind;

use crate::user_files::ReadFolders;

/// The downloads folder found, and the home folder it is shown from, both
/// where they really are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Found {
    pub folder: PathBuf,
    pub home: PathBuf,
}

/// Why there is no downloads folder to read.
#[derive(Debug)]
pub(super) enum Unfound {
    /// The session has no home folder.
    Homeless,
    /// The session names no downloads folder.
    Undeclared,
    Absent(PathBuf),
    /// It is the home folder or holds it.
    HoldsHome(PathBuf),
    /// `path` could not be read: the home folder, when it is the names of its
    /// folders that could not.
    Unreadable {
        path: PathBuf,
        error: io::Error,
    },
}

impl Unfound {
    /// A stable key, for traces.
    pub(super) const fn key(&self) -> &'static str {
        match self {
            Self::Homeless => "homeless",
            Self::Undeclared => "undeclared",
            Self::Absent(_) => "absent",
            Self::HoldsHome(_) => "holdsHome",
            Self::Unreadable { .. } => "unreadable",
        }
    }
}

/// The downloads folder that `folders` names for the home folder `home`: on
/// a thread, never the interface's (a mount that stopped answering would
/// hold it).
pub(super) fn find_folder(home: Option<&Path>, folders: &ReadFolders) -> Result<Found, Unfound> {
    let unreadable = |path: &Path| {
        let path = path.to_path_buf();
        move |error| Unfound::Unreadable { path, error }
    };
    let home = home.ok_or(Unfound::Homeless)?;
    let home = home.canonicalize().map_err(unreadable(home))?;
    let named = folders(&home)
        .map_err(unreadable(&home))?
        .into_iter()
        .find(|folder| folder.kind == PersonalKind::Download)
        .ok_or(Unfound::Undeclared)?
        .path;
    let folder = match named.canonicalize() {
        Ok(folder) => folder,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Err(Unfound::Absent(named));
        }
        Err(error) => return Err(unreadable(&named)(error)),
    };
    if home.starts_with(&folder) {
        return Err(Unfound::HoldsHome(folder));
    }
    if !std::fs::symlink_metadata(&folder)
        .map_err(unreadable(&folder))?
        .is_dir()
    {
        return Err(Unfound::Absent(folder));
    }
    Ok(Found { folder, home })
}

#[cfg(test)]
#[cfg(target_os = "linux")]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::sync::Arc;

    use okapi_platform::PersonalFolder;

    use super::*;

    /// The folders a session names, each of a kind.
    fn naming(named: Vec<(PersonalKind, PathBuf)>) -> ReadFolders {
        Arc::new(move |_| {
            Ok(named
                .iter()
                .map(|(kind, path)| PersonalFolder {
                    kind: *kind,
                    path: path.clone(),
                })
                .collect())
        })
    }

    #[test]
    fn only_the_folder_named_for_downloads_is_read_where_it_really_is() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().canonicalize().unwrap();
        fs::create_dir(root.join("Reçus")).unwrap();
        // Never guessed, though it exists.
        fs::create_dir(root.join("Downloads")).unwrap();
        symlink(root.join("Reçus"), root.join("lien")).unwrap();
        let documents = (PersonalKind::Documents, root.join("Downloads"));
        let found = find_folder(
            Some(&root),
            &naming(vec![
                documents.clone(),
                (PersonalKind::Download, root.join("lien")),
            ]),
        )
        .unwrap();
        assert_eq!(found.folder, root.join("Reçus"));
        assert_eq!(found.home, root);
        assert!(matches!(
            find_folder(Some(&root), &naming(vec![documents])),
            Err(Unfound::Undeclared)
        ));
        assert!(matches!(
            find_folder(None, &naming(Vec::new())),
            Err(Unfound::Homeless)
        ));
    }

    #[test]
    fn the_home_folder_and_what_holds_it_are_never_the_downloads_folder() {
        let above = tempfile::tempdir().unwrap();
        let root = above.path().canonicalize().unwrap();
        let home = root.join("ana");
        fs::create_dir(&home).unwrap();
        symlink(&root, home.join("tout")).unwrap();
        for named in [home.clone(), root.clone(), home.join("tout"), "/".into()] {
            let found = find_folder(
                Some(&home),
                &naming(vec![(PersonalKind::Download, named.clone())]),
            );
            assert!(
                matches!(found, Err(Unfound::HoldsHome(_))),
                "{named:?}: {found:?}"
            );
        }
    }

    #[test]
    fn an_absent_folder_is_told_from_one_that_cannot_be_known() {
        let home = tempfile::tempdir().unwrap();
        fs::write(home.path().join("fichier"), "").unwrap();
        for named in ["absent", "fichier", "fichier/dedans"] {
            let found = find_folder(
                Some(home.path()),
                &naming(vec![(PersonalKind::Download, home.path().join(named))]),
            );
            assert!(
                matches!(found, Err(Unfound::Absent(_))),
                "{named}: {found:?}"
            );
        }
        let root = home.path().canonicalize().unwrap();
        let refused: ReadFolders =
            Arc::new(|_| Err(io::Error::from(io::ErrorKind::PermissionDenied)));
        assert!(matches!(
            find_folder(Some(&root), &refused),
            Err(Unfound::Unreadable { path, .. }) if path == root
        ));
        // A link to itself leads nowhere, and says which.
        let ring = root.join("boucle");
        symlink(&ring, &ring).unwrap();
        assert!(matches!(
            find_folder(
                Some(&root),
                &naming(vec![(PersonalKind::Download, ring.clone())])
            ),
            Err(Unfound::Unreadable { path, .. }) if path == ring
        ));
    }
}
