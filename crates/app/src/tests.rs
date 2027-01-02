use std::fs;
use std::path::Path;

use i_slint_backend_testing::{AccessibleRole, ElementHandle};

use super::*;

use crate::cleaner::tests::{
    SIDEBAR_ENTRIES, SIDEBAR_GROUPS, SIDEBAR_STOPS, button, buttons, press, resize, shows,
    start_of, unnamed_images,
};

/// The license paragraphs said once on the screen, first to last: what
/// is found by its text is that one.
fn said_once() -> Vec<SharedString> {
    let paragraphs = license_paragraphs();
    paragraphs
        .iter()
        .filter(|paragraph| paragraphs.iter().filter(|other| other == paragraph).count() == 1)
        .cloned()
        .collect()
}

#[test]
fn a_key_held_to_leave_the_window_is_no_use_of_the_keyboard() {
    use winit::keyboard::{Key, NamedKey};
    assert!(is_modifier(&Key::Named(NamedKey::Alt)));
    assert!(!is_modifier(&Key::Named(NamedKey::Tab)));
    assert!(!is_modifier(&Key::Character("a".into())));
}

/// Invariant 4: the window frame `sctk-adwaita` draws on Wayland runs
/// dbus-send, gsettings and fc-match. Slint's winit backend is patched
/// not to bring it (`vendor/`); a Slint taken from crates.io again would.
#[test]
fn the_window_frame_that_runs_commands_is_never_built() {
    let lock = include_str!("../../../Cargo.lock");
    let backend = lock
        .split("[[package]]")
        .find(|package| package.contains("name = \"i-slint-backend-winit\""))
        .unwrap_or_default();
    assert!(
        !backend.is_empty() && !backend.contains("source = "),
        "Slint's winit backend no longer comes from vendor/: copy it again at Slint's version"
    );
    assert!(!lock.contains("name = \"sctk-adwaita\""));
}

#[test]
fn the_license_paragraphs_lose_no_word_and_stay_short() {
    let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let whole = LICENSE_TEXTS.join("\n\n");
    let paragraphs = license_paragraphs();
    assert_eq!(
        words(&paragraphs.join("\n\n")),
        words(&whole),
        "every word, in order"
    );
    // Laid out whole when in view: a text without blank lines would
    // take the About screen back to seconds.
    let longest = paragraphs.iter().map(SharedString::len).max().unwrap();
    assert!(longest < 4_000, "{longest}");
}

/// The window, its cleaner reading defaults and never scanning.
fn test_window() -> AppWindow {
    wide_window(
        cleaner::tests::seams_never_scanning(),
        dashboard::tests::inert(),
        Language::French,
    )
    .window
}

#[test]
fn the_sidebar_leads_to_the_about_screen_and_its_licenses() {
    // In French, whatever the machine's language.
    let window = test_window();
    let shown = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let recorded = std::rc::Rc::clone(&shown);
    window.on_page_shown(move |page| recorded.borrow_mut().push(page));

    assert_eq!(window.get_page(), Page::Home, "opens on the home screen");
    assert!(!shows(&window, "#MadeWithSlint"));
    // Each entry read once, as a button, the current one selected.
    for label in ["Accueil", "Nettoyeur", "Mises à jour", "À propos"] {
        assert_eq!(buttons(&window, label), 1, "{label}");
    }
    let current = |label| button(&window, label).accessible_description();
    assert_eq!(current("Accueil").as_deref(), Some("page affichée"));
    assert_eq!(current("À propos").as_deref(), Some(""));
    button(&window, "À propos").invoke_accessible_default_action();
    assert_eq!(window.get_page(), Page::About);
    // `changed` handlers run on the next turn of the event loop.
    slint::platform::update_timers_and_animations();
    assert_eq!(current("À propos").as_deref(), Some("page affichée"));
    // Slint's attribution, on the About screen.
    assert!(shows(&window, "#MadeWithSlint"));
    // The licenses are a named group; no unnamed image is read.
    assert!(
        ElementHandle::find_by_accessible_label(&window, "Licences")
            .any(|element| element.accessible_role() == Some(AccessibleRole::Groupbox))
    );
    assert_eq!(unnamed_images(&window), 0);
    let version = format!("Version {}", env!("CARGO_PKG_VERSION"));
    for text in [
        version.as_str(),
        "Licence MIT",
        "https://github.com/Cryborg/okapi",
    ] {
        assert!(shows(&window, text), "{text}");
    }
    let once = said_once();
    assert!(shows(&window, &once[0]), "the licenses reach the screen");
    assert!(
        !shows(&window, once.last().unwrap()),
        "only what is in view is laid out"
    );
    let licenses = license_paragraphs().join("\n\n");
    for expected in ["MIT License", "Kudu", "Slint", "Lucide", "serde 1."] {
        assert!(licenses.contains(expected), "{expected}");
    }
    button(&window, "Accueil").invoke_accessible_default_action();
    assert_eq!(window.get_page(), Page::Home);
    // `changed` handlers run on the next turn of the event loop.
    slint::platform::update_timers_and_animations();
    assert!(!shows(&window, "#MadeWithSlint"));
    assert_eq!(
        *shown.borrow(),
        [Page::About, Page::Home],
        "each page traced"
    );

    // The English translation is bundled and applied, arguments kept.
    slint::select_bundled_translation("en").unwrap();
    button(&window, "About").invoke_accessible_default_action();
    assert_eq!(window.get_page(), Page::About);
    for text in [version.as_str(), "MIT License"] {
        assert!(shows(&window, text), "{text}");
    }
    assert_eq!(
        button(&window, "About").accessible_description().as_deref(),
        Some("current page")
    );
    assert!(
        ElementHandle::find_by_accessible_label(&window, "Licenses")
            .any(|element| element.accessible_role() == Some(AccessibleRole::Groupbox))
    );
}

