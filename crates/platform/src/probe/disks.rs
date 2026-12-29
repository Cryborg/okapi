use std::io;

/// What a disk has transferred since it appeared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskCounters {
    /// The kernel's name of the disk (`nvme0n1`).
    pub name: String,
    pub read_bytes: u64,
    pub written_bytes: u64,
}

/// The physical disks, and those that could not be read.
#[derive(Debug, Default)]
pub struct DiskList {
    pub disks: Vec<DiskCounters>,
    pub unreadable: Vec<UnreadableDisk>,
}

/// A disk whose counters could not be read, and why.
#[derive(Debug)]
pub struct UnreadableDisk {
    pub name: String,
    pub error: io::Error,
}

/// The counters of the physical disks: a loop device, compressed memory, a
/// device-mapper volume or a RAID would count the same bytes twice.
///
/// # Errors
///
/// The system's error when the disks cannot be listed or none can be read;
/// [`io::ErrorKind::NotFound`] when there is no physical disk;
/// [`io::ErrorKind::Unsupported`] outside Linux.
#[cfg(target_os = "linux")]
pub fn disk_counters() -> io::Result<DiskList> {
    linux::disk_counters()
}

/// The counters of the physical disks: unknown here.
///
/// # Errors
///
/// [`io::ErrorKind::Unsupported`].
#[cfg(not(target_os = "linux"))]
pub fn disk_counters() -> io::Result<DiskList> {
    super::unsupported()
}

/// The kernel counts sectors of this size, whatever the disk's own.
const SECTOR_BYTES: u64 = 512;
/// The place of the sectors read, then written, in a disk's `stat`.
const SECTORS_READ: usize = 2;
const SECTORS_WRITTEN: usize = 6;

/// The bytes read and written a disk's `stat` says (11 fields, or more on
/// newer kernels).
pub(crate) fn transferred(stat: &str) -> Option<(u64, u64)> {
    let bytes = |field: usize| -> Option<u64> {
        let sectors: u64 = stat.split_whitespace().nth(field)?.parse().ok()?;
        Some(sectors.saturating_mul(SECTOR_BYTES))
    };
    Some((bytes(SECTORS_READ)?, bytes(SECTORS_WRITTEN)?))
}

#[cfg(target_os = "linux")]
mod linux {
    use std::fs;
    use std::path::Path;

    use super::super::block::FLAG_SET;
    use super::super::capped::read_capped;
    use super::{DiskCounters, DiskList, UnreadableDisk, io, transferred};

    const SYS_BLOCK: &str = "/sys/block";
    const STAT_LIMIT: usize = 1024;
    const FLAG_LIMIT: usize = 16;

    pub(super) fn disk_counters() -> io::Result<DiskList> {
        disk_counters_in(Path::new(SYS_BLOCK))
    }

    /// The counters of the physical disks listed in `root`.
    fn disk_counters_in(root: &Path) -> io::Result<DiskList> {
        let mut list = DiskList::default();
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            match counters(&entry.path(), &name) {
                Ok(Some(disk)) => list.disks.push(disk),
                Ok(None) => {}
                Err(error) => list.unreadable.push(UnreadableDisk { name, error }),
            }
        }
        if list.disks.is_empty() {
            return Err(list.unreadable.pop().map_or_else(
                || io::Error::new(io::ErrorKind::NotFound, "no physical disk"),
                |disk| disk.error,
            ));
        }
        Ok(list)
    }

    /// The counters of the disk at `directory`; `None` when it is not a
    /// physical one, or was unplugged meanwhile.
    fn counters(directory: &Path, name: &str) -> io::Result<Option<DiskCounters>> {
        if !directory.join("device").exists() || hidden(directory)? {
            return Ok(None);
        }
        let stat = match read_capped(&directory.join("stat"), STAT_LIMIT) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            stat => stat?,
        };
        let (read_bytes, written_bytes) = transferred(&stat)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "stat of a disk"))?;
        Ok(Some(DiskCounters {
            name: name.to_owned(),
            read_bytes,
            written_bytes,
        }))
    }

    /// Whether the kernel hides this disk: a path to a solid-state disk
    /// (`nvme0c0n1`), whose bytes the disk itself (`nvme0n1`) counts too.
    fn hidden(directory: &Path) -> io::Result<bool> {
        match read_capped(&directory.join("hidden"), FLAG_LIMIT) {
            Ok(flag) => Ok(flag.trim() == FLAG_SET),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        const STAT: &str = "5 0 10 0 7 0 30 0 0 0 0\n";

        fn disk(root: &Path, name: &str, files: &[(&str, &str)]) {
            let directory = root.join(name);
            fs::create_dir(&directory).unwrap();
            for (file, text) in files {
                fs::write(directory.join(file), text).unwrap();
            }
        }

        #[test]
        fn only_physical_disks_count_and_an_nvme_disk_once() {
            let root = tempfile::tempdir().unwrap();
            disk(
                root.path(),
                "nvme0n1",
                &[("device", ""), ("hidden", "0\n"), ("stat", STAT)],
            );
            disk(
                root.path(),
                "nvme0c0n1",
                &[("device", ""), ("hidden", "1\n"), ("stat", STAT)],
            );
            disk(root.path(), "dm-0", &[("hidden", "0\n"), ("stat", STAT)]);
            let list = disk_counters_in(root.path()).unwrap();
            assert_eq!(
                list.disks,
                [DiskCounters {
                    name: "nvme0n1".to_owned(),
                    read_bytes: 5_120,
                    written_bytes: 15_360,
                }]
            );
            assert!(list.unreadable.is_empty());
        }

        #[test]
        fn a_disk_unreadable_is_named_and_no_disk_at_all_is_an_error() {
            let root = tempfile::tempdir().unwrap();
            assert_eq!(
                disk_counters_in(root.path()).unwrap_err().kind(),
                io::ErrorKind::NotFound
            );
            disk(root.path(), "sda", &[("device", ""), ("stat", "x\n")]);
            assert_eq!(
                disk_counters_in(root.path()).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
            disk(root.path(), "sdb", &[("device", ""), ("stat", STAT)]);
            // Unplugged between the listing and its reading.
            disk(root.path(), "sdc", &[("device", "")]);
            let list = disk_counters_in(root.path()).unwrap();
            assert_eq!(list.disks.len(), 1);
            assert_eq!(list.unreadable.len(), 1);
            assert_eq!(list.unreadable[0].name, "sda");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sectors_of_a_disk_are_read_whatever_the_number_of_fields() {
        let eleven = "1 2 3 4 5 6 7 8 9 10 11";
        for stat in [
            eleven.to_owned(),
            format!("{eleven} 12 13 14 15"),
            format!("  {eleven} 12 13 14 15 16 17\n"),
        ] {
            assert_eq!(transferred(&stat), Some((1_536, 3_584)), "{stat}");
        }
        assert_eq!(transferred("1 2 3 4 5 6"), None, "cut before the writes");
        assert_eq!(transferred("1 2 x 4 5 6 7"), None);
    }
}
