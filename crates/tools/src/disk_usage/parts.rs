//! The parts of the disk analyzed that are mounted below the folder, as btrfs
//! subvolumes are (`/home`, `/var`): those an analysis enters, chosen for no
//! file to be counted twice. In doubt, a mount is left out.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use okapi_platform::{Device, Mount, MountClass, mount_of};

/// Where snapper keeps its snapshots: mounted from a subvolume of their own,
/// each would count the whole system once more.
const SNAPSHOTS: &str = ".snapshots";

/// What a mount entered shows: a folder (`root`) of a filesystem (`device`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Part {
    device: Device,
    root: PathBuf,
}

/// The mounts entered, by their mount point.
pub(super) type Parts = BTreeMap<PathBuf, Part>;

/// The mounts of `mounts` by their mount point: the last of several at one
/// hides the others.
fn seen(mounts: &[Mount]) -> BTreeMap<&Path, &Mount> {
    mounts
        .iter()
        .map(|mount| (mount.mount_point.as_path(), mount))
        .collect()
}

/// Whether `mount` is of the disk of `start`. openSUSE's kernel gives each
/// btrfs subvolume a device of its own there: only their source is the same.
fn is_on_the_disk_of(start: &Mount, mount: &Mount) -> bool {
    mount.device == start.device
        || start.class == MountClass::Block
            && mount.filesystem == start.filesystem
            && mount.source == start.source
}

fn is_below(point: &Path, folder: &Path) -> bool {
    point.starts_with(folder) && point != folder
}

/// The mounts below `folder` that an analysis of it enters: of its disk, as
/// is every mount on the way down to them, and showing nothing of what its
/// own mount or another one entered shows.
pub(super) fn parts_below(folder: &Path, mounts: &[Mount]) -> Parts {
    let Some(start) = mount_of(folder, mounts) else {
        return Parts::new();
    };
    let below: Vec<&Mount> = seen(mounts)
        .into_values()
        .filter(|mount| is_below(&mount.mount_point, folder))
        .collect();
    let on_other_disk = |mount: &Mount| {
        below.iter().any(|holder| {
            !is_on_the_disk_of(start, holder) && mount.mount_point.starts_with(&holder.mount_point)
        })
    };
    let mut candidates: Vec<&Mount> = below
        .iter()
        .copied()
        .filter(|mount| mount.mount_point.file_name() != Some(OsStr::new(SNAPSHOTS)))
        .filter(|mount| !on_other_disk(mount))
        .collect();
    // The widest first: a folder of `/home` mounted at `/export` never keeps
    // `/home` out.
    candidates.sort_by_key(|mount| {
        let depth = |path: &Path| path.components().count();
        (depth(&mount.root), depth(&mount.mount_point))
    });
    let mut shown = vec![&start.root];
    let mut parts = Parts::new();
    for mount in candidates {
        if shown
            .iter()
            .any(|root| root.starts_with(&mount.root) || mount.root.starts_with(root))
        {
            continue;
        }
        shown.push(&mount.root);
        parts.insert(
            mount.mount_point.clone(),
            Part {
                device: mount.device,
                root: mount.root.clone(),
            },
        );
    }
    parts
}