#[test]
fn the_sidebar_is_reached_and_chosen_with_the_keyboard() {
    let window = test_window();
    // Tab through the sidebar to its last entry (about): Enter.
    for _ in 0..SIDEBAR_STOPS {
        press(&window, slint::platform::Key::Tab);
    }
    press(&window, slint::platform::Key::Return);
    assert_eq!(window.get_page(), Page::About);
    // Backtab goes back to home, past every other entry and every
    // group's title; Escape does nothing.
    for _ in 0..SIDEBAR_STOPS - 2 {
        press(&window, slint::platform::Key::Backtab);
    }
    press(&window, slint::platform::Key::Escape);
    assert_eq!(window.get_page(), Page::About);
    // Back on home, with Space.
    press(&window, slint::platform::Key::Space);
    assert_eq!(window.get_page(), Page::Home);
}

#[test]
fn the_sidebar_folds_to_its_icons_by_choice_or_in_a_narrow_window() {
    let window = test_window();
    let entry_width = || button(&window, "Accueil").size().width;
    let buttons = |label| buttons(&window, label);
    // On Home only: About shows the name too.
    let named = || shows(&window, "Okapi");
    // The mark has no name: found by its id (debug builds only).
    let marked = || {
        ElementHandle::find_by_element_id(&window, "Sidebar::mark")
            .next()
            .is_some()
    };
    // The entry with the mark of the current one on its edge, if any.
    let current = || {
        let marks: Vec<_> =
            ElementHandle::find_by_element_id(&window, "NavItem::current").collect();
        assert!(marks.len() <= 1, "one current entry");
        let middle = marks.first()?.absolute_position().y + marks[0].size().height / 2.0;
        ["Accueil", "Nettoyage", "Logiciels", "À propos"]
            .into_iter()
            .find(|label| {
                let entry = button(&window, label);
                let top = entry.absolute_position().y;
                (top..top + entry.size().height).contains(&middle)
            })
    };

    // Unfolded at the window's first width: the mark, the name, the
    // entries' words, which set the current one apart.
    assert!(entry_width() > 200.0, "{}", entry_width());
    assert!(named());
    assert!(marked());
    assert_eq!(current(), None);
    let fold = button(&window, "Replier la barre latérale");
    assert_eq!(fold.accessible_expanded(), Some(true));

    // Folded by choice: the icons only, still named for a screen reader.
    fold.invoke_accessible_default_action();
    assert!(window.get_sidebar_chosen_folded());
    assert!(entry_width() < 50.0, "{}", entry_width());
    assert!(!named());
    assert!(!marked(), "the unfold button in its place");
    // The current entry marked on its edge, not by colour alone.
    assert_eq!(current(), Some("Accueil"));
    let unfold = button(&window, "Déplier la barre latérale");
    assert_eq!(unfold.accessible_expanded(), Some(false));
    button(&window, "À propos").invoke_accessible_default_action();
    assert_eq!(window.get_page(), Page::About);
    assert_eq!(current(), Some("À propos"));
    button(&window, "Accueil").invoke_accessible_default_action();
    unfold.invoke_accessible_default_action();
    assert!(!window.get_sidebar_chosen_folded());
    assert!(entry_width() > 200.0);
    assert_eq!(current(), None);

    // A narrow window folds it, with no button to unfold it; widened
    // again, it unfolds, as chosen.
    resize(&window, 1000);
    assert!(entry_width() < 50.0, "{}", entry_width());
    assert!(!named());
    assert!(marked(), "the mark, with no button in its place");
    assert_eq!(current(), Some("Accueil"));
    assert_eq!(buttons("Déplier la barre latérale"), 0);
    assert_eq!(buttons("Replier la barre latérale"), 0);
    assert!(!window.get_sidebar_chosen_folded(), "the choice kept");
    resize(&window, 1100);
    assert!(entry_width() > 200.0, "{}", entry_width());

    // Folded by choice, it stays folded when the window widens.
    button(&window, "Replier la barre latérale").invoke_accessible_default_action();
    resize(&window, 1000);
    resize(&window, 1280);
    assert!(entry_width() < 50.0, "{}", entry_width());
    assert_eq!(buttons("Déplier la barre latérale"), 1);
}

#[test]
fn the_sidebar_folds_with_the_keyboard_and_loses_its_button_when_narrow() {
    use slint::platform::Key;

    let window = test_window();
    // The fold button, first: Enter folds, and it keeps the focus.
    press(&window, Key::Tab);
    press(&window, Key::Return);
    assert!(window.get_sidebar_chosen_folded());
    press(&window, Key::Return);
    assert!(!window.get_sidebar_chosen_folded());

    // Narrow, the button gone with the focus: from the start, the
    // families and the entries without one, the last of them About.
    resize(&window, 1000);
    let grouped: usize = FAMILIES.iter().map(|(_, screens)| screens.len()).sum();
    for _ in 0..SIDEBAR_GROUPS + SIDEBAR_ENTRIES - grouped {
        press(&window, Key::Tab);
    }
    press(&window, Key::Return);
    assert_eq!(window.get_page(), Page::About);
}

/// The groups of the sidebar, top to bottom: each one's title, then its
/// screens and the pages they lead to.
const FAMILIES: [(&str, &[(&str, Page)]); 5] = [
    (
        "Nettoyage",
        &[
            ("Nettoyeur", Page::Cleaner),
            ("Espace disque", Page::DiskUsage),
            ("Évolution du disque", Page::StorageHistory),
        ],
    ),
    (
        "Logiciels",
        &[
            ("Applications", Page::Apps),
            ("Mises à jour", Page::Updates),
        ],
    ),
    (
        "Performances",
        &[("Moniteur", Page::Monitor), ("Démarrage", Page::Startup)],
    ),
    (
        "Stockage",
        &[
            ("Doublons", Page::Duplicates),
            ("Gros fichiers", Page::LargeFiles),
            ("Téléchargements", Page::Downloads),
            ("Santé des disques", Page::DiskHealth),
        ],
    ),
    (
        "Historique",
        &[("Activité", Page::History), ("Corbeille", Page::TrashBin)],
    ),
];

