//! The downloads screen in a window: a sandbox's downloads folder read by
//! the real engine, what it holds filtered, sorted, checked and moved to a
//! sandbox's trash, the file manager and the trash through stand-ins. No
//! system sets back when an entry last changed: the clock moves forward
//! instead.

use std::cell::Cell;
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::Mutex;
use std::time::Instant;

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use okapi_platform::{PersonalFolder, PersonalKind};
use slint::Model as _;
use slint::platform::Key;

use super::*;
use crate::cleaner::tests::{
    any_box_enabled, button, buttons, defaults, press, seams_never_scanning, shows,
};
use crate::cleaner::{Problem, Seams};
use crate::dashboard::tests::inert;

/// How long a test waits for the screen: a fault fails, it never hangs.
const WAIT: Duration = Duration::from_secs(20);
/// Between two entries, for the clock of the filesystem to tell them apart.
const TICK: Duration = Duration::from_millis(30);

thread_local! {
    static NOW: Cell<Timestamp> = const { Cell::new(Timestamp::UNIX_EPOCH) };
}

fn now() -> Timestamp {
    NOW.get()
}

/// The clock set `days` after `path` last changed, to the nanosecond.
fn set_days_after(path: &Path, days: i64) {
    let status = fs::symlink_metadata(path).unwrap();
    let changed =
        Timestamp::new(status.ctime(), i32::try_from(status.ctime_nsec()).unwrap()).unwrap();
    NOW.set(changed + SignedDuration::from_hours(24 * days));
}

/// What the file manager was asked.
type Asked = Rc<RefCell<Vec<OpenRequest>>>;
type SettingsExclusions = Rc<RefCell<Result<Vec<PathBuf>, Problem>>>;

/// A home folder, its downloads folder, and what the screen reads of them.
struct Sandbox {
    home: tempfile::TempDir,
    /// The folder the session names for downloads.
    named: Arc<Mutex<Option<PathBuf>>>,
    exclusions: SettingsExclusions,
    asked: Asked,
}

impl Sandbox {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let downloads = home.path().canonicalize().unwrap().join("Téléchargements");
        fs::create_dir(&downloads).unwrap();
        fs::create_dir_all(home.path().join(".local/share")).unwrap();
        // Two years on: whatever is written is old.
        NOW.set(Timestamp::now() + SignedDuration::from_hours(24 * 730));
        Self {
            home,
            named: Arc::new(Mutex::new(Some(downloads))),
            exclusions: Rc::new(RefCell::new(Ok(Vec::new()))),
            asked: Rc::default(),
        }
    }

    fn root(&self) -> PathBuf {
        self.home.path().canonicalize().unwrap()
    }

    fn name(&self, folder: Option<PathBuf>) {
        *self.named.lock().unwrap() = folder;
    }

    /// Writes `kilobytes` at `path` in the downloads folder, later than
    /// what was written before.
    fn write(&self, path: &str, kilobytes: usize) -> PathBuf {
        std::thread::sleep(TICK);
        let path = self.root().join("Téléchargements").join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        // Never one byte repeated: a compressing filesystem would count it
        // smaller.
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let content: Vec<u8> = (0..kilobytes * 1024)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state.to_le_bytes()[0]
            })
            .collect();
        fs::write(&path, content).unwrap();
        // What a file takes on disk may be known only once written there.
        fs::File::open(&path).unwrap().sync_all().unwrap();
        path
    }

    fn data(&self) -> PathBuf {
        self.root().join(".local/share")
    }

    fn trashed(&self, name: &str) -> bool {
        self.data().join("Trash/files").join(name).exists()
    }

    fn seams(&self) -> Seams {
        let (data, named) = (self.data(), Arc::clone(&self.named));
        let (asked, read) = (Rc::clone(&self.asked), Rc::clone(&self.exclusions));
        Seams {
            read: Rc::new(move || {
                let exclusions = read.borrow().clone()?;
                Ok(crate::cleaner::Inputs {
                    exclusions,
                    ..defaults()
                })
            }),
            downloads: SearchSeams {
                home: Some(self.root()),
                folders: Arc::new(move |_| {
                    let named = named.lock().unwrap().clone();
                    Ok(named
                        .map(|path| PersonalFolder {
                            kind: PersonalKind::Download,
                            path,
                        })
                        .into_iter()
                        .collect())
                }),
                trash: Arc::new(move || Trash::in_folder(&data)),
                open: Rc::new(move |request, done| {
                    asked.borrow_mut().push(request.clone());
                    done(true);
                }),
                now,
                zone: TimeZone::UTC,
            },
            ..seams_never_scanning()
        }
    }

    /// The window on the screen, its folder read.
    fn shown(&self) -> (ui::AppWindow, DownloadsScreen) {
        on_downloads(self.seams())
    }
}

