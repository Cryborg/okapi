//! The storage history screen in a window: a sandbox's home folder read by
//! the real analysis, its readings kept by the real store, the disk through
//! a stand-in. Never the user's home folder nor their readings.

use std::cell::Cell;
use std::fs;
use std::sync::atomic::AtomicUsize;

use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementQuery};
use okapi_rules::Language;
use okapi_store::{DashboardLayout, DashboardWidget, WidgetSize};
use slint::Model as _;
use slint::platform::Key;

use super::*;
use crate::Screens;
use crate::cleaner::Seams;
use crate::cleaner::tests::{SIDEBAR_STOPS, button, press, seams_never_scanning, shows};
use crate::dashboard::DashboardSeams;
use crate::dashboard::tests::inert as inert_dashboard;
use crate::disk_usage::DiskSeams;
use crate::keyboard_list::KeyboardList;

/// How long a test waits for the screen: a fault fails, it never hangs.
const WAIT: Duration = Duration::from_secs(20);
const MB: u64 = 1_000_000;
/// The disk of the sandboxes: a folder of a tenth of a megabyte is kept, a
/// change of a fifth of one is shown.
const DISK: Space = Space {
    total: 100 * MB,
    available: 40 * MB,
    used: 55 * MB,
};

fn now() -> Timestamp {
    "2026-12-30T15:00:00Z".parse().unwrap()
}

fn today() -> i32 {
    day_number(now(), &TimeZone::UTC)
}

/// Bytes no filesystem makes smaller.
fn noise(length: usize) -> Vec<u8> {
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    (0..length)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state.to_le_bytes()[0]
        })
        .collect()
}

/// Holds the readings where they ask for the space, once told to.
#[derive(Default)]
struct Gate {
    held: AtomicBool,
    /// How many readings came to it.
    reached: AtomicUsize,
}

impl Gate {
    fn pass(&self) {
        self.reached.fetch_add(1, Ordering::SeqCst);
        let started = Instant::now();
        while self.held.load(Ordering::SeqCst) && started.elapsed() < WAIT {
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn hold(&self) {
        self.held.store(true, Ordering::SeqCst);
    }

    fn release(&self) {
        self.held.store(false, Ordering::SeqCst);
    }

    fn reached(&self) -> usize {
        self.reached.load(Ordering::SeqCst)
    }
}

/// A home folder, and where its readings are kept.
struct Sandbox {
    home: tempfile::TempDir,
    state: tempfile::TempDir,
    gate: Arc<Gate>,
    asked: Rc<RefCell<Vec<OpenRequest>>>,
    opens: Rc<Cell<bool>>,
}

impl Sandbox {
    fn new() -> Self {
        let sandbox = Self {
            home: tempfile::tempdir().unwrap(),
            state: tempfile::tempdir().unwrap(),
            gate: Arc::default(),
            asked: Rc::default(),
            opens: Rc::new(Cell::new(true)),
        };
        sandbox.write("large/inner/data", 1_000_000);
        sandbox.write("small/data", 10_000);
        sandbox
    }

    fn write(&self, file: &str, length: usize) {
        let file = self.home().join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, noise(length)).unwrap();
    }

    fn home(&self) -> PathBuf {
        self.home.path().canonicalize().unwrap()
    }

    fn file(&self) -> Option<Vec<u8>> {
        fs::read(StorageHistory::path(self.state.path())).ok()
    }

    fn history(&self) -> StorageHistory {
        StorageHistory::load(self.state.path()).unwrap().unwrap()
    }

    /// Keeps a reading of `days_ago`: the disk's `used`, its home folder's
    /// `folders`, all in megabytes.
    fn kept(&self, days_ago: i32, used: u64, folders: &[(&str, u64)]) {
        StorageHistory::start(self.state.path()).unwrap();
        let space = Space {
            used: used * MB,
            available: 95 * MB - used * MB,
            ..DISK
        };
        let home = folders
            .iter()
            .filter(|(folder, _)| !folder.contains('/'))
            .map(|(_, size)| size * MB)
            .sum();
        let folders = folders
            .iter()
            .map(|(folder, size)| (PathBuf::from(folder), size * MB))
            .collect();
        let reading = Reading::new(today() - days_ago, space, home, true, folders);
        StorageHistory::record(self.state.path(), reading).unwrap();
    }

    fn seams(&self) -> StorageHistorySeams {
        let gate = Arc::clone(&self.gate);
        let asked = Rc::clone(&self.asked);
        let opens = Rc::clone(&self.opens);
        StorageHistorySeams {
            home: Some(self.home()),
            directory: Some(self.state.path().to_owned()),
            space: Arc::new(move |_| {
                gate.pass();
                Ok(DISK)
            }),
            filesystem: Arc::new(|_| Ok(Some("ext4".to_owned()))),
            open: Rc::new(move |request, done| {
                asked.borrow_mut().push(request.clone());
                done(opens.get());
            }),
            now,
            ..inert()
        }
    }

    fn shown(&self) -> Screens {
        shown_with(self.seams(), Language::French)
    }
}

fn seams_over(storage_history: StorageHistorySeams) -> Seams {
    Seams {
        disk: DiskSeams {
            home: storage_history.home.clone(),
            ..seams_never_scanning().disk
        },
        storage_history,
        ..seams_never_scanning()
    }
}

fn shown_with(storage_history: StorageHistorySeams, language: Language) -> Screens {
    let screens = crate::wide_window(seams_over(storage_history), inert_dashboard(), language);
    screens.window.set_page(ui::Page::StorageHistory);
    settle();
    screens
}

fn settle() {
    i_slint_backend_testing::mock_elapsed_time(ANSWER_EVERY);
    slint::platform::update_timers_and_animations();
}

fn page(screens: &Screens) -> ui::StorageHistory<'_> {
    screens.window.global::<ui::StorageHistory>()
}