#[test]
fn the_sidebar_groups_its_screens_by_family() {
    let window = test_window();
    set_height(&window, WHOLE_SIDEBAR);
    assert_eq!(SIDEBAR_GROUPS, FAMILIES.len());
    let mut order = scrolled_entries();
    order.extend(["Réglages", "À propos"]);
    assert_eq!(order.len(), SIDEBAR_ENTRIES + SIDEBAR_GROUPS);
    let tops: Vec<f32> = order
        .iter()
        .map(|label| {
            assert_eq!(buttons(&window, label), 1, "{label}");
            button(&window, label).absolute_position().y
        })
        .collect();
    assert!(
        tops.windows(2).all(|pair| pair[0] < pair[1]),
        "top to bottom: {order:?} {tops:?}"
    );
    for (title, screens) in FAMILIES {
        let title = button(&window, title);
        assert_eq!(title.accessible_expanded(), Some(true), "open by default");
        assert_eq!(title.accessible_description().as_deref(), Some(""));
        // A screen of a group is shorter than its title.
        let screen = button(&window, screens[0].0);
        assert!(screen.size().height < title.size().height);
    }
}

#[test]
fn a_closed_group_hides_its_screens_and_shows_the_page_it_holds() {
    let window = test_window();
    set_height(&window, WHOLE_SIDEBAR);
    let said = |label| button(&window, label).accessible_description();
    for (title, screens) in FAMILIES {
        for &(label, page) in screens {
            window.set_page(page);
            // `changed` handlers run on the next turn of the event loop.
            slint::platform::update_timers_and_animations();
            assert_eq!(said(label).as_deref(), Some("page affichée"), "{label}");
            assert_eq!(said(title).as_deref(), Some(""), "open: {title}");

            button(&window, title).invoke_accessible_default_action();
            assert_eq!(button(&window, title).accessible_expanded(), Some(false));
            for (hidden, _) in screens {
                assert_eq!(buttons(&window, hidden), 0, "{hidden} under {title}");
            }
            assert_eq!(window.get_page(), page, "closing leads nowhere");
            // Only its own title says it holds the page shown.
            for (other, others) in FAMILIES {
                let expected = if other == title {
                    "contient la page affichée"
                } else {
                    ""
                };
                assert_eq!(said(other).as_deref(), Some(expected), "{label}: {other}");
                if other != title {
                    assert_eq!(buttons(&window, others[0].0), 1, "{other} stays open");
                }
            }

            button(&window, title).invoke_accessible_default_action();
            assert_eq!(button(&window, title).accessible_expanded(), Some(true));
            assert_eq!(said(label).as_deref(), Some("page affichée"));
        }
    }
}

/// Every page: those of the groups, then those the sidebar shows alone.
fn every_page() -> impl Iterator<Item = Page> {
    FAMILIES
        .iter()
        .flat_map(|(_, screens)| screens.iter().map(|(_, page)| *page))
        .chain([Page::Home, Page::Protection, Page::Settings, Page::About])
}

#[test]
fn only_the_closed_title_of_the_page_shown_says_it_holds_it() {
    let window = test_window();
    for (title, _) in FAMILIES {
        button(&window, title).invoke_accessible_default_action();
    }
    let grouped: Vec<(&str, Page)> = FAMILIES
        .iter()
        .flat_map(|(title, screens)| screens.iter().map(|(_, page)| (*title, *page)))
        .collect();
    for page in every_page() {
        window.set_page(page);
        // `changed` handlers run on the next turn of the event loop.
        slint::platform::update_timers_and_animations();
        let holder = grouped
            .iter()
            .find(|(_, grouped_page)| *grouped_page == page)
            .map(|(title, _)| *title);
        for (title, _) in FAMILIES {
            let title_button = button(&window, title);
            let expected = if holder == Some(title) {
                "contient la page affichée"
            } else {
                ""
            };
            assert_eq!(
                title_button.accessible_description().as_deref(),
                Some(expected),
                "{page:?}: {title}"
            );
            // A title is never the page itself.
            assert_eq!(title_button.accessible_expandable(), Some(true));
            assert_eq!(title_button.accessible_item_selectable(), Some(false));
            assert_ne!(title_button.accessible_item_selected(), Some(true));
        }
    }
    // An entry or a screen is selected, never expandable.
    button(&window, "Nettoyage").invoke_accessible_default_action();
    window.set_page(Page::Cleaner);
    slint::platform::update_timers_and_animations();
    for label in ["Nettoyeur", "À propos"] {
        let entry = button(&window, label);
        assert_eq!(entry.accessible_expandable(), Some(false), "{label}");
        assert_eq!(entry.accessible_item_selectable(), Some(true), "{label}");
    }
    assert_eq!(
        button(&window, "Nettoyeur").accessible_item_selected(),
        Some(true)
    );
}

#[test]
fn a_group_opens_and_closes_with_the_keyboard_keeping_the_focus() {
    use slint::platform::Key;

    let window = test_window();
    // The fold button, home, the cleaning group and its three screens,
    // then the software group's title.
    for _ in 0..7 {
        press(&window, Key::Tab);
    }
    press(&window, Key::Return);
    assert!(!window.get_sidebar_software_open());
    assert_eq!(buttons(&window, "Applications"), 0);
    // A key held changes nothing more.
    for key in [Key::Return, Key::Space] {
        window
            .window()
            .dispatch_event(slint::platform::WindowEvent::KeyPressRepeated { text: key.into() });
        assert!(!window.get_sidebar_software_open(), "{key:?} held");
    }
    press(&window, Key::Space);
    assert!(
        window.get_sidebar_software_open(),
        "Space, on the title still"
    );
    press(&window, Key::Return);
    assert!(!window.get_sidebar_software_open());
    assert_eq!(window.get_page(), Page::Home, "a title leads nowhere");
    // The rest of the sidebar, two stops fewer, its last entry About.
    for _ in 7..SIDEBAR_STOPS - 2 {
        press(&window, Key::Tab);
    }
    press(&window, Key::Return);
    assert_eq!(window.get_page(), Page::About);
}

/// The lowest window the sidebar allows (`Theme.sidebar-min-height`).
const LOWEST: f32 = 500.0;
/// High enough for every entry of the sidebar at once.
const WHOLE_SIDEBAR: f32 = 900.0;

fn set_height(window: &AppWindow, height: f32) {
    window
        .window()
        .set_size(slint::LogicalSize::new(1280.0, height));
    slint::platform::update_timers_and_animations();
}

/// Where the entry `label` of the sidebar starts and ends in the window.
fn span(window: &AppWindow, label: &str) -> (f32, f32) {
    let entry = button(window, label);
    let top = entry.absolute_position().y;
    (top, top + entry.size().height)
}