fn page(window: &ui::AppWindow) -> ui::Downloads<'_> {
    window.global::<ui::Downloads>()
}

fn look() {
    i_slint_backend_testing::mock_elapsed_time(READ_EVERY);
    slint::platform::update_timers_and_animations();
}

fn look_until(window: &ui::AppWindow, done: impl Fn(&ui::Downloads<'_>) -> bool) {
    let started = Instant::now();
    while !done(&page(window)) {
        assert!(
            started.elapsed() < WAIT,
            "never done: {:?}",
            page(window).get_state()
        );
        look();
        std::thread::sleep(Duration::from_millis(5));
    }
    slint::platform::update_timers_and_animations();
}

/// The window just arrived on the page: the reading asked, not ended.
fn arrived(seams: Seams) -> (ui::AppWindow, DownloadsScreen) {
    let crate::Screens {
        window, downloads, ..
    } = crate::wide_window(seams, inert(), Language::French);
    window.set_page(ui::Page::Downloads);
    slint::platform::update_timers_and_animations();
    (window, downloads)
}

fn on_downloads(seams: Seams) -> (ui::AppWindow, DownloadsScreen) {
    let (window, screen) = arrived(seams);
    read(&window);
    (window, screen)
}

/// The reading under way ended.
fn read(window: &ui::AppWindow) {
    look_until(window, |page| {
        page.get_state() != ui::DownloadsState::Reading
    });
}

fn rows(window: &ui::AppWindow) -> Vec<ui::DownloadRow> {
    page(window).get_rows().iter().collect()
}

fn names(window: &ui::AppWindow) -> Vec<String> {
    rows(window)
        .iter()
        .map(|row| row.name.whole.to_string())
        .collect()
}

/// The line of the download `name`.
fn line_of(window: &ui::AppWindow, name: &str) -> i32 {
    let at = names(window).iter().position(|row| row == name);
    i32::try_from(at.unwrap_or_else(|| panic!("no line {name}"))).unwrap()
}

fn toggle(window: &ui::AppWindow, name: &str) {
    page(window).invoke_toggle(line_of(window, name));
}

/// What is chosen, moved to the trash: the receipt shown.
fn moved(window: &ui::AppWindow) {
    page(window).invoke_trash();
    page(window).invoke_confirm();
    look_until(window, |page| {
        page.get_state() == ui::DownloadsState::Receipt
    });
}

fn kept(window: &ui::AppWindow) -> Vec<(String, ui::ReceiptWhy)> {
    page(window)
        .get_kept()
        .iter()
        .map(|kept| (kept.name.whole.to_string(), kept.why))
        .collect()
}

#[test]
fn the_oldest_shows_first_and_nothing_is_checked() {
    let sandbox = Sandbox::new();
    sandbox.write("vieux.pdf", 8);
    sandbox.write("photos/a.jpg", 8);
    sandbox.write("photos/b.jpg", 8);
    sandbox.write("film.mp4.part", 8);
    let (window, _screen) = sandbox.shown();
    assert_eq!(page(&window).get_folder(), "~/Téléchargements");
    assert_eq!(names(&window), ["vieux.pdf", "photos", "film.mp4.part"]);
    let rows = rows(&window);
    assert!(rows.iter().all(|row| !row.checked));
    assert_eq!(page(&window).get_chosen(), 0);
    assert_eq!(
        rows.iter()
            .map(|row| (row.folder, row.entries, row.unfinished))
            .collect::<Vec<_>>(),
        [(false, 0, false), (true, 2, false), (false, 0, true)]
    );
    assert_eq!(rows[0].kind, ui::FileKindShown::Document);
    assert_eq!(
        button(&window, "Mettre à la corbeille").accessible_enabled(),
        Some(false)
    );
}

#[test]
fn a_line_is_read_whole_with_its_box() {
    let sandbox = Sandbox::new();
    let file = sandbox.write("film-de-vacances.mp4.part", 8);
    sandbox.write("photos/a.jpg", 8);
    set_days_after(&file, 40);
    let (window, _screen) = sandbox.shown();
    toggle(&window, "photos");
    let line = |row: usize| {
        ElementHandle::find_by_element_type_name(&window, "DownloadLine")
            .nth(row)
            .unwrap()
    };
    let read = |row| line(row).accessible_label().unwrap().to_string();
    let first = read(0);
    assert!(
        first.starts_with(
            "film-de-vacances.mp4.part, autre, téléchargement inachevé, dernier changement le "
        ),
        "{first}"
    );
    assert!(first.ends_with(", non coché"), "{first}");
    let second = read(1);
    assert!(
        second.starts_with("photos, dossier de 1 élément, dernier changement le "),
        "{second}"
    );
    assert!(
        second.ends_with(" ko, coché") || second.ends_with(" Ko, coché"),
        "{second}"
    );
    assert_eq!(line(0).accessible_checked(), Some(false));
    assert_eq!(line(1).accessible_checked(), Some(true));
    // Its note, below its name, is read once, by its line.
    assert!(!shows(&window, "Téléchargement inachevé"));
}

#[test]
fn an_age_hides_what_is_younger_and_keeps_it_chosen() {
    let sandbox = Sandbox::new();
    let old = sandbox.write("vieux.zip", 8);
    let young = sandbox.write("jeune.zip", 16);
    // A month to the nanosecond for the first, less for the second.
    set_days_after(&old, 30);
    let (window, _screen) = sandbox.shown();
    assert_eq!(names(&window), ["vieux.zip"]);
    assert_eq!(page(&window).get_found(), 2);
    // A week: all that was read.
    page(&window).invoke_filter_age(0);
    assert_eq!(names(&window), ["vieux.zip", "jeune.zip"]);
    toggle(&window, "vieux.zip");
    toggle(&window, "jeune.zip");
    page(&window).invoke_filter_age(1);
    assert_eq!(names(&window), ["vieux.zip"]);
    assert_eq!(page(&window).get_chosen(), 2);
    assert_eq!(page(&window).get_chosen_hidden(), 1);
    slint::platform::update_timers_and_animations();
    assert!(shows(&window, "2 éléments, dont 1 hors du filtre"));
    // All of it hidden, it is still said and may still be moved.
    page(&window).invoke_filter_age(4);
    slint::platform::update_timers_and_animations();
    assert_eq!(rows(&window).len(), 0);
    assert!(shows(&window, "2 éléments, dont 2 hors du filtre"));
    assert_eq!(buttons(&window, "Tout désélectionner"), 1);
    button(&window, "Mettre à la corbeille").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    assert!(shows(&window, "Mettre 2 éléments à la corbeille ?"));
    press(&window, Key::Escape);
    assert!(!page(&window).get_confirming());
    page(&window).invoke_filter_age(1);
    // Said by the confirmation, the largest first, then gone with it.
    page(&window).invoke_trash();
    let confirmed: Vec<(String, bool)> = page(&window)
        .get_confirmed()
        .iter()
        .map(|download| (download.name.whole.to_string(), download.hidden))
        .collect();
    assert_eq!(
        confirmed,
        [
            ("jeune.zip".to_owned(), true),
            ("vieux.zip".to_owned(), false)
        ]
    );
    page(&window).invoke_confirm();
    look_until(&window, |page| {
        page.get_state() == ui::DownloadsState::Receipt
    });
    assert!(!old.exists() && !young.exists());
    assert!(sandbox.trashed("vieux.zip") && sandbox.trashed("jeune.zip"));
    assert_eq!(page(&window).get_moved(), 2);
    assert_eq!(kept(&window).len(), 0);
}

#[test]
fn nothing_that_old_offers_the_newer() {
    let sandbox = Sandbox::new();
    let file = sandbox.write("a.zip", 8);
    set_days_after(&file, 29);
    let (window, _screen) = sandbox.shown();
    assert_eq!(page(&window).get_state(), ui::DownloadsState::Read);
    assert!(shows(
        &window,
        "Rien de plus d'un mois dans Téléchargements"
    ));
    button(&window, "Voir plus récent").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    assert_eq!(names(&window), ["a.zip"]);
    // Read again, the age stays, a box does not.
    page(&window).invoke_toggle(0);
    page(&window).invoke_refresh();
    read(&window);
    assert_eq!(page(&window).get_age(), 0);
    assert_eq!(names(&window), ["a.zip"]);
    assert_eq!(page(&window).get_chosen(), 0);
}

#[test]
fn the_boxes_and_the_focus_follow_their_downloads_whatever_the_order() {
    let sandbox = Sandbox::new();
    // By age: a, b, c. By size: b, c, a.
    sandbox.write("a.zip", 8);
    sandbox.write("b.zip", 64);
    sandbox.write("c.zip", 32);
    let (window, _screen) = sandbox.shown();
    toggle(&window, "a.zip");
    page(&window).set_current(0);
    page(&window).invoke_sort_by(ui::DownloadsSort::Size);
    assert_eq!(names(&window), ["b.zip", "c.zip", "a.zip"]);
    assert_eq!(page(&window).get_current(), 2);
    let checked: Vec<bool> = rows(&window).iter().map(|row| row.checked).collect();
    assert_eq!(checked, [false, false, true]);
    page(&window).invoke_sort_by(ui::DownloadsSort::Size);
    assert_eq!(names(&window), ["a.zip", "c.zip", "b.zip"]);
    page(&window).invoke_sort_by(ui::DownloadsSort::Changed);
    assert_eq!(names(&window), ["a.zip", "b.zip", "c.zip"]);
    // Kept when read again.
    page(&window).invoke_sort_by(ui::DownloadsSort::Changed);
    page(&window).invoke_refresh();
    read(&window);
    assert_eq!(names(&window), ["c.zip", "b.zip", "a.zip"]);
}

#[test]
fn without_a_folder_to_read_the_screen_says_so_and_never_guesses_one() {
    let sandbox = Sandbox::new();
    // What another session would call it: never read instead.
    fs::create_dir(sandbox.root().join("Downloads")).unwrap();
    let above = sandbox.root().parent().unwrap().to_path_buf();
    symlink(&above, sandbox.root().join("lien")).unwrap();
    sandbox.name(None);
    let (window, _screen) = sandbox.shown();
    for named in [
        None,
        Some(sandbox.root().join("absent")),
        Some(sandbox.root()),
        Some(above),
        Some(sandbox.root().join("lien")),
    ] {
        sandbox.name(named.clone());
        page(&window).invoke_refresh();
        read(&window);
        assert_eq!(
            page(&window).get_state(),
            ui::DownloadsState::NoFolder,
            "{named:?}"
        );
        assert!(shows(&window, "Aucun dossier Téléchargements trouvé"));
        assert_eq!(page(&window).get_folder(), "");
        assert_eq!(buttons(&window, "Actualiser"), 0);
    }
    sandbox.name(Some(sandbox.root().join("Téléchargements")));
    button(&window, "Réessayer").invoke_accessible_default_action();
    read(&window);
    assert!(shows(&window, "Rien ne traîne dans Téléchargements"));
}

#[test]
fn an_unreadable_folder_is_told_from_an_absent_one() {
    let sandbox = Sandbox::new();
    let mut seams = sandbox.seams();
    seams.downloads.folders = Arc::new(|_| Err(io::Error::from(io::ErrorKind::PermissionDenied)));
    let (window, _screen) = on_downloads(seams);
    assert_eq!(page(&window).get_state(), ui::DownloadsState::Unreadable);
    assert!(shows(
        &window,
        "Impossible de lire le dossier Téléchargements"
    ));
}

#[test]
fn an_excluded_folder_leads_to_the_settings_and_is_read_on_the_way_back() {
    let sandbox = Sandbox::new();
    sandbox.write("a.zip", 8);
    *sandbox.exclusions.borrow_mut() = Ok(vec![sandbox.root().join("Téléchargements")]);
    let (window, _screen) = sandbox.shown();
    assert_eq!(page(&window).get_state(), ui::DownloadsState::Excluded);
    ElementHandle::find_by_element_type_name(&window, "ResultState")
        .next()
        .unwrap()
        .query_descendants()
        .find_all()
        .into_iter()
        .find(|element| {
            element.accessible_role() == Some(AccessibleRole::Button)
                && element.accessible_label().as_deref() == Some("Réglages")
        })
        .unwrap()
        .invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    assert_eq!(window.get_page(), ui::Page::Settings);
    *sandbox.exclusions.borrow_mut() = Ok(Vec::new());
    window.set_page(ui::Page::Downloads);
    slint::platform::update_timers_and_animations();
    read(&window);
    assert_eq!(names(&window), ["a.zip"]);
    // A list is kept as it was left.
    page(&window).invoke_toggle(0);
    window.set_page(ui::Page::Home);
    slint::platform::update_timers_and_animations();
    window.set_page(ui::Page::Downloads);
    slint::platform::update_timers_and_animations();
    assert_eq!(page(&window).get_state(), ui::DownloadsState::Read);
    assert_eq!(page(&window).get_chosen(), 1);
}

#[test]
fn a_folder_on_another_disk_than_the_trash_lists_nothing_and_opens() {
    let sandbox = Sandbox::new();
    sandbox.write("a.zip", 8);
    // Of the memory's own filesystem, never the sandbox's.
    let elsewhere = tempfile::tempdir_in("/dev/shm").unwrap();
    let device = |path: &Path| fs::metadata(path).unwrap().dev();
    assert_ne!(device(elsewhere.path()), device(&sandbox.root()));
    let bin = elsewhere.path().to_path_buf();
    let mut seams = sandbox.seams();
    seams.downloads.trash = Arc::new(move || Trash::in_folder(&bin));
    let (window, _screen) = on_downloads(seams);
    assert_eq!(page(&window).get_state(), ui::DownloadsState::OtherDisk);
    assert_eq!(rows(&window).len(), 0);
    button(&window, "Ouvrir le dossier").invoke_accessible_default_action();
    let asked = sandbox.asked.borrow();
    assert_eq!(asked[0].path, sandbox.root().join("Téléchargements"));
    assert!(asked[0].folder);
}

#[test]
fn a_reading_can_be_stopped_after_a_moment_or_by_escape() {
    let sandbox = Sandbox::new();
    sandbox.write("a.zip", 8);
    let (release, held) = mpsc::channel::<()>();
    let held = Arc::new(Mutex::new(held));
    let mut seams = sandbox.seams();
    let folders = Arc::clone(&seams.downloads.folders);
    seams.downloads.folders = Arc::new(move |home| {
        held.lock().unwrap().recv().ok();
        folders(home)
    });
    let (window, _screen) = arrived(seams);
    assert!(shows(&window, "Lecture en cours"));
    assert_eq!(buttons(&window, "Arrêter"), 0);
    i_slint_backend_testing::mock_elapsed_time(STOP_AFTER);
    slint::platform::update_timers_and_animations();
    button(&window, "Arrêter").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    assert_eq!(page(&window).get_state(), ui::DownloadsState::Stopped);
    // What the thread finds afterwards is no longer heard.
    release.send(()).unwrap();
    std::thread::sleep(TICK);
    look();
    assert_eq!(page(&window).get_state(), ui::DownloadsState::Stopped);
    button(&window, "Réessayer").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    assert_eq!(page(&window).get_state(), ui::DownloadsState::Reading);
    press(&window, Key::Escape);
    assert_eq!(page(&window).get_state(), ui::DownloadsState::Stopped);
    // The keyboard goes on from there.
    slint::platform::update_timers_and_animations();
    press(&window, Key::Return);
    assert_eq!(page(&window).get_state(), ui::DownloadsState::Reading);
    drop(release);
}

#[test]
fn settings_not_read_start_nothing_and_leave_the_list() {
    let sandbox = Sandbox::new();
    let file = sandbox.write("a.zip", 8);
    *sandbox.exclusions.borrow_mut() = Err(Problem::SettingsUnsaved);
    let (window, _screen) = sandbox.shown();
    assert_eq!(page(&window).get_state(), ui::DownloadsState::Refused);
    assert_eq!(page(&window).get_refused(), ui::ToolRefusal::Unsaved);
    *sandbox.exclusions.borrow_mut() = Ok(Vec::new());
    button(&window, "Actualiser").invoke_accessible_default_action();
    read(&window);
    assert_eq!(page(&window).get_refused(), ui::ToolRefusal::None);
    page(&window).invoke_toggle(0);
    *sandbox.exclusions.borrow_mut() = Err(Problem::SettingsUnsaved);
    // Read again, or moved: refused over the list, which stays.
    page(&window).invoke_refresh();
    assert_eq!(page(&window).get_refused(), ui::ToolRefusal::Unsaved);
    page(&window).invoke_trash();
    page(&window).invoke_confirm();
    assert!(!page(&window).get_trashing());
    assert_eq!(names(&window), ["a.zip"]);
    assert_eq!(page(&window).get_chosen(), 1);
    assert!(file.exists());
}

#[test]
fn the_confirmation_waits_on_cancel_and_escape_closes_it() {
    let sandbox = Sandbox::new();
    let file = sandbox.write("a.zip", 8);
    sandbox.write("b.zip", 8);
    let (window, _screen) = sandbox.shown();
    // Nothing chosen: nothing to confirm.
    page(&window).invoke_trash();
    assert!(!page(&window).get_confirming());
    toggle(&window, "a.zip");
    page(&window).invoke_trash();
    slint::platform::update_timers_and_animations();
    assert!(shows(&window, "Mettre 1 élément à la corbeille ?"));
    // Behind it, frozen: the boxes are said disabled, and change nothing.
    assert!(!any_box_enabled(&window));
    page(&window).invoke_toggle(1);
    page(&window).invoke_deselect_all();
    page(&window).invoke_filter_age(4);
    page(&window).invoke_refresh();
    assert_eq!(page(&window).get_state(), ui::DownloadsState::Read);
    assert_eq!(
        (page(&window).get_chosen(), page(&window).get_age()),
        (1, 1)
    );
    // Enter twice never moves anything: the focus is on « Annuler ».
    press(&window, Key::Return);
    slint::platform::update_timers_and_animations();
    assert!(!page(&window).get_confirming());
    page(&window).invoke_trash();
    slint::platform::update_timers_and_animations();
    press(&window, Key::Escape);
    slint::platform::update_timers_and_animations();
    assert!(!page(&window).get_confirming());
    assert!(!page(&window).get_trashing());
    assert!(any_box_enabled(&window));
    // Built again under the confirmation, the page leaves it the focus.
    page(&window).invoke_trash();
    slint::platform::update_timers_and_animations();
    button(&window, "Accueil").invoke_accessible_default_action();
    button(&window, "Téléchargements").invoke_accessible_default_action();
    press(&window, Key::Return);
    slint::platform::update_timers_and_animations();
    assert!(!page(&window).get_confirming());
    assert!(file.exists());
}

#[test]
fn the_receipt_says_why_each_one_stayed() {
    let sandbox = Sandbox::new();
    let gone = sandbox.write("parti.zip", 8);
    let written = sandbox.write("dossier/fond/écrit.txt", 8);
    let excluded = sandbox.write("exclu.zip", 8);
    sandbox.write("va.zip", 8);
    let (window, _screen) = sandbox.shown();
    for name in ["parti.zip", "dossier", "exclu.zip", "va.zip"] {
        toggle(&window, name);
    }
    std::thread::sleep(TICK);
    fs::remove_file(&gone).unwrap();
    fs::write(&written, "récrit").unwrap();
    *sandbox.exclusions.borrow_mut() = Ok(vec![excluded.clone()]);
    moved(&window);
    assert!(sandbox.trashed("va.zip"));
    assert!(written.exists() && excluded.exists());
    let mut said = kept(&window);
    said.sort_by(|left, right| left.0.cmp(&right.0));
    assert_eq!(
        said,
        [
            ("dossier".to_owned(), ui::ReceiptWhy::Changed),
            ("exclu.zip".to_owned(), ui::ReceiptWhy::Excluded),
            ("parti.zip".to_owned(), ui::ReceiptWhy::Gone),
        ]
    );
    assert!(shows(&window, "dossier, A changé depuis la lecture"));
    assert!(shows(&window, "Restés en place"));
    // The page left and shown again keeps the receipt.
    window.set_page(ui::Page::Home);
    slint::platform::update_timers_and_animations();
    window.set_page(ui::Page::Downloads);
    slint::platform::update_timers_and_animations();
    assert_eq!(page(&window).get_state(), ui::DownloadsState::Receipt);
    // Its only button has the focus, and brings the list back.
    press(&window, Key::Return);
    read(&window);
    assert_eq!(names(&window), ["dossier"]);
}

#[test]
fn while_a_move_runs_nothing_changes_and_closing_waits_for_it() {
    let sandbox = Sandbox::new();
    sandbox.write("a.zip", 8);
    sandbox.write("b.zip", 8);
    let (release, held) = mpsc::channel::<()>();
    let held = Mutex::new(held);
    let mut seams = sandbox.seams();
    let trash = Arc::clone(&seams.downloads.trash);
    seams.downloads.trash = Arc::new(move || {
        held.lock().unwrap().recv().ok();
        trash()
    });
    // The reading opens the trash too: let it.
    release.send(()).unwrap();
    let (window, screen) = on_downloads(seams);
    toggle(&window, "a.zip");
    page(&window).invoke_trash();
    page(&window).invoke_confirm();
    assert!(page(&window).get_trashing());
    page(&window).invoke_toggle(1);
    page(&window).invoke_sort_by(ui::DownloadsSort::Size);
    page(&window).invoke_trash();
    page(&window).invoke_refresh();
    assert_eq!(page(&window).get_state(), ui::DownloadsState::Read);
    assert_eq!(page(&window).get_chosen(), 1);
    assert_eq!(page(&window).get_sort(), ui::DownloadsSort::Changed);
    assert!(!page(&window).get_confirming());
    let later = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        release.send(()).unwrap();
    });
    screen.shut_down();
    assert!(sandbox.trashed("a.zip") && !sandbox.trashed("b.zip"));
    later.join().unwrap();
}