fn look_until(done: impl Fn() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < WAIT, "never done");
        settle();
        thread::sleep(Duration::from_millis(2));
    }
    settle();
}

fn rests(screens: &Screens) -> bool {
    page(screens).get_reading() != ui::StorageReading::Running
}

/// Waits until no thread of the screen may write any more.
fn threads_gone(screens: &Screens) {
    let writing = Arc::clone(&screens.storage_history.0.borrow().writing);
    // The screen's and this one.
    look_until(|| Arc::strong_count(&writing) == 2);
}

fn click(screens: &Screens, label: &str) {
    button(&screens.window, label).invoke_accessible_default_action();
    settle();
}

fn labels(screens: &Screens, role: AccessibleRole) -> Vec<String> {
    ElementQuery::from_root(&screens.window)
        .match_accessible_role(role)
        .find_all()
        .iter()
        .filter_map(ElementHandle::accessible_label)
        .map(|label| label.to_string())
        .collect()
}

fn spoken_lines(screens: &Screens) -> Vec<String> {
    labels(screens, AccessibleRole::ListItem)
}

fn analyze_home(screens: &Screens) {
    screens.window.set_page(ui::Page::DiskUsage);
    settle();
    let disk = screens.window.global::<ui::DiskUsage>();
    disk.invoke_analyze_home();
    look_until(|| {
        i_slint_backend_testing::mock_elapsed_time(crate::disk_usage::READ_EVERY);
        disk.get_step() == ui::DiskStep::Result
    });
}

#[test]
fn nothing_is_read_or_written_before_the_user_starts() {
    let sandbox = Sandbox::new();
    let screens = sandbox.shown();
    assert_eq!(page(&screens).get_step(), ui::StorageStep::Start);
    analyze_home(&screens);
    threads_gone(&screens);
    assert_eq!(sandbox.gate.reached(), 0);
    assert_eq!(fs::read_dir(sandbox.state.path()).unwrap().count(), 0);
}

#[test]
fn starting_takes_a_first_reading_of_the_home_folder() {
    let sandbox = Sandbox::new();
    let screens = sandbox.shown();
    sandbox.gate.hold();
    // With the keyboard, past the sidebar.
    for _ in 0..=SIDEBAR_STOPS {
        press(&screens.window, Key::Tab);
    }
    press(&screens.window, Key::Return);
    settle();
    assert_eq!(page(&screens).get_step(), ui::StorageStep::Starting);
    button(&screens.window, "Relevé en cours");
    sandbox.gate.release();
    look_until(|| page(&screens).get_step() == ui::StorageStep::Followed);
    let last = sandbox.history().last().unwrap();
    assert_eq!((last.day, last.space), (today(), DISK));
    assert!(last.home >= MB, "{}", last.home);
    let folders = sandbox.history();
    assert_eq!(folders.largest_folders()[0].0, "large");
    assert!(shows(
        &screens.window,
        "Prochain relevé vers le 6 janvier 2027"
    ));
    // The button that had the keyboard is gone: the next one takes it.
    press(&screens.window, Key::Return);
    settle();
    look_until(|| rests(&screens));
    assert_eq!(sandbox.gate.reached(), 2);
}

#[test]
fn the_space_is_read_after_the_analysis() {
    let sandbox = Sandbox::new();
    let late = sandbox.home().join("late");
    let screens = shown_with(
        StorageHistorySeams {
            space: Arc::new(move |_| {
                fs::write(&late, noise(5_000_000)).unwrap();
                Ok(DISK)
            }),
            ..sandbox.seams()
        },
        Language::French,
    );
    click(&screens, "Commencer le suivi");
    look_until(|| page(&screens).get_step() == ui::StorageStep::Followed);
    assert!(sandbox.home().join("late").exists());
    assert!(sandbox.history().last().unwrap().home < 5 * MB);
}

#[test]
fn a_whole_analysis_of_the_home_folder_is_a_reading() {
    let sandbox = Sandbox::new();
    sandbox.kept(8, 50, &[("large", 1)]);
    let screens = sandbox.shown();
    analyze_home(&screens);
    look_until(|| sandbox.history().len() == 2);
    threads_gone(&screens);
    assert_eq!(sandbox.gate.reached(), 1, "once");
    assert_eq!(sandbox.history().last().unwrap().day, today());
    // Heard by the page, which says nothing of how it went.
    look_until(|| page(&screens).get_compared());
    assert_eq!(page(&screens).get_reading(), ui::StorageReading::Idle);
}

/// Analyzes again the folder `small` of `sandbox` alone, which has grown since
/// the analysis `screens` shows.
fn analyze_small_again(sandbox: &Sandbox, screens: &Screens) {
    let disk = screens.window.global::<ui::DiskUsage>();
    let names = || -> Vec<String> {
        i_slint_backend_testing::mock_elapsed_time(crate::disk_usage::READ_EVERY);
        disk.get_lines()
            .iter()
            .map(|line| line.name.to_string())
            .collect()
    };
    let small = names().iter().position(|name| name == "small").unwrap();
    disk.invoke_enter(i32::try_from(small).unwrap());
    look_until(|| names() == ["data"]);
    sandbox.write("small/more", 3_000_000);
    click(screens, "Réanalyser ce dossier");
    look_until(|| names() == ["more", "data"]);
    threads_gone(screens);
}

/// Analyzes the home folder, a second reading.
fn read_by_an_analysis(sandbox: &Sandbox, screens: &Screens) {
    analyze_home(screens);
    look_until(|| sandbox.history().len() == 2);
    threads_gone(screens);
}

