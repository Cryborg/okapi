//! The trash screen in a window: a sandbox's trash read and restored by the
//! real tool, the mounts through a stand-in. Never the user's trash.

use std::fs;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use okapi_platform::{Device, Mount, MountClass, MountList};
use okapi_rules::Language;
use slint::Model as _;
use slint::platform::{Key, PointerEventButton, WindowEvent};

use super::*;
use crate::cleaner::Seams;
use crate::cleaner::tests::{button, press, seams_never_scanning, shows};
use crate::dashboard::tests::inert as inert_dashboard;

/// How long a test waits for the screen: a fault fails, it never hangs.
const WAIT: Duration = Duration::from_secs(20);

/// December 30, 2026, at 15:00.
fn now() -> Timestamp {
    "2026-12-30T15:00:00Z".parse().unwrap()
}

/// A home folder and its trash.
struct Sandbox {
    home: tempfile::TempDir,
}

impl Sandbox {
    fn new() -> Self {
        let sandbox = Self {
            home: tempfile::tempdir().unwrap(),
        };
        for folder in ["files", "info"] {
            fs::create_dir_all(sandbox.trash().join(folder)).unwrap();
        }
        sandbox
    }

    fn root(&self) -> PathBuf {
        self.home.path().canonicalize().unwrap()
    }

    fn trash(&self) -> PathBuf {
        self.root().join(".local/share/Trash")
    }

    /// Puts a file in the trash, from `origin` below the home folder,
    /// deleted at `date`; where it was.
    fn trashed(&self, origin: &str, date: &str) -> PathBuf {
        let origin = self.root().join(origin);
        fs::create_dir_all(origin.parent().unwrap()).unwrap();
        let name = origin.file_name().unwrap().to_str().unwrap();
        fs::write(self.trash().join("files").join(name), name).unwrap();
        fs::write(
            self.trash().join(format!("info/{name}.trashinfo")),
            format!(
                "[Trash Info]\nPath={}\nDeletionDate={date}\n",
                origin.display()
            ),
        )
        .unwrap();
        origin
    }

    /// Puts a file in the trash that nothing says the origin of.
    fn left_by_hand(&self, name: &str) {
        fs::write(self.trash().join("files").join(name), name).unwrap();
    }

    fn seams(&self) -> TrashBinSeams {
        self.seams_with(vec![mount(1, PathBuf::from("/"))])
    }

    fn seams_with(&self, mounts: Vec<Mount>) -> TrashBinSeams {
        let data = self.root().join(".local/share");
        TrashBinSeams {
            home: Some(self.root()),
            read: Arc::new(move || {
                let mounts = MountList {
                    mounts: mounts.clone(),
                    malformed: 0,
                };
                read(&Places::new(
                    data.clone(),
                    Vec::new(),
                    Ok(mounts),
                    TimeZone::UTC,
                )?)
            }),
            restore: Arc::new(restore),
            restore_into: Arc::new(restore_into),
            choose_folder: Rc::new(|_, _| panic!("no folder is asked for")),
            now,
            zone: TimeZone::UTC,
        }
    }

    fn shown(&self) -> (ui::AppWindow, TrashBinScreen) {
        on_trash(self.seams())
    }
}

fn mount(id: u32, mount_point: PathBuf) -> Mount {
    Mount {
        id,
        device: Device {
            major: 8,
            minor: id,
        },
        root: PathBuf::from("/"),
        mount_point,
        filesystem: "ext4".to_owned(),
        source: format!("/dev/sda{id}"),
        class: MountClass::Block,
    }
}

fn page(window: &ui::AppWindow) -> ui::TrashBin<'_> {
    window.global::<ui::TrashBin>()
}

