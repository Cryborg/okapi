//! The verdict on a disk, from what udisks2 gives of it. A disk is told
//! failing when it says so itself, and watched when some data cannot be read
//! now: an old counter above zero is a fact, never an alert. What is not
//! read is never told fine.

/// In percent used: the whole life the maker of a disk planned for it.
const WHOLE_LIFE: u8 = 100;
const SECONDS_PER_HOUR: u64 = 3600;

/// How a disk is, the worst first: the order they are shown in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Health {
    Failing(FailingReason),
    Watch(WatchReason),
    Unknown(UnknownReason),
    /// Nothing to report, which is no promise.
    Fine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FailingReason {
    /// The disk announces its own failure.
    Announced,
    /// It takes no more writes.
    ReadOnly,
    /// Its spare blocks run out.
    EndOfLife,
    InternalErrors,
}

impl FailingReason {
    /// A stable key, to keep in a file.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Announced => "announced",
            Self::ReadOnly => "read-only",
            Self::EndOfLife => "end-of-life",
            Self::InternalErrors => "internal-errors",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WatchReason {
    /// Sectors wait to be read again: their data is lost for now.
    UnreadableData,
    /// Used beyond the life its maker planned, and nothing else wrong.
    PastPlannedLife,
    /// A warning told by no other reason.
    Problem,
    SelfTestFailed,
    Temperature,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum UnknownReason {
    /// The disk gives no state.
    NotGiven,
    TurnedOff,
    NotAnswering,
    /// Its state was never read, or not wholly.
    Unread,
}

/// What is known of a disk's past; a counter at zero is `None`, as one
/// unknown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Facts {
    /// In percent of the life its maker planned: may be over 100.
    pub wear: Option<u64>,
    /// In bytes. Never told of an ATA disk: each maker counts them in a unit
    /// of its own, and udisks2 takes them all for the same.
    pub written: Option<u64>,
    pub powered_on_hours: Option<u64>,
    /// Told of a hard disk alone: its starts wear its mechanics.
    pub power_cycles: Option<u64>,
    pub replaced_sectors: Option<u64>,
    pub read_errors: Option<u64>,
}

/// What udisks2 gives of a disk's health; `None` in a record is a property
/// absent or of another type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Record {
    /// Neither kind of disk it reads.
    NotGiven,
    Ata(AtaRecord),
    Nvme(NvmeRecord),
}

/// `org.freedesktop.UDisks2.Drive.Ata`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AtaRecord {
    pub supported: Option<bool>,
    pub enabled: Option<bool>,
    /// Seconds since the epoch, 0 when never read.
    pub updated: Option<u64>,
    pub failing: Option<bool>,
    pub self_test: Option<String>,
    pub powered_on_seconds: Option<u64>,
    /// For the traces alone: wear attributes below their threshold count.
    pub attributes_failing: Option<i32>,
    /// A hard disk, not an SSD.
    pub rotating: Option<bool>,
    /// `None` when not read.
    pub attributes: Option<AtaAttributes>,
}

/// `None` when the disk does not count them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct AtaAttributes {
    /// In sectors, as the next.
    pub reallocated: Option<u64>,
    pub pending: Option<u64>,
    /// Reads the disk could not correct, ever.
    pub uncorrectable: Option<u64>,
    pub power_cycles: Option<u64>,
}

/// `org.freedesktop.UDisks2.NVMe.Controller`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct NvmeRecord {
    pub state: Option<String>,
    /// Seconds since the epoch, 0 when never read.
    pub updated: Option<u64>,
    /// Empty too when never read.
    pub warnings: Option<Vec<String>>,
    pub self_test: Option<String>,
    pub powered_on_hours: Option<u64>,
    /// `None` when not read.
    pub attributes: Option<NvmeAttributes>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct NvmeAttributes {
    pub percent_used: Option<u8>,
    pub spare: Option<u8>,
    pub spare_threshold: Option<u8>,
    pub media_errors: Option<u64>,
    pub written: Option<u64>,
}

impl Record {
    /// When udisks2 read it last, in seconds since the epoch.
    pub(super) fn updated(&self) -> Option<u64> {
        match self {
            Self::NotGiven => None,
            Self::Ata(ata) => ata.updated,
            Self::Nvme(nvme) => nvme.updated,
        }
        .filter(|seconds| *seconds > 0)
    }
}

