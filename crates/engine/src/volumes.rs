//! The trashes of the mounted volumes: which mounts a scan looks at, and
//! where the trash of the user lies at the top of one.
//!
//! A volume has two places for it, both looked at: `.Trash/<uid>`, in a
//! folder all accounts share, which counts only when sticky, and
//! `.Trash-<uid>`. Another account may have put either there: each folder of
//! the way is judged by descriptors, never through a link. What it holds is
//! then offered and removed as the entries of any trash ([`crate::trash`]).

use std::cell::Cell;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Instant;

use okapi_platform::{
    EntryStatus, FileIdentity, Mount, MountClass, MountList, ROOT_USER, Unreached, VolumeTrash,
    filesystem_may_alias, mount_of, reach_with,
};
use okapi_rules::{CleanTarget, Effect, RuleSet, TargetDeletion};

use crate::options::{Exclusions, ScanOptions};
use crate::report::Origin;
use crate::walk::Readers;

/// A mounted volume whose trash is looked at, by the rule of the user's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Volume<'a> {
    /// The trash of the home folder: its label, its age and what it says
    /// hold for the trash of a volume.
    pub(crate) rule: &'a CleanTarget,
    pub(crate) mount_point: PathBuf,
}

/// Why the trash of a mount is not looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum MountRefusal {
    /// Of the kernel, in memory, a boot partition, or a snapshot: emptied at
    /// the next start, or nothing of the user's.
    NotADisk,
    /// Reached over the network: a server that stopped answering would hold
    /// the scan, and the dates are its own.
    Network,
    /// It may show a file under another identity than its own.
    MayAlias,
    /// Another mount hides it.
    Covered,
}

/// Whether the trash of `mount`, one of `mounts`, may be looked at. FAT and
/// exFAT, refused for a folder to clean since they keep no change date, are
/// not here: an entry of a trash is judged by the date its `.trashinfo` says.
fn retained(mount: &Mount, mounts: &[Mount]) -> Result<(), MountRefusal> {
    match mount.class {
        MountClass::Virtual | MountClass::Memory | MountClass::Boot => {
            return Err(MountRefusal::NotADisk);
        }
        MountClass::Network => return Err(MountRefusal::Network),
        MountClass::Block | MountClass::Pool { .. } | MountClass::Loop => {}
    }
    if filesystem_may_alias(&mount.filesystem) {
        return Err(MountRefusal::MayAlias);
    }
    if mount_of(&mount.mount_point, mounts).is_none_or(|seen| seen.id != mount.id) {
        return Err(MountRefusal::Covered);
    }
    Ok(())
}

/// The rule of the trash of the home folder, if `rules` have one.
fn trash_rule(rules: &RuleSet) -> Option<&CleanTarget> {
    rules
        .system()
        .clean_targets()
        .iter()
        .find(|target| match target.effect() {
            Effect::Delete(deletion) => TargetDeletion::is_trash(deletion),
            Effect::Maintenance { .. } => false,
        })
}

/// The volumes whose trash a scan with `options` looks at for `user`, in the
/// table of mounts `read_mounts` reads. None unless the trash is chosen, so
/// that no disk is woken for the browsers alone, nor for root nor a user
/// unknown, who empty none.
pub(crate) fn volumes<'a>(
    rules: &'a RuleSet,
    options: &ScanOptions,
    user: Option<u32>,
    read_mounts: impl FnOnce() -> io::Result<MountList>,
) -> Vec<Volume<'a>> {
    let Some(rule) = trash_rule(rules) else {
        return Vec::new();
    };
    if !options.chooses(&[Origin::of_target(rule)]) {
        return Vec::new();
    }
    mount_points(user, read_mounts)
        .into_iter()
        .map(|mount_point| Volume { rule, mount_point })
        .collect()
}

