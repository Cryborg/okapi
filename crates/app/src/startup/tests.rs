use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::mpsc::Sender;

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use okapi_tools::startup::services::ServicePlaces;
use slint::platform::{Key, PointerEventButton, WindowEvent};

use super::*;
use crate::cleaner::tests::{button, buttons, press, shows, watch_until};

/// Seams that know no folder: nothing read, nothing written.
pub fn nowhere() -> StartupSeams {
    StartupSeams {
        places: Rc::new(|_| None),
        list: Arc::new(|_| None),
        set: Arc::new(|_, _, _| Err(SetError::Changed)),
        services: Arc::new(|_| Vec::new()),
        icons: IconRoots {
            themes: Vec::new(),
            pixmaps: Vec::new(),
            absolute: Vec::new(),
        },
    }
}

/// A session of its own in a temporary folder, where `run` is a program.
struct Session(tempfile::TempDir);

impl Session {
    /// Two programs of the user's and one of the system's, their files not
    /// in the order of their titles, and two components.
    fn new() -> Self {
        let session = Self(tempfile::tempdir().unwrap());
        for folder in ["user", "system", "bin"] {
            fs::create_dir(session.path(folder)).unwrap();
        }
        let run = session.path("bin/run");
        fs::write(&run, "").unwrap();
        fs::set_permissions(&run, fs::Permissions::from_mode(0o755)).unwrap();
        session.write("user/a.desktop", "Zoom", "Comment=Visioconférence\n");
        session.write("user/z.desktop", "Éditeur", "Comment=Du texte\n");
        session.write("system/m.desktop", "Solaar", "Comment=Des souris\n");
        for (file, title) in [("x", "Rappels"), ("y", "Agenda")] {
            session.write(
                &format!("system/{file}.desktop"),
                title,
                "Comment=Du système\nNoDisplay=true\n",
            );
        }
        session
    }

    fn path(&self, below: &str) -> PathBuf {
        self.0.path().join(below)
    }

    fn write(&self, below: &str, title: &str, rest: &str) {
        fs::write(
            self.path(below),
            format!("[Desktop Entry]\nType=Application\nName={title}\nExec=run\n{rest}"),
        )
        .unwrap();
    }

    fn places(&self) -> Places {
        Places {
            user: self.path("user"),
            system: vec![self.path("system")],
            snaps: None,
            desktops: vec!["GNOME".to_owned()],
            programs: vec![self.path("bin")],
            language: Language::French,
            services: ServicePlaces {
                configured: self.path("etc"),
                given: self.path("usr"),
                dpkg: self.path("dpkg"),
                running: self.path("cgroup"),
                installer_records: Vec::new(),
            },
        }
    }

    /// The engine itself, on this session.
    fn seams(&self) -> StartupSeams {
        let places = self.places();
        StartupSeams {
            places: Rc::new(move |_| Some(places.clone())),
            list: Arc::new(|places| startup::list(places).ok()),
            services: Arc::new(|places| services::list(places).unwrap_or_default()),
            set: Arc::new(startup::set),
            ..nowhere()
        }
    }

    /// A service no package gave, off.
    fn service(&self, name: &str, title: &str) {
        for folder in ["etc", "dpkg/updates", "dpkg/info"] {
            fs::create_dir_all(self.path(folder)).unwrap();
        }
        fs::write(
            self.path("dpkg/status"),
            "Package: dpkg\nStatus: install ok installed\nArchitecture: amd64\n",
        )
        .unwrap();
        fs::write(
            self.path(&format!("etc/{name}.service")),
            format!("[Unit]\nDescription={title}\n[Install]\nWantedBy=a.target\n"),
        )
        .unwrap();
    }

    fn enable(&self, unit: &str) {
        let folder = self.path("etc/a.target.wants");
        fs::create_dir_all(&folder).unwrap();
        symlink(format!("../{unit}"), folder.join(unit)).unwrap();
    }

    /// Whether the program titled `title` starts, as its files say it.
    fn starts(&self, title: &str) -> bool {
        startup::list(&self.places())
            .unwrap()
            .into_iter()
            .find(|entry| entry.title == title)
            .unwrap()
            .enabled
    }
}