pub(super) fn health(record: &Record) -> Health {
    match record {
        Record::NotGiven => Health::Unknown(UnknownReason::NotGiven),
        Record::Ata(ata) => ata_health(ata),
        Record::Nvme(nvme) => nvme_health(nvme),
    }
}

fn ata_health(record: &AtaRecord) -> Health {
    // Said before what was not read: these disks never are.
    if record.supported == Some(false) {
        return Health::Unknown(UnknownReason::NotGiven);
    }
    if record.enabled == Some(false) {
        return Health::Unknown(UnknownReason::TurnedOff);
    }
    let (Some(true), Some(true), Some(1..), Some(failing), Some(self_test), Some(_)) = (
        record.supported,
        record.enabled,
        record.updated,
        record.failing,
        &record.self_test,
        record.powered_on_seconds,
    ) else {
        return Health::Unknown(UnknownReason::Unread);
    };
    if failing {
        return Health::Failing(FailingReason::Announced);
    }
    let Some(attributes) = record.attributes else {
        return Health::Unknown(UnknownReason::Unread);
    };
    if attributes.pending.is_some_and(|sectors| sectors > 0) {
        return Health::Watch(WatchReason::UnreadableData);
    }
    // `fatal`, `aborted` or `interrupted`: the test did not end, which says
    // nothing of the disk.
    if self_test.starts_with("error") {
        return Health::Watch(WatchReason::SelfTestFailed);
    }
    Health::Fine
}

/// A bit of the disk's critical warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Warning {
    ReadOnly,
    Spare,
    Degraded,
    Temperature,
    /// `volatile_mem`, `pmr_readonly`.
    OtherKnown,
    NotKnown,
}

impl Warning {
    fn of(word: &str) -> Self {
        match word {
            "readonly" => Self::ReadOnly,
            "spare" => Self::Spare,
            "degraded" => Self::Degraded,
            "temperature" => Self::Temperature,
            "volatile_mem" | "pmr_readonly" => Self::OtherKnown,
            _ => Self::NotKnown,
        }
    }
}

/// Whether a word of a disk's critical warning is one the verdict tells
/// apart.
pub(super) fn is_known_warning(word: &str) -> bool {
    Warning::of(word) != Warning::NotKnown
}

fn nvme_health(record: &NvmeRecord) -> Health {
    if record.state.as_ref().is_some_and(|state| state != "live") {
        return Health::Unknown(UnknownReason::NotAnswering);
    }
    let (Some(_), Some(1..), Some(warnings), Some(self_test), Some(_)) = (
        &record.state,
        record.updated,
        &record.warnings,
        &record.self_test,
        record.powered_on_hours,
    ) else {
        return Health::Unknown(UnknownReason::Unread);
    };
    let warnings: Vec<Warning> = warnings.iter().map(|word| Warning::of(word)).collect();
    let warned = |warning| warnings.contains(&warning);
    if warned(Warning::ReadOnly) {
        Health::Failing(FailingReason::ReadOnly)
    } else if warned(Warning::Spare) {
        Health::Failing(FailingReason::EndOfLife)
    } else if warned(Warning::Degraded) {
        if record.attributes.is_some_and(only_worn) {
            Health::Watch(WatchReason::PastPlannedLife)
        } else {
            Health::Failing(FailingReason::InternalErrors)
        }
    } else if warned(Warning::OtherKnown) || warned(Warning::NotKnown) {
        Health::Watch(WatchReason::Problem)
    } else if matches!(self_test.as_str(), "known_seg_fail" | "unknown_seg_fail") {
        Health::Watch(WatchReason::SelfTestFailed)
    } else if warned(Warning::Temperature) {
        Health::Watch(WatchReason::Temperature)
    } else {
        Health::Fine
    }
}

/// Used beyond its planned life, with spare blocks left and no data lost:
/// such a disk calls itself degraded for its wear alone.
fn only_worn(attributes: NvmeAttributes) -> bool {
    let NvmeAttributes {
        percent_used: Some(WHOLE_LIFE..),
        spare: Some(spare),
        spare_threshold: Some(threshold),
        media_errors: Some(0),
        ..
    } = attributes
    else {
        return false;
    };
    spare > threshold
}

