//! udisks2, on the system bus: the disks and what it last read of their
//! health. It can also format and erase: it is sent two requests that only
//! read, fixed here (invariant 4), `GetManagedObjects` and
//! `SmartGetAttributes`, the latter for a drive it has just named. An object
//! path holds the serial number of its disk: neither one nor an error's
//! words, which may quote it, are ever traced.

use std::collections::HashMap;

use zbus::zvariant::{OwnedObjectPath, OwnedValue};

use super::verdict::{self, AtaAttributes, AtaRecord, NvmeAttributes, NvmeRecord, Record};
use super::{DiskId, DiskKind};
use crate::packages::bus;

pub(super) const DESTINATION: &str = "org.freedesktop.UDisks2";
pub(super) const OBJECT: &str = "/org/freedesktop/UDisks2";
pub(super) const OBJECT_MANAGER: &str = "org.freedesktop.DBus.ObjectManager";
pub(super) const GET_MANAGED_OBJECTS: &str = "GetManagedObjects";
pub(super) const SMART_GET_ATTRIBUTES: &str = "SmartGetAttributes";
/// Where every drive is: nothing is asked of an object elsewhere.
pub(super) const DRIVES: &str = "/org/freedesktop/UDisks2/drives/";
pub(super) const MANAGER_OBJECT: &str = "/org/freedesktop/UDisks2/Manager";
pub(super) const MANAGER: &str = "org.freedesktop.UDisks2.Manager";
pub(super) const DRIVE: &str = "org.freedesktop.UDisks2.Drive";
pub(super) const ATA: &str = "org.freedesktop.UDisks2.Drive.Ata";
pub(super) const NVME: &str = "org.freedesktop.UDisks2.NVMe.Controller";
pub(super) const BLOCK: &str = "org.freedesktop.UDisks2.Block";
pub(super) const PARTITION: &str = "org.freedesktop.UDisks2.Partition";
/// The unit of an ATA attribute that is a mere count, and of one in sectors.
pub(super) const COUNT: i32 = 1;
pub(super) const SECTORS: i32 = 3;

type Properties = HashMap<String, OwnedValue>;
type Interfaces = HashMap<String, Properties>;
type Objects = HashMap<OwnedObjectPath, Interfaces>;
/// An ATA attribute: identifier, name, flags, value, worst, threshold, value
/// in its unit, that unit, expansion.
pub(super) type AtaAttribute = (u8, String, u16, i32, i32, i32, i64, i32, Properties);

