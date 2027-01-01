use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use okapi_rules::Language;
use okapi_tools::disk_health::{DiskId, Facts};
use okapi_tools::monitor::VolumeName;
use okapi_tools::packages::bus::JoinError;
use slint::platform::Key;

use super::*;
use crate::cleaner::tests::{SIDEBAR_STOPS, button, labels_read, press, shows, watch_until};

const NOW: SystemTime = SystemTime::UNIX_EPOCH;

/// Seams of a machine without any disk.
pub fn none() -> DiskHealthSeams {
    seams(|| Ok(Vec::new()))
}

/// Seams of a machine whose one disk may fail.
pub fn one_failing() -> DiskHealthSeams {
    seams(|| {
        Ok(vec![disk(
            "Crucial P3",
            Health::Failing(FailingReason::Announced),
        )])
    })
}

fn seams(
    read: impl Fn() -> Result<Vec<Disk>, DiskHealthError> + Send + Sync + 'static,
) -> DiskHealthSeams {
    DiskHealthSeams {
        read: Arc::new(read),
        now: || NOW + 100 * OLD_AFTER,
    }
}

/// A disk read just now, without any fact.
fn disk(model: &str, health: Health) -> Disk {
    Disk {
        id: DiskId::from(format!("{model}-serial")),
        model: model.to_owned(),
        kind: None,
        volumes: Vec::new(),
        size: Some(500_000_000_000),
        health,
        facts: Facts::default(),
        read_at: Some(NOW + 100 * OLD_AFTER),
    }
}

/// A window at the mockup's size, its disk health screen alone bound, on its
/// page, not read yet.
fn opened(seams: DiskHealthSeams, language: Language) -> (ui::AppWindow, DiskHealthScreen) {
    let window = ui::AppWindow::new().unwrap();
    let bundle = match language {
        Language::French => "",
        Language::English => "en",
    };
    slint::select_bundled_translation(bundle).unwrap();
    window
        .window()
        .set_size(slint::PhysicalSize::new(1280, 800));
    let screen = DiskHealthScreen::attach(&window, seams);
    window.set_page(ui::Page::DiskHealth);
    screen.page_shown(ui::Page::DiskHealth);
    slint::platform::update_timers_and_animations();
    (window, screen)
}

pub fn settle(window: &ui::AppWindow, screen: &DiskHealthScreen) {
    watch_until(window, |_| screen.0.borrow().reading.is_none());
}

/// What a screen reader reads of each card shown.
fn cards_of(disks: Vec<Disk>, language: Language) -> Vec<String> {
    let (window, screen) = opened(seams(move || Ok(disks.clone())), language);
    // Tall enough for them all: a card out of view is not in the tree.
    window
        .window()
        .set_size(slint::PhysicalSize::new(1280, 3000));
    settle(&window, &screen);
    cards(&window)
}

fn cards(window: &ui::AppWindow) -> Vec<String> {
    ElementHandle::find_by_element_type_name(window, "DiskCard")
        .filter(|card| card.accessible_role() == Some(AccessibleRole::ListItem))
        .filter_map(|card| card.accessible_label().map(String::from))
        .collect()
}