fn look_until(window: &ui::AppWindow, done: impl Fn(&ui::TrashBin<'_>) -> bool) {
    let started = Instant::now();
    while !done(&page(window)) {
        assert!(
            started.elapsed() < WAIT,
            "never done: {:?}",
            page(window).get_state()
        );
        i_slint_backend_testing::mock_elapsed_time(READ_EVERY);
        slint::platform::update_timers_and_animations();
        std::thread::sleep(Duration::from_millis(5));
    }
    slint::platform::update_timers_and_animations();
}

fn show_page(window: &ui::AppWindow, shown: ui::Page) {
    window.set_page(shown);
    slint::platform::update_timers_and_animations();
}

/// The reading under way ended.
fn wait_read(window: &ui::AppWindow) {
    look_until(window, |page| {
        page.get_state() != ui::TrashBinState::Reading
    });
}

fn on_trash(trash_bin: TrashBinSeams) -> (ui::AppWindow, TrashBinScreen) {
    let seams = Seams {
        trash_bin,
        ..seams_never_scanning()
    };
    let crate::Screens {
        window, trash_bin, ..
    } = crate::wide_window(seams, inert_dashboard(), Language::French);
    show_page(&window, ui::Page::TrashBin);
    wait_read(&window);
    (window, trash_bin)
}

fn rows(window: &ui::AppWindow) -> Vec<ui::TrashBinRow> {
    page(window).get_rows().iter().collect()
}

fn names(window: &ui::AppWindow) -> Vec<String> {
    rows(window)
        .iter()
        .map(|row| row.name.whole.to_string())
        .collect()
}

fn checked(window: &ui::AppWindow) -> Vec<String> {
    rows(window)
        .iter()
        .filter(|row| row.checked)
        .map(|row| row.name.whole.to_string())
        .collect()
}

fn toggle(window: &ui::AppWindow, name: &str) {
    let at = names(window).iter().position(|row| row == name);
    page(window).invoke_toggle(shown(at.unwrap_or_else(|| panic!("no line {name}"))));
}

fn search(window: &ui::AppWindow, text: &str) {
    page(window).set_search(text.into());
    page(window).invoke_searched();
    slint::platform::update_timers_and_animations();
}

/// What is checked, restored: its receipt told.
fn restored(window: &ui::AppWindow) {
    button(window, "Restaurer").invoke_accessible_default_action();
    look_until(window, |page| page.get_told() && !page.get_restoring());
}

/// Seams whose restoration waits for a word on the channel.
fn held(seams: &TrashBinSeams) -> (TrashBinSeams, mpsc::Sender<()>) {
    let (release, held) = mpsc::channel::<()>();
    let held = Mutex::new(held);
    let seams = TrashBinSeams {
        restore: Arc::new(move |report, ids| {
            held.lock().unwrap().recv().ok();
            restore(report, ids)
        }),
        ..seams.clone()
    };
    (seams, release)
}

#[test]
fn what_is_restored_leaves_the_list_and_what_stays_says_why() {
    let sandbox = Sandbox::new();
    let back = sandbox.trashed("Documents/a.txt", "2026-12-30T14:00:00");
    let taken = sandbox.trashed("Documents/b.txt", "2026-12-30T13:00:00");
    sandbox.trashed("Documents/c.txt", "2026-12-30T12:00:00");
    let (window, _screen) = sandbox.shown();
    assert_eq!(names(&window), ["a.txt", "b.txt", "c.txt"]);
    assert_eq!(rows(&window)[0].place, "~/Documents");
    assert_eq!(
        button(&window, "Restaurer").accessible_enabled(),
        Some(false),
        "nothing checked"
    );
    fs::write(&taken, "another").unwrap();
    toggle(&window, "a.txt");
    toggle(&window, "b.txt");
    restored(&window);

    assert_eq!(names(&window), ["b.txt", "c.txt"]);
    assert_eq!(rows(&window)[0].why, ui::TrashBinWhy::Taken);
    assert_eq!(rows(&window)[1].why, ui::TrashBinWhy::None);
    assert!(shows(
        &window,
        "1 élément restauré, 1 resté dans la corbeille"
    ));
    assert_eq!(fs::read_to_string(back).unwrap(), "a.txt");
    assert_eq!(fs::read_to_string(taken).unwrap(), "another");

    // Read again: the banner goes, the reason too.
    button(&window, "Actualiser").invoke_accessible_default_action();
    wait_read(&window);
    assert!(!page(&window).get_told());
    assert_eq!(rows(&window)[0].why, ui::TrashBinWhy::None);
}

#[test]
fn a_kept_line_is_unchecked_and_takes_the_focus() {
    let sandbox = Sandbox::new();
    sandbox.trashed("poster.png", "2026-12-30T14:00:00");
    sandbox.trashed("a.txt", "2026-12-30T13:00:00");
    let taken = sandbox.trashed("b.txt", "2026-12-30T12:00:00");
    let (window, _screen) = sandbox.shown();
    fs::write(taken, "another").unwrap();
    toggle(&window, "a.txt");
    toggle(&window, "b.txt");
    // Kept, it would be hidden by the search: the search goes.
    search(&window, "poster");
    assert_eq!(page(&window).get_chosen_hidden(), 2);
    assert!(shows(&window, "2 éléments, dont 2 hors de la recherche"));
    // By the keyboard: the focus is then on the button, not on the list.
    // « Tout cocher », the two headers and « Restaurer dans… » before it.
    for _ in 0..5 {
        press(&window, Key::Tab);
    }
    press(&window, Key::Return);
    look_until(&window, |page| page.get_told() && !page.get_restoring());
    assert_eq!(page(&window).get_search(), "");
    assert_eq!(names(&window), ["poster.png", "b.txt"]);
    assert_eq!(page(&window).get_current(), 1);
    assert_eq!(page(&window).get_chosen(), 0);
    // The list has the keyboard: Space checks that line again.
    press(&window, Key::Space);
    assert_eq!(checked(&window), ["b.txt"]);
}

#[test]
fn all_restored_leaves_the_trash_empty_and_says_how_many() {
    let sandbox = Sandbox::new();
    sandbox.trashed("a.txt", "2026-12-30T14:00:00");
    sandbox.trashed("b.txt", "2026-12-30T13:00:00");
    let (window, _screen) = sandbox.shown();
    page(&window).invoke_toggle_all();
    restored(&window);
    assert_eq!(page(&window).get_state(), ui::TrashBinState::Empty);
    assert!(shows(&window, "2 éléments restaurés"));
    assert!(shows(&window, "La corbeille est vide"));
}

#[test]
fn a_restoration_after_a_sort_takes_the_entries_checked_not_their_lines() {
    let sandbox = Sandbox::new();
    let back = sandbox.trashed("Images/c.txt", "2026-12-30T14:00:00");
    sandbox.trashed("a.txt", "2026-12-30T13:00:00");
    let taken = sandbox.trashed("b.txt", "2026-12-30T12:00:00");
    fs::write(taken, "another").unwrap();
    let (window, _screen) = sandbox.shown();
    page(&window).invoke_sort_by(ui::TrashBinSort::Name);
    toggle(&window, "b.txt");
    toggle(&window, "c.txt");
    restored(&window);
    assert_eq!(names(&window), ["a.txt", "b.txt"]);
    assert_eq!(rows(&window)[1].why, ui::TrashBinWhy::Taken);
    assert_eq!(page(&window).get_current(), 1);
    assert_eq!(fs::read_to_string(back).unwrap(), "c.txt");
}

#[test]
fn the_search_goes_only_when_it_hides_some_of_what_stayed() {
    let sandbox = Sandbox::new();
    sandbox.trashed("poster.png", "2026-12-30T14:00:00");
    for (name, date) in [
        ("a.txt", "2026-12-30T13:00:00"),
        ("b.txt", "2026-12-30T12:00:00"),
    ] {
        let taken = sandbox.trashed(name, date);
        fs::write(taken, "another").unwrap();
    }
    let (window, _screen) = sandbox.shown();
    search(&window, "b.t");
    toggle(&window, "b.txt");
    restored(&window);
    assert_eq!(page(&window).get_search(), "b.t");
    assert_eq!(names(&window), ["b.txt"]);
    // Two of them stay, one hidden: the first has the focus.
    toggle(&window, "b.txt");
    search(&window, "a.t");
    toggle(&window, "a.txt");
    restored(&window);
    assert_eq!(page(&window).get_search(), "");
    assert_eq!(page(&window).get_current(), 1);
}

/// The list was gone, no line shown: made again, it has the keyboard and
/// shows the first of those that stayed.
#[test]
fn what_stayed_has_the_focus_when_the_search_showed_nothing() {
    const FILES: usize = 60;
    let sandbox = Sandbox::new();
    for file in 0..FILES {
        sandbox.trashed(&format!("file{file:02}.zip"), "2026-12-30T14:00:00");
    }
    let taken = sandbox.trashed("last.txt", "2026-12-01T14:00:00");
    fs::write(taken, "another").unwrap();
    let (window, _screen) = sandbox.shown();
    toggle(&window, "last.txt");
    // Typed: the field had the keyboard.
    ElementHandle::find_by_element_type_name(&window, "LineEdit")
        .next()
        .unwrap()
        .invoke_accessible_default_action();
    search(&window, "nothing such");
    assert!(shows(&window, "Aucun résultat"));
    restored(&window);
    let list = crate::keyboard_list::KeyboardList {
        window: &window,
        view: "EntryList::view",
        lines: FILES + 1,
        words: &|line| names(&window)[line].clone(),
    };
    assert_eq!(page(&window).get_current(), shown(FILES));
    assert!(list.in_view(FILES));
    press(&window, Key::Space);
    assert_eq!(checked(&window), ["last.txt"]);
    // The page made again shows that line too.
    show_page(&window, ui::Page::Home);
    show_page(&window, ui::Page::TrashBin);
    assert!(list.in_view(FILES));
}

/// The banner still says that some stayed: the search keeps the keyboard all
/// the same when the list comes back under it.
#[test]
fn the_search_keeps_the_keyboard_after_a_restoration_too() {
    let sandbox = Sandbox::new();
    let taken = sandbox.trashed("poster.txt", "2026-12-30T14:00:00");
    fs::write(taken, "another").unwrap();
    let (window, _screen) = sandbox.shown();
    toggle(&window, "poster.txt");
    restored(&window);
    let field = ElementHandle::find_by_element_type_name(&window, "LineEdit")
        .next()
        .unwrap();
    let place = field.absolute_position();
    let size = field.size();
    let position =
        slint::LogicalPosition::new(place.x + size.width / 2.0, place.y + size.height / 2.0);
    let button = PointerEventButton::Left;
    for event in [
        WindowEvent::PointerPressed { position, button },
        WindowEvent::PointerReleased { position, button },
    ] {
        window.window().dispatch_event(event);
    }
    let write = |letter: &str| {
        let text = slint::SharedString::from(letter);
        for event in [
            WindowEvent::KeyPressed { text: text.clone() },
            WindowEvent::KeyReleased { text },
        ] {
            window.window().dispatch_event(event);
        }
        slint::platform::update_timers_and_animations();
    };
    write("p");
    write("x");
    assert!(shows(&window, "Aucun résultat"));
    press(&window, Key::Backspace);
    assert_eq!(names(&window), ["poster.txt"]);
    write("o");
    assert_eq!(page(&window).get_search(), "po");
}

#[test]
fn an_entry_of_another_disk_cannot_be_checked() {
    let sandbox = Sandbox::new();
    sandbox.trashed("a.txt", "2026-12-30T14:00:00");
    sandbox.trashed("disk/b.txt", "2026-12-30T13:00:00");
    let mounts = vec![
        mount(1, PathBuf::from("/")),
        mount(2, sandbox.root().join("disk")),
    ];
    let (window, _screen) = on_trash(sandbox.seams_with(mounts));
    page(&window).invoke_toggle_all();
    toggle(&window, "b.txt");
    assert_eq!(checked(&window), ["a.txt"]);
    assert_eq!(rows(&window)[1].why, ui::TrashBinWhy::OtherDisk);
    assert_eq!(
        rows(&window)[1].whole_place,
        "~/disk",
        "the panel still says where it was"
    );
}

#[test]
fn check_all_leaves_what_has_no_place() {
    let sandbox = Sandbox::new();
    sandbox.trashed("a.txt", "2026-12-30T14:00:00");
    sandbox.trashed("poster.png", "2026-12-30T13:00:00");
    sandbox.left_by_hand("found.bin");
    let (window, _screen) = sandbox.shown();
    page(&window).invoke_toggle_all();
    assert_eq!(checked(&window), ["a.txt", "poster.png"]);
    assert!(page(&window).get_all_checked());
    toggle(&window, "found.bin");
    assert_eq!(page(&window).get_chosen(), 2, "it cannot be checked");
    page(&window).invoke_toggle_all();
    assert_eq!(checked(&window), Vec::<String>::new());
    // Only the lines the search shows.
    search(&window, "poster");
    page(&window).invoke_toggle_all();
    search(&window, "");
    assert_eq!(checked(&window), ["poster.png"]);
}

#[test]
fn a_box_follows_its_entry_through_the_sort_and_the_search() {
    let sandbox = Sandbox::new();
    sandbox.trashed("Images/c.txt", "2026-12-30T14:00:00");
    sandbox.trashed("a.txt", "2026-12-30T13:00:00");
    sandbox.trashed("b.txt", "2026-12-30T12:00:00");
    let (window, _screen) = sandbox.shown();
    toggle(&window, "c.txt");
    assert_eq!(page(&window).get_current(), 0);
    button(&window, "Nom").invoke_accessible_default_action();
    assert_eq!(names(&window), ["a.txt", "b.txt", "c.txt"]);
    assert_eq!(checked(&window), ["c.txt"]);
    assert_eq!(page(&window).get_current(), 2, "the focus too");
    let sorted = "Nom, trié par ordre croissant";
    button(&window, sorted).invoke_accessible_default_action();
    assert_eq!(names(&window), ["c.txt", "b.txt", "a.txt"]);
    assert_eq!(checked(&window), ["c.txt"]);
    search(&window, "b.t");
    assert_eq!(names(&window), ["b.txt"]);
    assert!(shows(&window, "1 élément, hors de la recherche"));
    // The folder is searched too, in any case.
    search(&window, "IMAGES");
    assert_eq!(names(&window), ["c.txt"]);
    assert_eq!(checked(&window), ["c.txt"]);
    search(&window, "nothing such");
    assert!(shows(&window, "Aucun résultat"));
}

#[test]
fn the_page_is_read_again_unless_something_is_checked() {
    let sandbox = Sandbox::new();
    sandbox.trashed("a.txt", "2026-12-30T14:00:00");
    let (window, _screen) = sandbox.shown();
    let come_back = || {
        show_page(&window, ui::Page::Home);
        show_page(&window, ui::Page::TrashBin);
        wait_read(&window);
    };
    sandbox.trashed("b.txt", "2026-12-30T14:30:00");
    come_back();
    assert_eq!(names(&window), ["b.txt", "a.txt"]);
    toggle(&window, "a.txt");
    sandbox.trashed("c.txt", "2026-12-30T14:40:00");
    come_back();
    assert_eq!(names(&window), ["b.txt", "a.txt"]);
    assert_eq!(checked(&window), ["a.txt"]);
    // Asked for, it is read again: the boxes go, the search and the order
    // stay.
    page(&window).invoke_sort_by(ui::TrashBinSort::Name);
    search(&window, ".txt");
    sandbox.left_by_hand("found.bin");
    button(&window, "Actualiser").invoke_accessible_default_action();
    wait_read(&window);
    assert_eq!(names(&window), ["a.txt", "b.txt", "c.txt"]);
    assert_eq!(page(&window).get_chosen(), 0);
}

#[test]
fn the_trash_button_is_busy_until_the_restoration_ends() {
    let sandbox = Sandbox::new();
    let back = sandbox.trashed("a.txt", "2026-12-30T14:00:00");
    sandbox.trashed("b.txt", "2026-12-30T13:00:00");
    let (seams, release) = held(&sandbox.seams());
    let asked = Arc::new(AtomicUsize::new(0));
    let (count, restore) = (Arc::clone(&asked), Arc::clone(&seams.restore));
    let (window, _screen) = on_trash(TrashBinSeams {
        restore: Arc::new(move |report, ids| {
            count.fetch_add(1, Ordering::Relaxed);
            restore(report, ids)
        }),
        ..seams
    });
    toggle(&window, "a.txt");
    button(&window, "Restaurer").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    assert!(page(&window).get_restoring());
    assert_eq!(
        button(&window, "Restaurer").accessible_enabled(),
        Some(false)
    );
    assert!(shows(&window, "Restauration…"));
    assert!(!enabled(&window, PLACE));
    // Nothing changes meanwhile, whatever asks.
    page(&window).invoke_toggle(1);
    page(&window).invoke_toggle_all();
    page(&window).invoke_sort_by(ui::TrashBinSort::Name);
    page(&window).invoke_refresh();
    page(&window).invoke_restore();
    page(&window).invoke_restore_into();
    assert!(!page(&window).get_placing());
    assert_eq!(page(&window).get_state(), ui::TrashBinState::Read);
    assert_eq!(page(&window).get_sort(), ui::TrashBinSort::Deleted);
    assert_eq!(checked(&window), ["a.txt"]);
    assert_eq!(
        button(&window, "Actualiser").accessible_enabled(),
        Some(false)
    );
    assert!(!back.exists());
    // Left and come back to, the page still waits for it.
    show_page(&window, ui::Page::Home);
    show_page(&window, ui::Page::TrashBin);
    assert_eq!(page(&window).get_state(), ui::TrashBinState::Read);
    // Ended while another page shows, it is still told on the way back.
    show_page(&window, ui::Page::Home);
    release.send(()).unwrap();
    look_until(&window, |page| !page.get_restoring());
    show_page(&window, ui::Page::TrashBin);
    assert_eq!(asked.load(Ordering::Relaxed), 1);
    assert!(shows(&window, "1 élément restauré"));
    assert_eq!(names(&window), ["b.txt"]);
    // Seen once: the next time, the trashes are read again.
    sandbox.left_by_hand("found.bin");
    show_page(&window, ui::Page::Home);
    show_page(&window, ui::Page::TrashBin);
    wait_read(&window);
    assert_eq!(names(&window), ["b.txt", "found.bin"]);
    assert!(back.exists());
}

#[test]
fn closing_waits_for_the_restoration() {
    let sandbox = Sandbox::new();
    let back = sandbox.trashed("a.txt", "2026-12-30T14:00:00");
    let (seams, release) = held(&sandbox.seams());
    let (window, screen) = on_trash(seams);
    toggle(&window, "a.txt");
    page(&window).invoke_restore();
    let later = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        release.send(()).unwrap();
    });
    screen.shut_down();
    assert!(back.exists());
    later.join().unwrap();
}