/// `seams` whose turns each wait for a word, and what they were asked: the
/// file's title is not known there, only whether it was to start.
fn held(seams: StartupSeams) -> (StartupSeams, Sender<()>, Arc<Mutex<Vec<bool>>>) {
    let (go, wait) = mpsc::channel::<()>();
    let wait = Mutex::new(wait);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let noted = Arc::clone(&asked);
    let set = Arc::clone(&seams.set);
    let seams = StartupSeams {
        set: Arc::new(move |places, name, on| {
            noted.lock().unwrap().push(on);
            wait.lock().unwrap().recv().unwrap();
            set(places, name, on)
        }),
        ..seams
    };
    (seams, go, asked)
}

fn refusing(seams: StartupSeams, refuse: fn() -> SetError) -> StartupSeams {
    StartupSeams {
        set: Arc::new(move |_, _, _| Err(refuse())),
        ..seams
    }
}

/// A window at the mockup's size, its startup screen alone bound, on its
/// page, read once.
fn shown_startup(seams: StartupSeams) -> (ui::AppWindow, StartupScreen) {
    i_slint_backend_testing::init_no_event_loop();
    let window = ui::AppWindow::new().unwrap();
    window
        .window()
        .set_size(slint::PhysicalSize::new(1280, 800));
    let screen = StartupScreen::attach(&window, seams, Language::French);
    window.set_page(ui::Page::Startup);
    screen.page_shown(ui::Page::Startup);
    settled(&window, &screen);
    (window, screen)
}

/// Lets the threads end and what they said be shown.
fn settled(window: &ui::AppWindow, screen: &StartupScreen) {
    watch_until(window, |_| {
        let state = screen.0.borrow();
        state.reading.is_none() && state.writing.is_none()
    });
    slint::platform::update_timers_and_animations();
}

fn titles(lines: &slint::ModelRc<ui::StartupLine>) -> Vec<String> {
    lines
        .iter()
        .map(|line| format!("{}{}", if line.enabled { "" } else { "-" }, line.title))
        .collect()
}

fn programs(window: &ui::AppWindow) -> Vec<String> {
    titles(&window.global::<ui::Startup>().get_programs())
}

fn components(window: &ui::AppWindow) -> Vec<String> {
    titles(&window.global::<ui::Startup>().get_components())
}

/// The switch of the program titled `title`.
fn switch(window: &ui::AppWindow, title: &str) -> ElementHandle {
    ElementHandle::find_by_element_type_name(window, "StartupRow")
        .find(|row| {
            row.accessible_label()
                .is_some_and(|label| label.starts_with(&format!("{title}, ")))
        })
        .unwrap_or_else(|| panic!("no switch of {title}"))
}

fn turn(window: &ui::AppWindow, title: &str) {
    switch(window, title).invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
}

fn open_components(window: &ui::AppWindow) {
    button(window, "Composants du système, 2").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
}

/// Goes to another page: this one is only taken down once looked for.
fn leave(window: &ui::AppWindow) {
    window.set_page(ui::Page::Home);
    slint::platform::update_timers_and_animations();
    let left = ElementHandle::find_by_element_type_name(window, "StartupPage").count();
    assert_eq!(left, 0);
}

fn click(window: &ui::AppWindow, x: f32, y: f32) {
    let position = slint::LogicalPosition::new(x, y);
    let button = PointerEventButton::Left;
    window
        .window()
        .dispatch_event(WindowEvent::PointerPressed { position, button });
    window
        .window()
        .dispatch_event(WindowEvent::PointerReleased { position, button });
    slint::platform::update_timers_and_animations();
}

