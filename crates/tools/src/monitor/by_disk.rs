use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;

use okapi_platform::{Mount, MountClass};

use super::volumes::{VolumeKind, VolumeName, candidates, label_of};

/// The volumes mounted on each physical disk, by the kernel's name of the
/// disk (`nvme0n1`), named as the dashboard names them. A volume whose disk is
/// not known is left out.
pub(crate) fn volumes_by_disk() -> BTreeMap<String, Vec<VolumeName>> {
    let mounts = match okapi_platform::mounts() {
        Ok(list) => list.mounts,
        Err(error) => {
            tracing::warn!(%error, "mounts unreadable: no volume told of any disk");
            return BTreeMap::new();
        }
    };
    let labels = okapi_platform::device_labels().unwrap_or_else(|error| {
        tracing::warn!(%error, "labels of the volumes unreadable");
        Vec::new()
    });
    grouped(
        &mounts,
        |mount| label_of(|path| std::fs::canonicalize(path), &labels, mount),
        okapi_platform::disks_under,
    )
}

fn grouped(
    mounts: &[Mount],
    label_of: impl Fn(&Mount) -> Option<String>,
    disks_under: impl Fn(&Path) -> io::Result<BTreeSet<String>>,
) -> BTreeMap<String, Vec<VolumeName>> {
    let mut by_disk = BTreeMap::<String, Vec<VolumeName>>::new();
    for volume in candidates(mounts, label_of, |_| VolumeKind::Local).candidates {
        // The last one there covers the others.
        let Some(mount) = mounts
            .iter()
            .rfind(|mount| mount.mount_point == volume.mount_point)
            .filter(|mount| mount.class == MountClass::Block)
        else {
            continue;
        };
        match disks_under(Path::new(&mount.source)) {
            Ok(disks) => {
                for disk in disks {
                    by_disk.entry(disk).or_default().push(volume.name.clone());
                }
            }
            Err(error) => {
                tracing::warn!(%error, source = mount.source, "disk of a volume not known");
            }
        }
    }
    for volumes in by_disk.values_mut() {
        volumes.sort();
    }
    by_disk
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use okapi_platform::Device;

    use super::*;

    fn mount(point: &str, minor: u32, source: &str, class: MountClass) -> Mount {
        Mount {
            id: minor,
            device: Device { major: 8, minor },
            root: PathBuf::from("/"),
            mount_point: PathBuf::from(point),
            filesystem: "ext4".to_owned(),
            source: source.to_owned(),
            class,
        }
    }

    #[test]
    fn each_disk_has_the_volumes_on_it_the_system_first() {
        let mounts = [
            mount("/srv/photos", 1, "/dev/sda1", MountClass::Block),
            mount("/home", 2, "/dev/sda2", MountClass::Block),
            mount("/", 3, "/dev/mapper/root", MountClass::Block),
            mount("/boot/efi", 4, "/dev/sda3", MountClass::Boot),
            mount("/mnt/nas", 5, "nas:/photos", MountClass::Network),
            mount("/mnt/lost", 6, "/dev/sdz1", MountClass::Block),
        ];
        let by_disk = grouped(
            &mounts,
            |mount| (mount.source == "/dev/sda1").then(|| "Photos".to_owned()),
            |source| match source.to_str() {
                Some("/dev/sda1" | "/dev/sda2") => Ok(BTreeSet::from(["sda".to_owned()])),
                // A volume spread over two disks.
                Some("/dev/mapper/root") => {
                    Ok(BTreeSet::from(["sda".to_owned(), "sdb".to_owned()]))
                }
                _ => Err(io::ErrorKind::NotFound.into()),
            },
        );
        assert_eq!(
            by_disk,
            BTreeMap::from([
                (
                    "sda".to_owned(),
                    vec![
                        VolumeName::System,
                        VolumeName::Home,
                        VolumeName::Label("Photos".to_owned()),
                    ]
                ),
                ("sdb".to_owned(), vec![VolumeName::System]),
            ])
        );
    }
}