pub(super) fn facts(record: &Record) -> Facts {
    let facts = match record {
        Record::NotGiven => Facts::default(),
        Record::Ata(ata) => {
            let attributes = ata.attributes.unwrap_or_default();
            Facts {
                powered_on_hours: ata
                    .powered_on_seconds
                    .map(|seconds| seconds / SECONDS_PER_HOUR),
                power_cycles: attributes
                    .power_cycles
                    .filter(|_| ata.rotating == Some(true)),
                replaced_sectors: attributes.reallocated,
                read_errors: attributes.uncorrectable,
                ..Facts::default()
            }
        }
        Record::Nvme(nvme) => {
            let attributes = nvme.attributes.unwrap_or_default();
            Facts {
                wear: attributes.percent_used.map(u64::from),
                written: attributes.written,
                powered_on_hours: nvme.powered_on_hours,
                read_errors: attributes.media_errors,
                ..Facts::default()
            }
        }
    };
    let counted = |counter: Option<u64>| counter.filter(|count| *count > 0);
    // Without a reading, no other value means anything (udisks2's doc).
    if record.updated().is_none() {
        return Facts::default();
    }
    Facts {
        wear: counted(facts.wear),
        written: counted(facts.written),
        powered_on_hours: counted(facts.powered_on_hours),
        power_cycles: counted(facts.power_cycles),
        replaced_sectors: counted(facts.replaced_sectors),
        read_errors: counted(facts.read_errors),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(crate) fn fine_ata() -> AtaRecord {
        AtaRecord {
            supported: Some(true),
            enabled: Some(true),
            updated: Some(1_798_554_985),
            failing: Some(false),
            self_test: Some("success".to_owned()),
            powered_on_seconds: Some(7200),
            attributes_failing: Some(0),
            rotating: Some(true),
            attributes: Some(AtaAttributes {
                reallocated: Some(0),
                pending: Some(0),
                ..AtaAttributes::default()
            }),
        }
    }

    pub(crate) fn fine_nvme() -> NvmeRecord {
        NvmeRecord {
            state: Some("live".to_owned()),
            updated: Some(1_798_554_985),
            warnings: Some(Vec::new()),
            self_test: Some("success".to_owned()),
            powered_on_hours: Some(8685),
            attributes: Some(NvmeAttributes {
                percent_used: Some(13),
                spare: Some(100),
                spare_threshold: Some(5),
                media_errors: Some(0),
                written: None,
            }),
        }
    }

    fn ata(change: impl FnOnce(&mut AtaRecord)) -> Health {
        let mut record = fine_ata();
        change(&mut record);
        health(&Record::Ata(record))
    }

    fn nvme(change: impl FnOnce(&mut NvmeRecord)) -> Health {
        let mut record = fine_nvme();
        change(&mut record);
        health(&Record::Nvme(record))
    }

    fn warned(words: &[&str]) -> Health {
        nvme(|record| {
            record.warnings = Some(words.iter().map(|word| (*word).to_owned()).collect());
        })
    }

    /// A disk that calls itself degraded, of these attributes.
    fn degraded(change: impl FnOnce(&mut NvmeAttributes)) -> Health {
        nvme(|record| {
            record.warnings = Some(vec!["degraded".to_owned()]);
            let mut attributes = NvmeAttributes {
                percent_used: Some(133),
                spare: Some(100),
                spare_threshold: Some(5),
                media_errors: Some(0),
                written: None,
            };
            change(&mut attributes);
            record.attributes = Some(attributes);
        })
    }

    const UNREAD: Health = Health::Unknown(UnknownReason::Unread);
    const DEGRADED: Health = Health::Failing(FailingReason::InternalErrors);
    const PAST_LIFE: Health = Health::Watch(WatchReason::PastPlannedLife);

    #[test]
    fn a_disk_read_wholly_with_nothing_wrong_is_fine() {
        assert_eq!(ata(|_| {}), Health::Fine);
        assert_eq!(nvme(|_| {}), Health::Fine);
    }

    #[test]
    fn a_state_missing_any_property_or_never_read_is_never_fine() {
        // Rule 1. Each line takes one property away; a property the verdict
        // comes to use is added here.
        let ata_without: [fn(&mut AtaRecord); 8] = [
            |record| record.supported = None,
            |record| record.enabled = None,
            |record| record.updated = None,
            |record| record.updated = Some(0),
            |record| record.failing = None,
            |record| record.self_test = None,
            |record| record.powered_on_seconds = None,
            |record| record.attributes = None,
        ];
        for (index, without) in ata_without.into_iter().enumerate() {
            assert_eq!(ata(without), UNREAD, "ATA, {index}");
        }
        let nvme_without: [fn(&mut NvmeRecord); 6] = [
            |record| record.state = None,
            |record| record.updated = None,
            |record| record.updated = Some(0),
            |record| record.warnings = None,
            |record| record.self_test = None,
            |record| record.powered_on_hours = None,
        ];
        for (index, without) in nvme_without.into_iter().enumerate() {
            assert_eq!(nvme(without), UNREAD, "NVMe, {index}");
        }
        assert_eq!(
            health(&Record::NotGiven),
            Health::Unknown(UnknownReason::NotGiven)
        );
    }

    #[test]
    fn a_disk_without_smart_or_with_it_off_says_so_though_never_read() {
        assert_eq!(
            ata(|record| {
                record.supported = Some(false);
                record.enabled = Some(false);
                record.updated = Some(0);
            }),
            Health::Unknown(UnknownReason::NotGiven)
        );
        assert_eq!(
            ata(|record| {
                record.enabled = Some(false);
                record.updated = Some(0);
            }),
            Health::Unknown(UnknownReason::TurnedOff)
        );
    }

    #[test]
    fn an_ata_disk_is_judged_on_its_own_word_then_on_the_data_unreadable_now() {
        let failing = Health::Failing(FailingReason::Announced);
        let unreadable = Health::Watch(WatchReason::UnreadableData);
        let pending = |record: &mut AtaRecord| {
            record.attributes = Some(AtaAttributes {
                pending: Some(1),
                ..AtaAttributes::default()
            });
        };
        assert_eq!(ata(|record| record.failing = Some(true)), failing);
        assert_eq!(ata(pending), unreadable);
        for word in ["error_read", "error_unknown", "error_electrical"] {
            assert_eq!(
                ata(|record| record.self_test = Some(word.to_owned())),
                Health::Watch(WatchReason::SelfTestFailed),
                "{word}"
            );
        }
        // Two at once: the first of the table.
        assert_eq!(
            ata(|record| {
                pending(record);
                record.failing = Some(true);
            }),
            failing
        );
        assert_eq!(
            ata(|record| {
                record.failing = Some(true);
                record.attributes = None;
            }),
            failing
        );
        assert_eq!(
            ata(|record| {
                pending(record);
                record.self_test = Some("error_read".to_owned());
            }),
            unreadable
        );
    }

    #[test]
    fn what_says_nothing_of_the_disk_now_alerts_nobody() {
        for word in ["fatal", "aborted", "interrupted", "inprogress"] {
            assert_eq!(
                ata(|record| record.self_test = Some(word.to_owned())),
                Health::Fine,
                "{word}"
            );
        }
        for word in ["fatal_error", "aborted", "aborted_ctrl_reset", "inprogress"] {
            assert_eq!(
                nvme(|record| record.self_test = Some(word.to_owned())),
                Health::Fine,
                "{word}"
            );
        }
        assert_eq!(
            ata(|record| record.attributes_failing = Some(1)),
            Health::Fine
        );
        assert_eq!(
            nvme(|record| {
                record.attributes = Some(NvmeAttributes {
                    percent_used: Some(150),
                    media_errors: Some(2),
                    ..NvmeAttributes::default()
                });
            }),
            Health::Fine
        );
    }

    #[test]
    fn sectors_replaced_long_ago_are_a_fact_and_no_alert() {
        let mut record = fine_ata();
        record.attributes = Some(AtaAttributes {
            reallocated: Some(6),
            pending: Some(0),
            uncorrectable: Some(2),
            power_cycles: None,
        });
        let record = Record::Ata(record);
        assert_eq!(health(&record), Health::Fine);
        assert_eq!(
            facts(&record),
            Facts {
                powered_on_hours: Some(2),
                replaced_sectors: Some(6),
                read_errors: Some(2),
                ..Facts::default()
            }
        );
    }

    #[test]
    fn the_starts_are_told_of_a_hard_disk_alone() {
        let cycles = |rotating| {
            let mut record = fine_ata();
            record.rotating = rotating;
            record.attributes = Some(AtaAttributes {
                power_cycles: Some(1250),
                ..AtaAttributes::default()
            });
            facts(&Record::Ata(record)).power_cycles
        };
        assert_eq!(cycles(Some(true)), Some(1250));
        assert_eq!(cycles(Some(false)), None);
        assert_eq!(cycles(None), None);
    }

    #[test]
    fn an_nvme_disk_is_judged_on_the_first_warning_that_matters_most() {
        let read_only = Health::Failing(FailingReason::ReadOnly);
        let end_of_life = Health::Failing(FailingReason::EndOfLife);
        let problem = Health::Watch(WatchReason::Problem);
        let self_test_failed = Health::Watch(WatchReason::SelfTestFailed);
        assert_eq!(
            nvme(|record| record.state = Some("resetting".to_owned())),
            Health::Unknown(UnknownReason::NotAnswering)
        );
        assert_eq!(warned(&["readonly"]), read_only);
        assert_eq!(warned(&["spare"]), end_of_life);
        assert_eq!(warned(&["volatile_mem"]), problem);
        assert_eq!(warned(&["pmr_readonly"]), problem);
        assert_eq!(
            warned(&["temperature"]),
            Health::Watch(WatchReason::Temperature)
        );
        for word in ["known_seg_fail", "unknown_seg_fail"] {
            assert_eq!(
                nvme(|record| {
                    record.self_test = Some(word.to_owned());
                    record.warnings = Some(vec!["temperature".to_owned()]);
                }),
                self_test_failed,
                "{word}"
            );
        }
        // Two at once, whatever their order: the first of the table.
        assert_eq!(warned(&["spare", "readonly"]), read_only);
        assert_eq!(warned(&["degraded", "spare"]), end_of_life);
        assert_eq!(warned(&["volatile_mem", "degraded"]), DEGRADED);
        assert_eq!(warned(&["temperature", "volatile_mem"]), problem);
        assert_eq!(
            nvme(|record| {
                record.self_test = Some("known_seg_fail".to_owned());
                record.warnings = Some(vec!["pmr_readonly".to_owned()]);
            }),
            problem
        );
    }

    #[test]
    fn a_warning_not_known_is_never_fine() {
        for word in ["", "SPARE", "a_bit_of_tomorrow"] {
            assert_eq!(
                warned(&[word]),
                Health::Watch(WatchReason::Problem),
                "{word}"
            );
            assert!(!is_known_warning(word), "{word}");
        }
    }

    #[test]
    fn a_disk_degraded_by_its_wear_alone_is_watched_and_any_other_is_failing() {
        assert_eq!(degraded(|_| {}), PAST_LIFE);
        assert_eq!(
            degraded(|attributes| attributes.percent_used = Some(100)),
            PAST_LIFE
        );
        assert_eq!(
            degraded(|attributes| attributes.percent_used = Some(99)),
            DEGRADED
        );
        assert_eq!(degraded(|attributes| attributes.spare = Some(5)), DEGRADED);
        assert_eq!(degraded(|attributes| attributes.spare = Some(4)), DEGRADED);
        assert_eq!(
            degraded(|attributes| attributes.media_errors = Some(1)),
            DEGRADED
        );
        let without: [fn(&mut NvmeAttributes); 4] = [
            |attributes| attributes.percent_used = None,
            |attributes| attributes.spare = None,
            |attributes| attributes.spare_threshold = None,
            |attributes| attributes.media_errors = None,
        ];
        for (index, without) in without.into_iter().enumerate() {
            assert_eq!(degraded(without), DEGRADED, "{index}");
        }
        assert_eq!(
            nvme(|record| {
                record.warnings = Some(vec!["degraded".to_owned()]);
                record.attributes = None;
            }),
            DEGRADED
        );
    }

    #[test]
    fn a_counter_at_zero_or_a_disk_never_read_gives_no_fact() {
        let mut nvme = fine_nvme();
        nvme.attributes = Some(NvmeAttributes {
            percent_used: Some(0),
            media_errors: Some(2),
            ..NvmeAttributes::default()
        });
        assert_eq!(
            facts(&Record::Nvme(nvme.clone())),
            Facts {
                powered_on_hours: Some(8685),
                read_errors: Some(2),
                ..Facts::default()
            }
        );
        nvme.updated = Some(0);
        assert_eq!(facts(&Record::Nvme(nvme)), Facts::default());
        let mut ata = fine_ata();
        ata.powered_on_seconds = Some(0);
        assert_eq!(facts(&Record::Ata(ata)), Facts::default());
    }

    #[test]
    fn the_worst_comes_first() {
        let mut healths = [
            Health::Fine,
            UNREAD,
            PAST_LIFE,
            Health::Failing(FailingReason::InternalErrors),
        ];
        healths.sort_unstable();
        assert_eq!(healths, [DEGRADED, PAST_LIFE, UNREAD, Health::Fine]);
    }
}