#[test]
fn the_programs_come_by_title_and_the_components_apart_folded() {
    let session = Session::new();
    session.write("system/m.desktop", "Solaar", "Icon=mouse\n");
    fs::write(
        session.path("bin/mouse.svg"),
        include_str!("../../assets/icons/rocket.svg"),
    )
    .unwrap();
    let mut seams = session.seams();
    seams.icons.pixmaps.push(session.path("bin"));
    let (window, _screen) = shown_startup(seams);
    assert_eq!(programs(&window), ["Éditeur", "Solaar", "Zoom"]);
    let lines = window.global::<ui::Startup>().get_programs();
    let drawn: Vec<bool> = lines.iter().map(|line| line.has_icon).collect();
    assert_eq!(drawn, [false, true, false]);
    assert_eq!(components(&window), ["Agenda", "Rappels"]);
    let editor = switch(&window, "Éditeur");
    assert_eq!(editor.accessible_role(), Some(AccessibleRole::Switch));
    assert_eq!(
        editor.accessible_label().as_deref(),
        Some("Éditeur, Du texte")
    );
    assert_eq!(editor.accessible_checked(), Some(true));
    let title = button(&window, "Composants du système, 2");
    assert_eq!(title.accessible_expanded(), Some(false));
    assert!(!shows(&window, "Agenda, Du système"));
    open_components(&window);
    assert!(shows(&window, "Agenda, Du système"));
}

#[test]
fn a_switch_turns_once_its_file_is_written_and_is_asked_once() {
    let session = Session::new();
    let (seams, go, asked) = held(session.seams());
    let (window, screen) = shown_startup(seams);
    turn(&window, "Solaar");
    turn(&window, "Solaar");
    let line = window.global::<ui::Startup>().get_programs().row_data(1);
    assert!(line.is_some_and(|line| line.busy && line.enabled));
    let solaar = switch(&window, "Solaar");
    assert_eq!(solaar.accessible_checked(), Some(true), "not written yet");
    assert_eq!(solaar.accessible_enabled(), Some(false));
    go.send(()).unwrap();
    settled(&window, &screen);
    assert_eq!(programs(&window), ["Éditeur", "-Solaar", "Zoom"]);
    assert_eq!(switch(&window, "Solaar").accessible_enabled(), Some(true));
    assert_eq!(*asked.lock().unwrap(), [false]);
    assert!(!session.starts("Solaar"));

    go.send(()).unwrap();
    turn(&window, "Solaar");
    settled(&window, &screen);
    assert_eq!(programs(&window), ["Éditeur", "Solaar", "Zoom"]);
    assert!(session.starts("Solaar"));
}

#[test]
fn two_programs_turned_at_once_are_written_one_after_the_other() {
    let session = Session::new();
    let (seams, go, asked) = held(session.seams());
    let (window, screen) = shown_startup(seams);
    turn(&window, "Zoom");
    turn(&window, "Éditeur");
    watch_until(&window, |_| !asked.lock().unwrap().is_empty());
    assert_eq!(asked.lock().unwrap().len(), 1, "the second waits");
    go.send(()).unwrap();
    watch_until(&window, |_| asked.lock().unwrap().len() == 2);
    assert_eq!(programs(&window), ["Éditeur", "Solaar", "-Zoom"]);
    go.send(()).unwrap();
    settled(&window, &screen);
    assert_eq!(programs(&window), ["-Éditeur", "Solaar", "-Zoom"]);
    assert!(!session.starts("Zoom") && !session.starts("Éditeur"));
}

#[test]
fn a_refusal_leaves_the_switch_and_says_why_until_the_next_turn() {
    let session = Session::new();
    session.write("user/a.desktop", "Zoom", "Hidden=true\n");
    let seams = refusing(session.seams(), || SetError::Unwritable {
        path: PathBuf::from("/x"),
        error: ErrorKind::StorageFull.into(),
    });
    let (window, screen) = shown_startup(seams);
    let said = "Solaar n'a pas pu être coupé : le disque est plein.";
    turn(&window, "Solaar");
    settled(&window, &screen);
    assert_eq!(programs(&window), ["Éditeur", "Solaar", "-Zoom"]);
    assert_eq!(switch(&window, "Solaar").accessible_enabled(), Some(true));
    assert!(shows(&window, said));
    turn(&window, "Zoom");
    assert!(!shows(&window, said), "gone at the next turn");
    settled(&window, &screen);
    assert!(shows(
        &window,
        "Zoom n'a pas pu être réactivé : le disque est plein."
    ));
    screen.page_shown(ui::Page::Home);
    assert_eq!(
        window.global::<ui::Startup>().get_refusal(),
        ui::StartupRefusal::None,
        "gone with the page"
    );
}