#[test]
fn a_restoration_that_ends_without_word_reads_the_trash_again() {
    let sandbox = Sandbox::new();
    sandbox.trashed("a.txt", "2026-12-30T14:00:00");
    // Come since: listed only if the trash is read again.
    let later = sandbox.trash().join("files/found.bin");
    let seams = TrashBinSeams {
        restore: Arc::new(move |_, _| {
            fs::write(&later, "found").unwrap();
            panic!("the restoration broke")
        }),
        ..sandbox.seams()
    };
    let (window, _screen) = on_trash(seams);
    toggle(&window, "a.txt");
    page(&window).invoke_restore();
    look_until(&window, |page| !page.get_restoring());
    wait_read(&window);
    assert_eq!(names(&window), ["a.txt", "found.bin"]);
    assert_eq!(page(&window).get_chosen(), 0);
}

#[test]
fn a_trash_not_read_says_so_and_is_read_again() {
    let sandbox = Sandbox::new();
    sandbox.trashed("a.txt", "2026-12-30T14:00:00");
    let broken = Arc::new(Mutex::new(true));
    let (seams, breaks) = (sandbox.seams(), Arc::clone(&broken));
    let read = Arc::clone(&seams.read);
    let (window, _screen) = on_trash(TrashBinSeams {
        read: Arc::new(move || {
            if *breaks.lock().unwrap() {
                return Err(ReadError::NoDataFolder);
            }
            read()
        }),
        ..seams
    });
    assert!(shows(&window, "La corbeille n'a pas pu être lue"));
    *broken.lock().unwrap() = false;
    // The focus is on the button.
    press(&window, Key::Return);
    wait_read(&window);
    assert_eq!(names(&window), ["a.txt"]);
}