#[test]
fn a_folder_analyzed_again_is_no_reading() {
    let sandbox = Sandbox::new();
    sandbox.kept(8, 50, &[("large", 1)]);
    let screens = sandbox.shown();
    read_by_an_analysis(&sandbox, &screens);
    let before = sandbox.file();
    analyze_small_again(&sandbox, &screens);
    assert_eq!(sandbox.gate.reached(), 1);
    assert_eq!(sandbox.file(), before, "to the byte");
}

#[test]
fn two_readings_at_once_never_write_together() {
    let sandbox = Sandbox::new();
    sandbox.kept(8, 50, &[("large", 1)]);
    let before = sandbox.file();
    let screens = sandbox.shown();
    let writing = Arc::clone(&screens.storage_history.0.borrow().writing);
    let another_writes = lock(&writing);
    click(&screens, "Relever maintenant");
    analyze_home(&screens);
    look_until(|| sandbox.gate.reached() == 2);
    let started = Instant::now();
    while started.elapsed() < Duration::from_millis(200) {
        assert_eq!(sandbox.file(), before, "written while another writes");
        thread::sleep(Duration::from_millis(5));
    }
    drop(another_writes);
    drop(writing);
    look_until(|| rests(&screens));
    threads_gone(&screens);
    // Neither written over the other.
    assert_eq!(sandbox.history().len(), 3);
    look_until(|| page(&screens).get_readings() == 3);
}

#[test]
fn stopping_a_reading_leaves_the_file_as_it_was() {
    let sandbox = Sandbox::new();
    sandbox.kept(8, 50, &[("large", 1)]);
    let before = sandbox.file();
    let screens = sandbox.shown();
    sandbox.gate.hold();
    click(&screens, "Relever maintenant");
    assert!(shows(&screens.window, "Relevé en cours"));
    look_until(|| sandbox.gate.reached() == 1);
    click(&screens, "Arrêter");
    assert_eq!(page(&screens).get_reading(), ui::StorageReading::Idle);
    assert_eq!(page(&screens).get_step(), ui::StorageStep::Followed);
    sandbox.gate.release();
    threads_gone(&screens);
    assert_eq!(sandbox.file(), before);
}

#[test]
fn closing_during_a_reading_leaves_the_file_as_it_was() {
    let sandbox = Sandbox::new();
    sandbox.kept(8, 50, &[("large", 1)]);
    let before = sandbox.file();
    let screens = sandbox.shown();
    sandbox.gate.hold();
    click(&screens, "Relever maintenant");
    look_until(|| sandbox.gate.reached() == 1);
    screens.storage_history.shut_down();
    sandbox.gate.release();
    threads_gone(&screens);
    assert_eq!(sandbox.file(), before);
}

/// A sandbox whose first reading runs, held after its analysis.
fn first_reading_held() -> (Sandbox, Screens) {
    let sandbox = Sandbox::new();
    let screens = sandbox.shown();
    sandbox.gate.hold();
    click(&screens, "Commencer le suivi");
    look_until(|| sandbox.gate.reached() == 1);
    (sandbox, screens)
}

#[test]
fn stopping_the_first_reading_forgets_the_consent() {
    let (sandbox, screens) = first_reading_held();
    click(&screens, "Arrêter");
    assert_eq!(page(&screens).get_step(), ui::StorageStep::Start);
    sandbox.gate.release();
    threads_gone(&screens);
    assert_eq!(sandbox.file(), None);
}

#[test]
fn closing_during_the_first_reading_keeps_the_consent() {
    let (sandbox, screens) = first_reading_held();
    screens.storage_history.shut_down();
    sandbox.gate.release();
    threads_gone(&screens);
    assert!(sandbox.history().is_empty());
}

/// Okapi started at `now`, in `zone`, over the readings of `sandbox`.
fn launched(sandbox: &Sandbox, now: fn() -> Timestamp, zone: TimeZone) -> Screens {
    let screens = shown_with(
        StorageHistorySeams {
            now,
            zone,
            ..sandbox.seams()
        },
        Language::French,
    );
    screens.storage_history.read_if_due();
    settle();
    screens
}

fn a_week_later() -> Timestamp {
    "2027-01-06T15:00:00Z".parse().unwrap()
}

#[test]
fn a_reading_is_taken_at_launch_from_seven_days_on() {
    type Clock = fn() -> Timestamp;
    let six_days_later = || "2027-01-05T15:00:00Z".parse().unwrap();
    // The night of the seventh day, by the clock on the wall.
    let east = TimeZone::fixed(jiff::tz::offset(10));
    let launches: [(Clock, TimeZone, usize); 3] = [
        (six_days_later, TimeZone::UTC, 0),
        (a_week_later, TimeZone::UTC, 1),
        (six_days_later, east, 1),
    ];
    for (now, zone, taken) in launches {
        // A thread holds a single window.
        let launch = thread::spawn(move || {
            let sandbox = Sandbox::new();
            sandbox.kept(0, 50, &[("large", 1)]);
            let screens = launched(&sandbox, now, zone);
            look_until(|| rests(&screens));
            threads_gone(&screens);
            assert_eq!(sandbox.gate.reached(), taken, "at {}", now());
            assert_eq!(sandbox.history().len(), 1 + taken, "at {}", now());
        });
        launch.join().unwrap();
    }
}

#[test]
fn the_launch_takes_one_reading_only() {
    let sandbox = Sandbox::new();
    sandbox.kept(7, 50, &[("large", 1)]);
    let screens = launched(&sandbox, now, TimeZone::UTC);
    look_until(|| rests(&screens));
    assert_eq!(sandbox.history().len(), 2);
    screens.storage_history.0.borrow_mut().seams.now = a_week_later;
    for page in [ui::Page::Home, ui::Page::StorageHistory] {
        screens.window.set_page(page);
        settle();
    }
    threads_gone(&screens);
    assert_eq!(sandbox.gate.reached(), 1);
}