#[test]
fn each_refusal_has_its_own_words() {
    let unwritable = |kind: ErrorKind| SetError::Unwritable {
        path: PathBuf::from("/x"),
        error: kind.into(),
    };
    let refusals = [
        (SetError::Changed, "venait de changer"),
        (SetError::Linked, "est un lien"),
        (SetError::Overridden, "du même nom"),
        (SetError::Unverified, "ne sait pas"),
        (unwritable(ErrorKind::StorageFull), "le disque est plein"),
        (unwritable(ErrorKind::PermissionDenied), "pas le droit"),
        (
            unwritable(ErrorKind::Other),
            "Le détail est dans le journal",
        ),
    ];
    let session = Session::new();
    let (window, _screen) = shown_startup(session.seams());
    for (error, words) in refusals {
        window.global::<ui::Startup>().set_refusal(refusal(&error));
        slint::platform::update_timers_and_animations();
        let banner = ElementHandle::find_by_element_type_name(&window, "Banner")
            .next()
            .unwrap();
        let said = banner.accessible_label().unwrap();
        assert!(said.contains(words), "{error}: {said}");
    }
}

#[test]
fn a_component_asks_before_it_is_turned_off_never_before_it_is_back() {
    let session = Session::new();
    let (window, screen) = shown_startup(session.seams());
    let confirming = || window.global::<ui::Startup>().get_confirming();
    open_components(&window);

    turn(&window, "Rappels");
    assert!(shows(&window, "Couper Rappels ?"));
    // A click outside closes nothing and reaches nothing under it.
    click(&window, 5.0, 795.0);
    let zoom = switch(&window, "Zoom").absolute_position();
    click(&window, zoom.x + 690.0, zoom.y + 28.0);
    assert!(confirming());
    press(&window, Key::Escape);
    slint::platform::update_timers_and_animations();
    assert!(!confirming());
    turn(&window, "Rappels");
    // The focus is on « Annuler ».
    press(&window, Key::Return);
    slint::platform::update_timers_and_animations();
    assert!(!confirming());
    settled(&window, &screen);
    assert!(session.starts("Rappels") && session.starts("Zoom"));

    turn(&window, "Rappels");
    button(&window, "Couper").invoke_accessible_default_action();
    settled(&window, &screen);
    assert_eq!(components(&window), ["Agenda", "-Rappels"]);
    assert!(!session.starts("Rappels"));

    turn(&window, "Rappels");
    assert!(!confirming());
    settled(&window, &screen);
    assert!(session.starts("Rappels"));
}

#[test]
fn a_program_registered_by_a_link_never_turns() {
    let session = Session::new();
    session.write("bin/linked.desktop", "Lié", "");
    symlink(
        session.path("bin/linked.desktop"),
        session.path("user/linked.desktop"),
    )
    .unwrap();
    let (window, screen) = shown_startup(session.seams());
    let linked = switch(&window, "Lié");
    assert_eq!(
        linked.accessible_label().as_deref(),
        Some("Lié, Inscrit par un lien : Okapi ne le modifie pas")
    );
    assert_eq!(linked.accessible_enabled(), Some(false));
    turn(&window, "Lié");
    let place = linked.absolute_position();
    click(
        &window,
        place.x + linked.size().width - 36.0,
        place.y + 28.0,
    );
    window.global::<ui::Startup>().invoke_toggle(false, 1);
    assert!(screen.0.borrow().turns.is_empty());
}

#[test]
fn only_the_switch_of_a_line_takes_a_click() {
    let session = Session::new();
    let (window, screen) = shown_startup(session.seams());
    let solaar = switch(&window, "Solaar");
    let place = solaar.absolute_position();
    click(&window, place.x + 80.0, place.y + 28.0);
    settled(&window, &screen);
    assert!(session.starts("Solaar"));
    click(
        &window,
        place.x + solaar.size().width - 36.0,
        place.y + 28.0,
    );
    settled(&window, &screen);
    assert!(!session.starts("Solaar"));
}

