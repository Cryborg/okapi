use std::collections::{BTreeMap, HashMap};
use std::io;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

use super::udisks::{
    ATA, AtaAttribute, BLOCK, COUNT, DESTINATION, DRIVE, DRIVES, GET_MANAGED_OBJECTS, MANAGER,
    MANAGER_OBJECT, NVME, OBJECT, OBJECT_MANAGER, PARTITION, SECTORS, SMART_GET_ATTRIBUTES,
};
use super::*;
use crate::packages::fake_bus;

const SERIAL: &str = "S3R1AL0042";
const UPDATED: u64 = 1_798_554_985;

type Properties = HashMap<&'static str, OwnedValue>;

/// The objects of a fake udisks2.
#[derive(Clone, Default)]
struct Objects(HashMap<OwnedObjectPath, HashMap<&'static str, Properties>>);

fn value<'a>(value: impl Into<Value<'a>>) -> OwnedValue {
    OwnedValue::try_from(value.into()).unwrap()
}

fn path(text: &str) -> OwnedObjectPath {
    OwnedObjectPath::try_from(text).unwrap()
}

fn drive_path(model: &str) -> String {
    format!("{DRIVES}{model}_{SERIAL}")
}

impl Objects {
    fn with(mut self, object: &str, interface: &'static str, properties: Properties) -> Self {
        self.0
            .entry(path(object))
            .or_default()
            .insert(interface, properties);
        self
    }

    /// A drive, and its device `sd<letter>` with a partition.
    fn drive(self, model: &str, letter: char) -> Self {
        let object = drive_path(model);
        let block = |device: &str| {
            Properties::from([
                ("Device", value(format!("/dev/{device}\0").into_bytes())),
                (
                    "Drive",
                    value(ObjectPath::try_from(object.clone()).unwrap()),
                ),
            ])
        };
        let disk = format!("sd{letter}");
        let partition = format!("sd{letter}1");
        self.with(
            &object,
            DRIVE,
            Properties::from([
                ("Id", value(format!("{model}-{SERIAL}"))),
                ("Model", value(model.to_owned())),
                ("Serial", value(SERIAL)),
                ("WWN", value(format!("0x{SERIAL}"))),
                ("Size", value(1_000_u64)),
                ("MediaRemovable", value(false)),
                ("Optical", value(false)),
                ("RotationRate", value(-1_i32)),
            ]),
        )
        .with(
            &format!("/org/freedesktop/UDisks2/block_devices/{partition}"),
            BLOCK,
            block(&partition),
        )
        .with(
            &format!("/org/freedesktop/UDisks2/block_devices/{partition}"),
            PARTITION,
            Properties::new(),
        )
        .with(
            &format!("/org/freedesktop/UDisks2/block_devices/{disk}"),
            BLOCK,
            block(&disk),
        )
    }

    fn ata(self, model: &str, letter: char) -> Self {
        self.drive(model, letter).with(
            &drive_path(model),
            ATA,
            Properties::from([
                ("SmartSupported", value(true)),
                ("SmartEnabled", value(true)),
                ("SmartUpdated", value(UPDATED)),
                ("SmartFailing", value(false)),
                ("SmartSelftestStatus", value("success")),
                ("SmartPowerOnSeconds", value(7200_u64)),
                ("SmartNumAttributesFailing", value(0_i32)),
            ]),
        )
    }

    fn nvme(self, model: &str, letter: char) -> Self {
        self.drive(model, letter).with(
            &drive_path(model),
            NVME,
            Properties::from([
                ("State", value("live")),
                ("SmartUpdated", value(UPDATED)),
                ("SmartCriticalWarning", value(Vec::<String>::new())),
                ("SmartSelftestStatus", value("success")),
                ("SmartPowerOnHours", value(8685_u64)),
            ]),
        )
    }

    fn set(mut self, model: &str, interface: &str, name: &'static str, set: OwnedValue) -> Self {
        self.0
            .get_mut(&path(&drive_path(model)))
            .unwrap()
            .get_mut(interface)
            .unwrap()
            .insert(name, set);
        self
    }
}

fn attribute(name: &str, count: i64, unit: i32) -> AtaAttribute {
    (
        0,
        name.to_owned(),
        0,
        100,
        100,
        10,
        count,
        unit,
        HashMap::new(),
    )
}

/// The attributes of a disk with 6 sectors replaced, among others that say
/// nothing: one udisks2 does not name, one counted in another unit.
fn ata_attributes() -> Vec<AtaAttribute> {
    vec![
        attribute("attribute-197", 9, SECTORS),
        attribute("current-pending-sector", 9, SECTORS + 1),
        attribute("reallocated-sector-count", 6, SECTORS),
        attribute("reported-uncorrect", 2, SECTORS),
        attribute("power-cycle-count", 1250, COUNT),
        attribute("total-lbas-written", 9, 7),
    ]
}