#[test]
fn a_line_is_read_whole_with_its_box() {
    let sandbox = Sandbox::new();
    sandbox.trashed("Documents/a.txt", "2026-12-30T14:05:00");
    sandbox.left_by_hand("found.bin");
    fs::create_dir(sandbox.trash().join("files/pictures")).unwrap();
    let (window, _screen) = sandbox.shown();
    let line = |row| {
        ElementHandle::find_by_element_type_name(&window, "EntryLine")
            .nth(row)
            .unwrap()
    };
    assert_eq!(line(0).accessible_role(), Some(AccessibleRole::Checkbox));
    assert_eq!(
        line(0).accessible_label().unwrap(),
        "a.txt, document, supprimé le 30 décembre 2026 à 14 h 05, de ~/Documents, non coché"
    );
    assert_eq!(line(1).accessible_enabled(), Some(false));
    assert_eq!(
        line(1).accessible_label().unwrap(),
        "found.bin, autre, emplacement d'origine inconnu, ne peut pas être coché"
    );
    assert_eq!(
        line(2).accessible_label().unwrap(),
        "pictures, dossier, emplacement d'origine inconnu, ne peut pas être coché"
    );
}

#[test]
fn the_line_of_the_keyboard_stays_in_view() {
    const FILES: usize = 60;
    let sandbox = Sandbox::new();
    for file in 0..FILES {
        sandbox.trashed(&format!("file{file:02}.zip"), "2026-12-30T14:00:00");
    }
    let (window, _screen) = sandbox.shown();
    let list = crate::keyboard_list::KeyboardList {
        window: &window,
        view: "EntryList::view",
        lines: FILES,
        words: &|line| names(&window)[line].clone(),
    };
    list.keeps_the_line_of_the_keyboard_in_view();
    list.says_the_place_of_each_line();
}

