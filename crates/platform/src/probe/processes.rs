use std::io;

use super::memory::KIBIBYTE;

/// A process, the memory it holds and the processor time it took.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    /// Its name as the kernel keeps it (`comm`, cut at 15 bytes).
    pub name: String,
    /// Its memory, resident and in the swap, in bytes: a shared page counts
    /// in every process that maps it.
    pub memory_bytes: u64,
    /// When it started, in clock ticks since the system did: with `pid`, it
    /// tells a process from a later one given the same number.
    pub started: u64,
    /// The processor time it took, in clock ticks, as
    /// [`CpuTimes`](super::CpuTimes) counts them. That of its ended children
    /// is not in it.
    pub busy: u64,
    /// The path of its cgroup (`0::` line), if told.
    pub cgroup: Option<String>,
}

/// The processes that hold memory, and how many could not be read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProcessList {
    pub processes: Vec<Process>,
    pub unreadable: usize,
}

/// The processes holding memory (kernel threads hold none, and are left
/// out before anything else of them is read). A process gone between the
/// listing and its reading is left out unsaid; one that cannot be read, or
/// listed, is counted.
///
/// # Errors
///
/// The system's error when `/proc` cannot be listed;
/// [`io::ErrorKind::Unsupported`] outside Linux.
#[cfg(target_os = "linux")]
pub fn processes() -> io::Result<ProcessList> {
    linux::processes()
}

/// The processes holding memory: unknown here.
///
/// # Errors
///
/// [`io::ErrorKind::Unsupported`].
#[cfg(not(target_os = "linux"))]
pub fn processes() -> io::Result<ProcessList> {
    super::unsupported()
}

/// The unified (v2) cgroup paths Okapi itself runs in, then each of its
/// ancestors up to the first process: closing any of them may end Okapi.
///
/// # Errors
///
/// The system's error reading one; [`io::ErrorKind::InvalidData`] when the
/// system has no unified hierarchy (cgroup v1) or a `stat` cannot be read;
/// [`io::ErrorKind::Unsupported`] outside Linux.
#[cfg(target_os = "linux")]
pub fn lineage_cgroups() -> io::Result<Vec<String>> {
    linux::lineage_cgroups()
}

/// Okapi's cgroups: unknown here.
///
/// # Errors
///
/// [`io::ErrorKind::Unsupported`].
#[cfg(not(target_os = "linux"))]
pub fn lineage_cgroups() -> io::Result<Vec<String>> {
    super::unsupported()
}

/// The cgroup of the system's first process.
const FIRST_PROCESS_CGROUP: &str = "/init.scope";

/// Whether `cgroups` (a lineage, Okapi's first) is seen whole: up to the
/// system's first process, every path absolute below the root. In a cgroup
/// or pid namespace of its own, paths are relative (`/`, `/../..`) or the
/// lineage stops at the namespace's first process: where Okapi runs is not
/// known.
pub(crate) fn lineage_whole(cgroups: &[String]) -> bool {
    cgroups.last().map(String::as_str) == Some(FIRST_PROCESS_CGROUP)
        && cgroups
            .iter()
            .all(|cgroup| cgroup != "/" && cgroup.split('/').all(|part| part != ".."))
}

/// The fields of a `stat` line after the name in parentheses, which may hold
/// anything, even a character cut in half: the first one is the state, the
/// third field of the line.
fn fields_after_name(stat: &[u8]) -> Option<std::str::SplitWhitespace<'_>> {
    let name_end = stat.iter().rposition(|&byte| byte == b')')?;
    let fields = std::str::from_utf8(&stat[name_end + 1..]).ok()?;
    Some(fields.split_whitespace())
}

/// The parent's pid a `stat` line says.
pub(crate) fn parent_pid(stat: &[u8]) -> Option<u32> {
    fields_after_name(stat)?.nth(1)?.parse().ok()
}

/// What a `stat` line says of a process's time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProcessTime {
    pub started: u64,
    pub busy: u64,
}

/// The time of a process, from its `stat` line: `utime` and `stime` (fields
/// 14 and 15), `starttime` (field 22).
pub(crate) fn process_time(stat: &[u8]) -> Option<ProcessTime> {
    let mut fields = fields_after_name(stat)?;
    let user: u64 = fields.nth(11)?.parse().ok()?;
    let system: u64 = fields.next()?.parse().ok()?;
    let started = fields.nth(6)?.parse().ok()?;
    Some(ProcessTime {
        started,
        busy: user.saturating_add(system),
    })
}