#[test]
fn a_list_that_cannot_be_read_says_so_and_is_read_again_on_demand() {
    let session = Session::new();
    let fails = Arc::new(Mutex::new(true));
    let failing = Arc::clone(&fails);
    let seams = StartupSeams {
        list: Arc::new(move |places| {
            if *failing.lock().unwrap() {
                None
            } else {
                startup::list(places).ok()
            }
        }),
        ..session.seams()
    };
    let (window, screen) = shown_startup(seams);
    assert!(shows(&window, "La liste n'a pas pu être lue"));
    assert!(!shows(
        &window,
        "Aucun programme ne se lance à l'ouverture de session"
    ));
    *fails.lock().unwrap() = false;
    button(&window, "Réessayer").invoke_accessible_default_action();
    assert_eq!(
        window.global::<ui::Startup>().get_reading(),
        ui::StartupReading::Reading
    );
    settled(&window, &screen);
    assert_eq!(buttons(&window, "Réessayer"), 0);
    assert_eq!(programs(&window).len(), 3);
}

#[test]
fn no_program_is_said_with_the_components_still_there() {
    let session = Session::new();
    for file in ["user/a", "user/z", "system/m"] {
        fs::remove_file(session.path(&format!("{file}.desktop"))).unwrap();
    }
    let (window, _screen) = shown_startup(session.seams());
    assert!(shows(
        &window,
        "Aucun programme ne se lance à l'ouverture de session"
    ));
    assert_eq!(buttons(&window, "Composants du système, 2"), 1);
}

#[test]
fn the_arrows_go_from_line_to_line_and_space_turns() {
    let session = Session::new();
    let (window, screen) = shown_startup(session.seams());
    // The sidebar, then the first line.
    for _ in 0..=crate::cleaner::tests::SIDEBAR_STOPS {
        press(&window, Key::Tab);
    }
    let arrow = |key| {
        press(&window, key);
        slint::platform::update_timers_and_animations();
    };
    arrow(Key::DownArrow);
    press(&window, Key::Space);
    settled(&window, &screen);
    assert_eq!(programs(&window), ["Éditeur", "-Solaar", "Zoom"]);
    // Past the last program, the components' title; past the end, nothing.
    arrow(Key::DownArrow);
    arrow(Key::DownArrow);
    press(&window, Key::Return);
    slint::platform::update_timers_and_animations();
    assert!(window.global::<ui::Startup>().get_components_open());
    for _ in 0..4 {
        arrow(Key::DownArrow);
    }
    press(&window, Key::Space);
    slint::platform::update_timers_and_animations();
    assert!(shows(&window, "Couper Rappels ?"));
    press(&window, Key::Escape);
    slint::platform::update_timers_and_animations();
    // The line has the keyboard again.
    for _ in 0..3 {
        arrow(Key::UpArrow);
    }
    press(&window, Key::Space);
    settled(&window, &screen);
    assert_eq!(programs(&window), ["Éditeur", "-Solaar", "-Zoom"]);
}

#[test]
fn the_arrow_past_the_end_leaves_the_next_ones_alive() {
    let session = Session::new();
    let (window, _screen) = shown_startup(session.seams());
    // The sidebar, the three programs, then the components' title.
    for _ in 0..crate::cleaner::tests::SIDEBAR_STOPS + 4 {
        press(&window, Key::Tab);
    }
    let key = |key| {
        press(&window, key);
        slint::platform::update_timers_and_animations();
    };
    key(Key::DownArrow);
    key(Key::Return);
    assert!(window.global::<ui::Startup>().get_components_open());
    key(Key::DownArrow);
    key(Key::Space);
    assert!(shows(&window, "Couper Agenda ?"));
}