#[test]
fn entries_without_a_date_come_last_both_ways() {
    let sandbox = Sandbox::new();
    sandbox.left_by_hand("found.bin");
    sandbox.trashed("late.txt", "2026-12-30T14:00:00");
    sandbox.trashed("early.txt", "2026-12-01T14:00:00");
    let (window, _screen) = sandbox.shown();
    assert_eq!(names(&window), ["late.txt", "early.txt", "found.bin"]);
    button(&window, "Supprimé, trié par ordre décroissant").invoke_accessible_default_action();
    assert_eq!(names(&window), ["early.txt", "late.txt", "found.bin"]);
}

#[test]
fn a_folder_too_long_for_its_line_is_whole_in_its_row() {
    let sandbox = Sandbox::new();
    let origin = Path::new("Documents").join("deep/".repeat(40));
    sandbox.trashed(
        origin.join("a.txt").to_str().unwrap(),
        "2026-12-30T14:00:00",
    );
    let (window, _screen) = sandbox.shown();
    let row = rows(&window).remove(0);
    assert!(row.place.starts_with('…') && row.place.ends_with("deep"));
    assert!(row.whole_place.starts_with("~/Documents/deep"));
}

/// What a chooser still open answers to.
type Asked = Rc<RefCell<Option<Box<dyn FnOnce(Chosen)>>>>;

