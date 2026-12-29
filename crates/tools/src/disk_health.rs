//! What each disk says of its own health (SMART), as udisks2 read it last:
//! asked on the system bus, without a password, by two requests that only
//! read ([`udisks`], invariant 4). A state that was not read is unknown,
//! never good ([`verdict`]).

mod udisks;
mod verdict;

use std::time::{Duration, Instant, SystemTime};

pub use udisks::DiskHealthError;
use udisks::{Drive, Udisks};
pub use verdict::{Facts, FailingReason, Health, UnknownReason, WatchReason};

/// Which disk, from one reading to the next: its model and serial number,
/// which no trace may hold.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DiskId(String);

impl DiskId {
    /// To keep in a file of the user's, never to trace.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<String> for DiskId {
    fn from(id: String) -> Self {
        Self(id)
    }
}

impl std::fmt::Debug for DiskId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("DiskId(..)")
    }
}

/// A disk that may keep a health record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disk {
    pub id: DiskId,
    /// On one line, without control characters; its device's name when it
    /// gives no model.
    pub model: String,
    /// In bytes, when known.
    pub size: Option<u64>,
    pub health: Health,
    pub facts: Facts,
    /// When udisks2 read it last, if it ever did.
    pub read_at: Option<SystemTime>,
}

impl Disk {
    fn of(drive: Drive) -> Self {
        let model = one_line(&drive.model);
        Self {
            model: if model.is_empty() {
                drive.device
            } else {
                model
            },
            id: drive.id,
            size: drive.size,
            health: verdict::health(&drive.record),
            facts: verdict::facts(&drive.record),
            read_at: drive.record.updated().and_then(|seconds| {
                SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(seconds))
            }),
        }
    }
}

/// The disks of the machine, the worst first, then by model; those with a
/// removable medium (USB sticks, cards, optical drives) keep no record and
/// are left out. It waits for the bus: call it from a thread.
///
/// # Errors
/// udisks2 absent, or its list not read. A disk whose own record is not
/// read is unknown, beside the others.
pub fn read() -> Result<Vec<Disk>, DiskHealthError> {
    let _span = tracing::info_span!("disk_health").entered();
    Udisks::connect()
        .and_then(|udisks| read_from(&udisks))
        .inspect_err(|error| tracing::warn!(%error, "health of the disks not read"))
}

fn read_from(udisks: &Udisks) -> Result<Vec<Disk>, DiskHealthError> {
    let started = Instant::now();
    let listing = udisks.drives()?;
    let mut disks: Vec<Disk> = listing
        .drives
        .into_iter()
        .map(|drive| {
            let device = drive.device.clone();
            let record = drive.record.clone();
            let disk = Disk::of(drive);
            tracing::info!(
                disk = device,
                health = ?disk.health,
                age = ?disk.read_at.and_then(|at| at.elapsed().ok()),
                ?record,
                "health of a disk"
            );
            disk
        })
        .collect();
    disks.sort_by(|left, right| {
        (left.health, &left.model, &left.id).cmp(&(right.health, &right.model, &right.id))
    });
    tracing::info!(
        elapsed = ?started.elapsed(),
        udisks2 = listing.version,
        disks = disks.len(),
        left_out = listing.left_out,
        "health of the disks read"
    );
    Ok(disks)
}

fn one_line(text: &str) -> String {
    text.split(|character: char| character.is_whitespace() || character.is_control())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests;