/// Where the volumes whose trash may be looked at for `user` are mounted, in
/// the table of mounts `read_mounts` reads: none for root nor for a user
/// unknown, nor when the table is not read whole.
fn mount_points(
    user: Option<u32>,
    read_mounts: impl FnOnce() -> io::Result<MountList>,
) -> Vec<PathBuf> {
    if user.is_none_or(|user| user == ROOT_USER) {
        tracing::info!(
            ?user,
            "no trash of a volume looked at for root nor for a user unknown"
        );
        return Vec::new();
    }
    let started = Instant::now();
    let list = match read_mounts() {
        Ok(list) => list,
        Err(error) => {
            tracing::warn!(%error, code = error.raw_os_error(), "mounts unreadable: no trash of a volume looked at");
            return Vec::new();
        }
    };
    if list.malformed > 0 {
        // The mount not understood may be the one that hides another.
        tracing::warn!(
            lines = list.malformed,
            "mounts partly unreadable: no trash of a volume looked at"
        );
        return Vec::new();
    }
    let mut refused: BTreeMap<MountRefusal, usize> = BTreeMap::new();
    let volumes: Vec<PathBuf> = list
        .mounts
        .iter()
        .filter(|mount| match retained(mount, &list.mounts) {
            Ok(()) => {
                tracing::debug!(mount_point = ?mount.mount_point, filesystem = mount.filesystem, "trash of a mount looked at");
                true
            }
            Err(refusal) => {
                tracing::debug!(mount_point = ?mount.mount_point, filesystem = mount.filesystem, ?refusal, "trash of a mount not looked at");
                *refused.entry(refusal).or_default() += 1;
                false
            }
        })
        .map(|mount| mount.mount_point.clone())
        .collect();
    tracing::info!(
        mounts = list.mounts.len(),
        retained = volumes.len(),
        ?refused,
        elapsed = ?started.elapsed(),
        "volumes whose trash is looked at"
    );
    volumes
}

/// The `files` folder of a trash of the user's, at the top of a mounted
/// volume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeTrashFolder {
    /// Where the volume is mounted: what a relative `Path` of its
    /// `.trashinfo` starts from.
    pub mount_point: PathBuf,
    pub files: PathBuf,
    /// The same for two mounts of one volume.
    pub identity: FileIdentity,
}

/// The trashes `user` has on the mounted volumes: those a scan looks at,
/// whatever the rules, the options and the exclusions, which only say what
/// may be removed.
#[must_use]
pub fn volume_trashes(user: Option<u32>) -> Vec<VolumeTrashFolder> {
    volume_trashes_in(user, okapi_platform::mounts, Readers::SYSTEM)
}

/// [`volume_trashes`], in the table of mounts `read_mounts` reads, by
/// `readers`.
pub(crate) fn volume_trashes_in(
    user: Option<u32>,
    read_mounts: impl FnOnce() -> io::Result<MountList>,
    readers: Readers,
) -> Vec<VolumeTrashFolder> {
    let Some(account) = user else {
        return Vec::new();
    };
    mount_points(user, read_mounts)
        .into_iter()
        .flat_map(|mount_point| {
            locate(&mount_point, account, &Exclusions::none(), readers)
                .into_iter()
                .map(move |(files, identity)| VolumeTrashFolder {
                    mount_point: mount_point.clone(),
                    files,
                    identity,
                })
        })
        .collect()
}

/// Why a trash at the top of a volume is left alone.
#[derive(Debug, thiserror::Error)]
enum VolumeTrashRefusal {
    #[error("the folder the accounts share is not sticky")]
    NotSticky,
    /// Another account may have put it there.
    #[error("a folder of it belongs to user {owner}")]
    NotOwned { owner: u32 },
    #[error("a link, a mount or no folder is on its way")]
    NotAFolder,
    #[error("its entries cannot be removed: {0}")]
    NotWritable(io::Error),
    #[error("it cannot be read: {0}")]
    Unreadable(io::Error),
}

/// The `files` folders of the trashes `user` has at the top of the volume
/// mounted at `mount_point`, each with its identity, from which its walk must
/// start: none when nothing is mounted there any more, nor of a trash left
/// alone, which only the journal says.
pub(crate) fn locate(
    mount_point: &Path,
    user: u32,
    exclusions: &Exclusions,
    readers: Readers,
) -> Vec<(PathBuf, FileIdentity)> {
    let trashes: Vec<(VolumeTrash, Vec<OsString>, PathBuf)> = VolumeTrash::ALL
        .into_iter()
        .map(|trash| {
            let folders = trash.folders(user);
            let files = mount_point.join(folders.iter().collect::<PathBuf>());
            (trash, folders, files)
        })
        // Before the volume is read: one the user excludes stays asleep.
        .filter(|(_, _, files)| {
            let excluded = exclusions.excludes(files);
            if excluded {
                tracing::info!(files = ?files, reason = "the user excludes it", "trash of a volume left alone");
            }
            !excluded
        })
        .collect();
    if trashes.is_empty() {
        return Vec::new();
    }
    let top = match top_of(mount_point, readers) {
        Ok(Some(top)) => top,
        Ok(None) => {
            tracing::info!(mount_point = ?mount_point, "not told to be the top of a mount: its trash not looked at");
            return Vec::new();
        }
        Err(error) => {
            tracing::info!(mount_point = ?mount_point, %error, code = error.raw_os_error(), "top of a volume unreadable: its trash not looked at");
            return Vec::new();
        }
    };
    trashes
        .into_iter()
        .filter_map(|(trash, folders, files)| {
            match reach_files(mount_point, top, trash, &folders, user, readers) {
                Ok(found) => found.map(|identity| (files, identity)),
                Err(refusal) => {
                    let code = match &refusal {
                        VolumeTrashRefusal::NotWritable(error) | VolumeTrashRefusal::Unreadable(error) => {
                            error.raw_os_error()
                        }
                        _ => None,
                    };
                    tracing::info!(files = ?files, reason = %refusal, code, "trash of a volume left alone");
                    None
                }
            }
        })
        .collect()
}