/// `seams` with a chooser that stays open until its answer is taken.
fn choosing(seams: TrashBinSeams) -> (TrashBinSeams, Asked) {
    let asked = Asked::default();
    let answer_to = Rc::clone(&asked);
    let seams = TrashBinSeams {
        choose_folder: Rc::new(move |title, done| {
            assert_eq!(title, "Choisir où restaurer");
            assert!(answer_to.replace(Some(done)).is_none(), "one at a time");
        }),
        ..seams
    };
    (seams, asked)
}

fn answer(asked: &Asked, chosen: Chosen) {
    let done = asked.borrow_mut().take().expect("a folder asked for");
    done(chosen);
}

const PLACE: &str = "Restaurer dans…";

fn enabled(window: &ui::AppWindow, name: &str) -> bool {
    button(window, name).accessible_enabled() == Some(true)
}

/// The entry `name` asked for in a folder.
fn place(window: &ui::AppWindow, name: &str) {
    let at = names(window).iter().position(|row| row == name).unwrap();
    page(window).set_current(shown(at));
    button(window, PLACE).invoke_accessible_default_action();
}

fn wait_placed(window: &ui::AppWindow) {
    look_until(window, |page| page.get_told() && !page.get_placing());
}

#[test]
fn an_entry_goes_into_the_folder_chosen_whatever_the_list_does_meanwhile() {
    let sandbox = Sandbox::new();
    sandbox.trashed("a.txt", "2026-12-30T14:00:00");
    sandbox.left_by_hand("found.bin");
    let folder = sandbox.root().join("Documents");
    fs::create_dir(&folder).unwrap();
    let (seams, asked) = choosing(sandbox.seams());
    let (window, _screen) = on_trash(seams);
    toggle(&window, "a.txt");
    place(&window, "found.bin");
    slint::platform::update_timers_and_animations();
    // What would change the trash or the list read waits; the rest does not.
    for name in [PLACE, "Restaurer", "Actualiser"] {
        assert!(!enabled(&window, name), "{name}");
    }
    page(&window).invoke_restore_into();
    page(&window).invoke_restore();
    page(&window).invoke_refresh();
    assert_eq!(page(&window).get_state(), ui::TrashBinState::Read);
    assert!(!page(&window).get_restoring());
    page(&window).invoke_sort_by(ui::TrashBinSort::Name);
    page(&window).set_current(0);
    toggle(&window, "a.txt");
    show_page(&window, ui::Page::Home);
    show_page(&window, ui::Page::TrashBin);
    assert_eq!(page(&window).get_state(), ui::TrashBinState::Read);

    answer(&asked, Chosen::Folder(folder.clone()));
    wait_placed(&window);
    assert!(folder.join("found.bin").exists());
    assert_eq!(names(&window), ["a.txt"]);
    assert!(shows(&window, "1 élément restauré"));
    assert!(enabled(&window, PLACE) && enabled(&window, "Actualiser"));
}