#[test]
fn a_move_that_ends_without_word_no_longer_lists_what_it_may_have_moved() {
    let sandbox = Sandbox::new();
    sandbox.write("a.zip", 8);
    let mut seams = sandbox.seams();
    let trash = Arc::clone(&seams.downloads.trash);
    // The reading opens it, the move breaks.
    let opened = Mutex::new(false);
    seams.downloads.trash = Arc::new(move || {
        let again = std::mem::replace(&mut *opened.lock().unwrap(), true);
        assert!(!again, "the trash broke");
        trash()
    });
    let (window, _screen) = on_downloads(seams);
    page(&window).invoke_toggle(0);
    page(&window).invoke_trash();
    page(&window).invoke_confirm();
    look_until(&window, |page| !page.get_trashing());
    assert_eq!(page(&window).get_refused(), ui::ToolRefusal::Interrupted);
    assert_eq!(page(&window).get_state(), ui::DownloadsState::Refused);
    assert_eq!(rows(&window).len(), 0);
}

#[test]
fn a_trash_that_does_not_open_moves_nothing() {
    let sandbox = Sandbox::new();
    let file = sandbox.write("a.zip", 8);
    let mut seams = sandbox.seams();
    seams.downloads.trash = Arc::new(|| Err(io::Error::other("no trash")));
    let (window, _screen) = on_downloads(seams);
    page(&window).invoke_toggle(0);
    page(&window).invoke_trash();
    page(&window).invoke_confirm();
    look_until(&window, |page| !page.get_trashing());
    assert_eq!(page(&window).get_refused(), ui::ToolRefusal::Trash);
    assert_eq!(page(&window).get_state(), ui::DownloadsState::Read);
    assert!(file.exists());
}