/// The memory a `status` file tells, resident and in the swap, in bytes;
/// `None` when the process holds none, as a kernel thread. Read as bytes: the
/// name in it may be cut within a character.
pub(crate) fn held_bytes(status: &[u8]) -> io::Result<Option<u64>> {
    let Some(resident) = kibibytes(status, "VmRSS:")? else {
        return Ok(None);
    };
    let swapped = kibibytes(status, "VmSwap:")?.unwrap_or(0);
    let held = resident.saturating_add(swapped).saturating_mul(KIBIBYTE);
    Ok((held > 0).then_some(held))
}

/// The number of kibibytes on the line of `status` that `key` begins, if any.
fn kibibytes(status: &[u8], key: &str) -> io::Result<Option<u64>> {
    status
        .split(|&byte| byte == b'\n')
        .find_map(|line| line.strip_prefix(key.as_bytes()))
        .map(|value| {
            std::str::from_utf8(value)
                .ok()
                .and_then(|value| value.split_whitespace().next()?.parse().ok())
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, format!("`{key}` in status"))
                })
        })
        .transpose()
}

/// The unified (v2) cgroup path of a `cgroup` file: its `0::` line.
pub(crate) fn unified_cgroup(text: &str) -> Option<&str> {
    text.lines().find_map(|line| line.strip_prefix("0::"))
}

#[cfg(target_os = "linux")]
mod linux {
    use std::fs;
    use std::path::Path;

    use super::super::capped::{read_capped, read_capped_bytes};
    use super::{
        Process, ProcessList, ProcessTime, held_bytes, io, lineage_whole, parent_pid, process_time,
        unified_cgroup,
    };

    const PROC: &str = "/proc";
    const STATUS_LIMIT: usize = 64 * 1024;
    const STAT_LIMIT: usize = 4096;
    const COMM_LIMIT: usize = 64;
    const CGROUP_LIMIT: usize = 16 * 1024;
    /// `ESRCH`: the process ended while being read.
    const NO_SUCH_PROCESS: i32 = rustix::io::Errno::SRCH.raw_os_error();