#[test]
fn a_folder_chooser_closed_says_nothing() {
    let sandbox = Sandbox::new();
    sandbox.left_by_hand("found.bin");
    let (seams, asked) = choosing(sandbox.seams());
    let (window, _screen) = on_trash(seams);
    let before = rows(&window);
    place(&window, "found.bin");
    answer(&asked, Chosen::Cancelled);
    assert!(!page(&window).get_told());
    assert_eq!(rows(&window), before);
    // Asked again, it opens again.
    place(&window, "found.bin");
    answer(&asked, Chosen::Cancelled);
}

#[test]
fn an_entry_that_cannot_go_into_the_folder_chosen_says_why() {
    let sandbox = Sandbox::new();
    sandbox.trashed("a.txt", "2026-12-30T14:00:00");
    sandbox.left_by_hand("found.bin");
    let taken = sandbox.root().join("Documents");
    fs::create_dir(&taken).unwrap();
    fs::write(taken.join("found.bin"), "another").unwrap();
    let (seams, asked) = choosing(sandbox.seams());
    let (window, _screen) = on_trash(seams);
    for (chosen, why) in [
        (
            // Another filesystem, on every Linux.
            Chosen::Folder("/proc".into()),
            "ce dossier est sur un autre disque",
        ),
        (
            Chosen::Folder(sandbox.trash()),
            "ce dossier est dans une corbeille",
        ),
        (
            Chosen::Folder(taken.clone()),
            "un élément porte déjà ce nom à cet endroit",
        ),
        (
            Chosen::Unavailable,
            "le sélecteur de dossiers n'a pas pu s'ouvrir",
        ),
    ] {
        place(&window, "found.bin");
        answer(&asked, chosen);
        wait_placed(&window);
        assert!(shows(&window, "Rien n'a été restauré"), "{why}");
        assert!(
            shows(
                &window,
                &format!("found.bin, autre, {why}, ne peut pas être coché")
            ),
            "{why}"
        );
        assert_eq!(page(&window).get_current(), 1);
    }
    assert_eq!(fs::read(taken.join("found.bin")).unwrap(), b"another");
    assert!(sandbox.trash().join("files/found.bin").exists());
}