/// Those of `parts` below `folder` still mounted as they were. The rule is
/// not applied again: from another folder, it could take one left out, and
/// count it twice.
pub(super) fn still_below(parts: &Parts, folder: &Path, mounts: &[Mount]) -> Parts {
    let seen = seen(mounts);
    parts
        .iter()
        .filter(|(point, part)| {
            is_below(point, folder)
                && seen
                    .get(point.as_path())
                    .is_some_and(|mount| mount.device == part.device && mount.root == part.root)
        })
        .map(|(point, part)| (point.clone(), part.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISK: u32 = 1;

    fn mount(minor: u32, root: &str, point: &str) -> Mount {
        Mount {
            id: 1,
            device: Device { major: 0, minor },
            root: root.into(),
            mount_point: point.into(),
            filesystem: "btrfs".to_owned(),
            source: "/dev/sda".to_owned(),
            class: MountClass::Block,
        }
    }

    fn other_disk(root: &str, point: &str) -> Mount {
        Mount {
            source: "/dev/sdb".to_owned(),
            ..mount(2, root, point)
        }
    }

    /// The mount points entered from `folder`, `mounts` those of the disk.
    fn entered(folder: &str, mounts: &[(&str, &str)]) -> Vec<String> {
        let mounts: Vec<Mount> = mounts
            .iter()
            .map(|(root, point)| mount(DISK, root, point))
            .collect();
        entered_among(folder, &mounts)
    }

    fn entered_among(folder: &str, mounts: &[Mount]) -> Vec<String> {
        parts_below(Path::new(folder), mounts)
            .into_keys()
            .map(|point| point.display().to_string())
            .collect()
    }

    #[test]
    fn the_subvolumes_of_fedora_are_entered() {
        assert_eq!(
            entered("/", &[("/root", "/"), ("/home", "/home"), ("/var", "/var")]),
            ["/home", "/var"]
        );
    }

    #[test]
    fn those_of_opensuse_each_under_its_own_device_are_entered_but_the_snapshots() {
        assert_eq!(
            entered_among(
                "/",
                &[
                    mount(42, "/@/.snapshots/1/snapshot", "/"),
                    mount(40, "/@/.snapshots", "/.snapshots"),
                    mount(43, "/@/var", "/var"),
                    mount(51, "/@/home", "/home"),
                    mount(51, "/@/home/ana/photos", "/export"),
                    mount(44, "/@/usr/local", "/usr/local"),
                ]
            ),
            ["/home", "/usr/local", "/var"]
        );
    }

    #[test]
    fn a_source_tells_a_disk_only_with_its_filesystem_and_when_it_is_one() {
        let sourced = |minor, root, point, filesystem: &str, source: &str, class| Mount {
            filesystem: filesystem.to_owned(),
            source: source.to_owned(),
            class,
            ..mount(minor, root, point)
        };
        let disk = |minor, root, point, filesystem| {
            sourced(
                minor,
                root,
                point,
                filesystem,
                "/dev/sda",
                MountClass::Block,
            )
        };
        let memory =
            |minor, root, point| sourced(minor, root, point, "tmpfs", "tmpfs", MountClass::Virtual);
        assert_eq!(
            entered_among(
                "/",
                &[
                    disk(1, "/@", "/", "btrfs"),
                    disk(2, "/data", "/data", "ext4")
                ]
            ),
            Vec::<String>::new(),
            "another filesystem, read from a disk of the same name"
        );
        assert_eq!(
            entered_among(
                "/run",
                &[memory(1, "/a", "/run"), memory(2, "/b", "/run/b")]
            ),
            Vec::<String>::new(),
            "every tmpfs has the same source"
        );
    }

    #[test]
    fn snapshots_in_a_subvolume_apart_are_left_out_by_their_name() {
        assert_eq!(
            entered("/", &[("/@", "/"), ("/@snapshots", "/.snapshots")]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn what_another_mount_shows_is_entered_once() {
        assert_eq!(
            entered("/", &[("/@", "/"), ("/", "/mnt/top")]),
            Vec::<String>::new(),
            "the top of the disk holds all the rest"
        );
        assert_eq!(
            entered("/", &[("/@", "/"), ("/@/srv/www", "/var/www")]),
            Vec::<String>::new(),
            "a folder of the system mounted once more"
        );
        assert_eq!(
            entered(
                "/",
                &[
                    ("/@", "/"),
                    ("/@home", "/mnt/copy/home"),
                    ("/@home", "/home")
                ]
            ),
            ["/home"],
            "a subvolume mounted twice, at its shortest path"
        );
        assert_eq!(
            entered(
                "/",
                &[
                    ("/@", "/"),
                    ("/@home/ana/export", "/export"),
                    ("/@home", "/home")
                ]
            ),
            ["/home"],
            "a folder of `/home`, mounted before it by path"
        );
    }

    #[test]
    fn folders_are_told_apart_by_whole_names() {
        assert_eq!(entered("/", &[("/@", "/"), ("/@home", "/home")]), ["/home"]);
    }

    #[test]
    fn only_the_mounts_below_the_folder_are_entered() {
        let mounts = [
            ("/@", "/"),
            ("/@home", "/home"),
            ("/@games", "/home/ana/games"),
        ];
        assert_eq!(entered("/home/ana", &mounts), ["/home/ana/games"]);
        assert_eq!(entered("/home", &mounts), ["/home/ana/games"]);
        assert_eq!(entered("/homework", &mounts), Vec::<String>::new());
    }

    #[test]
    fn another_disk_is_never_entered_nor_what_is_mounted_below_it() {
        assert_eq!(
            entered_among(
                "/",
                &[
                    mount(DISK, "/@", "/"),
                    other_disk("/", "/media/usb"),
                    mount(DISK, "/@home", "/media/usb/home"),
                    mount(DISK, "/@home", "/srv/long/way/home"),
                ]
            ),
            ["/srv/long/way/home"],
            "never reached below the other disk, it keeps its true place"
        );
    }

    #[test]
    fn the_last_mount_at_a_path_is_the_one_seen() {
        let system = mount(DISK, "/@", "/");
        let home = mount(DISK, "/@home", "/home");
        let other = other_disk("/", "/home");
        let hidden = [system.clone(), home.clone(), other.clone()];
        assert_eq!(entered_among("/", &hidden), Vec::<String>::new());
        assert_eq!(entered_among("/", &[system, other, home]), ["/home"]);
    }
}