#[test]
fn the_list_answers_the_keyboard_and_opens_what_it_shows() {
    let sandbox = Sandbox::new();
    sandbox.write("a.zip", 8);
    sandbox.write("photos/a.jpg", 8);
    let (window, _screen) = sandbox.shown();
    press(&window, Key::Space);
    assert!(rows(&window)[0].checked);
    press(&window, Key::Return);
    press(&window, Key::DownArrow);
    press(&window, Key::DownArrow);
    assert_eq!(page(&window).get_current(), 1);
    press(&window, Key::Return);
    let asked: Vec<(PathBuf, bool)> = sandbox
        .asked
        .borrow()
        .iter()
        .map(|request| (request.path.clone(), request.folder))
        .collect();
    let folder = sandbox.root().join("Téléchargements");
    assert_eq!(
        asked,
        [(folder.join("a.zip"), false), (folder.join("photos"), true)]
    );
    assert!(
        sandbox
            .asked
            .borrow()
            .iter()
            .all(|request| request.expected.is_some())
    );
    press(&window, Key::Home);
    assert_eq!(page(&window).get_current(), 0);
}

#[test]
fn a_refusal_of_the_file_manager_goes_with_the_focus() {
    let sandbox = Sandbox::new();
    sandbox.write("a.zip", 8);
    sandbox.write("b.zip", 16);
    let mut seams = sandbox.seams();
    seams.downloads.open = Rc::new(|_, done| done(false));
    let (window, _screen) = on_downloads(seams);
    page(&window).invoke_open(0);
    assert!(page(&window).get_open_refused());
    // a moves to the last line, the focus with it: still said.
    page(&window).invoke_sort_by(ui::DownloadsSort::Size);
    assert_eq!(page(&window).get_current(), 1);
    assert!(page(&window).get_open_refused());
    press(&window, Key::UpArrow);
    assert!(!page(&window).get_open_refused());
}