/// The entries of the sidebar that scroll in a low window, top to
/// bottom.
fn scrolled_entries() -> Vec<&'static str> {
    let mut entries = vec!["Accueil"];
    for (title, screens) in FAMILIES {
        if title == "Historique" {
            entries.push("Protection");
        }
        entries.push(title);
        entries.extend(screens.iter().map(|(label, _)| label));
    }
    entries
}

#[test]
fn in_a_low_window_the_entry_of_the_keyboard_scrolls_into_view() {
    use slint::platform::Key;

    let window = test_window();
    set_height(&window, LOWEST);
    let ends = || {
        (
            span(&window, "Replier la barre latérale"),
            span(&window, "Réglages"),
        )
    };
    let fixed = ends();
    let ((_, head), (foot, _)) = fixed;
    // An entry scrolled away is not found.
    assert_eq!(buttons(&window, "Historique"), 0, "too low for all");
    let shown = |label| {
        slint::platform::update_timers_and_animations();
        let (top, bottom) = span(&window, label);
        assert!(top >= head && bottom <= foot, "{label}: {top} {bottom}");
        assert_eq!(ends(), fixed, "the head and the foot stay");
    };
    // The fold button, then each entry, down and back up.
    press(&window, Key::Tab);
    let entries = scrolled_entries();
    for label in &entries {
        press(&window, Key::Tab);
        shown(label);
    }
    assert_eq!(buttons(&window, "Accueil"), 0, "scrolled away");
    for label in entries.iter().rev().skip(1) {
        press(&window, Key::Backtab);
        shown(label);
    }
}

#[test]
fn the_wheel_scrolls_the_entries_only_when_the_window_is_too_low() {
    use slint::platform::WindowEvent;

    let window = test_window();
    let scroll = |delta_y| {
        let (top, bottom) = span(&window, "Nettoyeur");
        let entry = button(&window, "Nettoyeur");
        window
            .window()
            .dispatch_event(WindowEvent::PointerScrolled {
                position: slint::LogicalPosition::new(
                    entry.absolute_position().x + entry.size().width / 2.0,
                    f32::midpoint(top, bottom),
                ),
                delta_x: 0.0,
                delta_y,
            });
        slint::platform::update_timers_and_animations();
    };
    set_height(&window, 900.0);
    let first = span(&window, "Accueil");
    scroll(-30.0);
    assert_eq!(span(&window, "Accueil"), first, "all of them shown");

    set_height(&window, LOWEST);
    let foot = span(&window, "Réglages");
    // Lower still, the sidebar keeps its height: its foot stays.
    set_height(&window, LOWEST - 40.0);
    assert_eq!(span(&window, "Réglages"), foot);
    set_height(&window, LOWEST);
    scroll(-30.0);
    assert!(span(&window, "Accueil").0 < first.0);
    assert_eq!(span(&window, "Réglages"), foot);
    // Room for all of them again: none stays out of view.
    set_height(&window, 900.0);
    assert_eq!(span(&window, "Accueil"), first);
}

/// The menu of the family `title` in the folded sidebar, opened as a
/// screen reader does.
fn open_menu(window: &AppWindow, title: &str) {
    button(window, title).invoke_accessible_default_action();
    settle();
}

/// `changed` handlers run on the next turns of the event loop: the
/// screen chosen in a menu, then its focus.
fn settle() {
    slint::platform::update_timers_and_animations();
    slint::platform::update_timers_and_animations();
}

/// Clicks at `position` of the window.
fn click(window: &AppWindow, position: slint::LogicalPosition) {
    use slint::platform::{PointerEventButton, WindowEvent};

    let button = PointerEventButton::Left;
    for event in [
        WindowEvent::PointerMoved { position },
        WindowEvent::PointerPressed { position, button },
        WindowEvent::PointerReleased { position, button },
    ] {
        window.window().dispatch_event(event);
    }
    settle();
}

/// Presses and releases a side button of the mouse over the page, as
/// winit's events do.
fn press_side(window: &AppWindow, button: slint::platform::PointerEventButton) {
    use slint::platform::WindowEvent;

    let position = slint::LogicalPosition::new(600.0, 300.0);
    window.set_side_button_held(true);
    window
        .window()
        .dispatch_event(WindowEvent::PointerPressed { position, button });
    window.set_side_button_held(false);
    window
        .window()
        .dispatch_event(WindowEvent::PointerReleased { position, button });
    settle();
}

#[test]
fn the_side_buttons_of_the_mouse_go_through_the_screens_shown() {
    use slint::platform::PointerEventButton::{Back, Forward};

    let window = test_window();
    for label in ["Nettoyeur", "À propos"] {
        button(&window, label).invoke_accessible_default_action();
        settle();
    }
    for (side, expected) in [
        (Back, Page::Cleaner),
        (Back, Page::Home),
        (Back, Page::Home),
        (Forward, Page::Cleaner),
        (Forward, Page::About),
        (Forward, Page::About),
    ] {
        press_side(&window, side);
        assert_eq!(window.get_page(), expected, "{side:?}");
    }
    // The page is clicked as before once the button is let go.
    click(&window, middle(&window, "Accueil"));
    assert_eq!(window.get_page(), Page::Home);
}

#[test]
fn a_dialog_open_keeps_the_side_buttons_from_leaving_its_screen() {
    use slint::platform::PointerEventButton::Back;

    let window = test_window();
    for page in [Page::About, Page::Home] {
        window.set_page(page);
        settle();
    }
    button(&window, "Personnaliser").invoke_accessible_default_action();
    settle();
    button(&window, "Rétablir la disposition par défaut").invoke_accessible_default_action();
    settle();
    press_side(&window, Back);
    assert_eq!(window.get_page(), Page::Home);
    button(&window, "Annuler").invoke_accessible_default_action();
    settle();
    press_side(&window, Back);
    assert_eq!(window.get_page(), Page::About);
}

/// The middle of the button `label`.
fn middle(window: &AppWindow, label: &str) -> slint::LogicalPosition {
    let button = button(window, label);
    slint::LogicalPosition::new(
        button.absolute_position().x + button.size().width / 2.0,
        button.absolute_position().y + button.size().height / 2.0,
    )
}