#[test]
fn without_consent_the_launch_reads_nothing() {
    let sandbox = Sandbox::new();
    let screens = launched(&sandbox, now, TimeZone::UTC);
    assert_eq!(page(&screens).get_step(), ui::StorageStep::Start);
    threads_gone(&screens);
    assert_eq!(sandbox.gate.reached(), 0);
    assert_eq!(fs::read_dir(sandbox.state.path()).unwrap().count(), 0);
}

#[test]
fn an_unreadable_file_is_left_alone_at_launch() {
    let sandbox = Sandbox::new();
    fs::write(StorageHistory::path(sandbox.state.path()), "{").unwrap();
    let screens = launched(&sandbox, now, TimeZone::UTC);
    threads_gone(&screens);
    assert_eq!(sandbox.gate.reached(), 0);
    assert_eq!(sandbox.file().unwrap(), b"{");
}

#[test]
fn a_first_reading_cut_short_starts_again_at_launch() {
    let sandbox = Sandbox::new();
    // What closing during the first reading leaves.
    StorageHistory::start(sandbox.state.path()).unwrap();
    let screens = launched(&sandbox, now, TimeZone::UTC);
    look_until(|| page(&screens).get_step() == ui::StorageStep::Followed);
    assert_eq!(sandbox.history().len(), 1);
}

#[test]
fn closing_during_the_weekly_reading_leaves_the_file_as_it_was() {
    let sandbox = Sandbox::new();
    sandbox.kept(7, 50, &[("large", 1)]);
    let before = sandbox.file();
    sandbox.gate.hold();
    let screens = launched(&sandbox, now, TimeZone::UTC);
    look_until(|| sandbox.gate.reached() == 1);
    assert!(shows(&screens.window, "Relevé en cours"));
    screens.storage_history.shut_down();
    sandbox.gate.release();
    threads_gone(&screens);
    assert_eq!(sandbox.file(), before);
}

#[test]
fn the_weekly_reading_uses_two_threads() {
    let most = NonZeroUsize::new(8).unwrap();
    assert_eq!(Trigger::Launch.threads(most).get(), 2);
    assert_eq!(Trigger::Asked.threads(most), most);
}

#[test]
fn started_without_a_reading_yet_the_page_offers_to_start() {
    let sandbox = Sandbox::new();
    StorageHistory::start(sandbox.state.path()).unwrap();
    let screens = sandbox.shown();
    assert_eq!(page(&screens).get_step(), ui::StorageStep::Start);
}

#[test]
fn before_the_start_the_page_says_what_it_would_do() {
    let sandbox = Sandbox::new();
    let screens = sandbox.shown();
    button(&screens.window, "Commencer le suivi");
    assert!(shows(
        &screens.window,
        "Okapi peut noter une fois par semaine, quand il est ouvert, la taille de vos dossiers. Vous verrez ce qui remplit le disque."
    ));
}

#[test]
fn the_readings_say_what_changed_and_the_curve_each_of_them() {
    let sandbox = Sandbox::new();
    sandbox.kept(100, 48, &[("large", 1), ("Vidéos", 5)]);
    sandbox.kept(0, 55, &[("large", 9), ("Vidéos", 2)]);
    let screens = sandbox.shown();
    assert!(shows(&screens.window, "40 Mo libres sur 100 Mo"));
    assert!(shows(&screens.window, "Relevé le 30 décembre"));
    assert!(shows(
        &screens.window,
        "Ce qui a changé depuis le 21 septembre"
    ));
    assert_eq!(
        spoken_lines(&screens),
        [
            "Disque entier, plus 7 Mo depuis le 21 septembre, 55 Mo aujourd'hui",
            "large, plus 8 Mo depuis le 21 septembre, 9 Mo aujourd'hui",
            "Le reste du disque, plus 2 Mo depuis le 21 septembre, 44 Mo aujourd'hui",
            "Vidéos, moins 3 Mo depuis le 21 septembre, 2 Mo aujourd'hui",
        ]
    );
    let plot = |screens: &Screens| {
        ElementQuery::from_root(&screens.window)
            .match_accessible_role(AccessibleRole::Slider)
            .find_first()
            .unwrap()
    };
    assert_eq!(plot(&screens).accessible_label().unwrap(), "Disque entier");
    assert_eq!(
        plot(&screens).accessible_value().unwrap(),
        "30 décembre, 55 Mo"
    );
    plot(&screens).invoke_accessible_decrement_action();
    settle();
    assert_eq!(
        plot(&screens).accessible_value().unwrap(),
        "21 septembre, 48 Mo"
    );
}

#[test]
fn readings_that_cannot_be_read_can_only_be_erased() {
    let sandbox = Sandbox::new();
    fs::write(StorageHistory::path(sandbox.state.path()), "{").unwrap();
    let screens = sandbox.shown();
    assert!(shows(&screens.window, "Impossible de lire les relevés"));
    click(&screens, "Arrêter le suivi…");
    assert!(shows(&screens.window, "Les relevés seront effacés."));
    click(&screens, "Arrêter et effacer");
    assert_eq!(page(&screens).get_step(), ui::StorageStep::Start);
    assert_eq!(sandbox.file(), None);
}

#[test]
fn nothing_changed_says_so_under_the_disk() {
    let sandbox = Sandbox::new();
    sandbox.kept(8, 55, &[("large", 1)]);
    sandbox.kept(0, 55, &[("large", 1)]);
    let screens = sandbox.shown();
    assert_eq!(spoken_lines(&screens), ["Disque entier, 55 Mo aujourd'hui"]);
    assert!(shows(&screens.window, "Aucun dossier n'a beaucoup changé"));
    // Eight days: no period to choose yet.
    assert!(!page(&screens).get_periods_offered());
}

