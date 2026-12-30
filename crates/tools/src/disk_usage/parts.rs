//! The parts of the disk analyzed that are mounted below the folder, as btrfs
//! subvolumes are (`/home`, `/var`): those an analysis enters, chosen for no
//! file to be counted twice. In doubt, a mount is left out.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use okapi_platform::{Device, Mount, mount_of};

/// Where snapper keeps its snapshots: each would count the whole system once
/// more, whether they are mounted there or one of them elsewhere.
const SNAPSHOTS: &str = ".snapshots";

/// What a mount entered shows: the folder `root` of the disk.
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

fn is_below(point: &Path, folder: &Path) -> bool {
    point.starts_with(folder) && point != folder
}

fn shows_snapshots(mount: &Mount) -> bool {
    let snapshots = Some(OsStr::new(SNAPSHOTS));
    mount.mount_point.file_name() == snapshots
        || mount.root.iter().any(|name| Some(name) == snapshots)
}

/// Whether `mount` covers the very place where `holder` would show the same
/// folder of the disk.
fn is_in_place(mount: &Mount, holder: &Mount) -> bool {
    match (
        mount.root.strip_prefix(&holder.root),
        mount.mount_point.strip_prefix(&holder.mount_point),
    ) {
        (Ok(root), Ok(point)) => root == point,
        _ => false,
    }
}

/// The mounts below `folder` that an analysis of it enters: of its disk, as
/// is every mount on the way down to them, and showing nothing of what its
/// own mount or another one entered shows, unless it covers that very place.
pub(super) fn parts_below(folder: &Path, mounts: &[Mount]) -> Parts {
    let Some(start) = mount_of(folder, mounts) else {
        return Parts::new();
    };
    let mut below: Vec<&Mount> = seen(mounts)
        .into_values()
        .filter(|mount| is_below(&mount.mount_point, folder))
        .collect();
    // The widest first: a folder of `/home` mounted at `/export` never keeps
    // `/home` out.
    below.sort_by_key(|mount| {
        let depth = |path: &Path| path.components().count();
        (depth(&mount.root), depth(&mount.mount_point))
    });
    let on_other_disk = |mount: &Mount| {
        below.iter().any(|holder| {
            !holder.shares_disk_with(start) && mount.mount_point.starts_with(&holder.mount_point)
        })
    };
    let mut shown = vec![start];
    let mut parts = Parts::new();
    for mount in &below {
        let left_out = if on_other_disk(mount) {
            Some("on or below another disk")
        } else if shows_snapshots(mount) {
            Some("snapshots")
        } else if shown.iter().any(|holder| {
            holder.root.starts_with(&mount.root)
                || (mount.root.starts_with(&holder.root) && !is_in_place(mount, holder))
        }) {
            Some("shown by another mount")
        } else {
            None
        };
        if let Some(reason) = left_out {
            tracing::debug!(
                path = %mount.mount_point.display(),
                root = %mount.root.display(),
                device = ?mount.device,
                filesystem = mount.filesystem,
                source = mount.source,
                reason,
                "mount left out"
            );
            continue;
        }
        shown.push(mount);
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
    let mut still = Parts::new();
    for (point, part) in parts.iter().filter(|(point, _)| is_below(point, folder)) {
        let now = seen.get(point.as_path());
        if now.is_some_and(|mount| mount.device == part.device && mount.root == part.root) {
            still.insert(point.clone(), part.clone());
        } else {
            tracing::debug!(path = %point.display(), before = ?part, ?now, "mount entered before left out");
        }
    }
    still
}

#[cfg(test)]
mod tests {
    use okapi_platform::MountClass;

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

    /// The mount points entered from `folder`, `mounts` those of the disk:
    /// the same whether they share their device or, on openSUSE, do not.
    fn entered(folder: &str, mounts: &[(&str, &str)]) -> Vec<String> {
        let sharing = mounts.iter().map(|(root, point)| mount(DISK, root, point));
        let apart = (10..)
            .zip(mounts)
            .map(|(minor, (root, point))| mount(minor, root, point));
        let entered = entered_among(folder, &sharing.collect::<Vec<_>>());
        assert_eq!(entered_among(folder, &apart.collect::<Vec<_>>()), entered);
        entered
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
    fn those_of_opensuse_are_entered_but_the_snapshots() {
        assert_eq!(
            entered(
                "/",
                &[
                    ("/@/.snapshots/1/snapshot", "/"),
                    ("/@/.snapshots", "/.snapshots"),
                    ("/@/boot/grub2/i386-pc", "/boot/grub2/i386-pc"),
                    ("/@/var", "/var"),
                    ("/@/home", "/home"),
                    ("/@/usr/local", "/usr/local"),
                ]
            ),
            ["/boot/grub2/i386-pc", "/home", "/usr/local", "/var"]
        );
    }

    #[test]
    fn those_of_opensuse_without_snapshots_are_entered() {
        assert_eq!(
            entered(
                "/",
                &[
                    ("/@", "/"),
                    ("/@/boot/grub2/i386-pc", "/boot/grub2/i386-pc"),
                    ("/@/home", "/home"),
                    ("/@/opt", "/opt"),
                    ("/@/root", "/root"),
                    ("/@/srv", "/srv"),
                    ("/@/usr/local", "/usr/local"),
                    ("/@/var", "/var"),
                ]
            ),
            [
                "/boot/grub2/i386-pc",
                "/home",
                "/opt",
                "/root",
                "/srv",
                "/usr/local",
                "/var"
            ]
        );
    }

    #[test]
    fn a_mount_at_its_own_place_is_entered_but_not_its_copy() {
        let mounts = [
            ("/@", "/"),
            ("/@/home", "/mnt/copy"),
            ("/@/home", "/home"),
            ("/@/home/ana/games", "/home/ana/games"),
        ];
        assert_eq!(entered("/", &mounts), ["/home", "/home/ana/games"]);
        assert_eq!(entered("/home/ana", &mounts), ["/home/ana/games"]);
    }

    #[test]
    fn a_snapshot_mounted_elsewhere_is_left_out() {
        assert_eq!(
            entered(
                "/",
                &[
                    ("/@/.snapshots/1/snapshot", "/"),
                    ("/@/.snapshots/5/snapshot", "/mnt/old"),
                ]
            ),
            Vec::<String>::new()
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