#[test]
fn the_folded_sidebar_reaches_every_screen_by_the_menu_of_its_family() {
    let window = test_window();
    for (title, _) in FAMILIES {
        button(&window, title).invoke_accessible_default_action();
    }
    for narrow in [false, true] {
        if narrow {
            button(&window, "Déplier la barre latérale").invoke_accessible_default_action();
            resize(&window, 1000);
        } else {
            button(&window, "Replier la barre latérale").invoke_accessible_default_action();
        }
        for (title, screens) in FAMILIES {
            for &(label, page) in screens {
                let icon = button(&window, title);
                assert!(icon.size().width < 50.0, "{title} folded");
                assert_eq!(icon.accessible_expanded(), Some(false));
                assert_eq!(buttons(&window, label), 0, "{label} in its menu only");
                open_menu(&window, title);
                assert_eq!(button(&window, title).accessible_expanded(), Some(true));
                let tops: Vec<f32> = screens
                    .iter()
                    .map(|(other, _)| button(&window, other).absolute_position().y)
                    .collect();
                assert!(tops.is_sorted(), "{title}: {tops:?}");

                button(&window, label).invoke_accessible_default_action();
                settle();
                assert_eq!(window.get_page(), page);
                assert_eq!(buttons(&window, label), 0, "closed by the choice");

                // The icon of its family alone shows it, then its screen
                // in the menu, alone too.
                for (other, _) in FAMILIES {
                    let holds = if other == title {
                        "contient la page affichée"
                    } else {
                        ""
                    };
                    assert_eq!(
                        button(&window, other).accessible_description().as_deref(),
                        Some(holds),
                        "{label}: {other}"
                    );
                }
                assert_eq!(
                    ElementHandle::find_by_element_id(&window, "NavItem::current").count(),
                    1,
                    "one mark"
                );
                open_menu(&window, title);
                for (other, _) in screens {
                    let shown = if *other == label {
                        "page affichée"
                    } else {
                        ""
                    };
                    assert_eq!(
                        button(&window, other).accessible_description().as_deref(),
                        Some(shown),
                        "{label}: {other}"
                    );
                }
                press(&window, slint::platform::Key::Escape);
                settle();
            }
        }
    }
    // Widened again, the groups as they were left: closed.
    resize(&window, 1280);
    for (title, screens) in FAMILIES {
        assert_eq!(button(&window, title).accessible_expanded(), Some(false));
        for (label, _) in screens {
            assert_eq!(buttons(&window, label), 0, "{label} widened");
        }
    }
}

#[test]
fn a_family_s_menu_answers_the_keyboard() {
    use slint::platform::{Key, WindowEvent};

    let window = test_window();
    resize(&window, 1000);
    let press = |key| {
        press(&window, key);
        settle();
    };
    // Home, then the families: storage the fourth.
    for _ in 0..5 {
        press(Key::Tab);
    }
    // Opened on its first screen; Enter held chooses nothing.
    press(Key::Return);
    window
        .window()
        .dispatch_event(WindowEvent::KeyPressRepeated {
            text: Key::Return.into(),
        });
    settle();
    assert_eq!(window.get_page(), Page::Home, "held");
    assert_eq!(buttons(&window, "Doublons"), 1);
    press(Key::Return);
    assert_eq!(window.get_page(), Page::Duplicates);
    assert_eq!(buttons(&window, "Doublons"), 0);

    // The focus back on the icon: Space opens it again. The arrows stop
    // at both ends.
    for (keys, page) in [
        (&[Key::DownArrow][..], Page::LargeFiles),
        (
            &[Key::DownArrow, Key::DownArrow, Key::UpArrow],
            Page::LargeFiles,
        ),
        (&[Key::DownArrow; 5], Page::DiskHealth),
        (
            &[Key::DownArrow, Key::UpArrow, Key::UpArrow],
            Page::Duplicates,
        ),
        (&[Key::End], Page::DiskHealth),
        (&[Key::End, Key::Home], Page::Duplicates),
        // Tab moves too, and the arrows go on from there.
        (&[Key::Tab, Key::Tab, Key::DownArrow], Page::DiskHealth),
    ] {
        window.set_page(Page::Home);
        press(Key::Space);
        for key in keys {
            press(*key);
        }
        press(Key::Space);
        assert_eq!(window.get_page(), page, "{keys:?}");
    }

    // Escape: nothing chosen, the focus back on the icon.
    window.set_page(Page::Home);
    press(Key::Return);
    press(Key::DownArrow);
    press(Key::Escape);
    assert_eq!(buttons(&window, "Doublons"), 0);
    assert_eq!(window.get_page(), Page::Home);
    // Above it, the family of the monitor.
    press(Key::Backtab);
    press(Key::Return);
    press(Key::Return);
    assert_eq!(window.get_page(), Page::Monitor);
}

#[test]
fn a_family_s_menu_answers_the_mouse() {
    use slint::platform::Key;

    const FOLDED_SIDEBAR: f32 = 64.0;
    const MENU_GAP: f32 = 4.0;

    let window = test_window();
    resize(&window, 1000);
    let open = || buttons(&window, "Mises à jour") == 1;

    click(&window, middle(&window, "Logiciels"));
    assert!(open());
    // A button of the menu is placed from the menu's start: just after
    // the folded sidebar, its first screen beside the icon.
    let icon = middle(&window, "Logiciels");
    let first = middle(&window, "Applications");
    let second = middle(&window, "Mises à jour");
    click(
        &window,
        slint::LogicalPosition::new(
            FOLDED_SIDEBAR + MENU_GAP + second.x,
            icon.y + second.y - first.y,
        ),
    );
    assert_eq!(window.get_page(), Page::Updates);
    assert!(!open());

    // A click outside closes it and does nothing else, on the page, on
    // its own icon or on another entry.
    let page = slint::LogicalPosition::new(700.0, 500.0);
    for outside in [
        page,
        middle(&window, "Logiciels"),
        middle(&window, "À propos"),
    ] {
        click(&window, middle(&window, "Logiciels"));
        assert!(open());
        click(&window, outside);
        assert!(!open(), "{outside:?}");
        assert_eq!(window.get_page(), Page::Updates, "{outside:?}");
    }

    // Opened with the mouse, Escape gives the focus to the icon, not back
    // to Home, which had it.
    press(&window, Key::Tab);
    click(&window, middle(&window, "Logiciels"));
    press(&window, Key::Escape);
    settle();
    assert!(!open());
    press(&window, Key::Return);
    settle();
    assert!(open());

    // Unfolded while it is open: the sidebar shows the screens itself.
    resize(&window, 1280);
    settle();
    assert!(open(), "once, in the sidebar");
}