#[test]
fn a_reading_that_fails_says_so_and_is_tried_again() {
    let sandbox = Sandbox::new();
    sandbox.kept(8, 50, &[("large", 1)]);
    let before = sandbox.file();
    let refuses = Arc::new(AtomicBool::new(true));
    let refusing = Arc::clone(&refuses);
    let screens = shown_with(
        StorageHistorySeams {
            space: Arc::new(move |_| {
                if refusing.load(Ordering::SeqCst) {
                    Err(io::ErrorKind::PermissionDenied.into())
                } else {
                    Ok(DISK)
                }
            }),
            ..sandbox.seams()
        },
        Language::French,
    );
    click(&screens, "Relever maintenant");
    look_until(|| rests(&screens));
    assert!(shows(&screens.window, "Le relevé n'a pas abouti"));
    assert_eq!(sandbox.file(), before);
    refuses.store(false, Ordering::SeqCst);
    click(&screens, "Réessayer");
    assert!(!shows(&screens.window, "Le relevé n'a pas abouti"));
    look_until(|| rests(&screens));
    assert_eq!(sandbox.history().len(), 2);
    button(&screens.window, "Relever maintenant");
}

#[test]
fn a_first_reading_that_fails_says_so_and_is_tried_again() {
    let sandbox = Sandbox::new();
    let refuses = Arc::new(AtomicBool::new(true));
    let refusing = Arc::clone(&refuses);
    let screens = shown_with(
        StorageHistorySeams {
            space: Arc::new(move |_| {
                if refusing.load(Ordering::SeqCst) {
                    Err(io::ErrorKind::PermissionDenied.into())
                } else {
                    Ok(DISK)
                }
            }),
            ..sandbox.seams()
        },
        Language::French,
    );
    click(&screens, "Commencer le suivi");
    look_until(|| rests(&screens));
    assert_eq!(page(&screens).get_step(), ui::StorageStep::Start);
    assert!(shows(&screens.window, "Le relevé n'a pas abouti"));
    refuses.store(false, Ordering::SeqCst);
    click(&screens, "Commencer le suivi");
    look_until(|| page(&screens).get_step() == ui::StorageStep::Followed);
    assert!(!shows(&screens.window, "Le relevé n'a pas abouti"));
}

#[test]
fn a_start_that_cannot_be_written_says_so() {
    let sandbox = Sandbox::new();
    let directory = sandbox.state.path().join("okapi");
    let screens = shown_with(
        StorageHistorySeams {
            directory: Some(directory.clone()),
            ..sandbox.seams()
        },
        Language::French,
    );
    fs::write(directory, "in the way").unwrap();
    click(&screens, "Commencer le suivi");
    look_until(|| rests(&screens));
    assert_eq!(page(&screens).get_step(), ui::StorageStep::Start);
    assert!(shows(&screens.window, "Le relevé n'a pas abouti"));
}

#[test]
fn readings_that_cannot_be_erased_are_said_still_there() {
    let sandbox = Sandbox::new();
    fs::create_dir(StorageHistory::path(sandbox.state.path())).unwrap();
    let screens = sandbox.shown();
    assert_eq!(page(&screens).get_step(), ui::StorageStep::Unreadable);
    click(&screens, "Arrêter le suivi…");
    click(&screens, "Arrêter et effacer");
    assert!(shows(&screens.window, "Impossible d'effacer les relevés"));
    assert!(!page(&screens).get_confirming());
    assert_eq!(page(&screens).get_step(), ui::StorageStep::Unreadable);
}

#[test]
fn a_reading_of_the_disk_usage_screen_takes_the_failure_away() {
    let sandbox = Sandbox::new();
    sandbox.kept(8, 50, &[("large", 1)]);
    let refuses = Arc::new(AtomicBool::new(true));
    let refusing = Arc::clone(&refuses);
    let screens = shown_with(
        StorageHistorySeams {
            space: Arc::new(move |_| {
                if refusing.load(Ordering::SeqCst) {
                    Err(io::ErrorKind::PermissionDenied.into())
                } else {
                    Ok(DISK)
                }
            }),
            ..sandbox.seams()
        },
        Language::French,
    );
    click(&screens, "Relever maintenant");
    look_until(|| page(&screens).get_reading() == ui::StorageReading::Failed);
    refuses.store(false, Ordering::SeqCst);
    analyze_home(&screens);
    look_until(|| page(&screens).get_readings() == 2);
    assert_eq!(page(&screens).get_reading(), ui::StorageReading::Idle);
}

#[test]
fn every_size_marked_is_said_apart_and_exact() {
    const GB: u64 = 1_000_000_000;
    for (volume, least, most) in [
        (1_967 * GB, 1_210 * GB, 1_250 * GB),
        (3_936 * GB, 1_210 * GB, 1_290 * GB),
        (3_936 * GB, 960 * GB, 1_010 * GB),
        (GB * 1_000, 975 * GB, 995 * GB),
        (31 * GB, 20 * GB, 203 * GB / 10),
        (489 * GB, 396 * GB, 414 * GB),
    ] {
        let readings = [(0, Some(least)), (7, Some(most))];
        let series = plot::Series {
            readings: &readings,
            volume,
            full: None,
        };
        let marks = plot::plot(series, 700.0, 200.0).marks;
        assert!(marks.len() > 1);
        for (size, _) in marks {
            let said = short_size(size);
            let unit = match said.unit {
                ui::SizeUnit::Terabyte => 1_000 * GB,
                ui::SizeUnit::Gigabyte => GB,
                other => panic!("{size} said in {other:?}"),
            };
            let tenths = u64::try_from(said.whole * 10 + said.tenths).unwrap();
            assert_eq!(tenths * (unit / 10), size, "on {volume}");
        }
    }
}