/// As where no portal can be asked: the chooser answers before it returns.
#[test]
fn a_chooser_that_answers_at_once_is_heard() {
    let sandbox = Sandbox::new();
    sandbox.left_by_hand("found.bin");
    let (window, _screen) = on_trash(TrashBinSeams {
        choose_folder: Rc::new(|_, done| done(Chosen::Unavailable)),
        ..sandbox.seams()
    });
    place(&window, "found.bin");
    assert_eq!(rows(&window)[0].why, ui::TrashBinWhy::Chooser);
    assert!(!page(&window).get_placing());
}

#[test]
fn the_line_of_an_entry_gone_into_a_folder_goes_to_the_next_one() {
    let sandbox = Sandbox::new();
    sandbox.trashed("a.txt", "2026-12-30T14:00:00");
    for name in ["b.bin", "c.bin", "d.bin"] {
        sandbox.left_by_hand(name);
    }
    let folder = sandbox.root().join("Documents");
    fs::create_dir(&folder).unwrap();
    let (seams, asked) = choosing(sandbox.seams());
    let (window, _screen) = on_trash(seams);
    for (name, next) in [("c.bin", 2), ("d.bin", 1)] {
        place(&window, name);
        answer(&asked, Chosen::Folder(folder.clone()));
        wait_placed(&window);
        assert_eq!(page(&window).get_current(), next, "{name}");
    }
}