#[test]
fn every_page_narrows_its_margin_in_a_narrow_window() {
    let window = test_window();
    set_height(&window, WHOLE_SIDEBAR);
    // Each page's title, after the sidebar and the margin. The other
    // pages are measured with their state, next to it.
    for (page, title) in [
        ("Nettoyeur", "Nettoyeur"),
        ("Réglages", "Réglages"),
        ("Mises à jour", "Mises à jour"),
        ("Évolution du disque", "Évolution du disque"),
        ("Activité", "Activité"),
        ("Corbeille", "Corbeille"),
        ("Doublons", "Doublons"),
        ("Gros fichiers", "Gros fichiers"),
        ("Téléchargements", "Téléchargements"),
        ("Santé des disques", "Santé des disques"),
        ("Applications", "Applications"),
        ("À propos", "À propos"),
    ] {
        resize(&window, 1280);
        button(&window, page).invoke_accessible_default_action();
        let wide = start_of(&window, title);
        assert!((wide - (248.0 + 32.0)).abs() < 1.0, "{page}: {wide}");
        resize(&window, 1000);
        let narrow = start_of(&window, title);
        assert!((narrow - (64.0 + 24.0)).abs() < 1.0, "{page}: {narrow}");
    }
}

#[test]
fn each_change_of_the_sidebar_is_traced_once() {
    i_slint_backend_testing::init_no_event_loop();
    // Narrow from its creation, never sized yet.
    let Screens { window, .. } = window(
        cleaner::tests::seams_never_scanning(),
        dashboard::tests::inert(),
        Language::French,
    )
    .unwrap();
    let shown = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let recorded = std::rc::Rc::clone(&shown);
    window.on_sidebar_shown(move |chosen_folded, narrow| {
        recorded.borrow_mut().push((chosen_folded, narrow));
    });
    // A choice before the first width is said with it, narrow still.
    window.set_sidebar_chosen_folded(true);
    slint::platform::update_timers_and_animations();
    resize(&window, 900);
    window.set_sidebar_chosen_folded(false);
    slint::platform::update_timers_and_animations();
    resize(&window, 1280);
    resize(&window, 1300);
    resize(&window, 1000);
    assert_eq!(
        *shown.borrow(),
        [(true, true), (false, true), (false, false), (false, true)]
    );
}

#[test]
fn a_window_that_opens_narrow_opens_with_the_sidebar_folded() {
    i_slint_backend_testing::init_no_event_loop();
    // As wide as the testing backend makes it: never resized.
    let Screens { window, .. } = window(
        cleaner::tests::seams_never_scanning(),
        dashboard::tests::inert(),
        Language::French,
    )
    .unwrap();
    assert!(window.window().size().width < 1100, "a narrow window");
    assert!(button(&window, "Accueil").size().width < 50.0);
    assert!(
        ElementHandle::find_by_accessible_label(&window, "Déplier la barre latérale")
            .next()
            .is_none()
    );
}

#[test]
fn the_licenses_scroll_with_the_keyboard_within_their_bounds() {
    use slint::platform::Key;

    let window = test_window();
    // The sidebar to About (chosen), then the licenses.
    for _ in 0..SIDEBAR_STOPS {
        press(&window, Key::Tab);
    }
    press(&window, Key::Return);
    press(&window, Key::Tab);
    let once = said_once();
    let (first, beyond, last) = (&once[0], &once[2], once.last().unwrap());
    // Where a paragraph shows, none when it is not laid out.
    let top = |paragraph: &str| {
        ElementHandle::find_by_accessible_label(&window, paragraph)
            .next()
            .map(|element| element.absolute_position().y)
    };
    let start = top(first).unwrap();
    press(&window, Key::DownArrow);
    let step = start - top(first).unwrap();
    assert!(step > 0.0, "down scrolls the text up");
    press(&window, Key::UpArrow);
    press(&window, Key::UpArrow);
    assert!(
        (top(first).unwrap() - start).abs() < 0.5,
        "never above the first line"
    );
    assert_eq!(top(beyond), None, "beyond the first page");
    press(&window, Key::PageDown);
    assert_eq!(top(first), None, "a page is more than a line");
    assert!(top(beyond).is_some(), "it reaches the next page");
    press(&window, Key::PageUp);
    assert!((top(first).unwrap() - start).abs() < 0.5, "a page back up");
    assert_eq!(top(last), None, "the end not laid out yet");
    press(&window, Key::End);
    let bottom = top(last).expect("the end shown");
    press(&window, Key::End);
    press(&window, Key::PageDown);
    press(&window, Key::DownArrow);
    assert!(
        (top(last).unwrap() - bottom).abs() < 0.5,
        "the end is the last line"
    );
    press(&window, Key::Home);
    assert!(
        (top(first).unwrap() - start).abs() < 0.5,
        "home goes back to the top"
    );
}

/// An `@tr` text, in the component it is in (its translation context),
/// with its plural form when it has one.
struct Translatable {
    component: String,
    text: String,
    plural: Option<String>,
}