#[test]
fn readings_dated_in_the_future_refuse_a_new_one() {
    let sandbox = Sandbox::new();
    sandbox.kept(-10, 50, &[("large", 1)]);
    sandbox.kept(-20, 50, &[("large", 1)]);
    let before = sandbox.file();
    let screens = sandbox.shown();
    click(&screens, "Relever maintenant");
    look_until(|| rests(&screens));
    assert!(shows(&screens.window, "Le relevé n'a pas abouti"));
    assert_eq!(sandbox.file(), before);
}

#[test]
fn stopping_asks_first_and_escape_keeps_everything() {
    let sandbox = Sandbox::new();
    sandbox.kept(8, 50, &[("large", 1)]);
    sandbox.kept(0, 55, &[("large", 1)]);
    let before = sandbox.file();
    let screens = sandbox.shown();
    let ask = || {
        click(&screens, "Plus d'actions");
        ElementHandle::find_by_accessible_label(&screens.window, "Arrêter le suivi…")
            .next()
            .unwrap()
            .invoke_accessible_default_action();
        settle();
        assert!(shows(&screens.window, "Les 2 relevés seront effacés."));
    };
    let asked_no_more = || {
        assert!(!page(&screens).get_confirming());
        assert!(!shows(&screens.window, "Les 2 relevés seront effacés."));
    };
    ask();
    press(&screens.window, Key::Escape);
    settle();
    asked_no_more();
    ask();
    // The focus is on « Annuler ».
    press(&screens.window, Key::Return);
    settle();
    asked_no_more();
    assert_eq!(sandbox.file(), before);

    ask();
    click(&screens, "Arrêter et effacer");
    assert_eq!(sandbox.file(), None);
    assert_eq!(page(&screens).get_step(), ui::StorageStep::Start);
    // And the disk usage screen is no longer heard.
    analyze_home(&screens);
    threads_gone(&screens);
    assert_eq!(sandbox.file(), None);
}

#[test]
fn stopping_erases_even_while_a_reading_runs() {
    let sandbox = Sandbox::new();
    sandbox.kept(8, 50, &[("large", 1)]);
    let screens = sandbox.shown();
    sandbox.gate.hold();
    click(&screens, "Relever maintenant");
    look_until(|| sandbox.gate.reached() == 1);
    page(&screens).invoke_erase();
    sandbox.gate.release();
    threads_gone(&screens);
    assert_eq!(sandbox.file(), None);
    assert_eq!(page(&screens).get_step(), ui::StorageStep::Start);
}

#[test]
fn a_folder_of_the_list_opens_in_the_file_manager() {
    let sandbox = Sandbox::new();
    let gone = [("large", 1), ("gone", 9)];
    sandbox.kept(60, 40, &gone);
    sandbox.kept(0, 55, &[("large", 9), ("large/inner", 5), ("gone", 0)]);
    let screens = sandbox.shown();
    let line = |part, name: &str| {
        let lines = page(&screens).get_lines();
        lines
            .iter()
            .position(|line| line.part == part && line.name.whole == name)
            .map(shown)
            .unwrap()
    };
    let folder = line(ui::StoragePart::RestOfFolder, "large");
    page(&screens).invoke_choose(folder);
    settle();
    click(&screens, "Ouvrir le dossier");
    assert_eq!(sandbox.asked.borrow()[0].path, sandbox.home().join("large"));
    assert!(sandbox.asked.borrow()[0].folder);
    sandbox.opens.set(false);
    click(&screens, "Ouvrir le dossier");
    assert!(shows(
        &screens.window,
        "Le gestionnaire de fichiers n'a pas pu s'ouvrir."
    ));
    // Not there any more, nor a folder: nothing to open.
    for (part, name) in [
        (ui::StoragePart::Folder, "gone"),
        (ui::StoragePart::Disk, ""),
    ] {
        page(&screens).invoke_choose(line(part, name));
        settle();
        assert!(!shows(&screens.window, "Ouvrir le dossier"), "{name}");
    }
}

#[test]
fn another_line_chosen_forgets_the_folder_still_opening() {
    let sandbox = Sandbox::new();
    sandbox.kept(8, 50, &[("large", 1), ("small", 1)]);
    sandbox.kept(0, 55, &[("large", 3), ("small", 2)]);
    let answers = Rc::new(RefCell::new(Vec::new()));
    let held = Rc::clone(&answers);
    let screens = shown_with(
        StorageHistorySeams {
            open: Rc::new(move |_, done| held.borrow_mut().push(done)),
            ..sandbox.seams()
        },
        Language::French,
    );
    let line = |name: &str| {
        let lines = page(&screens).get_lines();
        lines
            .iter()
            .position(|line| line.name.whole == name)
            .map(shown)
            .unwrap()
    };
    page(&screens).invoke_choose(line("large"));
    settle();
    click(&screens, "Ouvrir le dossier");
    assert!(page(&screens).get_opening());
    page(&screens).invoke_choose(line("small"));
    settle();
    assert!(!page(&screens).get_opening());
    let late = answers.borrow_mut().pop().unwrap();
    late(false);
    settle();
    assert!(!page(&screens).get_open_refused());
}