fn nvme_attributes() -> HashMap<&'static str, Value<'static>> {
    HashMap::from([
        ("percent_used", Value::from(13_u8)),
        ("avail_spare", Value::from(100_u8)),
        ("spare_thresh", Value::from(5_u8)),
        ("media_errors", Value::from(0_u64)),
        ("num_err_log_entries", Value::from(77_u64)),
        ("total_data_written", Value::from(52_382_614_016_000_u64)),
        ("power_cycles", Value::from(182_u64)),
    ])
}

/// What a udisks2 with `objects` answers; `attributes` first, when it has
/// its own answer.
fn udisks_with(
    objects: Objects,
    attributes: impl Fn(&zbus::Message) -> Option<Option<zbus::Message>> + Send + 'static,
) -> (Udisks, Receiver<zbus::Message>) {
    let (connection, heard) = fake_bus::serving(move |call| {
        let [_, _, interface, member, _] = fake_bus::addressed(call);
        if member == GET_MANAGED_OBJECTS {
            return fake_bus::reply(call, &(&objects.0,));
        }
        if let Some(answer) = attributes(call) {
            return answer;
        }
        if interface == ATA {
            fake_bus::reply(call, &(ata_attributes(),))
        } else {
            fake_bus::reply(call, &(nvme_attributes(),))
        }
    });
    (Udisks::on(connection), heard)
}

fn udisks(objects: Objects) -> (Udisks, Receiver<zbus::Message>) {
    udisks_with(objects, |_| None)
}

/// The disks of `udisks`, no volume mounted on any.
fn read_from(udisks: &Udisks) -> Result<Vec<Disk>, DiskHealthError> {
    read_with(udisks, BTreeMap::new())
}

fn healths(disks: &[Disk]) -> Vec<(&str, Health)> {
    disks
        .iter()
        .map(|disk| (disk.model.as_str(), disk.health))
        .collect()
}

#[test]
fn udisks2_is_sent_its_two_readings_and_nothing_else() {
    // Invariant 4: udisks2 also formats and erases.
    let elsewhere = "/org/freedesktop/UDisks2/block_devices/sdz";
    let mut objects = Objects::default()
        .ata("Alpha", 'a')
        .nvme("Beta", 'b')
        .drive("Gamma", 'c');
    let alpha = objects.0[&path(&drive_path("Alpha"))].clone();
    objects.0.insert(path(elsewhere), alpha);
    let (udisks, heard) = udisks(objects);
    let disks = read_from(&udisks).unwrap();
    assert_eq!(disks.len(), 3, "the one elsewhere is no drive");
    drop(udisks);
    let calls: Vec<[String; 5]> = heard
        .iter()
        .map(|call| fake_bus::addressed(&call))
        .collect();
    let smart = |model: &str, interface: &str| {
        [
            DESTINATION,
            &drive_path(model),
            interface,
            SMART_GET_ATTRIBUTES,
            "a{sv}",
        ]
        .map(str::to_owned)
    };
    assert_eq!(
        calls[0],
        [DESTINATION, OBJECT, OBJECT_MANAGER, GET_MANAGED_OBJECTS, ""].map(str::to_owned)
    );
    let mut asked = calls[1..].to_vec();
    asked.sort();
    assert_eq!(asked, [smart("Alpha", ATA), smart("Beta", NVME)]);
}

#[test]
fn the_attributes_are_asked_without_any_option() {
    let (udisks, heard) = udisks(Objects::default().ata("Alpha", 'a'));
    read_from(&udisks).unwrap();
    let call = heard.iter().nth(1).unwrap();
    let options: HashMap<String, OwnedValue> = call.body().deserialize().unwrap();
    assert!(options.is_empty(), "{options:?}");
}

#[test]
fn each_disk_is_told_with_its_facts_and_when_it_was_read() {
    let (udisks, _heard) = udisks(Objects::default().ata("Alpha", 'a').nvme("Beta", 'b'));
    let disks = read_with(
        &udisks,
        BTreeMap::from([("sda".to_owned(), vec![VolumeName::System, VolumeName::Home])]),
    )
    .unwrap();
    assert_eq!(
        disks,
        [
            Disk {
                id: DiskId(format!("Alpha-{SERIAL}")),
                model: "Alpha".to_owned(),
                kind: Some(DiskKind::HardDisk),
                volumes: vec![VolumeName::System, VolumeName::Home],
                size: Some(1000),
                health: Health::Fine,
                facts: Facts {
                    powered_on_hours: Some(2),
                    power_cycles: Some(1250),
                    replaced_sectors: Some(6),
                    read_errors: Some(2),
                    ..Facts::default()
                },
                read_at: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(UPDATED)),
            },
            Disk {
                id: DiskId(format!("Beta-{SERIAL}")),
                model: "Beta".to_owned(),
                kind: None,
                volumes: Vec::new(),
                size: Some(1000),
                health: Health::Fine,
                facts: Facts {
                    wear: Some(13),
                    written: Some(52_382_614_016_000),
                    powered_on_hours: Some(8685),
                    ..Facts::default()
                },
                read_at: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(UPDATED)),
            },
        ]
    );
}