/// Every `@tr` text of `ui/`. A call this parser cannot read is a
/// failure, never a text left unchecked.
fn translatable_texts() -> Vec<Translatable> {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
    let mut texts = Vec::new();
    for file in fs::read_dir(directory).unwrap() {
        let path = file.unwrap().path();
        let source = fs::read_to_string(&path).unwrap();
        let mut component = String::new();
        let mut read = 0;
        for line in source.lines() {
            let declaration = line.trim_start();
            if let Some(rest) = [
                "export component ",
                "component ",
                "export global ",
                "global ",
            ]
            .iter()
            .find_map(|keyword| declaration.strip_prefix(keyword))
            {
                component = rest.split_whitespace().next().unwrap().to_owned();
            }
            for call in line.split("@tr(\"").skip(1) {
                let text = call.split('"').next().unwrap();
                let after = call[text.len() + 1..].trim_start();
                assert!(
                    !text.ends_with('\\') && !after.starts_with("=>"),
                    "{}: a form of @tr this test cannot read: {line}",
                    path.display()
                );
                // `"singular" | "plural" % count`, on the same line.
                let plural = after.strip_prefix('|').map(|rest| {
                    let plural = rest.trim_start().strip_prefix('"').and_then(|rest| {
                        rest.split_once('"')
                            .filter(|(_, after)| after.trim_start().starts_with('%'))
                    });
                    let (plural, _) = plural.unwrap_or_else(|| {
                        panic!(
                            "{}: a plural form this test cannot read: {line}",
                            path.display()
                        )
                    });
                    plural.to_owned()
                });
                texts.push(Translatable {
                    component: component.clone(),
                    text: text.to_owned(),
                    plural,
                });
                read += 1;
            }
        }
        assert_eq!(
            source.matches("@tr").count(),
            read,
            "{}: an @tr this test cannot read",
            path.display()
        );
    }
    texts
}

/// Where the desktop entry of `APP_ID` lies: named after it, as GNOME
/// looks it up.
fn desktop_entry() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packaging/linux")
        .join(format!("{APP_ID}.desktop"))
}

/// The desktop entry names the application id as its icon and its
/// window class, and the scripts that install it the same id.
#[test]
fn the_desktop_entry_and_its_scripts_carry_the_application_id() {
    let entry = fs::read_to_string(desktop_entry()).unwrap();
    for key in ["Icon", "StartupWMClass"] {
        let values: Vec<&str> = entry
            .lines()
            .filter_map(|line| line.strip_prefix(key)?.strip_prefix('='))
            .collect();
        assert_eq!(values, [APP_ID], "{key}");
    }
    for script in ["install-desktop-entry.sh", "deb/assemble.sh"] {
        let read = fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../packaging/linux")
                .join(script),
        )
        .unwrap();
        assert!(
            read.contains(&format!("\nreadonly APP_ID={APP_ID}\n")),
            "{script}"
        );
    }
}

/// Texts the same in both languages.
const SAME_IN_ENGLISH: [&str; 37] = [
    "SSD",
    "Image",
    "Images",
    "Document",
    "Documents",
    "Archive",
    "Archives",
    "Type",
    "{}, {}",
    "{}, {}, {}",
    "Version {}",
    "{} {}",
    "{} → {}",
    "{} {} {}",
    "Applications",
    "Distribution",
    "{} · {}",
    "{} ({})",
    "Exclusions",
    "Extension",
    "Français",
    "English",
    "{} min",
    "2 min",
    "{} h",
    "snap",
    "{}, version {}",
    "{}, ",
    "Deb",
    "Snap",
    "Flatpak",
    "Source",
    "{}. {}",
    "Protection",
    "port {}",
    "ports {}",
    "{} copies",
];

#[test]
fn no_text_shown_has_an_em_dash() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = vec![
        manifest.join("lang/en/LC_MESSAGES/okapi-app.po"),
        desktop_entry(),
    ];
    files.extend(
        fs::read_dir(manifest.join("ui"))
            .unwrap()
            .map(|file| file.unwrap().path()),
    );
    for file in files {
        let text = fs::read_to_string(&file).unwrap();
        assert!(!text.contains('\u{2014}'), "{}", file.display());
    }
}

#[test]
fn every_text_is_translated_into_english() {
    let po_file = Path::new(env!("CARGO_MANIFEST_DIR")).join("lang/en/LC_MESSAGES/okapi-app.po");
    let po = fs::read_to_string(po_file).unwrap();
    let texts = translatable_texts();
    for Translatable {
        component,
        text,
        plural,
    } in texts
    {
        let plural_line = plural
            .as_ref()
            .map(|plural| format!("msgid_plural \"{plural}\"\n"))
            .unwrap_or_default();
        let head = format!("msgctxt \"{component}\"\nmsgid \"{text}\"\n{plural_line}");
        let (before, entry) = po.split_once(&head).unwrap_or_default();
        // Its translations, up to the next entry.
        let entry = entry.split("\n\n").next().unwrap_or_default();
        // Each form in English, against the French it stands for.
        let forms = match &plural {
            None => vec![("msgstr \"", &text)],
            Some(plural) => vec![("msgstr[0] \"", &text), ("msgstr[1] \"", plural)],
        };
        for (form, french) in forms {
            let translation = entry
                .split_once(form)
                .and_then(|(_, rest)| rest.split('"').next())
                .unwrap_or_default();
            assert!(!translation.is_empty(), "{component}: {french}");
            assert!(
                translation != french || SAME_IN_ENGLISH.contains(&french.as_str()),
                "{component}: {french}: left in French"
            );
            assert!(
                !before.trim_end().ends_with("#, fuzzy"),
                "{component}: {french}: fuzzy, so never applied"
            );
            for placeholder in ["{}", "{n}"] {
                assert_eq!(
                    translation.matches(placeholder).count(),
                    french.matches(placeholder).count(),
                    "{component}: {french}: the placeholders are kept"
                );
            }
        }
    }
}

/// The interface alone, on `page`: no screen's reading changes it.
fn bare_on(page: Page) -> AppWindow {
    i_slint_backend_testing::init_no_event_loop();
    let window = AppWindow::new().unwrap();
    window.set_page(page);
    window
}

/// What `window` says beside its title, once drawn again.
fn reads(window: &AppWindow, text: &str) -> bool {
    slint::platform::update_timers_and_animations();
    shows(window, text)
}

/// The largest width and height `window` lets the desktop give it.
fn largest(window: &AppWindow) -> (f32, f32) {
    use slint::private_unstable_api::re_exports::{ItemTreeRc, Orientation, WindowInner};
    let inner = WindowInner::from_pub(window.window());
    // Without it, the page just set is not built yet: nothing measured.
    inner.ensure_tree_instantiated();
    let tree = inner.component();
    let along = |orientation| {
        ItemTreeRc::borrow_pin(&tree)
            .as_ref()
            .layout_info(orientation)
            .max
    };
    (along(Orientation::Horizontal), along(Orientation::Vertical))
}