#[test]
fn the_line_chosen_stays_from_a_period_to_the_next_while_it_is_there() {
    let sandbox = Sandbox::new();
    sandbox.kept(100, 40, &[("early", 1), ("both", 1)]);
    sandbox.kept(40, 45, &[("early", 5), ("both", 3)]);
    sandbox.kept(0, 50, &[("early", 5), ("both", 6)]);
    let screens = sandbox.shown();
    let chosen = || {
        let page = page(&screens);
        let index = usize::try_from(page.get_chosen()).unwrap();
        assert_eq!(page.get_current(), page.get_chosen());
        let line = page.get_lines().row_data(index).unwrap();
        (line.part, line.name.whole.to_string())
    };
    let choose = |name: &str| {
        let lines = page(&screens).get_lines();
        let index = lines.iter().position(|line| line.name.whole == name);
        page(&screens).invoke_choose(shown(index.unwrap()));
        settle();
    };
    assert_eq!(chosen().0, ui::StoragePart::Disk);
    choose("both");
    assert_eq!(page(&screens).get_points().row_count(), 3);
    page(&screens).invoke_choose_period(0);
    assert_eq!(chosen(), (ui::StoragePart::Folder, "both".to_owned()));
    assert_eq!(page(&screens).get_points().row_count(), 2);
    page(&screens).invoke_choose_period(1);
    choose("early");
    page(&screens).invoke_choose_period(0);
    assert_eq!(chosen().0, ui::StoragePart::Disk);
}

#[test]
fn the_pointer_and_the_arrows_go_from_a_reading_to_the_next() {
    let sandbox = Sandbox::new();
    for (days_ago, used) in [(21, 40), (14, 45), (7, 50), (0, 55)] {
        sandbox.kept(days_ago, used, &[("large", 1)]);
    }
    let screens = sandbox.shown();
    let page = page(&screens);
    let places: Vec<f32> = page.get_points().iter().map(|point| point.x).collect();
    assert_eq!(places.len(), 4);
    assert!(places[3] > 0.0, "drawn in the room of the page");
    page.invoke_point_at(places[1] + 3.0);
    assert_eq!(page.get_pointed(), 1);
    page.invoke_point_at(-50.0);
    assert_eq!(page.get_pointed(), 0);
    page.set_pointed(-1);
    // Tab reaches the curve: from its last reading, back.
    let reached = (0..100).any(|_| {
        press(&screens.window, Key::Tab);
        press(&screens.window, Key::LeftArrow);
        settle();
        page.get_pointed() == 2
    });
    assert!(reached);
    press(&screens.window, Key::Home);
    assert_eq!(page.get_pointed(), 0);
    press(&screens.window, Key::RightArrow);
    assert_eq!(page.get_pointed(), 1);
    press(&screens.window, Key::Tab);
    settle();
    assert_eq!(page.get_pointed(), -1);
}

#[test]
fn a_name_cut_short_is_said_whole_with_the_focus() {
    let sandbox = Sandbox::new();
    let long = "enregistrements-".repeat(12);
    sandbox.kept(8, 40, &[(&long, 1)]);
    sandbox.kept(0, 50, &[(&long, 9)]);
    let screens = sandbox.shown();
    let tips = || ElementHandle::find_by_element_type_name(&screens.window, "NameTip").count();
    assert_eq!(tips(), 0);
    let shown_whole = (0..100).any(|_| {
        press(&screens.window, Key::Tab);
        press(&screens.window, Key::DownArrow);
        settle();
        tips() == 1
    });
    assert!(shown_whole);
}

#[test]
fn the_line_of_the_keyboard_stays_in_view() {
    let sandbox = Sandbox::new();
    let names: Vec<String> = (0..60).map(|index| format!("folder-{index:02}")).collect();
    let of = |size: fn(u64) -> u64| {
        (0..)
            .zip(&names)
            .map(|(index, name)| (name.as_str(), size(index)))
            .collect::<Vec<_>>()
    };
    sandbox.kept(8, 40, &of(|_| 1));
    // Each more than the next: in the order of their names.
    sandbox.kept(0, 50, &of(|index| 80 - index));
    let screens = sandbox.shown();
    let list = KeyboardList {
        window: &screens.window,
        view: "StorageLines::view",
        lines: spoken_count(&screens),
        words: &|line| match line {
            0 => "Disque entier".to_owned(),
            line => {
                let lines = page(&screens).get_lines();
                let line = lines.row_data(line).unwrap();
                match line.part {
                    ui::StoragePart::RestOfDisk => "Le reste du disque".to_owned(),
                    ui::StoragePart::RestOfHome => "Le reste du dossier personnel".to_owned(),
                    _ => line.name.whole.to_string(),
                }
            }
        },
    };
    list.focus_with_tab();
    list.keeps_the_line_of_the_keyboard_in_view();
    list.says_the_place_of_each_line();
}

fn spoken_count(screens: &Screens) -> usize {
    page(screens).get_lines().row_count()
}

#[test]
fn the_page_speaks_english() {
    let sandbox = Sandbox::new();
    sandbox.kept(100, 48, &[("large", 1)]);
    sandbox.kept(0, 55, &[("large", 9)]);
    let screens = shown_with(sandbox.seams(), Language::English);
    assert!(shows(&screens.window, "Disk history"));
    assert_eq!(
        spoken_lines(&screens)[1],
        "large, up 8 MB since 21 September, 9 MB today"
    );
    button(&screens.window, "Take a reading now");
}

#[test]
fn the_space_of_a_disk_is_told_in_round_units() {
    let told = |bytes| {
        let size = round_size(bytes);
        (size.whole, size.has_tenths.then_some(size.tenths))
    };
    assert_eq!(told(414_200_000_000), (414, None));
    assert_eq!(told(38_700_000_000), (39, None));
    assert_eq!(told(9_600_000_000), (9, Some(6)));
}