#[test]
fn a_disk_is_an_ssd_or_a_hard_disk_only_when_that_is_sure() {
    let turning = |objects: Objects, rate: i32, bus: &str| {
        let (udisks, _heard) = udisks(
            objects
                .set("Alpha", DRIVE, "RotationRate", value(rate))
                .set("Alpha", DRIVE, "ConnectionBus", value(bus.to_owned())),
        );
        read_from(&udisks).unwrap()[0].kind
    };
    let ata = || Objects::default().ata("Alpha", 'a');
    let bare = || Objects::default().drive("Alpha", 'a');
    assert_eq!(turning(ata(), 0, ""), Some(DiskKind::Ssd));
    assert_eq!(turning(ata(), 7200, "usb"), Some(DiskKind::HardDisk));
    assert_eq!(turning(ata(), -1, ""), Some(DiskKind::HardDisk));
    assert_eq!(turning(ata(), -1, "usb"), None, "a case that does not tell");
    assert_eq!(turning(bare(), -1, ""), None, "a virtual disk");
    assert_eq!(turning(bare(), 0, "sdio"), None, "an eMMC chip");
}

#[test]
fn an_nvme_disk_is_known_by_its_device_with_or_without_its_controller() {
    let block = "/org/freedesktop/UDisks2/block_devices/sda";
    let mut objects = Objects::default().drive("Alpha", 'a');
    objects
        .0
        .get_mut(&path(block))
        .unwrap()
        .get_mut(BLOCK)
        .unwrap()
        .insert("Device", value(b"/dev/nvme0n1\0".to_vec()));
    let (udisks, _heard) = udisks(objects);
    assert_eq!(read_from(&udisks).unwrap()[0].kind, Some(DiskKind::NvmeSsd));
}

#[test]
fn sectors_waiting_are_read_of_an_ata_disk() {
    let (udisks, _heard) = udisks_with(Objects::default().ata("Alpha", 'a'), |call| {
        Some(fake_bus::reply(
            call,
            &(vec![attribute("current-pending-sector", 1, SECTORS)],),
        ))
    });
    assert_eq!(
        healths(&read_from(&udisks).unwrap()),
        [("Alpha", Health::Watch(WatchReason::UnreadableData))]
    );
}

#[test]
fn the_worst_disk_comes_first_and_one_unread_leaves_the_others() {
    let objects = Objects::default()
        .nvme("Alpha", 'a')
        .ata("Beta", 'b')
        .nvme("Gamma", 'c')
        .set(
            "Gamma",
            NVME,
            "SmartCriticalWarning",
            value(vec!["spare".to_owned()]),
        );
    let (udisks, _heard) = udisks_with(objects, |call| {
        (fake_bus::addressed(call)[2] == ATA)
            .then(|| fake_bus::error(call, "org.freedesktop.UDisks2.Error.Failed"))
    });
    assert_eq!(
        healths(&read_from(&udisks).unwrap()),
        [
            ("Gamma", Health::Failing(FailingReason::EndOfLife)),
            ("Beta", Health::Unknown(UnknownReason::Unread)),
            ("Alpha", Health::Fine),
        ]
    );
}

#[test]
fn a_disk_never_read_is_asked_nothing_more() {
    let (udisks, heard) = udisks(Objects::default().ata("Alpha", 'a').set(
        "Alpha",
        ATA,
        "SmartUpdated",
        value(0_u64),
    ));
    let disks = read_from(&udisks).unwrap();
    assert_eq!(disks[0].health, Health::Unknown(UnknownReason::Unread));
    assert_eq!(disks[0].read_at, None);
    drop(udisks);
    assert_eq!(heard.iter().count(), 1);
}

#[test]
fn a_property_of_another_type_leaves_the_disk_unknown() {
    let (udisks, _heard) = udisks(Objects::default().nvme("Alpha", 'a').set(
        "Alpha",
        NVME,
        "SmartCriticalWarning",
        value("spare"),
    ));
    assert_eq!(
        read_from(&udisks).unwrap()[0].health,
        Health::Unknown(UnknownReason::Unread)
    );
}