/// The identity of the folder at `mount_point`, `None` unless it is the root
/// of a mount: one unmounted since the table was read, or hidden below a
/// mount higher up, is the folder of another volume. Refused too when the
/// system cannot tell.
fn top_of(mount_point: &Path, readers: Readers) -> io::Result<Option<FileIdentity>> {
    if (readers.mount_root)(mount_point)? != Some(true) {
        return Ok(None);
    }
    Ok((readers.identity)(&fs::symlink_metadata(mount_point)?))
}

/// The identity of the `files` folder of `trash`, `folders` below the volume
/// mounted at `mount_point` whose top is `top`; `None` when there is none.
fn reach_files(
    mount_point: &Path,
    top: FileIdentity,
    trash: VolumeTrash,
    folders: &[OsString],
    user: u32,
    readers: Readers,
) -> Result<Option<FileIdentity>, VolumeTrashRefusal> {
    let names: Vec<&OsStr> = folders.iter().map(OsString::as_os_str).collect();
    let refused = Cell::new(None);
    let accepts = |index: usize, status: &EntryStatus| {
        let refusal = refusal_of(trash, index, status, user, readers);
        let accepted = refusal.is_none();
        refused.set(refusal);
        accepted
    };
    let reached = match reach_with(mount_point, top, &names, accepts) {
        Ok(Some(reached)) => reached,
        Ok(None) => return Ok(None),
        Err(Unreached::Changed) => {
            return Err(refused.take().unwrap_or(VolumeTrashRefusal::NotAFolder));
        }
        Err(Unreached::Io(error)) => return Err(VolumeTrashRefusal::Unreadable(error)),
    };
    reached
        .directory
        .ensure_modifiable()
        .map_err(VolumeTrashRefusal::NotWritable)?;
    let status = reached
        .directory
        .status()
        .map_err(VolumeTrashRefusal::Unreadable)?;
    Ok(Some(status.identity))
}