#[test]
fn each_state_is_said_with_its_reason_and_its_facts_on_one_card() {
    i_slint_backend_testing::init_no_event_loop();
    let worn = Disk {
        kind: Some(DiskKind::NvmeSsd),
        volumes: vec![
            VolumeName::System,
            VolumeName::Home,
            VolumeName::Label("Photos".to_owned()),
            VolumeName::MountPoint("/srv".into()),
        ],
        facts: Facts {
            wear: Some(104),
            written: Some(300_400_000_000_000),
            powered_on_hours: Some(3 * HOURS_PER_YEAR),
            read_errors: Some(2),
            ..Facts::default()
        },
        ..disk("Crucial P3", Health::Failing(FailingReason::EndOfLife))
    };
    let unreadable = Disk {
        kind: Some(DiskKind::HardDisk),
        facts: Facts {
            powered_on_hours: Some(HOURS_PER_YEAR),
            power_cycles: Some(1250),
            replaced_sectors: Some(1),
            ..Facts::default()
        },
        read_at: Some(NOW + 97 * OLD_AFTER),
        ..disk("WDC", Health::Watch(WatchReason::UnreadableData))
    };
    let unknown = Disk {
        size: None,
        ..disk("Seagate", Health::Unknown(UnknownReason::NotGiven))
    };
    let disks = vec![worn, unreadable, unknown, disk("Samsung", Health::Fine)];
    assert_eq!(
        cards_of(disks.clone(), Language::French),
        [
            "Système, Dossier personnel, Photos, /srv, SSD NVMe, Crucial P3, 500 Go, panne possible. Le disque est en fin de vie. Sauvegardez vos données et remplacez-le. Usure : 104 %, 300,4 To écrits, 3 ans de fonctionnement, 2 erreurs de lecture.",
            "WDC, Disque dur, 500 Go, à surveiller. Des données de ce disque sont illisibles. Sauvegardez vos données. 1 an de fonctionnement, 1250 allumages, 1 secteur remplacé. Lu il y a 3 h.",
            "Seagate, inconnu.",
            "Samsung, 500 Go, rien à signaler.",
        ]
    );
    assert_eq!(
        cards_of(disks, Language::English),
        [
            "System, Home folder, Photos, /srv, NVMe SSD, Crucial P3, 500 GB, possible failure. The disk is at the end of its life. Back up your data and replace it. Wear: 104%, 300.4 TB written, 3 years of use, 2 read errors.",
            "WDC, Hard disk, 500 GB, keep an eye on it. Some data on this disk cannot be read. Back up your data. 1 year of use, 1250 start-ups, 1 sector replaced. Read 3 h ago.",
            "Seagate, unknown.",
            "Samsung, 500 GB, nothing to report.",
        ]
    );
}

#[test]
fn every_reason_has_its_words_and_only_a_disk_that_says_nothing_has_none() {
    i_slint_backend_testing::init_no_event_loop();
    let healths = [
        Health::Failing(FailingReason::Announced),
        Health::Failing(FailingReason::ReadOnly),
        Health::Failing(FailingReason::EndOfLife),
        Health::Failing(FailingReason::InternalErrors),
        Health::Watch(WatchReason::UnreadableData),
        Health::Watch(WatchReason::PastPlannedLife),
        Health::Watch(WatchReason::Problem),
        Health::Watch(WatchReason::SelfTestFailed),
        Health::Watch(WatchReason::Temperature),
        Health::Unknown(UnknownReason::TurnedOff),
        Health::Unknown(UnknownReason::NotAnswering),
        Health::Unknown(UnknownReason::Unread),
    ];
    let disks: Vec<Disk> = healths.iter().map(|health| disk("X", *health)).collect();
    let french = cards_of(disks.clone(), Language::French);
    let english = cards_of(disks, Language::English);
    assert_eq!(french.len(), healths.len());
    let mut reasons: Vec<&str> = french
        .iter()
        .map(|card| card.split_once(". ").unwrap().1)
        .collect();
    reasons.sort_unstable();
    reasons.dedup();
    assert_eq!(reasons.len(), healths.len(), "{reasons:?}");
    for (french, english) in french.iter().zip(&english) {
        assert_ne!(
            french.split_once(". ").unwrap().1,
            english.split_once(". ").unwrap().1,
            "not translated"
        );
    }
}

#[test]
fn a_card_is_read_once_whole() {
    i_slint_backend_testing::init_no_event_loop();
    let (window, screen) = opened(
        seams(|| Ok(vec![disk("Samsung", Health::Fine)])),
        Language::French,
    );
    settle(&window, &screen);
    let said: Vec<String> = labels_read(&window)
        .into_iter()
        .filter(|label| label.contains("Samsung") || label.contains("signaler"))
        .collect();
    assert_eq!(said, ["Samsung, 500 Go, rien à signaler."]);
}