#[test]
fn removable_media_are_left_out_and_a_disk_without_a_record_is_unknown() {
    // Gamma is also an NVMe disk to udisks2 2.9.4, or one in a USB case.
    let (udisks, heard) = udisks(
        Objects::default()
            .drive("Stick", 'a')
            .set("Stick", DRIVE, "MediaRemovable", value(true))
            .ata("Reader", 'b')
            .set("Reader", DRIVE, "MediaRemovable", value(true))
            .set("Reader", DRIVE, "Optical", value(true))
            .drive("Gamma", 'c'),
    );
    assert_eq!(
        healths(&read_from(&udisks).unwrap()),
        [("Gamma", Health::Unknown(UnknownReason::NotGiven))]
    );
    drop(udisks);
    assert_eq!(heard.iter().count(), 1, "nothing asked of the reader");
}

#[test]
fn a_model_is_shown_on_one_line_or_by_its_device() {
    let (udisks, _heard) = udisks(
        Objects::default()
            .drive("Alpha", 'a')
            .set("Alpha", DRIVE, "Model", value(" Al\npha\u{7} \u{1b}[1m "))
            .drive("Beta", 'b')
            .set("Beta", DRIVE, "Model", value("")),
    );
    let models: Vec<_> = read_from(&udisks)
        .unwrap()
        .into_iter()
        .map(|disk| disk.model)
        .collect();
    assert_eq!(models, ["Al pha [1m", "sdb"]);
}

#[test]
fn no_udisks2_is_told_apart_from_a_refusal_and_from_silence() {
    let failing = |answer: fn(&zbus::Message) -> Option<zbus::Message>| {
        let (connection, _heard) = fake_bus::serving(answer);
        read_from(&Udisks::on(connection)).unwrap_err()
    };
    assert!(matches!(
        failing(|call| fake_bus::error(call, "org.freedesktop.DBus.Error.ServiceUnknown")),
        DiskHealthError::Absent
    ));
    assert!(matches!(
        failing(|call| fake_bus::error(call, "org.freedesktop.DBus.Error.AccessDenied")),
        DiskHealthError::Bus(_)
    ));
    assert!(matches!(
        failing(|call| fake_bus::reply(call, &("not a list",))),
        DiskHealthError::Bus(_)
    ));
    let (mute, _heard) = fake_bus::serving_within(Some(Duration::from_millis(100)), |_| None);
    assert!(matches!(
        read_from(&Udisks::on(mute)),
        Err(DiskHealthError::Bus(_))
    ));
}

/// Everything traced while `act` runs, whatever its level.
fn traced(act: impl FnOnce()) -> String {
    #[derive(Clone, Default)]
    struct Kept(Arc<Mutex<Vec<u8>>>);
    impl io::Write for Kept {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let kept = Kept::default();
    let writer = kept.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    // With a single subscriber alive, a trace first met by another test's
    // thread is asked of that thread's, none, and never kept again.
    let _second = tracing::Dispatch::new(tracing_subscriber::registry());
    tracing::subscriber::with_default(subscriber, act);
    let bytes = kept.0.lock().unwrap().clone();
    // Okapi's own: the journal keeps no other crate's.
    String::from_utf8(bytes)
        .unwrap()
        .lines()
        .filter(|line| line.contains("okapi_tools"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn no_trace_holds_what_names_a_disk_among_all() {
    let objects = Objects::default()
        .with(
            MANAGER_OBJECT,
            MANAGER,
            Properties::from([("Version", value("2.10.91"))]),
        )
        .ata("Alpha", 'a')
        .nvme("Beta", 'b')
        .set(
            "Beta",
            NVME,
            "SmartCriticalWarning",
            value(vec!["a_bit_of_tomorrow".to_owned()]),
        )
        .drive("Gamma", 'c');
    let traces = traced(|| {
        let (udisks, _heard) = udisks_with(objects, |call| {
            // As GDBus words it: the object's path, whole.
            (fake_bus::addressed(call)[2] == ATA).then(|| {
                Some(
                    zbus::Message::error(
                        &call.header(),
                        "org.freedesktop.DBus.Error.UnknownMethod",
                    )
                    .unwrap()
                    .build(&format!("No such interface on {}", drive_path("Alpha")))
                    .unwrap(),
                )
            })
        });
        let disks = read_from(&udisks).unwrap();
        tracing::info!(target: "okapi_tools", ?disks, "a caller that traces them");
    });
    for expected in [
        "2.10.91",
        "sda",
        "sdb",
        "sdc",
        "a_bit_of_tomorrow",
        "UnknownMethod",
        "attributes of a disk not read",
    ] {
        assert!(traces.contains(expected), "{expected} in {traces}");
    }
    assert!(!traces.contains(SERIAL), "{traces}");
    assert!(!traces.contains(DRIVES), "{traces}");
}
