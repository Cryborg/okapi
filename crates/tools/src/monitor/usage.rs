use std::collections::HashMap;
use std::time::Instant;

use okapi_platform::{DiskCounters, Process};

use super::processor::share;

/// The bytes the disks transferred between two readings, each second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Throughput {
    pub read_per_second: u64,
    pub written_per_second: u64,
}

/// What the physical disks do, all together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisksReading {
    /// `None` at the first reading (after a pause too), or when no time
    /// passed.
    pub throughput: Option<Throughput>,
    /// Disks that could not be read.
    pub unreadable: usize,
}

/// The processor time of each process at the last reading, to measure its
/// use between two readings.
#[derive(Debug, Default)]
pub(crate) struct ProcessTimes {
    last: Option<TimesRead>,
}

#[derive(Debug)]
struct TimesRead {
    /// The time all processors spent.
    total: u64,
    /// By process: its number alone may be given again to another one.
    busy: HashMap<(u32, u64), u64>,
}

impl ProcessTimes {
    /// The share of all the processors each process, by its number, took
    /// since the last reading, which this one becomes. `None` at the first
    /// reading, or when no time passed. A process not read last time is taken
    /// to have started since: all its time counts, or short-lived ones (a
    /// compilation) would never show.
    pub(crate) fn shares(
        &mut self,
        total: u64,
        processes: &[Process],
    ) -> Option<HashMap<u32, f64>> {
        let busy = processes
            .iter()
            .map(|process| ((process.pid, process.started), process.busy))
            .collect();
        let last = self.last.replace(TimesRead { total, busy })?;
        let elapsed = total.saturating_sub(last.total);
        processes
            .iter()
            .map(|process| {
                let before = last
                    .busy
                    .get(&(process.pid, process.started))
                    .copied()
                    .unwrap_or(0);
                Some((
                    process.pid,
                    share(process.busy.saturating_sub(before), elapsed)?,
                ))
            })
            .collect()
    }

    /// Forgets the last reading (after a pause).
    pub(crate) fn reset(&mut self) {
        self.last = None;
    }
}

/// The counters of each disk at the last reading.
#[derive(Debug, Default)]
pub(crate) struct DiskActivity {
    last: Option<(Instant, Vec<DiskCounters>)>,
}

impl DiskActivity {
    /// What `disks`, read at `now`, transferred since the last reading,
    /// which they become. `None` at the first reading, or when no time
    /// passed. A disk plugged in since counts from the next reading; a counter
    /// that went back counts nothing.
    pub(crate) fn throughput(
        &mut self,
        now: Instant,
        disks: Vec<DiskCounters>,
    ) -> Option<Throughput> {
        let (then, before) = self.last.replace((now, disks))?;
        let (_, disks) = self.last.as_ref()?;
        let elapsed = now.duration_since(then).as_nanos();
        let mut read = 0_u64;
        let mut written = 0_u64;
        for disk in disks {
            let Some(before) = before.iter().find(|before| before.name == disk.name) else {
                continue;
            };
            read = read.saturating_add(disk.read_bytes.saturating_sub(before.read_bytes));
            written =
                written.saturating_add(disk.written_bytes.saturating_sub(before.written_bytes));
        }
        Some(Throughput {
            read_per_second: per_second(read, elapsed)?,
            written_per_second: per_second(written, elapsed)?,
        })
    }

    /// Forgets the last reading (after a pause).
    pub(crate) fn reset(&mut self) {
        self.last = None;
    }
}

/// `bytes` moved in `elapsed` nanoseconds, each second.
fn per_second(bytes: u64, elapsed: u128) -> Option<u64> {
    const NANOSECONDS: u128 = 1_000_000_000;
    let rate = (u128::from(bytes) * NANOSECONDS).checked_div(elapsed)?;
    Some(u64::try_from(rate).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn process(pid: u32, started: u64, busy: u64) -> Process {
        Process {
            pid,
            name: "tool".to_owned(),
            resident_bytes: 1,
            started,
            busy,
            cgroup: None,
        }
    }

    #[test]
    fn a_process_s_share_is_its_time_over_all_the_processors_time() {
        let mut times = ProcessTimes::default();
        assert_eq!(times.shares(1_000, &[process(1, 5, 900)]), None);
        assert_eq!(
            times.shares(1_400, &[process(1, 5, 1_000), process(2, 7, 200)]),
            Some(HashMap::from([(1, 0.25), (2, 0.5)])),
            "the second one started since: all its time counts"
        );
        assert_eq!(
            times.shares(1_800, &[process(2, 7, 100)]),
            Some(HashMap::from([(2, 0.0)])),
            "a counter that went back, a process gone"
        );
        assert_eq!(
            times.shares(2_200, &[process(2, 8, 300)]),
            Some(HashMap::from([(2, 0.75)])),
            "its number given again to another process"
        );
        assert_eq!(
            times.shares(2_200, &[process(2, 8, 300)]),
            None,
            "no time passed"
        );
        times.reset();
        assert_eq!(times.shares(3_000, &[process(2, 8, 400)]), None);
    }

    fn disk(name: &str, read_bytes: u64, written_bytes: u64) -> DiskCounters {
        DiskCounters {
            name: name.to_owned(),
            read_bytes,
            written_bytes,
        }
    }

    fn throughput(read_per_second: u64, written_per_second: u64) -> Throughput {
        Throughput {
            read_per_second,
            written_per_second,
        }
    }

    #[test]
    fn the_disks_throughput_is_their_sum_each_second() {
        let start = Instant::now();
        let second = Duration::from_secs(1);
        let mut activity = DiskActivity::default();
        assert_eq!(
            activity.throughput(start, vec![disk("sda", 1_000, 50), disk("sdb", 0, 0)]),
            None
        );
        assert_eq!(
            activity.throughput(
                start + second * 5 / 2,
                vec![
                    disk("sda", 1_550, 175),
                    disk("sdb", 200, 0),
                    // Plugged in since, it already transferred this much.
                    disk("sdc", 9_000, 9_000),
                ]
            ),
            Some(throughput(300, 50))
        );
        assert_eq!(
            activity.throughput(
                start + second * 7 / 2,
                vec![disk("sda", 100, 0), disk("sdc", 9_070, 9_020)]
            ),
            Some(throughput(70, 20)),
            "counters that went back, a disk gone, one counted from now on"
        );
        assert_eq!(
            activity.throughput(start + second * 7 / 2, vec![disk("sda", 200, 0)]),
            None,
            "no time passed"
        );
        activity.reset();
        assert_eq!(
            activity.throughput(start + second * 4, vec![disk("sda", 300, 0)]),
            None
        );
    }
}
