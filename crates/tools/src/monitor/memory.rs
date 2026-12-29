use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use okapi_platform::{MemoryStatus, Process, desktop_id};

use super::sampler::Unavailable;
use crate::one_line;

/// The applications shown, the heaviest first.
const TOP_APPLICATIONS: usize = 10;
/// An application without a `.desktop` file is looked for again after this,
/// in case one was installed since.
const DESKTOP_RECHECK: Duration = Duration::from_mins(10);
/// A name not met for this many readings is forgotten.
const FORGET_AFTER: u64 = 10;

/// The name of an application, as the interface shows it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ApplicationName {
    /// From its `.desktop` file (`Google Chrome`).
    Desktop(String),
    /// Its process's name (cut at 15 bytes by the kernel), for a service or
    /// an application without a `.desktop` file.
    Process(String),
}

/// An application and the memory its processes hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplicationMemory {
    pub name: ApplicationName,
    /// Resident memory: pages shared between processes count in each, so
    /// these never add up to the memory used.
    pub resident_bytes: u64,
    pub processes: usize,
}

/// The applications holding the most memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applications {
    pub top: Vec<ApplicationMemory>,
    /// Processes that could not be read.
    pub unreadable: usize,
}

/// The memory, and when they were read this time, the applications.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryReading {
    pub status: MemoryStatus,
    /// `None` when not read this time (they are read less often).
    pub applications: Option<Result<Applications, Unavailable>>,
}

/// An application, what it uses and its processes.
#[derive(Debug, Clone, PartialEq)]
pub struct ApplicationUse {
    pub name: ApplicationName,
    /// The share of all the processors its processes took since the last
    /// reading, between 0 and 1; `None`, for every application then, at the
    /// first one (after a pause too) or when no time passed.
    pub processor: Option<f64>,
    /// Counted as in [`ApplicationMemory`].
    pub resident_bytes: u64,
    pub processes: Vec<ProcessUse>,
}

/// A process and what it uses, counted as in [`ApplicationUse`].
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessUse {
    pub pid: u32,
    pub name: String,
    pub processor: Option<f64>,
    pub resident_bytes: u64,
}

/// What every application uses.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessesReading {
    /// In the order of their names.
    pub applications: Vec<ApplicationUse>,
    /// Processes that could not be read.
    pub unreadable: usize,
}

/// `processes` by the application each runs in (named by `name_of`, from its
/// `.desktop` identifier), else by process name. A program chooses what it
/// is called: its name is kept on one line, without control characters.
fn by_application(
    processes: &[Process],
    mut name_of: impl FnMut(&str) -> Option<String>,
) -> BTreeMap<ApplicationName, Vec<&Process>> {
    let mut applications: BTreeMap<ApplicationName, Vec<&Process>> = BTreeMap::new();
    for process in processes {
        let name = process
            .cgroup
            .as_deref()
            .and_then(desktop_id)
            .and_then(|identifier| name_of(&identifier))
            .map_or_else(
                || ApplicationName::Process(one_line(&process.name)),
                |name| ApplicationName::Desktop(one_line(&name)),
            );
        applications.entry(name).or_default().push(process);
    }
    applications
}

fn resident_bytes(processes: &[&Process]) -> u64 {
    processes
        .iter()
        .fold(0, |sum, process| sum.saturating_add(process.resident_bytes))
}

/// The [`TOP_APPLICATIONS`] heaviest applications of `processes`, heaviest
/// first, equal ones in the order of their names.
pub(crate) fn heaviest(
    processes: &[Process],
    name_of: impl FnMut(&str) -> Option<String>,
) -> Vec<ApplicationMemory> {
    let mut applications: Vec<ApplicationMemory> = by_application(processes, name_of)
        .into_iter()
        .map(|(name, processes)| ApplicationMemory {
            name,
            resident_bytes: resident_bytes(&processes),
            processes: processes.len(),
        })
        .collect();
    // Stable: equal ones keep the order of their names.
    applications.sort_by_key(|application| Reverse(application.resident_bytes));
    applications.truncate(TOP_APPLICATIONS);
    applications
}

/// What each application of `processes` uses, in the order of their names;
/// `shares` is the processor's share each process took, once measured.
pub(crate) fn uses(
    processes: &[Process],
    shares: Option<&HashMap<u32, f64>>,
    name_of: impl FnMut(&str) -> Option<String>,
) -> Vec<ApplicationUse> {
    let share_of =
        |process: &Process| shares.map(|shares| shares.get(&process.pid).copied().unwrap_or(0.0));
    by_application(processes, name_of)
        .into_iter()
        .map(|(name, processes)| ApplicationUse {
            name,
            processor: processes
                .iter()
                .map(|process| share_of(process))
                .sum::<Option<f64>>()
                // Every process is read a little after the processors' time.
                .map(|share| share.min(1.0)),
            resident_bytes: resident_bytes(&processes),
            processes: processes
                .into_iter()
                .map(|process| ProcessUse {
                    pid: process.pid,
                    name: one_line(&process.name),
                    processor: share_of(process),
                    resident_bytes: process.resident_bytes,
                })
                .collect(),
        })
        .collect()
}