#[test]
fn the_ages_are_chosen_with_the_keyboard() {
    let sandbox = Sandbox::new();
    sandbox.write("a.zip", 8);
    let (window, _screen) = sandbox.shown();
    let open_menu = || {
        ElementHandle::find_by_accessible_label(&window, "Dernier changement")
            .find(|element| element.accessible_role() == Some(AccessibleRole::Combobox))
            .unwrap()
            .invoke_accessible_default_action();
        slint::platform::update_timers_and_animations();
    };
    let press = |key| {
        press(&window, key);
        slint::platform::update_timers_and_animations();
    };
    // Opened on the age set, a month: up is a week.
    open_menu();
    press(Key::UpArrow);
    press(Key::Return);
    assert_eq!(page(&window).get_age(), 0);
    open_menu();
    press(Key::End);
    press(Key::Return);
    assert_eq!(page(&window).get_age(), 4);
    open_menu();
    press(Key::Home);
    press(Key::Escape);
    assert_eq!(page(&window).get_age(), 4);
}

#[test]
fn the_line_of_the_keyboard_stays_in_view() {
    const FILES: usize = 60;
    let sandbox = Sandbox::new();
    for file in 0..FILES {
        sandbox.write(&format!("file{file:02}.zip"), 1);
    }
    let (window, _screen) = sandbox.shown();
    let list = crate::keyboard_list::KeyboardList {
        window: &window,
        view: "DownloadsList::view",
        lines: FILES,
        words: &|line| names(&window)[line].clone(),
    };
    list.keeps_the_line_of_the_keyboard_in_view();
    list.says_the_place_of_each_line();
}