/// Why the disks were not read.
#[derive(Debug, thiserror::Error)]
pub enum DiskHealthError {
    /// udisks2 is not on this system.
    #[error("no udisks2 on this system")]
    Absent,
    /// The system bus is not reached by a socket.
    #[error("the system bus is not reached by a socket: {0}")]
    Transport(String),
    #[error(transparent)]
    Joining(#[from] bus::JoinError),
    #[error("{}", cause(.0))]
    Bus(#[source] zbus::Error),
}

impl From<zbus::Error> for DiskHealthError {
    fn from(error: zbus::Error) -> Self {
        match &error {
            zbus::Error::MethodError(name, ..) if bus::UNKNOWN_SERVICE.contains(&name.as_str()) => {
                Self::Absent
            }
            _ => Self::Bus(error),
        }
    }
}

/// `error` without the words of a daemon: they may quote an object's path.
fn cause(error: &zbus::Error) -> String {
    match error {
        zbus::Error::MethodError(name, ..) => name.to_string(),
        _ => error.to_string(),
    }
}

/// A drive as udisks2 gives it.
#[derive(Debug)]
pub(super) struct Drive {
    /// Its model and serial number, else its model alone.
    pub id: DiskId,
    pub model: String,
    pub size: Option<u64>,
    /// The name of its device (`nvme0n1`).
    pub device: String,
    pub kind: Option<DiskKind>,
    pub record: Record,
}

#[derive(Debug)]
pub(super) struct Listing {
    pub drives: Vec<Drive>,
    /// With a removable medium.
    pub left_out: usize,
    pub version: Option<String>,
}

/// udisks2, joined on the system bus.
#[derive(Debug)]
pub(super) struct Udisks {
    connection: zbus::Connection,
}

impl Udisks {
    /// Joins the system bus, waiting [`bus::CALL_WAIT`] at most, and as much
    /// for each call.
    pub(super) fn connect() -> Result<Self, DiskHealthError> {
        let address =
            bus::socket_only(zbus::Address::system()?).map_err(DiskHealthError::Transport)?;
        Ok(Self::on(bus::joined(
            address,
            bus::CALL_WAIT,
            Some(bus::CALL_WAIT),
        )?))
    }

    pub(super) fn on(connection: zbus::Connection) -> Self {
        Self { connection }
    }

    pub(super) fn drives(&self) -> Result<Listing, DiskHealthError> {
        let reply = futures_lite::future::block_on(self.connection.call_method(
            Some(DESTINATION),
            OBJECT,
            Some(OBJECT_MANAGER),
            GET_MANAGED_OBJECTS,
            &(),
        ))?;
        let objects: Objects = reply.body().deserialize()?;
        let version = objects
            .iter()
            .find(|(path, _)| path.as_str() == MANAGER_OBJECT)
            .and_then(|(_, interfaces)| interfaces.get(MANAGER))
            .and_then(|manager| property(manager, "Version"));
        let devices = devices(&objects);
        let mut listing = Listing {
            drives: Vec::new(),
            left_out: 0,
            version,
        };
        for (path, interfaces) in &objects {
            let Some(drive) = interfaces.get(DRIVE) else {
                continue;
            };
            if !path.as_str().starts_with(DRIVES) {
                tracing::warn!("a drive out of udisks2's own: left alone");
                continue;
            }
            if property(drive, "MediaRemovable") == Some(true)
                || property(drive, "Optical") == Some(true)
            {
                listing.left_out += 1;
                continue;
            }
            let device = devices.get(path).cloned().unwrap_or_default();
            let model: String = property(drive, "Model").unwrap_or_default();
            listing.drives.push(Drive {
                id: property(drive, "Id")
                    .filter(|id: &String| !id.is_empty())
                    .unwrap_or_else(|| model.clone())
                    .into(),
                model,
                size: property(drive, "Size").filter(|size| *size > 0),
                kind: kind(drive, interfaces.contains_key(ATA), &device),
                record: self.record(path, interfaces, &device),
                device,
            });
        }
        Ok(listing)
    }

    fn record(&self, path: &OwnedObjectPath, interfaces: &Interfaces, device: &str) -> Record {
        if let Some(ata) = interfaces.get(ATA) {
            let updated = property(ata, "SmartUpdated");
            Record::Ata(AtaRecord {
                supported: property(ata, "SmartSupported"),
                enabled: property(ata, "SmartEnabled"),
                updated,
                failing: property(ata, "SmartFailing"),
                self_test: property(ata, "SmartSelftestStatus"),
                powered_on_seconds: property(ata, "SmartPowerOnSeconds"),
                attributes_failing: property(ata, "SmartNumAttributesFailing"),
                // 0 for an SSD, -1 for a hard disk of a speed unknown.
                rotating: interfaces
                    .get(DRIVE)
                    .and_then(|drive| property::<i32>(drive, "RotationRate"))
                    .map(|rate| rate != 0),
                attributes: self
                    .attributes(path, ATA, updated, device)
                    .map(|attributes: Vec<AtaAttribute>| ata_attributes(&attributes)),
            })
        } else if let Some(nvme) = interfaces.get(NVME) {
            let updated = property(nvme, "SmartUpdated");
            let warnings: Option<Vec<String>> = property(nvme, "SmartCriticalWarning");
            for word in warnings.iter().flatten() {
                if !verdict::is_known_warning(word) {
                    tracing::warn!(disk = device, word, "a warning of a disk not known");
                }
            }
            Record::Nvme(NvmeRecord {
                state: property(nvme, "State"),
                updated,
                warnings,
                self_test: property(nvme, "SmartSelftestStatus"),
                powered_on_hours: property(nvme, "SmartPowerOnHours"),
                attributes: self.attributes(path, NVME, updated, device).map(
                    |attributes: Properties| NvmeAttributes {
                        percent_used: property(&attributes, "percent_used"),
                        spare: property(&attributes, "avail_spare"),
                        spare_threshold: property(&attributes, "spare_thresh"),
                        media_errors: property(&attributes, "media_errors"),
                        written: property(&attributes, "total_data_written"),
                    },
                ),
            })
        } else {
            Record::NotGiven
        }
    }

    /// The attributes udisks2 keeps of the drive at `path`, by its
    /// `interface`; nothing is asked of a drive never read, which has none.
    fn attributes<Body>(
        &self,
        path: &OwnedObjectPath,
        interface: &str,
        updated: Option<u64>,
        device: &str,
    ) -> Option<Body>
    where
        Body: serde::de::DeserializeOwned + zbus::zvariant::Type,
    {
        if updated.unwrap_or_default() == 0 {
            return None;
        }
        let options = HashMap::<&str, zbus::zvariant::Value<'_>>::new();
        futures_lite::future::block_on(self.connection.call_method(
            Some(DESTINATION),
            path,
            Some(interface),
            SMART_GET_ATTRIBUTES,
            &(options,),
        ))
        .and_then(|reply| reply.body().deserialize())
        .inspect_err(|error| {
            tracing::warn!(disk = device, error = %cause(error), "attributes of a disk not read");
        })
        .ok()
    }
}

/// What the disk is, when that is sure. The kernel takes any disk that does
/// not tell for a rotating one, of a speed unknown (-1): often so in a USB
/// case, always in a virtual machine.
fn kind(drive: &Properties, ata: bool, device: &str) -> Option<DiskKind> {
    // The controller's interface is only there from udisks2 2.10.
    if device.starts_with("nvme") {
        return Some(DiskKind::NvmeSsd);
    }
    let bus: Option<String> = property(drive, "ConnectionBus");
    match property::<i32>(drive, "RotationRate")? {
        // An SD card or an eMMC chip.
        0 if bus.as_deref() == Some("sdio") => None,
        0 => Some(DiskKind::Ssd),
        1.. => Some(DiskKind::HardDisk),
        _ => (ata && bus.as_deref() != Some("usb")).then_some(DiskKind::HardDisk),
    }
}

/// The name of each drive's own device, not of its partitions.
fn devices(objects: &Objects) -> HashMap<OwnedObjectPath, String> {
    let mut devices = HashMap::<OwnedObjectPath, String>::new();
    for interfaces in objects.values() {
        let Some(block) = interfaces.get(BLOCK) else {
            continue;
        };
        if interfaces.contains_key(PARTITION) {
            continue;
        }
        let (Some(drive), Some(device)) = (
            property::<OwnedObjectPath>(block, "Drive"),
            property::<Vec<u8>>(block, "Device"),
        ) else {
            continue;
        };
        let path = String::from_utf8_lossy(&device);
        let path = path.trim_end_matches('\0');
        let name = path.strip_prefix("/dev/").unwrap_or(path).to_owned();
        // An NVMe disk may have several: always the same one.
        devices
            .entry(drive)
            .and_modify(|kept| {
                if name < *kept {
                    kept.clone_from(&name);
                }
            })
            .or_insert(name);
    }
    devices
}

fn ata_attributes(attributes: &[AtaAttribute]) -> AtaAttributes {
    let counted = |asked: &str, asked_unit: i32| {
        attributes
            .iter()
            .find(|(_, name, .., unit, _)| name == asked && *unit == asked_unit)
            .and_then(|(.., count, _, _)| u64::try_from(*count).ok())
    };
    AtaAttributes {
        reallocated: counted("reallocated-sector-count", SECTORS),
        pending: counted("current-pending-sector", SECTORS),
        uncorrectable: counted("reported-uncorrect", SECTORS),
        power_cycles: counted("power-cycle-count", COUNT),
    }
}

/// The property `name` of `properties`; `None` when absent or, which is
/// traced, of another type.
fn property<T>(properties: &Properties, name: &str) -> Option<T>
where
    T: TryFrom<OwnedValue>,
{
    let value = properties.get(name)?;
    let read = value
        .try_clone()
        .ok()
        .and_then(|value| T::try_from(value).ok());
    if read.is_none() {
        tracing::warn!(
            property = name,
            signature = %value.value_signature(),
            "a property of udisks2 of another type"
        );
    }
    read
}