/// The names of `.desktop` identifiers already looked up, and those without
/// a file, for a while.
#[derive(Debug, Default)]
pub(crate) struct DesktopNames {
    entries: HashMap<String, Entry>,
    reading: u64,
}

#[derive(Debug)]
struct Entry {
    name: Option<String>,
    looked_up: Instant,
    seen: u64,
}

impl DesktopNames {
    /// The name of `identifier`, looked up by `lookup` unless known (a name
    /// found is kept; none found is looked up again after
    /// [`DESKTOP_RECHECK`]).
    pub(crate) fn name(
        &mut self,
        identifier: &str,
        now: Instant,
        lookup: impl FnOnce(&str) -> Option<String>,
    ) -> Option<String> {
        let reading = self.reading;
        if let Some(entry) = self.entries.get_mut(identifier)
            && (entry.name.is_some() || now.duration_since(entry.looked_up) < DESKTOP_RECHECK)
        {
            entry.seen = reading;
            return entry.name.clone();
        }
        let name = lookup(identifier);
        self.entries.insert(
            identifier.to_owned(),
            Entry {
                name: name.clone(),
                looked_up: now,
                seen: reading,
            },
        );
        name
    }

    /// Ends a reading: names not met for [`FORGET_AFTER`] readings go.
    pub(crate) fn end_reading(&mut self) {
        let reading = self.reading;
        self.entries
            .retain(|_, entry| entry.seen + FORGET_AFTER > reading);
        self.reading += 1;
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    const APPS: &str = "/user.slice/user-1000.slice/user@1000.service/app.slice";

    fn process(name: &str, bytes: u64, unit: Option<&str>) -> Process {
        Process {
            pid: 1,
            name: name.to_owned(),
            resident_bytes: bytes,
            started: 1,
            busy: 0,
            cgroup: unit.map(|unit| {
                if unit.starts_with('/') {
                    unit.to_owned()
                } else {
                    format!("{APPS}/{unit}")
                }
            }),
        }
    }

    fn desktop(identifier: &str) -> Option<String> {
        match identifier {
            "google-chrome" | "com.google.Chrome" => Some("Google Chrome".to_owned()),
            "firefox_firefox" => Some("Firefox".to_owned()),
            _ => None,
        }
    }

    #[test]
    fn a_name_is_said_on_one_line_without_control_characters() {
        let processes = [
            process("evil\n\u{1b}[2Jname", 2, None),
            process("app", 1, Some("app-gnome-odd-1.scope")),
        ];
        let name_of = |identifier: &str| (identifier == "odd").then(|| "Odd\tone\u{7}".to_owned());
        assert!(
            uses(&processes, None, name_of)
                .iter()
                .any(|application| application.processes[0].name == "evil [2Jname"),
            "a process's own name too"
        );
        let applications = heaviest(&processes, name_of);
        let names: Vec<&ApplicationName> = applications
            .iter()
            .map(|application| &application.name)
            .collect();
        assert_eq!(
            names,
            [
                &ApplicationName::Process("evil [2Jname".to_owned()),
                &ApplicationName::Desktop("Odd one".to_owned()),
            ]
        );
    }

    #[test]
    fn processes_of_one_application_are_one_however_they_were_launched() {
        let processes = [
            process("chrome", 300, Some(r"app-gnome-google\x2dchrome-1.scope")),
            process("chrome", 200, Some("app-com.google.Chrome-1.scope")),
            process(
                "Isolated Web Co",
                700,
                Some("snap.firefox.firefox-0b6f2c1e-4d2a-4c1e-9a7f-1f2e3d4c5b6a.scope"),
            ),
            process(
                "WebExtensions",
                100,
                Some("snap.firefox.firefox-0b6f2c1e-4d2a-4c1e-9a7f-1f2e3d4c5b6a.scope"),
            ),
            process("gnome-shell", 400, None),
            process("tool", 50, Some("app-org.example.Tool-9.scope")),
            process("cupsd", 50, Some("/system.slice/cups.service")),
        ];
        assert_eq!(
            heaviest(&processes, desktop),
            [
                ApplicationMemory {
                    name: ApplicationName::Desktop("Firefox".to_owned()),
                    resident_bytes: 800,
                    processes: 2,
                },
                ApplicationMemory {
                    name: ApplicationName::Desktop("Google Chrome".to_owned()),
                    resident_bytes: 500,
                    processes: 2,
                },
                ApplicationMemory {
                    name: ApplicationName::Process("gnome-shell".to_owned()),
                    resident_bytes: 400,
                    processes: 1,
                },
                ApplicationMemory {
                    name: ApplicationName::Process("cupsd".to_owned()),
                    resident_bytes: 50,
                    processes: 1,
                },
                ApplicationMemory {
                    name: ApplicationName::Process("tool".to_owned()),
                    resident_bytes: 50,
                    processes: 1,
                },
            ],
            "equal ones in the order of their names"
        );
    }

    #[test]
    fn only_the_heaviest_are_kept() {
        let processes: Vec<Process> = (1..=12)
            .map(|index| process(&format!("p{index:02}"), index, None))
            .collect();
        let top = heaviest(&processes, desktop);
        assert_eq!(top.len(), TOP_APPLICATIONS);
        assert_eq!(top[0].resident_bytes, 12);
        assert_eq!(top[9].resident_bytes, 3);
    }

    #[test]
    fn an_application_uses_what_its_processes_do_and_keeps_them() {
        let chrome = Some("app-com.google.Chrome-1.scope");
        let mut processes = [
            process("tool", 50, None),
            process("chrome", 300, chrome),
            process("chrome", 200, chrome),
        ];
        for (process, pid) in processes.iter_mut().zip([7, 8, 9]) {
            process.pid = pid;
        }
        let shares = HashMap::from([(7, 0.125), (8, 0.25), (9, 0.5)]);
        let part = |pid, name: &str, processor, resident_bytes| ProcessUse {
            pid,
            name: name.to_owned(),
            processor,
            resident_bytes,
        };
        assert_eq!(
            uses(&processes, Some(&shares), desktop),
            [
                ApplicationUse {
                    name: ApplicationName::Desktop("Google Chrome".to_owned()),
                    processor: Some(0.75),
                    resident_bytes: 500,
                    processes: vec![
                        part(8, "chrome", Some(0.25), 300),
                        part(9, "chrome", Some(0.5), 200),
                    ],
                },
                ApplicationUse {
                    name: ApplicationName::Process("tool".to_owned()),
                    processor: Some(0.125),
                    resident_bytes: 50,
                    processes: vec![part(7, "tool", Some(0.125), 50)],
                },
            ]
        );
        let beyond = HashMap::from([(8, 0.75), (9, 0.5)]);
        assert_eq!(
            uses(&processes, Some(&beyond), desktop)[0].processor,
            Some(1.0),
            "never more than all the processors"
        );
        assert!(
            uses(&processes, None, desktop)
                .iter()
                .all(|application| application.processor.is_none()),
            "not measured yet, never said idle"
        );
    }

    #[test]
    fn a_name_is_looked_up_once_and_an_absence_again_after_a_while() {
        let start = Instant::now();
        let mut names = DesktopNames::default();
        let lookups = Cell::new(0);
        let lookup = |identifier: &str| {
            lookups.set(lookups.get() + 1);
            desktop(identifier)
        };
        assert_eq!(
            names.name("firefox_firefox", start, lookup).as_deref(),
            Some("Firefox")
        );
        assert_eq!(
            names
                .name("firefox_firefox", start + DESKTOP_RECHECK * 2, lookup)
                .as_deref(),
            Some("Firefox")
        );
        assert_eq!(names.name("org.example.Tool", start, lookup), None);
        assert_eq!(
            names.name("org.example.Tool", start + Duration::from_secs(1), lookup),
            None
        );
        assert_eq!(lookups.get(), 2);
        names.name("org.example.Tool", start + DESKTOP_RECHECK, lookup);
        assert_eq!(lookups.get(), 3, "an absence is looked up again");
    }

    #[test]
    fn a_name_long_unmet_is_forgotten_and_one_met_kept() {
        let start = Instant::now();
        let mut names = DesktopNames::default();
        let lookups = Cell::new(0);
        let lookup = |identifier: &str| {
            lookups.set(lookups.get() + 1);
            desktop(identifier)
        };
        names.name("firefox_firefox", start, lookup);
        names.name("google-chrome", start, lookup);
        // Chrome met at every reading; Firefox in the first one only, then
        // kept one reading short of the limit...
        for _ in 0..FORGET_AFTER {
            names.name("google-chrome", start, lookup);
            names.end_reading();
        }
        names.name("firefox_firefox", start, lookup);
        assert_eq!(lookups.get(), 2, "not yet forgotten");
        for _ in 0..=FORGET_AFTER {
            names.name("google-chrome", start, lookup);
            names.end_reading();
        }
        names.name("google-chrome", start, lookup);
        assert_eq!(lookups.get(), 2, "met all along: kept");
        names.name("firefox_firefox", start, lookup);
        assert_eq!(lookups.get(), 3, "unmet too long: looked up again");
    }
}