#[test]
fn the_tip_of_a_line_goes_with_it() {
    let session = Session::new();
    let long = "Comment=".to_owned() + &"mot ".repeat(80) + "\n";
    session.write("user/a.desktop", "Zoom", &long);
    session.write("system/x.desktop", "Rappels", &(long + "NoDisplay=true\n"));
    let (window, screen) = shown_startup(session.seams());
    let tips = || ElementHandle::find_by_element_type_name(&window, "NameTip").count();
    let tab = |times: usize| {
        for _ in 0..times {
            press(&window, Key::Tab);
        }
        slint::platform::update_timers_and_animations();
        slint::platform::update_timers_and_animations();
    };
    open_components(&window);
    // The sidebar, the programs, the title, then the second component.
    tab(crate::cleaner::tests::SIDEBAR_STOPS + 6);
    assert_eq!(tips(), 1);
    open_components(&window);
    assert_eq!(tips(), 0, "folded with its line");

    leave(&window);
    window.set_page(ui::Page::Startup);
    screen.page_shown(ui::Page::Startup);
    settled(&window, &screen);
    tab(crate::cleaner::tests::SIDEBAR_STOPS + 3);
    assert_eq!(tips(), 1);
    leave(&window);
    window.set_page(ui::Page::Startup);
    slint::platform::update_timers_and_animations();
    assert_eq!(tips(), 0, "gone with its page");
}

#[test]
fn a_page_built_again_still_asks_what_it_asked() {
    let session = Session::new();
    let (window, _screen) = shown_startup(session.seams());
    open_components(&window);
    turn(&window, "Rappels");
    leave(&window);
    window.set_page(ui::Page::Startup);
    // Built once looked for, its dialog then.
    switch(&window, "Zoom");
    slint::platform::update_timers_and_animations();
    assert!(shows(&window, "Couper Rappels ?"));
    press(&window, Key::Escape);
    slint::platform::update_timers_and_animations();
    assert!(!shows(&window, "Couper Rappels ?"));
}

#[test]
fn a_reading_started_before_a_turn_is_done_again() {
    let session = Session::new();
    let (go, wait) = mpsc::channel::<()>();
    let (tell, told) = mpsc::channel::<()>();
    let wait = Mutex::new(wait);
    let seams = StartupSeams {
        list: Arc::new(move |places| {
            let read = startup::list(places).ok();
            tell.send(()).unwrap();
            wait.lock().unwrap().recv().unwrap();
            read
        }),
        ..session.seams()
    };
    go.send(()).unwrap();
    let (window, screen) = shown_startup(seams);
    told.recv().unwrap();
    screen.page_shown(ui::Page::Startup);
    // Read, not said yet: the turn passes it.
    told.recv().unwrap();
    turn(&window, "Solaar");
    watch_until(&window, |_| screen.0.borrow().writing.is_none());
    go.send(()).unwrap();
    watch_until(&window, |_| !screen.0.borrow().stale);
    assert_eq!(programs(&window), ["Éditeur", "-Solaar", "Zoom"]);
    go.send(()).unwrap();
    settled(&window, &screen);
    assert_eq!(programs(&window), ["Éditeur", "-Solaar", "Zoom"]);
}

#[test]
fn the_list_is_read_again_after_the_turns() {
    let session = Session::new();
    let (seams, go, _asked) = held(session.seams());
    let (window, screen) = shown_startup(seams);
    turn(&window, "Solaar");
    fs::remove_file(session.path("system/m.desktop")).unwrap();
    go.send(()).unwrap();
    settled(&window, &screen);
    assert_eq!(programs(&window), ["Éditeur", "Zoom"]);
    assert!(shows(
        &window,
        "Solaar n'a pas pu être coupé : son fichier de démarrage venait de changer. Réessayez."
    ));
}

#[test]
fn the_turns_asked_are_written_before_the_window_goes() {
    let session = Session::new();
    let (seams, go, _asked) = held(session.seams());
    let (window, screen) = shown_startup(seams);
    turn(&window, "Solaar");
    turn(&window, "Zoom");
    go.send(()).unwrap();
    go.send(()).unwrap();
    screen.shut_down();
    assert!(!session.starts("Solaar") && !session.starts("Zoom"));
}

/// The commands to copy, each with what it is for.
fn commands(window: &ui::AppWindow) -> Vec<(String, String)> {
    ElementHandle::find_by_accessible_label(window, "Commande à copier")
        .map(|field| {
            (
                field.accessible_description().unwrap().to_string(),
                field.accessible_value().unwrap().to_string(),
            )
        })
        .collect()
}