/// What refuses the folder `status`, the `index`th on the way to `trash`:
/// the one all accounts share must be sticky, whoever owns it, and those
/// below it, or of the user's own trash, must be `user`'s.
fn refusal_of(
    trash: VolumeTrash,
    index: usize,
    status: &EntryStatus,
    user: u32,
    readers: Readers,
) -> Option<VolumeTrashRefusal> {
    if trash == VolumeTrash::Shared && index == 0 {
        return (!status.sticky).then_some(VolumeTrashRefusal::NotSticky);
    }
    let owner = (readers.entry_owner)(status);
    (owner != user).then_some(VolumeTrashRefusal::NotOwned { owner })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::time::{Duration, SystemTime};

    use okapi_platform::Device;
    use okapi_rules::Os;

    use super::*;
    use crate::report::Category;
    use crate::roots::RuleEntry;
    use crate::scan::entries_of;

    const USER: u32 = 1000;

    fn mount(id: u32, mount_point: &str, filesystem: &str, class: MountClass) -> Mount {
        Mount {
            id,
            device: Device {
                major: 8,
                minor: id,
            },
            root: PathBuf::from("/"),
            mount_point: PathBuf::from(mount_point),
            filesystem: filesystem.to_owned(),
            source: format!("/dev/sd{id}"),
            class,
        }
    }

    #[test]
    fn a_disk_whose_files_are_its_own_is_retained_and_no_other_mount() {
        let pool = MountClass::Pool {
            pool: "tank".to_owned(),
        };
        for (filesystem, class, expected) in [
            ("ext4", MountClass::Block, Ok(())),
            ("ntfs3", MountClass::Block, Ok(())),
            ("ext4", MountClass::Loop, Ok(())),
            ("zfs", pool, Ok(())),
            // A filesystem not known to be unsafe is retained.
            ("bcachefs", MountClass::Block, Ok(())),
            // No change date there, but an entry's age is its `.trashinfo`'s.
            ("vfat", MountClass::Block, Ok(())),
            ("exfat", MountClass::Block, Ok(())),
            ("fuseblk", MountClass::Block, Err(MountRefusal::MayAlias)),
            ("overlay", MountClass::Block, Err(MountRefusal::MayAlias)),
            ("9p", MountClass::Block, Err(MountRefusal::MayAlias)),
            ("nfs4", MountClass::Network, Err(MountRefusal::Network)),
            ("tmpfs", MountClass::Virtual, Err(MountRefusal::NotADisk)),
            ("ext4", MountClass::Memory, Err(MountRefusal::NotADisk)),
            ("ext4", MountClass::Boot, Err(MountRefusal::NotADisk)),
        ] {
            let mounts = [mount(1, "/media/key", filesystem, class.clone())];
            assert_eq!(
                retained(&mounts[0], &mounts),
                expected,
                "{filesystem}, {class:?}"
            );
        }
    }

    #[test]
    fn a_mount_hidden_by_another_is_not_looked_at() {
        let mounts = [
            mount(1, "/media/key", "ext4", MountClass::Block),
            mount(2, "/media/key", "ext4", MountClass::Block),
            mount(3, "/media/key/below", "ext4", MountClass::Block),
        ];
        assert_eq!(retained(&mounts[0], &mounts), Err(MountRefusal::Covered));
        assert_eq!(retained(&mounts[1], &mounts), Ok(()));
        assert_eq!(retained(&mounts[2], &mounts), Ok(()));
    }

    fn options(categories: &[Category]) -> ScanOptions {
        ScanOptions::new(SystemTime::now(), Duration::ZERO, Exclusions::none())
            .with_categories(categories.iter().copied().collect::<BTreeSet<_>>())
    }

    #[test]
    fn the_mounts_are_read_only_for_a_user_who_chose_the_trash() {
        let rules = RuleSet::embedded(Os::Linux).unwrap();
        for (categories, user) in [
            (&[Category::Browsers][..], Some(USER)),
            (&[Category::Custom], Some(USER)),
            (&[Category::System], Some(ROOT_USER)),
            (&[Category::System], None),
        ] {
            let found = volumes(&rules, &options(categories), user, || {
                panic!("read for {categories:?}, {user:?}")
            });
            assert_eq!(found, []);
        }
        let list = |malformed| MountList {
            mounts: vec![
                mount(1, "/", "ext4", MountClass::Block),
                mount(2, "/media/share", "nfs4", MountClass::Network),
                mount(3, "/media/disk", "ext4", MountClass::Block),
            ],
            malformed,
        };
        let read = |read: io::Result<MountList>| -> Vec<PathBuf> {
            volumes(&rules, &options(&[Category::System]), Some(USER), || read)
                .into_iter()
                .map(|volume| volume.mount_point)
                .collect()
        };
        assert_eq!(
            read(Ok(list(0))),
            [Path::new("/"), Path::new("/media/disk")]
        );
        // The line not understood may be the mount that hides another.
        assert_eq!(read(Ok(list(1))), [] as [PathBuf; 0]);
        assert_eq!(
            read(Err(io::ErrorKind::PermissionDenied.into())),
            [] as [PathBuf; 0]
        );
    }

    #[test]
    fn the_trash_of_a_volume_comes_right_after_the_home_folder_s() {
        let rules = RuleSet::embedded(Os::Linux).unwrap();
        let list = MountList {
            mounts: vec![
                mount(1, "/", "ext4", MountClass::Block),
                mount(2, "/media/disk", "ext4", MountClass::Block),
            ],
            malformed: 0,
        };
        let options = options(&[Category::System]);
        let found = volumes(&rules, &options, Some(USER), || Ok(list));
        let entries = entries_of(&rules, &found);
        let home = entries
            .iter()
            .position(|entry| {
                matches!(entry, RuleEntry::Target(target) if *target == trash_rule(&rules).unwrap())
            })
            .unwrap();
        let of_volumes: Vec<_> = entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| match entry {
                RuleEntry::VolumeTrash(volume) => Some((index, volume.mount_point.as_path())),
                _ => None,
            })
            .collect();
        assert_eq!(
            of_volumes,
            [
                (home + 1, Path::new("/")),
                (home + 2, Path::new("/media/disk"))
            ]
        );
    }
}