#[test]
fn a_reading_is_dated_only_past_an_hour() {
    let read_at = |age: Duration| Disk {
        read_at: Some(NOW + 100 * OLD_AFTER - age),
        ..disk("X", Health::Fine)
    };
    let hours = |age| line(&read_at(age), NOW + 100 * OLD_AFTER).read_hours_ago;
    assert_eq!(hours(Duration::from_mins(10)), 0);
    assert_eq!(hours(OLD_AFTER), 0);
    assert_eq!(hours(OLD_AFTER + Duration::from_secs(1)), 1);
    assert_eq!(hours(Duration::from_mins(200)), 3);
    // A clock set back.
    assert_eq!(line(&read_at(Duration::ZERO), NOW).read_hours_ago, 0);
}

#[test]
fn the_time_powered_on_is_in_the_largest_unit_it_fills() {
    for (hours, said) in [
        (1, (1, ui::DurationUnit::Hours)),
        (23, (23, ui::DurationUnit::Hours)),
        (24, (1, ui::DurationUnit::Days)),
        (729, (30, ui::DurationUnit::Days)),
        (730, (1, ui::DurationUnit::Months)),
        (8685, (11, ui::DurationUnit::Months)),
        (8760, (1, ui::DurationUnit::Years)),
        (30_000, (3, ui::DurationUnit::Years)),
    ] {
        assert_eq!(in_whole_units(hours), said, "{hours}");
    }
}

#[test]
fn what_stands_for_the_disks_says_why_and_what_to_install_only_when_absent() {
    const UNREADABLE: &str = "L'état des disques n'a pas pu être lu.";
    const INSTALL: &str = "Installez le paquet udisks2.";

    i_slint_backend_testing::init_no_event_loop();
    for (answer, unreadable, install) in [
        (
            (|| Err(DiskHealthError::Absent)) as fn() -> Result<Vec<Disk>, DiskHealthError>,
            true,
            true,
        ),
        (
            || {
                Err(DiskHealthError::Joining(JoinError::Transport(
                    "tcp".to_owned(),
                )))
            },
            true,
            false,
        ),
        (|| Ok(Vec::new()), false, false),
    ] {
        let (window, screen) = opened(seams(answer), Language::French);
        settle(&window, &screen);
        assert_eq!(shows(&window, UNREADABLE), unreadable);
        assert_eq!(shows(&window, INSTALL), install);
        assert_eq!(shows(&window, "Aucun disque"), !unreadable);
        assert_eq!(cards(&window), [""; 0]);
    }
}

/// Seams whose readings each wait for the answer the test sends.
fn answered() -> (DiskHealthSeams, mpsc::Sender<Vec<Disk>>) {
    let (answer, answers) = mpsc::channel::<Vec<Disk>>();
    let answers = Mutex::new(answers);
    (
        seams(move || Ok(answers.lock().unwrap().recv().unwrap())),
        answer,
    )
}

#[test]
fn a_wheel_waits_for_the_first_reading_then_each_opening_reads_again_in_silence() {
    const WHEEL: &str = "Lecture en cours";

    i_slint_backend_testing::init_no_event_loop();
    let (seams, answer) = answered();
    let (window, screen) = opened(seams, Language::French);
    assert!(shows(&window, WHEEL));
    answer.send(vec![disk("Samsung", Health::Fine)]).unwrap();
    settle(&window, &screen);
    assert!(!shows(&window, WHEEL));

    screen.page_shown(ui::Page::Home);
    assert!(screen.0.borrow().reading.is_none(), "not read elsewhere");
    screen.page_shown(ui::Page::DiskHealth);
    slint::platform::update_timers_and_animations();
    assert!(!shows(&window, WHEEL));
    assert_eq!(cards(&window), ["Samsung, 500 Go, rien à signaler."]);
    answer
        .send(vec![disk(
            "Samsung",
            Health::Unknown(UnknownReason::NotGiven),
        )])
        .unwrap();
    settle(&window, &screen);
    assert_eq!(cards(&window), ["Samsung, 500 Go, inconnu."]);
}

