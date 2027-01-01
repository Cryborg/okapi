//! When apt last downloaded its package lists, from the stamps left in
//! `/var/lib/apt/periodic`: `update-success-stamp`, touched after each
//! successful `apt update` by update-notifier-common's hook
//! (`15update-stamp`, Ubuntu), says it; without it (Debian), `update-stamp`,
//! touched by `apt.systemd.daily` when its update exits with 0, which a
//! network error does not always prevent. Neither (Linux Mint): the `Release`
//! files of the lists themselves say it, rather too early than too late. No
//! such file either: the lists' age is unknown. Files' dates, no command.

use std::fs;
use std::io;
use std::path::Path;
use std::time::SystemTime;

use super::apt_lists::RELEASES;

/// Where apt leaves its stamps.
pub const PERIODIC: &str = "/var/lib/apt/periodic";
/// The stamps, the surest first.
const STAMPS: [&str; 2] = ["update-success-stamp", "update-stamp"];

/// When the lists were last downloaded, by the surest stamp in `periodic`, or
/// without one by the files of `lists`.
///
/// # Errors
/// A stamp or a list that could not be read.
pub fn lists_downloaded_at(periodic: &Path, lists: &Path) -> io::Result<Option<SystemTime>> {
    for stamp in STAMPS {
        match fs::symlink_metadata(periodic.join(stamp)) {
            Ok(metadata) => return metadata.modified().map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    releases_confirmed_at(lists)
}

/// When every archive of `lists` had answered, rather too early than too late.
///
/// apt sets the mode of an archive's `Release` file again each time the
/// archive answers, with a new file or with "not modified", and never when it
/// fails: the last change of the inode dates that answer, and the archive
/// that answered longest ago dates the lists. Copied files (a system restored
/// or installed from an image) have a new inode, so the lists are never dated
/// after the newest of them was published, which is the modification time apt
/// gives these files.
fn releases_confirmed_at(lists: &Path) -> io::Result<Option<SystemTime>> {
    let entries = match fs::read_dir(lists) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut confirmed = None;
    let mut published = None;
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        if !RELEASES
            .iter()
            .any(|end| name.as_encoded_bytes().ends_with(end.as_bytes()))
        {
            continue;
        }
        let metadata = entry.metadata()?;
        let changed = okapi_platform::last_change(&metadata)
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))?;
        let modified = metadata.modified()?;
        tracing::debug!(release = ?name, ?changed, ?modified, "release file dated");
        confirmed = Some(confirmed.map_or(changed, |oldest: SystemTime| oldest.min(changed)));
        published = published.max(Some(modified));
    }
    Ok(confirmed.min(published))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn at(seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
    }

    fn file(directory: &Path, name: &str, modified: SystemTime) {
        fs::File::create(directory.join(name))
            .unwrap()
            .set_modified(modified)
            .unwrap();
    }

    #[test]
    fn the_lists_are_dated_by_the_surest_stamp_or_not_at_all() {
        let directory = tempfile::tempdir().unwrap();
        let lists = tempfile::tempdir().unwrap();
        let dated = || lists_downloaded_at(directory.path(), lists.path()).unwrap();
        assert_eq!(dated(), None);
        let stamp = |name, seconds| file(directory.path(), name, at(seconds));
        // Linux Mint: the lists alone, which no stamp is compared with.
        file(lists.path(), "mirror_dists_r_InRelease", at(1_763_200_009));
        assert_eq!(dated(), Some(at(1_763_200_009)));
        // Debian: apt's daily run alone.
        stamp("update-stamp", 1_763_100_007);
        assert_eq!(dated(), Some(at(1_763_100_007)));
        // Ubuntu: the success stamp says it, even older than the daily run
        // that may have failed since.
        stamp("update-success-stamp", 1_763_000_003);
        assert_eq!(dated(), Some(at(1_763_000_003)));
    }

    #[test]
    fn copied_lists_are_as_old_as_the_newest_was_published() {
        let lists = tempfile::tempdir().unwrap();
        // Their inodes are of now.
        file(lists.path(), "mirror_dists_r_InRelease", at(1_745_000_003));
        file(
            lists.path(),
            "mirror_dists_r-updates_Release",
            at(1_763_000_003),
        );
        file(
            lists.path(),
            "mirror_dists_r_main_Packages",
            at(1_764_000_001),
        );
        assert_eq!(
            releases_confirmed_at(lists.path()).unwrap(),
            Some(at(1_763_000_003))
        );
    }

    #[test]
    fn the_archive_that_answered_longest_ago_dates_the_lists() {
        let lists = tempfile::tempdir().unwrap();
        file(lists.path(), "silent_InRelease", at(1_745_000_003));
        let silent = fs::symlink_metadata(lists.path().join("silent_InRelease")).unwrap();
        // An inode cannot be dated by hand: what was published after it
        // stands for the archive that answered since.
        let later = SystemTime::now() + Duration::from_hours(1);
        file(lists.path(), "answering_InRelease", later);
        assert_eq!(
            releases_confirmed_at(lists.path()).unwrap(),
            okapi_platform::last_change(&silent)
        );
    }

    #[test]
    fn a_system_without_apt_has_no_date() {
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("lists");
        assert_eq!(releases_confirmed_at(&missing).unwrap(), None);
    }
}