/// The Home page over `sandbox`, showing the folders widget alone, at `size`.
fn home_of(sandbox: &Sandbox, size: WidgetSize) -> (Screens, tempfile::TempDir) {
    let layout = tempfile::tempdir().unwrap();
    DashboardLayout {
        widgets: vec![DashboardWidget {
            kind: "folders".to_owned(),
            size,
        }],
    }
    .save(layout.path())
    .unwrap();
    let home = DashboardSeams {
        config_directory: Some(layout.path().to_owned()),
        ..inert_dashboard()
    };
    let screens = crate::wide_window(seams_over(sandbox.seams()), home, Language::French);
    (screens, layout)
}

/// What the folders widget says of itself to a screen reader.
fn widget_said(screens: &Screens) -> String {
    ElementHandle::find_by_accessible_label(&screens.window, "Plus gros dossiers")
        .find(|element| element.accessible_role() == Some(AccessibleRole::Groupbox))
        .unwrap()
        .accessible_description()
        .unwrap_or_default()
        .to_string()
}

#[test]
fn the_folders_widget_shows_the_last_reading_with_its_date() {
    let folders = [
        ("d", 5),
        ("large", 9),
        ("large/inner", 8),
        ("b", 7),
        ("c", 6),
        ("e", 4),
        ("f", 3),
        ("g", 2),
        ("h", 2),
        ("i", 1),
    ];
    let three = "29 décembre : large 9 Mo, b 7 Mo, c 6 Mo";
    let eight = format!("{three}, d 5 Mo, e 4 Mo, f 3 Mo, g 2 Mo, h 2 Mo");
    for (size, listed, said) in [
        (WidgetSize::Small, 3, three.to_owned()),
        (WidgetSize::Tall, 8, eight),
    ] {
        // A thread holds a single window.
        let shown = thread::spawn(move || {
            let sandbox = Sandbox::new();
            sandbox.kept(9, 50, &[("before", 20)]);
            sandbox.kept(1, 50, &folders);
            let (screens, _layout) = home_of(&sandbox, size);
            assert_eq!(widget_said(&screens), said);
            let lines = ElementHandle::find_by_element_type_name(&screens.window, "FolderLine");
            assert_eq!(lines.count(), listed);
            click(&screens, "Voir l'espace disque");
            assert_eq!(screens.window.get_page(), ui::Page::DiskUsage);
            let disk = screens.window.global::<ui::DiskUsage>();
            assert_eq!(disk.get_step(), ui::DiskStep::Start, "nothing analyzed");
        });
        shown.join().unwrap();
    }
}

#[test]
fn it_reads_nothing_and_starts_nothing_by_itself() {
    let sandbox = Sandbox::new();
    let screens = sandbox.shown();
    screens.window.set_page(ui::Page::Home);
    screens
        .window
        .global::<ui::Dashboard>()
        .invoke_add(ui::WidgetKind::Folders);
    settle();
    assert_eq!(widget_said(&screens), "Aucun relevé");
    threads_gone(&screens);
    assert_eq!(sandbox.gate.reached(), 0);
    assert_eq!(fs::read_dir(sandbox.state.path()).unwrap().count(), 0);
}

#[test]
fn without_consent_its_button_leads_to_the_screen_that_asks() {
    let sandbox = Sandbox::new();
    let (screens, _layout) = home_of(&sandbox, WidgetSize::Small);
    click(&screens, "Commencer le suivi");
    assert_eq!(screens.window.get_page(), ui::Page::StorageHistory);
    assert_eq!(page(&screens).get_step(), ui::StorageStep::Start);
    threads_gone(&screens);
    assert_eq!(sandbox.file(), None);
}

#[test]
fn readings_erased_leave_no_folder_on_the_home_page() {
    let sandbox = Sandbox::new();
    sandbox.kept(1, 50, &[("large", 9)]);
    let (screens, _layout) = home_of(&sandbox, WidgetSize::Small);
    assert_eq!(widget_said(&screens), "29 décembre : large 9 Mo");
    page(&screens).invoke_erase();
    settle();
    assert_eq!(widget_said(&screens), "Aucun relevé");
}

#[test]
fn an_unreadable_file_is_said() {
    let sandbox = Sandbox::new();
    fs::write(StorageHistory::path(sandbox.state.path()), "{").unwrap();
    let (screens, _layout) = home_of(&sandbox, WidgetSize::Small);
    assert_eq!(widget_said(&screens), "Impossible de lire les relevés");
    click(&screens, "Voir l'évolution du disque");
    assert_eq!(screens.window.get_page(), ui::Page::StorageHistory);
}

#[test]
fn the_widget_waits_for_the_first_reading_then_shows_it() {
    let sandbox = Sandbox::new();
    StorageHistory::start(sandbox.state.path()).unwrap();
    sandbox.gate.hold();
    let (screens, _layout) = home_of(&sandbox, WidgetSize::Small);
    screens.storage_history.read_if_due();
    settle();
    assert_eq!(widget_said(&screens), "Lecture en cours");
    sandbox.gate.release();
    look_until(|| rests(&screens));
    let said = widget_said(&screens);
    assert!(said.starts_with("30 décembre : large 1"), "{said}");
}

#[test]
fn a_folder_analyzed_again_does_not_change_it() {
    let sandbox = Sandbox::new();
    sandbox.kept(8, 50, &[("large", 1)]);
    let (screens, _layout) = home_of(&sandbox, WidgetSize::Small);
    let kept = widget_said(&screens);
    read_by_an_analysis(&sandbox, &screens);
    screens.window.set_page(ui::Page::Home);
    settle();
    let analyzed = widget_said(&screens);
    assert_ne!(analyzed, kept, "the whole analysis is a reading");
    screens.window.set_page(ui::Page::DiskUsage);
    settle();
    analyze_small_again(&sandbox, &screens);
    screens.window.set_page(ui::Page::Home);
    settle();
    assert_eq!(widget_said(&screens), analyzed);
}