#[test]
fn a_list_too_long_scrolls_with_the_keyboard() {
    i_slint_backend_testing::init_no_event_loop();
    let (window, screen) = opened(
        seams(|| {
            Ok((0..12)
                .map(|index| disk(&format!("Disque {index}"), Health::Fine))
                .collect())
        }),
        Language::French,
    );
    settle(&window, &screen);
    let list = || {
        ElementHandle::find_by_accessible_label(&window, "Santé des disques")
            .find(|element| element.accessible_role() == Some(AccessibleRole::List))
            .unwrap()
    };
    let top = || {
        ElementHandle::find_by_element_type_name(&window, "DiskCard")
            .next()
            .unwrap()
            .absolute_position()
            .y
    };
    assert!(list().size().height > 0.0);
    let before = top();
    // The list comes after every stop of the sidebar.
    for _ in 0..40 {
        press(&window, Key::Tab);
        press(&window, Key::PageDown);
        slint::platform::update_timers_and_animations();
        if top() < before {
            return;
        }
    }
    panic!("the list never scrolled");
}

/// The Home page, its alerts read from `seams`.
fn home(seams: DiskHealthSeams, language: Language) -> (ui::AppWindow, DiskHealthScreen) {
    let (window, screen) = opened(seams, language);
    settle(&window, &screen);
    go_home(&window, &screen);
    (window, screen)
}

fn go_home(window: &ui::AppWindow, screen: &DiskHealthScreen) {
    window.set_page(ui::Page::Home);
    screen.page_shown(ui::Page::Home);
    slint::platform::update_timers_and_animations();
    settle(window, screen);
}

/// What a screen reader reads of each alert.
fn alerts(window: &ui::AppWindow) -> Vec<String> {
    ElementHandle::find_by_element_type_name(window, "Banner")
        .filter_map(|banner| banner.accessible_label().map(String::from))
        .collect()
}

const ALERT: &str = "Un disque risque de tomber en panne : Crucial P3. Sauvegardez vos données.";

#[test]
fn the_home_page_alerts_only_about_the_disks_that_may_fail() {
    i_slint_backend_testing::init_no_event_loop();
    let disks = || {
        Ok(vec![
            disk("Crucial P3", Health::Failing(FailingReason::EndOfLife)),
            disk("Kingston", Health::Failing(FailingReason::ReadOnly)),
            disk("WDC", Health::Watch(WatchReason::UnreadableData)),
            disk("Seagate", Health::Unknown(UnknownReason::NotGiven)),
            disk("Samsung", Health::Fine),
        ])
    };
    let (window, _screen) = home(seams(disks), Language::French);
    assert_eq!(
        alerts(&window),
        [ALERT, &ALERT.replace("Crucial P3", "Kingston")]
    );
    let (window, _screen) = home(seams(disks), Language::English);
    assert_eq!(
        alerts(&window)[0],
        "A disk may fail soon: Crucial P3. Back up your data."
    );
}

#[test]
fn a_reading_that_fails_says_nothing_on_the_home_page() {
    i_slint_backend_testing::init_no_event_loop();
    let (window, _screen) = home(seams(|| Err(DiskHealthError::Absent)), Language::French);
    assert_eq!(alerts(&window), [""; 0]);
}