    pub(super) fn lineage_cgroups() -> io::Result<Vec<String>> {
        let proc = Path::new(PROC);
        let mut cgroups = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut directory = proc.join("self");
        loop {
            let text = read_capped(&directory.join("cgroup"), CGROUP_LIMIT)?;
            let cgroup = unified_cgroup(&text).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "no unified cgroup hierarchy")
            })?;
            cgroups.push(cgroup.to_owned());
            let stat = read_capped_bytes(&directory.join("stat"), STAT_LIMIT)?;
            let parent = parent_pid(&stat)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "stat"))?;
            if parent == 0 {
                return if lineage_whole(&cgroups) {
                    Ok(cgroups)
                } else {
                    Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "the lineage is not seen whole (a namespace of its own)",
                    ))
                };
            }
            if !seen.insert(parent) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "a process met twice in the lineage",
                ));
            }
            directory = proc.join(parent.to_string());
        }
    }

    pub(super) fn processes() -> io::Result<ProcessList> {
        processes_in(Path::new(PROC))
    }

    /// The processes of the `proc` filesystem at `root`.
    fn processes_in(root: &Path) -> io::Result<ProcessList> {
        let mut list = ProcessList::default();
        for entry in fs::read_dir(root)? {
            let Ok(entry) = entry else {
                list.unreadable += 1;
                continue;
            };
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok())
            else {
                continue;
            };
            match process(&root.join(pid.to_string()), pid) {
                Ok(Some(process)) => list.processes.push(process),
                Ok(None) => {}
                Err(error) if gone(&error) => {}
                Err(_) => list.unreadable += 1,
            }
        }
        Ok(list)
    }

    fn gone(error: &io::Error) -> bool {
        error.kind() == io::ErrorKind::NotFound || error.raw_os_error() == Some(NO_SUCH_PROCESS)
    }

    /// The process at `directory`; `None` when it holds no memory.
    fn process(directory: &Path, pid: u32) -> io::Result<Option<Process>> {
        let status = read_capped_bytes(&directory.join("status"), STATUS_LIMIT)?;
        let Some(memory_bytes) = held_bytes(&status)? else {
            return Ok(None);
        };
        // Cut at 15 bytes by the kernel, perhaps within a character.
        let name =
            String::from_utf8_lossy(&read_capped_bytes(&directory.join("comm"), COMM_LIMIT)?)
                .trim_end()
                .to_owned();
        let ProcessTime { started, busy } =
            process_time(&read_capped_bytes(&directory.join("stat"), STAT_LIMIT)?)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "stat"))?;
        let cgroup = read_capped(&directory.join("cgroup"), CGROUP_LIMIT)?;
        Ok(Some(Process {
            pid,
            name,
            memory_bytes,
            started,
            busy,
            cgroup: unified_cgroup(&cgroup).map(str::to_owned),
        }))
    }

    #[cfg(test)]
    mod tests {
        use std::collections::BTreeSet;

        use super::*;

        const STAT: &str = "7 (app) S 1 7 7 0 -1 0 0 0 0 0 40 2 900 900 20 0 1 0 1234 0 5\n";
        const STATUS: &str = "Name:\tapp\nVmRSS:\t      12 kB\nVmSwap:\t       8 kB\n";

        #[test]
        fn a_process_holding_no_memory_is_left_out_before_anything_else_is_read() {
            let directory = tempfile::tempdir().unwrap();
            fs::write(directory.path().join("status"), "Name:\tkthreadd\n").unwrap();
            // No `comm`, `stat` nor `cgroup`: reading them would fail.
            assert_eq!(process(directory.path(), 7).unwrap(), None);
        }

        #[test]
        fn a_process_is_read_its_memory_in_bytes_its_name_trimmed() {
            let directory = tempfile::tempdir().unwrap();
            fs::write(directory.path().join("status"), STATUS).unwrap();
            fs::write(directory.path().join("comm"), "gnome-terminal-\n").unwrap();
            fs::write(directory.path().join("stat"), STAT).unwrap();
            fs::write(
                directory.path().join("cgroup"),
                "0::/app.slice/app-x-1.scope\n",
            )
            .unwrap();
            assert_eq!(
                process(directory.path(), 7).unwrap(),
                Some(Process {
                    pid: 7,
                    name: "gnome-terminal-".to_owned(),
                    memory_bytes: 20_480,
                    started: 1_234,
                    busy: 42,
                    cgroup: Some("/app.slice/app-x-1.scope".to_owned()),
                })
            );
        }

        #[test]
        fn every_process_is_read_a_gone_one_unsaid_an_unreadable_one_counted() {
            let root = tempfile::tempdir().unwrap();
            let process = |pid: &str, status: Option<&str>| {
                let directory = root.path().join(pid);
                fs::create_dir(&directory).unwrap();
                if let Some(status) = status {
                    fs::write(directory.join("status"), status).unwrap();
                    fs::write(directory.join("comm"), "app\n").unwrap();
                    fs::write(directory.join("stat"), STAT).unwrap();
                    fs::write(directory.join("cgroup"), "0::/\n").unwrap();
                }
            };
            process("1", Some(STATUS));
            process("2", None);
            process("3", Some("VmRSS:\tx kB\n"));
            process("4", Some("VmRSS:\t0 kB\nVmSwap:\t0 kB\n"));
            process("5", Some(STATUS));
            fs::write(root.path().join("5/stat"), "5 (app) S 1\n").unwrap();
            process("6", Some("VmRSS:\t0 kB\nVmSwap:\t8 kB\n"));
            process("self", Some(STATUS));
            fs::write(root.path().join("cpuinfo"), "").unwrap();
            let list = processes_in(root.path()).unwrap();
            assert_eq!(
                list.processes
                    .iter()
                    .map(|process| process.pid)
                    .collect::<BTreeSet<_>>(),
                BTreeSet::from([1, 6]),
                "wholly in the swap (6) kept; gone (2), holding nothing (4) and not processes left out"
            );
            assert_eq!(list.unreadable, 2, "3 and 5 could not be read");
            assert!(processes_in(&root.path().join("none")).is_err());
        }

        #[test]
        fn a_name_cut_within_a_character_is_still_read() {
            let directory = tempfile::tempdir().unwrap();
            let status = [b"Name:\tcaf\xC3\n".as_slice(), STATUS.as_bytes()].concat();
            fs::write(directory.path().join("status"), status).unwrap();
            fs::write(directory.path().join("comm"), b"caf\xC3\n").unwrap();
            let stat = [b"7 (caf\xC3".as_slice(), &STAT.as_bytes()[6..]].concat();
            fs::write(directory.path().join("stat"), stat).unwrap();
            fs::write(directory.path().join("cgroup"), "0::/\n").unwrap();
            let process = process(directory.path(), 7).unwrap().unwrap();
            assert_eq!(process.name, "caf\u{FFFD}");
            assert_eq!(process.busy, 42);
        }

        #[test]
        fn a_process_gone_is_told_apart_from_one_unreadable() {
            assert!(gone(&io::ErrorKind::NotFound.into()));
            assert!(gone(&io::Error::from_raw_os_error(NO_SUCH_PROCESS)));
            assert!(!gone(&io::ErrorKind::PermissionDenied.into()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_memory_held_is_the_resident_one_and_that_in_the_swap_in_bytes() {
        let held = |status: &[u8]| held_bytes(status).unwrap();
        assert_eq!(
            held(b"Name:\tcaf\xC3\nVmHWM:\t 900 kB\nVmRSS:\t 12 kB\nRssAnon:\t 9 kB\nVmSwap:\t 8 kB\n"),
            Some(20 * 1024),
            "the name cut within a character"
        );
        assert_eq!(held(b"VmRSS:\t 12 kB\n"), Some(12 * 1024));
        assert_eq!(held(b"VmRSS:\t 0 kB\nVmSwap:\t 8 kB\n"), Some(8 * 1024));
        assert_eq!(held(b"VmRSS:\t 0 kB\nVmSwap:\t 0 kB\n"), None);
        assert_eq!(held(b"Name:\tkthreadd\nThreads:\t1\n"), None);
    }

    #[test]
    fn a_memory_that_is_not_a_number_is_an_error() {
        for status in [
            "VmRSS:\tx kB\n",
            "VmRSS:\n",
            "VmRSS:\t1 kB\nVmSwap:\tx kB\n",
        ] {
            let error = held_bytes(status.as_bytes()).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{status}");
        }
    }

    #[test]
    fn the_unified_cgroup_is_read() {
        assert_eq!(
            unified_cgroup("0::/user.slice/app.slice/app-x-1.scope\n"),
            Some("/user.slice/app.slice/app-x-1.scope")
        );
        assert_eq!(unified_cgroup("12:pids:/\n"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn this_process_s_cgroups_are_its_own_then_its_ancestors() {
        let lineage = lineage_cgroups().unwrap();
        let listed = processes().unwrap().processes;
        let cgroup_of = |pid: u32| {
            listed
                .iter()
                .find(|process| process.pid == pid)
                .and_then(|process| process.cgroup.clone())
        };
        assert_eq!(cgroup_of(std::process::id()).as_ref(), lineage.first());
        // Up to the first process, whose cgroup is the system's.
        assert!(lineage.len() >= 2, "{lineage:?}");
        assert_eq!(lineage.last().map(String::as_str), Some("/init.scope"));
    }

    #[test]
    fn a_lineage_is_whole_only_up_to_the_system_s_first_process_seen_from_the_root() {
        let lineage =
            |paths: &[&str]| -> Vec<String> { paths.iter().map(|&path| path.to_owned()).collect() };
        assert!(lineage_whole(&lineage(&[
            "/user.slice/app-gnome-x-1.scope",
            "/init.scope"
        ])));
        // In a cgroup namespace of its own.
        assert!(!lineage_whole(&lineage(&["/", "/../../../init.scope"])));
        assert!(!lineage_whole(&lineage(&["/", "/init.scope"])));
        // In a pid namespace: it stops at that namespace's first process.
        assert!(!lineage_whole(&lineage(&[
            "/user.slice/app-gnome-x-1.scope",
            "/user.slice/app-gnome-x-1.scope"
        ])));
        assert!(!lineage_whole(&[]));
    }

    #[test]
    fn the_parent_is_read_past_a_name_that_holds_anything() {
        assert_eq!(parent_pid(b"1234 (cargo) S 987 1234 1234 0"), Some(987));
        assert_eq!(parent_pid(b"42 (a) b) c) R 7 42"), Some(7));
        assert_eq!(parent_pid(b"1 (systemd) S 0 1 1"), Some(0));
        assert_eq!(parent_pid(b"garbage"), None);
        assert_eq!(
            parent_pid(b"9 (t\xc3\xa9l\xc3\xa9chargeme\xc3) S 4 9"),
            Some(4),
            "a name cut in the middle of a character"
        );
    }

    #[test]
    fn a_process_s_time_is_read_past_a_name_that_holds_anything() {
        let time = "S 1 7 7 0 -1 0 0 0 0 0 40 2 900 900 20 0 1 0 1234 0 5";
        for name in ["app", "a) S 9 (b c", "Web Content"] {
            assert_eq!(
                process_time(format!("7 ({name}) {time}").as_bytes()),
                Some(ProcessTime {
                    started: 1_234,
                    busy: 42
                }),
                "{name}: its ended children's time (900) left out"
            );
        }
        assert_eq!(process_time(b"7 (app) S 1 7 7 0 -1 0 0 0 0 0 40 2"), None);
        assert_eq!(process_time(b"garbage"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn this_process_is_among_those_holding_memory() {
        let list = processes().unwrap();
        let this = list
            .processes
            .iter()
            .find(|process| process.pid == std::process::id())
            .unwrap();
        assert!(this.memory_bytes > 0);
        assert_ne!(this.name, "");
        assert!(this.started > 0);
    }
}