#[test]
fn no_screen_bounds_the_window() {
    // Catches a bounded block with nothing stretching beside it: opening its
    // screen shrinks the window, which stays so.
    let largest_screen = 16_384.0;
    let window = test_window();
    let bounded: Vec<_> = every_page()
        .map(|page| {
            window.set_page(page);
            (page, largest(&window))
        })
        .filter(|(_, (width, height))| width.min(*height) < largest_screen)
        .collect();
    assert!(bounded.is_empty(), "{bounded:?}");
}

#[test]
fn a_screen_says_beside_its_title_what_it_reads_and_only_then() {
    let window = bare_on(Page::History);
    let history = window.global::<ui::History>();
    history.set_reading(ui::HistoryReading::Reading);
    assert!(reads(&window, "Lecture de l'historique…"));
    // Said once, by the line beside the title: its written words silent.
    assert_eq!(
        i_slint_backend_testing::ElementHandle::find_by_accessible_label(
            &window,
            "Lecture de l'historique…"
        )
        .count(),
        1
    );
    // Read again under a list shown: nothing said.
    history.set_rows(slint::ModelRc::new(slint::VecModel::from(vec![
        ui::HistoryRow::default(),
    ])));
    assert!(!reads(&window, "Lecture de l'historique…"));

    window.set_page(Page::DiskUsage);
    let disk = window.global::<ui::DiskUsage>();
    disk.set_volumes_state(ui::DiskVolumes::Reading);
    assert!(reads(&window, "Lecture des disques…"));
    disk.set_volumes_state(ui::DiskVolumes::Ready);
    assert!(!reads(&window, "Lecture des disques…"));

    // Each screen its own folders' reading, never the other's.
    let large = window.global::<ui::LargeFiles>();
    let duplicates = window.global::<ui::Duplicates>();
    large.set_folders_state(ui::FoldersState::Reading);
    duplicates.set_folders_state(ui::FoldersState::Read);
    window.set_page(Page::LargeFiles);
    assert!(reads(&window, "Lecture de vos dossiers…"));
    window.set_page(Page::Duplicates);
    assert!(!reads(&window, "Lecture de vos dossiers…"));
    large.set_folders_state(ui::FoldersState::None);
    duplicates.set_folders_state(ui::FoldersState::Reading);
    assert!(reads(&window, "Lecture de vos dossiers…"));
    window.set_page(Page::LargeFiles);
    assert!(!reads(&window, "Lecture de vos dossiers…"));
}

#[test]
fn the_applications_say_the_reading_of_the_tab_shown() {
    let window = bare_on(Page::Apps);
    let apps = window.global::<ui::Apps>();
    apps.set_reading(true);
    assert!(reads(&window, "Lecture des applis installées…"));
    apps.set_reading(false);
    // Each tab its own reading, never another's, nor any.
    window.global::<ui::Leftovers>().set_analysing(true);
    assert!(!reads(&window, "Recherche des restes…"));
    assert!(!reads(&window, "Recherche des anciennes versions…"));
    apps.set_tab(ui::AppsTab::Leftovers);
    assert!(reads(&window, "Recherche des restes…"));
    window.global::<ui::OldVersions>().set_finding(true);
    assert!(!reads(&window, "Recherche des anciennes versions…"));
    apps.set_tab(ui::AppsTab::OldVersions);
    assert!(reads(&window, "Recherche des anciennes versions…"));
    // The installed apps' reading comes first, on every tab.
    apps.set_reading(true);
    assert!(reads(&window, "Lecture des applis installées…"));
}

#[test]
fn the_updates_say_their_search_but_never_over_a_check_of_what_was_installed() {
    let window = bare_on(Page::Updates);
    let updates = window.global::<ui::Updates>();
    updates.set_step(ui::UpdatesStep::Searching);
    assert!(reads(&window, "Recherche des mises à jour…"));
    updates.set_refreshing(true);
    assert!(reads(&window, "Téléchargement des listes de paquets…"));
    updates.set_waiting(true);
    assert!(reads(
        &window,
        "Recherche en attente d'une autre installation…"
    ));
    updates.set_waiting(false);
    // The check after an installation searches too: its own card says it.
    updates.set_install_step(ui::InstallStep::Verifying);
    assert!(!reads(&window, "Téléchargement des listes de paquets…"));
}

#[test]
fn a_receipt_adds_a_word_only_when_nothing_or_not_all_went() {
    let window = bare_on(Page::Cleaner);
    let cleaner = window.global::<ui::Cleaner>();
    cleaner.set_step(ui::CleanerStep::Receipt);
    cleaner.set_ending(ui::CleanEnding::Done);
    cleaner.set_removed(3);
    let none = "Rien n'a été retiré : le détail par résultat est ci-dessous.";
    assert!(!reads(&window, none));
    cleaner.set_removed(0);
    assert!(reads(&window, none));
    // Some removed in part: something went.
    cleaner.set_partial(2);
    assert!(!reads(&window, none));
    cleaner.set_partial(0);
    cleaner.set_removed(3);
    cleaner.set_ending(ui::CleanEnding::Cancelled);
    assert!(reads(
        &window,
        "Ce qui n'était pas encore retiré est resté."
    ));
}

#[test]
fn the_large_files_panel_notes_only_what_the_badge_does_not_say() {
    let window = bare_on(Page::LargeFiles);
    let large = window.global::<ui::LargeFiles>();
    large.set_folder_names("Documents, Images".into());
    let free = ui::LargeFileRow {
        name: "a.iso".into(),
        ..ui::LargeFileRow::default()
    };
    let outside = ui::LargeFileRow {
        name: "b.vdi".into(),
        outside: true,
        ..ui::LargeFileRow::default()
    };
    large.set_rows(slint::ModelRc::new(slint::VecModel::from(vec![
        free, outside,
    ])));
    large.set_files(2);
    large.set_step(ui::ToolStep::Result);
    let note = "Ce fichier n'est dans aucun de ces dossiers : Documents, Images. Il appartient peut-être à une application.";
    large.set_current(1);
    assert!(reads(&window, note));
    large.set_current(0);
    assert!(!reads(&window, note));
}