#[test]
fn an_alert_hidden_stays_so_for_its_disk_and_its_reason_alone() {
    i_slint_backend_testing::init_no_event_loop();
    let (seams, answer) = answered();
    let failing = |model, reason| disk(model, Health::Failing(reason));
    answer
        .send(vec![
            failing("Crucial P3", FailingReason::EndOfLife),
            failing("Kingston", FailingReason::EndOfLife),
        ])
        .unwrap();
    let (window, screen) = home(seams, Language::French);
    let kept = Rc::new(Cell::new(0));
    let counted = Rc::clone(&kept);
    screen.when_hidden(Rc::new(move || counted.set(counted.get() + 1)));

    // The first "Masquer" is the first alert's.
    button(&window, "Masquer").invoke_accessible_default_action();
    assert_eq!(alerts(&window), [ALERT.replace("Crucial P3", "Kingston")]);
    assert_eq!(kept.get(), 1);

    let again = |disks| {
        answer.send(disks).unwrap();
        screen.read();
        settle(&window, &screen);
        alerts(&window)
    };
    assert_eq!(
        again(vec![failing("Crucial P3", FailingReason::EndOfLife)]),
        [""; 0]
    );
    assert_eq!(
        again(vec![failing("Crucial P3", FailingReason::ReadOnly)]),
        [ALERT]
    );
}

#[test]
fn a_reading_that_fails_leaves_the_alert_of_the_one_before() {
    static ABSENT: AtomicBool = AtomicBool::new(false);

    i_slint_backend_testing::init_no_event_loop();
    let (window, screen) = home(
        seams(|| {
            if ABSENT.load(Ordering::Relaxed) {
                Err(DiskHealthError::Absent)
            } else {
                Ok(vec![disk(
                    "Crucial P3",
                    Health::Failing(FailingReason::Announced),
                )])
            }
        }),
        Language::French,
    );
    ABSENT.store(true, Ordering::Relaxed);
    screen.read();
    settle(&window, &screen);
    assert_eq!(alerts(&window), [ALERT]);
}

#[test]
fn the_last_alert_hidden_with_the_keyboard_leaves_the_focus_on_the_page() {
    i_slint_backend_testing::init_no_event_loop();
    let (window, _screen) = home(one_failing(), Language::French);
    let customized = Rc::new(Cell::new(false));
    let told = Rc::clone(&customized);
    window
        .global::<ui::Dashboard>()
        .on_customize(move |_| told.set(true));
    // The page, "Personnaliser", "Voir", then "Masquer".
    for _ in 0..SIDEBAR_STOPS + 4 {
        press(&window, Key::Tab);
    }
    press(&window, Key::Return);
    slint::platform::update_timers_and_animations();
    assert_eq!(alerts(&window), [""; 0]);
    press(&window, Key::Return);
    assert!(customized.get(), "the focus is on \"Personnaliser\"");
}

#[test]
fn an_alert_leads_to_the_disks() {
    i_slint_backend_testing::init_no_event_loop();
    let (window, _screen) = home(
        seams(|| {
            Ok(vec![disk(
                "Crucial P3",
                Health::Failing(FailingReason::Announced),
            )])
        }),
        Language::French,
    );
    button(&window, "Voir").invoke_accessible_default_action();
    assert_eq!(window.get_page(), ui::Page::DiskHealth);
}

#[test]
fn the_home_page_reads_the_disks_again_only_when_udisks2_has() {
    static MINUTES: AtomicU64 = AtomicU64::new(0);
    static READINGS: AtomicU64 = AtomicU64::new(0);

    i_slint_backend_testing::init_no_event_loop();
    let counting = DiskHealthSeams {
        read: Arc::new(|| {
            READINGS.fetch_add(1, Ordering::Relaxed);
            Ok(Vec::new())
        }),
        now: || NOW + Duration::from_mins(MINUTES.load(Ordering::Relaxed)),
    };
    let (window, screen) = home(counting, Language::French);
    assert_eq!(READINGS.load(Ordering::Relaxed), 1);
    for (minutes, readings) in [(9, 1), (10, 2), (15, 2), (3, 3)] {
        MINUTES.store(minutes, Ordering::Relaxed);
        go_home(&window, &screen);
        assert_eq!(READINGS.load(Ordering::Relaxed), readings, "{minutes}");
    }
}