fn service_rows(window: &ui::AppWindow) -> Vec<String> {
    ElementHandle::find_by_element_type_name(window, "ServiceRow")
        .map(|row| row.accessible_label().unwrap().to_string())
        .collect()
}

#[test]
fn a_service_shows_the_command_that_turns_it_the_other_way() {
    let session = Session::new();
    session.service("smbd", "Samba");
    session.service("mysql", "MySQL");
    session.enable("mysql.service");
    fs::create_dir_all(session.path("cgroup/mysql.service")).unwrap();
    fs::write(
        session.path("cgroup/mysql.service/memory.stat"),
        "anon 473000000\n",
    )
    .unwrap();
    let (window, _screen) = shown_startup(session.seams());
    assert_eq!(
        service_rows(&window),
        [
            "MySQL, mysql, 473,0 Mo en mémoire, activé",
            "Samba, smbd, coupé"
        ]
    );
    assert_eq!(
        commands(&window),
        [
            (
                "MySQL".to_owned(),
                "sudo systemctl disable mysql.service".to_owned()
            ),
            (
                "Samba".to_owned(),
                "sudo systemctl enable smbd.service".to_owned()
            ),
        ]
    );
}

#[test]
fn a_service_and_its_socket_are_turned_by_one_command() {
    let session = Session::new();
    session.service("docker", "Docker");
    fs::write(
        session.path("etc/docker.socket"),
        "[Install]\nWantedBy=sockets.target\n",
    )
    .unwrap();
    let (window, screen) = shown_startup(session.seams());
    assert_eq!(
        commands(&window)[0].1,
        "sudo systemctl enable docker.service docker.socket"
    );
    session.enable("docker.socket");
    screen.window_back();
    settled(&window, &screen);
    assert_eq!(
        commands(&window)[0].1,
        "sudo systemctl disable docker.service docker.socket"
    );
}

#[test]
fn the_services_are_read_again_as_the_window_comes_back() {
    let session = Session::new();
    session.service("mysql", "MySQL");
    session.enable("mysql.service");
    let (window, screen) = shown_startup(session.seams());
    fs::remove_file(session.path("etc/a.target.wants/mysql.service")).unwrap();
    screen.window_back();
    settled(&window, &screen);
    assert_eq!(service_rows(&window), ["MySQL, mysql, coupé"]);
    // Away from the page, nothing is read.
    screen.page_shown(ui::Page::Home);
    screen.window_back();
    assert!(screen.0.borrow().reading.is_none());
}

#[test]
fn there_is_no_section_without_a_service() {
    let session = Session::new();
    let (window, _screen) = shown_startup(session.seams());
    assert_eq!(
        ElementHandle::find_by_accessible_label(&window, "Lancés avec l'ordinateur").count(),
        0
    );
}

#[test]
fn a_service_alone_is_no_empty_list() {
    let session = Session::new();
    for folder in ["user", "system"] {
        fs::remove_dir_all(session.path(folder)).unwrap();
        fs::create_dir(session.path(folder)).unwrap();
    }
    session.service("mysql", "MySQL");
    let (window, _screen) = shown_startup(session.seams());
    assert_eq!(programs(&window), Vec::<String>::new());
    assert_eq!(service_rows(&window).len(), 1);
    assert!(!shows(
        &window,
        "Aucun programme ne se lance à l'ouverture de session"
    ));
}

#[test]
fn long_names_leave_the_command_and_its_button_within_the_card() {
    let session = Session::new();
    session.service(&"a-long-name".repeat(8), &"Un long titre ".repeat(12));
    let (window, _screen) = shown_startup(session.seams());
    window.window().set_size(slint::PhysicalSize::new(960, 640));
    slint::platform::update_timers_and_animations();
    let row = ElementHandle::find_by_element_type_name(&window, "ServiceRow")
        .next()
        .unwrap();
    let copy = button(&window, "Copier");
    let right = |element: &ElementHandle| element.absolute_position().x + element.size().width;
    assert!(right(&copy) <= right(&row));
    assert!(right(&row) <= 960.0);
}
