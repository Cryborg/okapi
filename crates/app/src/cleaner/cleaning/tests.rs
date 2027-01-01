use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use okapi_engine::ScanOptions;
use okapi_rules::{Os, RuleSet, TemplateVariables};
use slint::ComponentHandle as _;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::super::tests::{
    EXCLUSION_REFUSED, SIDEBAR_STOPS, Sandbox, button, checkbox, let_the_screen_settle, on_cleaner,
    press, refused_for_an_exclusion, refused_when, resize, seams_never_scanning, settle_files,
    shows, shows_a_text_starting, start_of, step, watch_until,
};
use super::super::{Inputs, Job, Seams};
use crate::ui;

/// The window on the results of an analysis of Applications alone.
fn on_results(seams: Seams) -> (ui::AppWindow, super::super::CleanerScreen) {
    let (window, screen) = on_cleaner(seams);
    for category in ["Système", "Jeux"] {
        checkbox(&window, category).invoke_accessible_default_action();
    }
    button(&window, "Analyser").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Results);
    let_the_screen_settle();
    (window, screen)
}

fn found(window: &ui::AppWindow, label: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(window, label)
        .find(|element| element.accessible_role() == Some(AccessibleRole::Checkbox))
        .unwrap_or_else(|| panic!("no line {label} in the results"))
}

/// The padlock that says `label`, beside one group only: never written.
fn padlock(window: &ui::AppWindow, label: &str) -> ElementHandle {
    let mut padlocks = ElementHandle::find_by_accessible_label(window, label)
        .filter(|element| element.accessible_role() == Some(AccessibleRole::Image));
    let padlock = padlocks.next().expect("a padlock");
    assert!(padlocks.next().is_none(), "one padlock only");
    assert!(
        !shows_a_text_starting(window, label),
        "said by the padlock, never in words"
    );
    padlock
}

/// A press and release of the pointer at the middle of `element`: through
/// the touch areas, as a mouse goes, never its accessible action.
fn click(window: &ui::AppWindow, element: &ElementHandle) {
    let corner = element.absolute_position();
    let size = element.size();
    click_at(
        window,
        slint::LogicalPosition::new(corner.x + size.width / 2.0, corner.y + size.height / 2.0),
    );
}

/// A little to the right of `element`, at its middle height.
fn right_of(element: &ElementHandle) -> slint::LogicalPosition {
    let corner = element.absolute_position();
    let size = element.size();
    slint::LogicalPosition::new(
        corner.x + size.width + size.height,
        corner.y + size.height / 2.0,
    )
}

/// A press and release of the pointer at `position`.
fn click_at(window: &ui::AppWindow, position: slint::LogicalPosition) {
    use slint::platform::{PointerEventButton, WindowEvent};
    let button = PointerEventButton::Left;
    window
        .window()
        .dispatch_event(WindowEvent::PointerPressed { position, button });
    window
        .window()
        .dispatch_event(WindowEvent::PointerReleased { position, button });
    slint::platform::update_timers_and_animations();
}

/// The button that unfolds the description of the group `group`, its
/// words `words`.
fn why_button(window: &ui::AppWindow, words: &str, group: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(window, words)
        .find(|button| button.accessible_description().as_deref() == Some(group))
        .unwrap_or_else(|| panic!("no button {words} for {group}"))
}

/// The description of the group of pip, in French.
const PIP_SAID: &str = "Paquets wheel et archives de sources téléchargés par pip.";

#[test]
fn a_description_unfolds_without_checking_its_group() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    settle_files();
    let (window, _screen) = on_results(sandbox.read(&sandbox.root.join("state")));
    let pip = "Cache de pip";
    let said = PIP_SAID;
    let why = || why_button(&window, "Pourquoi c'est sans risque", pip);
    let checked = || found(&window, pip).accessible_checked();
    assert_eq!(checked(), Some(true));
    let name = found(&window, pip);
    assert!(
        why().absolute_position().y >= name.absolute_position().y + name.size().height,
        "below the name, which keeps its room"
    );
    assert_eq!(why().accessible_expanded(), Some(false));
    assert!(!shows(&window, said));
    click(&window, &why());
    assert_eq!(why().accessible_expanded(), Some(true));
    assert!(shows(&window, said), "its description, in French");
    assert_eq!(
        checked(),
        Some(true),
        "a click on the button checks nothing"
    );
    let text = ElementHandle::find_by_accessible_label(&window, said)
        .next()
        .unwrap();
    click(&window, &text);
    assert_eq!(checked(), Some(true), "nor one on the description");
    click(&window, &found(&window, pip));
    assert_eq!(checked(), Some(false), "the checkbox itself does");
    click_at(&window, right_of(&found(&window, pip)));
    assert_eq!(checked(), Some(true), "so does the rest of its line");
    // Under the confirmation, the results are frozen, but a description
    // still folds.
    button(&window, "Nettoyer").invoke_accessible_default_action();
    let cleaner = window.global::<ui::Cleaner>();
    assert!(cleaner.get_confirming());
    let_the_screen_settle();
    cleaner.invoke_explain(1);
    slint::platform::update_timers_and_animations();
    assert!(!shows(&window, said), "folded");
    assert!(cleaner.get_confirming());
}

#[test]
fn under_the_confirmation_what_rust_refuses_is_said_disabled() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    settle_files();
    let (window, _screen) = on_cleaner(sandbox.read(&sandbox.root.join("state")));
    button(&window, "Analyser").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Results);
    let_the_screen_settle();
    let enabled = || {
        [
            found(&window, "Cache de pip"),
            button(&window, "Replier Applications"),
            button(&window, "Nouvelle analyse"),
            button(&window, "Tout désélectionner"),
            button(&window, "Retour au choix des catégories"),
            button(&window, "Nettoyer"),
        ]
        .map(|element| element.accessible_enabled().unwrap_or(true))
    };
    assert_eq!(enabled(), [true; 6]);
    button(&window, "Nettoyer").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    assert_eq!(enabled(), [false; 6]);
    // What Rust still does under it stays offered.
    let why = why_button(&window, "Pourquoi c'est sans risque", "Cache de pip");
    assert_ne!(why.accessible_enabled(), Some(false));
    let_the_screen_settle();
    button(&window, "Annuler").invoke_accessible_default_action();
    assert_eq!(enabled(), [true; 6]);
}

#[test]
fn a_group_left_to_choose_says_what_goes_and_stays_unchecked() {
    let sandbox = Sandbox::new();
    // A performance cache: left to the user's choice (invariant 5).
    sandbox.file("home/.cache/fontconfig/old");
    settle_files();
    let (window, _screen) = on_cleaner(sandbox.read(&sandbox.root.join("state")));
    button(&window, "Analyser").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Results);
    let_the_screen_settle();
    let fonts = "Cache des polices";
    assert!(
        ElementHandle::find_by_accessible_label(&window, "Pourquoi c'est sans risque")
            .all(|button| button.accessible_description().as_deref() != Some(fonts)),
        "never called safe"
    );
    let what = why_button(&window, "Ce qui part", fonts);
    click(&window, &what);
    assert_eq!(what.accessible_expanded(), Some(true));
    assert!(shows(
        &window,
        "Cache de rendu des polices de Fontconfig : recréé tout seul quand il manque."
    ));
    assert_eq!(found(&window, fonts).accessible_checked(), Some(false));
}

/// On the results of the default categories in `sandbox`, scanned with
/// `seams`, pip's cache preselected and `group` left to choose: the
/// confirmation says `sentence` only once `group` is checked. Gives the
/// window, the confirmation open over `group` checked.
fn confirmation_says_once_checked(
    sandbox: &Sandbox,
    seams: Seams,
    group: &str,
    sentence: &str,
) -> ui::AppWindow {
    sandbox.file("home/.cache/pip/old");
    settle_files();
    let (window, _screen) = on_cleaner(seams);
    button(&window, "Analyser").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Results);
    let_the_screen_settle();
    button(&window, "Nettoyer").invoke_accessible_default_action();
    // `changed` handlers run on the next turn of the event loop.
    slint::platform::update_timers_and_animations();
    assert!(shows_a_text_starting(&window, "Taille : "), "confirming");
    assert!(!shows(&window, sentence), "pip's cache alone");
    let_the_screen_settle();
    button(&window, "Annuler").invoke_accessible_default_action();
    let_the_screen_settle();

    found(&window, group).invoke_accessible_default_action();
    button(&window, "Nettoyer").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    assert!(shows(&window, sentence));
    window
}

/// A cache reset checked is said once, at the confirmation, never when
/// none is.
#[test]
fn the_confirmation_says_a_cache_reset_checked_is_built_again() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/fontconfig/old");
    let window = confirmation_says_once_checked(
        &sandbox,
        sandbox.read(&sandbox.root.join("state")),
        "Cache des polices",
        "Les caches retirés seront recréés : ce qui s'en sert démarrera un peu plus lentement la prochaine fois.",
    );
    assert!(
        !window.global::<ui::Cleaner>().get_confirm_trash(),
        "no trash checked"
    );
}

/// The trash checked is said once, at the confirmation: what leaves it
/// is gone for good. Never when it is not checked.
#[test]
fn the_confirmation_says_the_trash_checked_is_gone_for_good() {
    // Past the trash's minimum age: its entry just written changed now,
    // which keeps it until then (as the engine's own tests of the trash).
    const LATER: Duration = Duration::from_hours(24 * 40);
    let sandbox = Sandbox::new();
    // Put in the trash long before its rule's minimum age.
    sandbox.file("home/.local/share/Trash/files/old");
    let information = sandbox.file("home/.local/share/Trash/info/old.trashinfo");
    fs::write(
        information,
        "[Trash Info]\nPath=/home/a/old\nDeletionDate=2020-01-01T00:00:00\n",
    )
    .unwrap();
    let seams = sandbox.read(&sandbox.root.join("state"));
    let work = Arc::clone(&seams.work);
    let seams = Seams {
        work: Arc::new(move |job, cancel, progress| {
            let options = &job.options;
            let later = ScanOptions::new(
                options.now() + LATER,
                options.min_age(),
                options.exclusions().clone(),
            )
            .with_categories(options.categories().clone());
            work(
                Job {
                    options: later,
                    ..job
                },
                cancel,
                progress,
            )
        }),
        ..seams
    };
    let window = confirmation_says_once_checked(
        &sandbox,
        seams,
        "Corbeille",
        "Ce qui part de la corbeille ne pourra plus être restauré.",
    );
    let cleaner = window.global::<ui::Cleaner>();
    assert!(cleaner.get_confirm_trash());
    assert!(!cleaner.get_confirm_cache_reset(), "no cache reset checked");
}

#[test]
fn the_description_is_english_in_an_english_window() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    settle_files();
    let (window, _screen) = super::super::tests::on_cleaner_in(
        sandbox.read(&sandbox.root.join("state")),
        okapi_rules::Language::English,
    );
    for category in ["System", "Games"] {
        checkbox(&window, category).invoke_accessible_default_action();
    }
    let_the_screen_settle();
    button(&window, "Analyze").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Results);
    let_the_screen_settle();
    why_button(&window, "Why it's safe", "pip Cache").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    assert!(shows(
        &window,
        "pip downloaded wheel and source distribution cache"
    ));
}

/// Opens the confirmation, says it is understood, and deletes.
fn confirm(window: &ui::AppWindow) {
    button(window, "Nettoyer").invoke_accessible_default_action();
    assert!(window.global::<ui::Cleaner>().get_confirming());
    slint::platform::update_timers_and_animations();
    let_the_screen_settle();
    found(window, "J'ai compris que c'est définitif").invoke_accessible_default_action();
    button(window, "Supprimer définitivement").invoke_accessible_default_action();
}

#[test]
fn what_is_checked_is_cleaned_and_recorded_with_every_entry() {
    let sandbox = Sandbox::new();
    let old = sandbox.file("home/.cache/pip/old");
    settle_files();
    let (window, _screen) = on_results(sandbox.read(&sandbox.root.join("state")));
    assert_eq!(
        found(&window, "Applications").accessible_checked(),
        Some(true)
    );
    assert_eq!(
        found(&window, "Cache de pip").accessible_checked(),
        Some(true)
    );
    assert!(shows(&window, "Éléments : 1 sur 1"));
    confirm(&window);
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!(!old.exists(), "removed");
    assert!(shows(&window, "Nettoyage terminé"));
    assert_eq!(
        steps_shown(&window),
        [
            (ui::CleanStepKind::Check, ui::RowState::Done),
            (ui::CleanStepKind::Remove, ui::RowState::Done),
            (ui::CleanStepKind::History, ui::RowState::Done),
        ],
        "no part of root's"
    );
    assert!(shows(&window, "Vérification de chaque élément"));
    assert!(shows(&window, "Suppression des éléments vérifiés"));
    // Each said once, by its step, its figure or its line: the words
    // written beside them silent.
    assert!(!shows(&window, "1 sur 1"));
    assert!(shows(&window, "Retirées : 1"));
    assert!(!shows(&window, "Espace libéré"));
    assert!(shows(&window, "Déplier Retirées"));
    assert!(!shows(&window, "Retirées"));
    assert!(!shows(&window, "1"));
    let history = sandbox.history();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["removed"], 1);
    assert_eq!(
        sandbox.deletion_logs()[0][0]["path"],
        old.to_string_lossy().as_ref(),
        "the deletion log asked for"
    );
    button(&window, "Terminer").invoke_accessible_default_action();
    assert_eq!(step(&window), ui::CleanerStep::Receipt, "a double click");
    let_the_screen_settle();
    button(&window, "Terminer").invoke_accessible_default_action();
    assert_eq!(step(&window), ui::CleanerStep::Idle);
}

#[test]
fn a_result_s_figures_are_said_once_by_its_box() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    settle_files();
    let (window, _screen) = on_results(sandbox.read(&sandbox.root.join("state")));
    let pip = found(&window, "Cache de pip");
    // Unchecked, so that the size selected below is not its own.
    pip.invoke_accessible_default_action();
    let description = pip.accessible_description().unwrap();
    let (figures, state) = description.split_once(". ").unwrap();
    assert_eq!(state, "Présélectionné");
    let size = figures.strip_prefix("Éléments : 1, ").unwrap();
    // Its columns write them, silent.
    assert!(!shows(&window, size), "{size}");
    assert!(!shows(&window, "1"));
}

#[test]
fn nothing_is_removed_without_the_confirmation() {
    let sandbox = Sandbox::new();
    let old = sandbox.file("home/.cache/pip/old");
    settle_files();
    let (window, screen) = on_results(sandbox.read(&sandbox.root.join("state")));
    button(&window, "Nettoyer").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    // Enter twice on "Nettoyer": the second lands on "Annuler", which
    // keeps the confirmation open.
    press(&window, slint::platform::Key::Return);
    assert!(window.global::<ui::Cleaner>().get_confirming());
    let_the_screen_settle();
    assert_eq!(
        button(&window, "Supprimer définitivement").accessible_enabled(),
        Some(false),
        "not before it is understood"
    );
    // Rust deletes nothing either, whoever asks.
    window.global::<ui::Cleaner>().invoke_confirm_delete();
    assert_eq!(step(&window), ui::CleanerStep::Results);
    assert!(window.global::<ui::Cleaner>().get_confirming());
    // Under the confirmation, the results never change.
    found(&window, "Cache de pip").invoke_accessible_default_action();
    assert_eq!(
        found(&window, "Cache de pip").accessible_checked(),
        Some(true)
    );
    button(&window, "Nouvelle analyse").invoke_accessible_default_action();
    assert_eq!(step(&window), ui::CleanerStep::Results);
    button(&window, "Annuler").invoke_accessible_default_action();
    assert!(!window.global::<ui::Cleaner>().get_confirming());
    assert!(old.exists());
    // The second click of a double click on "Annuler" lands on the
    // results below: they do not change.
    found(&window, "Cache de pip").invoke_accessible_default_action();
    assert_eq!(
        found(&window, "Cache de pip").accessible_checked(),
        Some(true)
    );
    let_the_screen_settle();
    // A double click on "Analyser" lands on "Nettoyer", in its place.
    screen.settle();
    button(&window, "Nettoyer").invoke_accessible_default_action();
    assert!(!window.global::<ui::Cleaner>().get_confirming());
    // Nothing checked: nothing to clean.
    let_the_screen_settle();
    button(&window, "Tout désélectionner").invoke_accessible_default_action();
    assert_eq!(
        button(&window, "Nettoyer").accessible_enabled(),
        Some(false)
    );
    window.global::<ui::Cleaner>().invoke_clean();
    assert!(!window.global::<ui::Cleaner>().get_confirming());
}

#[test]
fn a_deletion_log_that_cannot_be_kept_removes_nothing() {
    let sandbox = Sandbox::new();
    let old = sandbox.file("home/.cache/pip/old");
    let not_a_directory = sandbox.file("state-is-a-file");
    settle_files();
    let (window, _screen) = on_results(sandbox.read(&not_a_directory));
    confirm(&window);
    assert_eq!(step(&window), ui::CleanerStep::Results);
    assert_eq!(
        window.global::<ui::Cleaner>().get_problem(),
        ui::SetupProblem::History
    );
    // Read by its banner, its written words silent.
    assert!(shows(
        &window,
        "L'historique ne peut pas être tenu alors que vous demandez le journal des suppressions : rien n'est supprimé. Le détail est dans le journal."
    ));
    assert!(!shows_a_text_starting(
        &window,
        "L'historique ne peut pas être tenu"
    ));
    assert!(old.exists());
    // An analysis may start: the refusal is then over.
    let_the_screen_settle();
    button(&window, "Nouvelle analyse").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Results);
    assert_eq!(
        window.global::<ui::Cleaner>().get_problem(),
        ui::SetupProblem::None
    );
}

#[test]
fn a_confirmation_open_stays_open_when_its_page_comes_back() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    settle_files();
    let (window, _screen) = on_results(sandbox.read(&sandbox.root.join("state")));
    button(&window, "Nettoyer").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    window.set_page(ui::Page::About);
    slint::platform::update_timers_and_animations();
    window.set_page(ui::Page::Cleaner);
    slint::platform::update_timers_and_animations();
    assert!(
        ElementHandle::find_by_accessible_label(&window, "Supprimer définitivement")
            .next()
            .is_some(),
        "never a frozen screen without its confirmation"
    );
}

/// A cleaning that waits for the test's go before cleaning for real.
fn held_back(seams: Seams) -> (Seams, std::sync::mpsc::Sender<()>) {
    let (go, gone) = std::sync::mpsc::channel::<()>();
    let gone = std::sync::Mutex::new(gone);
    let real = Arc::clone(&seams.clean);
    let clean: super::super::Clean = Arc::new(move |job, cancel, progress| {
        // A test that ends without its go drops it, which releases this
        // at once; the bound only spares a test stuck holding it.
        if gone
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(30))
            .is_err()
        {
            tracing::warn!("held back cleaning released by its bound");
        }
        real(job, cancel, progress)
    });
    (Seams { clean, ..seams }, go)
}

#[test]
fn closing_during_a_cleaning_waits_for_its_receipt_and_history() {
    let sandbox = Sandbox::new();
    let old = sandbox.file("home/.cache/pip/old");
    settle_files();
    let (seams, go) = held_back(sandbox.read(&sandbox.root.join("state")));
    let (window, screen) = on_results(seams);
    confirm(&window);
    assert_eq!(step(&window), ui::CleanerStep::Cleaning);
    window.window().show().unwrap();
    window.set_page(ui::Page::About);
    assert_eq!(
        screen.close_requested(),
        slint::CloseRequestResponse::KeepWindowShown,
        "the history line first"
    );
    assert!(shows(&window, "Annulation du nettoyage"));
    assert_eq!(
        window.get_page(),
        ui::Page::Cleaner,
        "shown, wherever the user was"
    );
    go.send(()).unwrap();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!(
        !window.window().is_visible(),
        "closed once the receipt is in"
    );
    assert!(old.exists(), "cancelled before its turn");
    assert!(shows(&window, "Nettoyage annulé"));
    let history = sandbox.history();
    assert_eq!(history.len(), 1, "recorded before the window went");
    assert_eq!(history[0]["kept"], 1);
}

#[test]
fn closing_again_during_a_cleaning_closes() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    settle_files();
    let (seams, go) = held_back(sandbox.read(&sandbox.root.join("state")));
    let (window, screen) = on_results(seams);
    confirm(&window);
    assert_eq!(
        screen.close_requested(),
        slint::CloseRequestResponse::KeepWindowShown
    );
    let_the_screen_settle();
    assert_eq!(
        screen.close_requested(),
        slint::CloseRequestResponse::HideWindow,
        "the user insisted"
    );
    go.send(()).unwrap();
    screen.shut_down();
    assert_eq!(
        sandbox.history().len(),
        1,
        "the cancelled cleaning finished in time: its line is written"
    );
}

#[test]
fn a_double_click_on_close_is_no_insistence() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    settle_files();
    let (seams, go) = held_back(sandbox.read(&sandbox.root.join("state")));
    let (window, screen) = on_results(seams);
    confirm(&window);
    for _ in 0..2 {
        assert_eq!(
            screen.close_requested(),
            slint::CloseRequestResponse::KeepWindowShown
        );
    }
    go.send(()).unwrap();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert_eq!(sandbox.history().len(), 1);
}

#[test]
fn cancelling_while_removing_keeps_the_check_done_and_the_removal_where_it_was() {
    let sandbox = Sandbox::new();
    for name in ["a", "b", "c"] {
        sandbox.file(&format!("home/.cache/pip/{name}"));
    }
    settle_files();
    let seams = sandbox.read(&sandbox.root.join("state"));
    let real = Arc::clone(&seams.clean);
    let (emitted, reached) = std::sync::mpsc::channel::<()>();
    let (go, gone) = std::sync::mpsc::channel::<()>();
    let gone = std::sync::Mutex::new(gone);
    // The check over and one entry removed, as the engine says them;
    // then the real cleaning, cancelled by then.
    let clean: super::super::Clean = Arc::new(move |job, cancel, progress| {
        let total = job.ids.len();
        for (pass, done) in [
            (super::CleanPass::Check, total),
            (super::CleanPass::Remove, 1),
        ] {
            progress
                .send(super::Progress::Cleaning {
                    pass,
                    done,
                    total,
                    removed_bytes: 0,
                })
                .unwrap();
        }
        emitted.send(()).unwrap();
        gone.lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(30))
            .unwrap();
        real(job, cancel, progress)
    });
    let (window, _screen) = on_results(Seams { clean, ..seams });
    confirm(&window);
    reached.recv_timeout(Duration::from_secs(30)).unwrap();
    let_the_screen_settle();
    button(&window, "Annuler le nettoyage").invoke_accessible_default_action();
    go.send(()).unwrap();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    let counted: Vec<_> = {
        use slint::Model as _;
        window
            .global::<ui::Cleaner>()
            .get_clean_steps()
            .iter()
            .map(|step| (step.kind, step.state, step.done, step.total))
            .collect()
    };
    assert_eq!(
        counted,
        [
            (ui::CleanStepKind::Check, ui::RowState::Done, 3, 3),
            (ui::CleanStepKind::Remove, ui::RowState::NotDone, 1, 3),
            (ui::CleanStepKind::History, ui::RowState::Done, 0, 0),
        ],
        "the entries left after the cancel never counted as gone through"
    );
}

#[test]
fn a_cancelled_cleaning_is_never_given_up() {
    let sandbox = Sandbox::new();
    let old = sandbox.file("home/.cache/pip/old");
    settle_files();
    let (seams, go) = held_back(sandbox.read(&sandbox.root.join("state")));
    let (window, _screen) = on_results(seams);
    confirm(&window);
    let_the_screen_settle();
    assert_eq!(
        steps_shown(&window),
        [
            (ui::CleanStepKind::Check, ui::RowState::Waiting),
            (ui::CleanStepKind::Remove, ui::RowState::Waiting),
            (ui::CleanStepKind::History, ui::RowState::Waiting),
        ],
        "every step shown from the start"
    );
    button(&window, "Annuler le nettoyage").invoke_accessible_default_action();
    assert_eq!(
        button(&window, "Annuler le nettoyage").accessible_enabled(),
        Some(false)
    );
    // Far beyond the time an analysis is given up after.
    for _ in 0..200 {
        i_slint_backend_testing::mock_elapsed_time(super::super::WATCH_EVERY);
        slint::platform::update_timers_and_animations();
    }
    assert_eq!(step(&window), ui::CleanerStep::Cleaning, "still waiting");
    go.send(()).unwrap();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!(shows(&window, "Nettoyage annulé"));
    assert!(old.exists());
    assert_eq!(sandbox.history().len(), 1);
    assert_eq!(
        steps_shown(&window),
        [
            (ui::CleanStepKind::Check, ui::RowState::NotDone),
            (ui::CleanStepKind::Remove, ui::RowState::NotDone),
            (ui::CleanStepKind::History, ui::RowState::Done),
        ],
        "cancelled before its check"
    );
}

#[test]
fn each_step_keeps_its_bar_as_the_passes_go() {
    use ui::RowState::{Done, NotDone, Running, Waiting};
    let states = |view: &super::CleanView| -> Vec<_> {
        view.steps(true, 3)
            .iter()
            .map(|step| (step.state, step.done, step.total))
            .collect()
    };
    let mut view = super::CleanView::default();
    assert_eq!(
        states(&view),
        [
            (Running, 0, 0),
            (Waiting, 0, 3),
            (Waiting, 0, 3),
            (Waiting, 0, 0)
        ],
        "root first, its bar sweeping"
    );
    view.admin_done = Some(true);
    view.check = Some((2, 3));
    assert_eq!(
        states(&view),
        [
            (Done, 0, 0),
            (Running, 2, 3),
            (Waiting, 0, 3),
            (Waiting, 0, 0)
        ]
    );
    view.check = Some((3, 3));
    view.remove = Some((1, 3));
    assert_eq!(
        states(&view),
        [(Done, 0, 0), (Done, 3, 3), (Running, 1, 3), (Waiting, 0, 0)],
        "the check stays shown, full"
    );
    view.admin_done = Some(false);
    assert_eq!(states(&view)[0], (NotDone, 0, 0), "said as soon as known");
    let kinds =
        |steps: Vec<ui::CleanStep>| -> Vec<_> { steps.iter().map(|step| step.kind).collect() };
    assert_eq!(
        kinds(view.steps(true, 0)),
        [ui::CleanStepKind::Admin, ui::CleanStepKind::History],
        "root's part alone: no pass of the user's"
    );
    assert_eq!(kinds(view.steps(false, 0)), [ui::CleanStepKind::History]);
}

/// What each step came to (root's, the check, the removal, the history),
/// and the entries it shows done.
fn ended(view: &super::CleanView, ended: Option<super::Ended>) -> Vec<(ui::RowState, i32)> {
    view.ended_steps(true, 3, ended)
        .iter()
        .map(|step| (step.state, step.done))
        .collect()
}

const ALL_DONE: super::Ended = super::Ended {
    admin_done: true,
    user: super::UserEnd::Whole,
    docker_done: true,
    recorded: true,
};

#[test]
fn a_step_is_done_only_to_its_end() {
    use ui::RowState::{Done, NotDone};
    let removing = super::CleanView {
        admin_done: Some(true),
        check: Some((3, 3)),
        remove: Some((1, 3)),
        ..super::CleanView::default()
    };
    assert_eq!(
        ended(&removing, Some(ALL_DONE)),
        [(Done, 0), (Done, 3), (Done, 3), (Done, 0)],
        "a pass done to its end counts every entry"
    );
    let cancelled = super::Ended {
        user: super::UserEnd::Cancelled,
        ..ALL_DONE
    };
    let cancelled_while_removing = super::CleanView {
        cancel_asked: true,
        ..removing
    };
    assert_eq!(
        ended(&cancelled_while_removing, Some(cancelled)),
        [(Done, 0), (Done, 3), (NotDone, 1), (Done, 0)],
        "cancelled during the removal: the check was over"
    );
    let checking = super::CleanView {
        check: Some((1, 3)),
        remove: None,
        ..cancelled_while_removing
    };
    assert_eq!(
        ended(&checking, Some(cancelled)),
        [(Done, 0), (NotDone, 1), (NotDone, 0), (Done, 0)],
        "cancelled during the check"
    );
    let between = super::CleanView {
        check: Some((3, 3)),
        ..checking
    };
    assert_eq!(
        ended(&between, Some(cancelled))[1],
        (Done, 3),
        "cancelled once the check was over"
    );
    let removing_only = super::CleanView {
        check: None,
        remove: Some((1, 3)),
        ..between
    };
    assert_eq!(
        ended(&removing_only, Some(cancelled))[1],
        (Done, 3),
        "the removal begun says the check was over"
    );
    let too_late = super::CleanView {
        check: Some((2, 3)),
        remove: None,
        ..removing_only
    };
    assert_eq!(
        ended(&too_late, Some(ALL_DONE)),
        [(Done, 0), (Done, 3), (Done, 3), (Done, 0)],
        "cancelled once everything was done: done, every entry counted"
    );
    let stopped = super::Ended {
        admin_done: false,
        user: super::UserEnd::Stopped,
        docker_done: false,
        recorded: false,
    };
    assert_eq!(
        ended(&super::CleanView::default(), Some(stopped)),
        [(NotDone, 0), (NotDone, 0), (NotDone, 0), (NotDone, 0)],
        "nothing of a stopped cleaning is done"
    );
}

#[test]
fn a_cleaning_whose_thread_dies_keeps_only_what_it_had_finished() {
    use ui::RowState::{Done, NotDone};
    let removing = super::CleanView {
        admin_done: Some(true),
        check: Some((3, 3)),
        remove: Some((1, 3)),
        ..super::CleanView::default()
    };
    assert_eq!(
        ended(&removing, None),
        [(Done, 0), (Done, 3), (NotDone, 1), (NotDone, 0)]
    );
}

/// Each step shown, by kind, with its state.
fn steps_shown(window: &ui::AppWindow) -> Vec<(ui::CleanStepKind, ui::RowState)> {
    use slint::Model as _;
    window
        .global::<ui::Cleaner>()
        .get_clean_steps()
        .iter()
        .map(|step| (step.kind, step.state))
        .collect()
}

#[test]
fn a_cleaning_whose_thread_dies_says_it_was_interrupted() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    settle_files();
    let seams = Seams {
        clean: Arc::new(|_, _, _| panic!("the cleaning thread dies, as a test asks")),
        ..sandbox.read(&sandbox.root.join("state"))
    };
    let (window, screen) = on_results(seams);
    confirm(&window);
    window.window().show().unwrap();
    assert_eq!(
        screen.close_requested(),
        slint::CloseRequestResponse::KeepWindowShown
    );
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!(
        window.window().is_visible(),
        "the lost deletion log is read before the window goes"
    );
    assert!(shows(&window, "Nettoyage interrompu"));
    assert!(shows(&window, "L'historique n'a pas été écrit."));
    assert!(
        steps_shown(&window)
            .iter()
            .all(|(_, state)| *state == ui::RowState::NotDone),
        "nothing it had not finished is said done"
    );
    assert!(window.global::<ui::Cleaner>().get_deletion_log_lost());
    assert!(shows_a_text_starting(
        &window,
        "Le journal des suppressions que vous demandez n'a pas été écrit"
    ));
}

#[test]
fn the_results_answer_the_keyboard() {
    use slint::platform::Key;

    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    settle_files();
    let (window, _screen) = on_results(sandbox.read(&sandbox.root.join("state")));
    // The sidebar, "Nouvelle analyse", the three headers that sort,
    // then the fold of Applications.
    for _ in 0..SIDEBAR_STOPS + 5 {
        press(&window, Key::Tab);
    }
    let fold = || {
        ElementHandle::find_by_accessible_label(&window, "Replier Applications")
            .chain(ElementHandle::find_by_accessible_label(
                &window,
                "Déplier Applications",
            ))
            .next()
            .unwrap()
    };
    assert_eq!(fold().accessible_expanded(), Some(true));
    press(&window, Key::Return);
    assert_eq!(fold().accessible_expanded(), Some(false));
    assert!(
        ElementHandle::find_by_accessible_label(&window, "Cache de pip")
            .next()
            .is_none(),
        "folded away"
    );
    press(&window, Key::Return);
    assert_eq!(fold().accessible_expanded(), Some(true), "the focus stayed");
    // The category's checkbox, then the group's.
    press(&window, Key::Tab);
    press(&window, Key::Tab);
    press(&window, Key::Space);
    assert_eq!(
        found(&window, "Cache de pip").accessible_checked(),
        Some(false)
    );
}

#[test]
fn the_arrows_go_from_one_box_of_the_results_to_the_other() {
    use slint::platform::Key;

    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/yarn/old");
    sandbox.file("home/.cache/pip/old");
    settle_files();
    let (window, _screen) = on_results(sandbox.read(&sandbox.root.join("state")));
    // As above, then the category's checkbox.
    for _ in 0..SIDEBAR_STOPS + 6 {
        press(&window, Key::Tab);
    }
    let press_and_show = |key| {
        press(&window, key);
        slint::platform::update_timers_and_animations();
    };
    let checked = || {
        ["Cache de Yarn", "Cache de pip"]
            .map(|group| found(&window, group).accessible_checked() == Some(true))
    };
    press_and_show(Key::DownArrow);
    press_and_show(Key::DownArrow);
    press_and_show(Key::Space);
    assert_eq!(checked(), [true, false], "down to pip");
    press_and_show(Key::UpArrow);
    press_and_show(Key::Space);
    assert_eq!(checked(), [false, false], "up to Yarn");
    press_and_show(Key::End);
    press_and_show(Key::Space);
    assert_eq!(checked(), [false, true], "to the last");
    press_and_show(Key::Home);
    press_and_show(Key::Space);
    // A category in part checked unchecks whole.
    assert_eq!(checked(), [false, false], "to the first, the category's");
}

#[test]
fn only_the_groups_checked_are_cleaned() {
    let sandbox = Sandbox::new();
    // Yarn, pip, Pipenv: the rules' order; the one in the middle stays.
    let yarn = sandbox.file("home/.cache/yarn/old");
    let pip = sandbox.file("home/.cache/pip/old");
    let pipenv = sandbox.file("home/.cache/pipenv/old");
    settle_files();
    let (window, _screen) = on_results(sandbox.read(&sandbox.root.join("state")));
    found(&window, "Cache de pip").invoke_accessible_default_action();
    assert_eq!(
        found(&window, "Cache de pip").accessible_checked(),
        Some(false)
    );
    assert!(shows(&window, "Éléments : 2 sur 3"));
    button(&window, "Nettoyer").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    assert!(shows_a_text_starting(
        &window,
        "Taille : 14 o. Éléments : 2."
    ));
    let_the_screen_settle();
    // Said once, by its box: its written words are silent.
    assert_eq!(
        ElementHandle::find_by_accessible_label(&window, "J'ai compris que c'est définitif")
            .count(),
        1
    );
    found(&window, "J'ai compris que c'est définitif").invoke_accessible_default_action();
    button(&window, "Supprimer définitivement").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!(!yarn.exists());
    assert!(pip.exists(), "unchecked, never cleaned (invariant 1)");
    assert!(!pipenv.exists());
    let mut paths: Vec<String> = sandbox.deletion_logs()[0]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["path"].as_str().unwrap().to_owned())
        .collect();
    paths.sort();
    let mut expected = [pipenv, yarn].map(|path| path.to_string_lossy().into_owned());
    expected.sort();
    assert_eq!(paths, expected);
}

#[test]
fn the_confirmation_starts_on_cancel_and_closes_with_escape() {
    use slint::platform::Key;

    let sandbox = Sandbox::new();
    let old = sandbox.file("home/.cache/pip/old");
    settle_files();
    let (window, screen) = on_results(sandbox.read(&sandbox.root.join("state")));
    button(&window, "Nettoyer").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    let_the_screen_settle();
    press(&window, Key::Return);
    assert!(
        !window.global::<ui::Cleaner>().get_confirming(),
        "Enter on the focus, \"Annuler\""
    );
    let_the_screen_settle();
    button(&window, "Nettoyer").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    assert_eq!(
        found(&window, "J'ai compris que c'est définitif").accessible_checked(),
        Some(false),
        "never left checked from before"
    );
    found(&window, "J'ai compris que c'est définitif").invoke_accessible_default_action();
    let_the_screen_settle();
    // Tab goes round the confirmation, never below it.
    // "Supprimer", the checkbox, then "Annuler" again.
    for _ in 0..3 {
        press(&window, Key::Tab);
    }
    press(&window, Key::Return);
    assert!(
        !window.global::<ui::Cleaner>().get_confirming(),
        "Enter on \"Annuler\" again, never on what lies below"
    );
    assert!(old.exists());
    button(&window, "Nettoyer").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    let_the_screen_settle();
    press(&window, Key::Escape);
    assert!(!window.global::<ui::Cleaner>().get_confirming());
    assert!(!screen.is_confirming(), "closed for Rust too");
    let_the_screen_settle();
    found(&window, "Cache de pip").invoke_accessible_default_action();
    assert_eq!(
        found(&window, "Cache de pip").accessible_checked(),
        Some(false),
        "the results answer again"
    );
    found(&window, "Cache de pip").invoke_accessible_default_action();
    let_the_screen_settle();
    button(&window, "Nettoyer").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    assert_eq!(
        found(&window, "J'ai compris que c'est définitif").accessible_checked(),
        Some(false),
        "a new confirmation, unchecked"
    );
    assert!(old.exists());
}

#[test]
fn a_double_click_never_opens_the_confirmation_as_the_results_arrive() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    settle_files();
    let (window, _screen) = on_cleaner(sandbox.read(&sandbox.root.join("state")));
    for category in ["Système", "Jeux"] {
        checkbox(&window, category).invoke_accessible_default_action();
    }
    let_the_screen_settle();
    button(&window, "Analyser").invoke_accessible_default_action();
    let_the_screen_settle();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Results);
    // "Nettoyer" in place of "Annuler l'analyse", clicked twice.
    button(&window, "Nettoyer").invoke_accessible_default_action();
    assert!(!window.global::<ui::Cleaner>().get_confirming());
}

#[test]
fn the_results_the_cleaning_and_the_receipt_narrow_their_margins_in_a_narrow_window() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    settle_files();
    let (seams, go) = held_back(sandbox.read(&sandbox.root.join("state")));
    let (window, _screen) = on_results(seams);
    assert!((start_of(&window, "Résultats") - (248.0 + 32.0)).abs() < 1.0);
    resize(&window, 1000);
    // The sidebar folded, the narrow margin: the title and the footer
    // on the left, the footer's button on the right.
    assert!((start_of(&window, "Résultats") - (64.0 + 24.0)).abs() < 1.0);
    assert!((start_of(&window, "Sélectionné") - (64.0 + 24.0)).abs() < 1.0);
    let clean = button(&window, "Nettoyer");
    let right = clean.absolute_position().x + clean.size().width;
    assert!((right - (1000.0 - 24.0)).abs() < 1.0, "{right}");
    confirm(&window);
    let_the_screen_settle();
    assert!((start_of(&window, "Nettoyage en cours") - (64.0 + 24.0)).abs() < 1.0);
    go.send(()).unwrap();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!((start_of(&window, "Nettoyage terminé") - (64.0 + 24.0)).abs() < 1.0);
}

#[test]
fn a_receipt_says_when_the_history_is_unavailable() {
    let sandbox = Sandbox::new();
    let old = sandbox.file("home/.cache/pip/old");
    settle_files();
    let inputs = Inputs {
        deletion_log: false,
        ..sandbox.inputs(None)
    };
    let (window, _screen) = on_results(Seams {
        read: Rc::new(move || Ok(inputs.clone())),
        ..seams_never_scanning()
    });
    confirm(&window);
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!(!old.exists(), "without a deletion log, it goes on");
    assert!(shows(
        &window,
        "L'historique est indisponible : ce reçu n'y est pas ajouté. Le détail est dans le journal."
    ));
    assert!(!window.global::<ui::Cleaner>().get_deletion_log_lost());
}

#[test]
fn a_cleaning_stopped_before_reading_says_why() {
    let sandbox = Sandbox::new();
    let old = sandbox.file("home/.cache/pip/old");
    settle_files();
    let deleting = Rc::new(std::cell::Cell::new(false));
    let lacking = Rc::clone(&deleting);
    let inputs = sandbox.inputs(Some(&sandbox.root.join("state")));
    let (window, _screen) = on_results(Seams {
        read: Rc::new(move || {
            let mut read = inputs.clone();
            // The settings read as the deletion starts lack a variable.
            if lacking.get() {
                read.variables = TemplateVariables::new();
            }
            Ok(read)
        }),
        ..seams_never_scanning()
    });
    deleting.set(true);
    confirm(&window);
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!(old.exists());
    assert!(shows(&window, "Nettoyage arrêté"));
    assert!(shows(&window, "Rien n'a été touché."));
    assert!(shows(
        &window,
        "La variable HOME n'est pas définie : ce qu'elle protège ne peut pas être garanti."
    ));
    let line = &sandbox.history()[0];
    assert_eq!(line["removed"], 0);
    assert!(
        line["stops"]
            .as_array()
            .unwrap()
            .iter()
            .all(|stop| stop == "missingVariable"),
        "{line}"
    );
}

/// The checkbox of the line `label`: where it sits and how high it is.
fn place(window: &ui::AppWindow, label: &str) -> (f32, f32, f32) {
    let line = found(window, label);
    let (position, size) = (line.absolute_position(), line.size());
    (position.x, position.y, size.height)
}

#[test]
fn the_lines_of_the_results_never_overlap_and_fold_away() {
    let sandbox = Sandbox::new();
    // Many groups: more lines than the list shows.
    for rule in ["yarn", "pip", "pipenv", "npm/_cacache", "go-build", "deno"] {
        let relative = if rule.contains('/') {
            format!("home/.{rule}/old")
        } else {
            format!("home/.cache/{rule}/old")
        };
        sandbox.file(&relative);
    }
    sandbox.file("home/.cache/thumbnails/normal/old");
    // Left to choose: its note makes it a line of two.
    sandbox.file("home/.cache/fontconfig/old");
    settle_files();
    let (window, _screen) = on_cleaner(sandbox.read(&sandbox.root.join("state")));
    // Too short for every line, high enough to show Applications: what
    // the window does not show, the tests cannot find.
    window
        .window()
        .set_size(slint::PhysicalSize::new(1280, 600));
    checkbox(&window, "Jeux").invoke_accessible_default_action();
    let_the_screen_settle();
    button(&window, "Analyser").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Results);
    // Lines at the top of a list too short for all: never squeezed.
    let (_, system_top, system_height) = place(&window, "Système");
    let (_, thumbnails_top, thumbnails_height) = place(&window, "Cache des miniatures");
    assert!(
        thumbnails_top >= system_top + system_height,
        "a line below the one before: {system_top} + {system_height} > {thumbnails_top}"
    );
    let (_, applications_top, _) = place(&window, "Applications");
    assert!(
        applications_top >= thumbnails_top + thumbnails_height,
        "{thumbnails_top} + {thumbnails_height} > {applications_top}"
    );
    // A checkbox covers its name only: a line runs from it to the next.
    let (_, font_top, _) = place(&window, "Cache des polices");
    assert!(
        applications_top - font_top > font_top - thumbnails_top,
        "a line with its note is higher: {thumbnails_top} {font_top} {applications_top}"
    );
    let (category_x, ..) = place(&window, "Système");
    let (group_x, ..) = place(&window, "Cache des miniatures");
    assert!(group_x > category_x, "a group further in than its category");
    // Folded, Système leaves no room: Applications comes right below,
    // nearer than the second group was.
    let_the_screen_settle();
    window.global::<ui::Cleaner>().invoke_fold(0);
    let (_, folded_top, _) = place(&window, "Applications");
    assert!(
        folded_top - system_top < font_top - system_top,
        "folded away: {system_top} {font_top} {folded_top}"
    );
}

/// The rules' labels and Slint's own texts in one language: `words` are
/// two categories to leave out, "Analyser", "Résultats" and pip's label.
fn labels_follow(language: okapi_rules::Language, words: [&str; 5]) {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    settle_files();
    let (window, _screen) =
        super::super::tests::on_cleaner_in(sandbox.read(&sandbox.root.join("state")), language);
    let [system, games, analyze, results, pip] = words;
    for category in [system, games] {
        checkbox(&window, category).invoke_accessible_default_action();
    }
    let_the_screen_settle();
    button(&window, analyze).invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Results);
    assert!(shows(&window, results), "{language:?}: Slint's own text");
    assert_eq!(
        found(&window, pip).accessible_checked(),
        Some(true),
        "{language:?}: the rule's label"
    );
}

#[test]
fn the_labels_are_french_in_a_french_window() {
    labels_follow(
        okapi_rules::Language::French,
        ["Système", "Jeux", "Analyser", "Résultats", "Cache de pip"],
    );
}

#[test]
fn the_labels_are_english_in_an_english_window() {
    labels_follow(
        okapi_rules::Language::English,
        ["System", "Games", "Analyze", "Results", "pip Cache"],
    );
}

/// Chrome's cache and pip's, Chrome open: its lock names this machine
/// and this very process (live, and never signalled by Okapi).
fn chrome_open(sandbox: &Sandbox, with_pip: bool) -> (PathBuf, Option<PathBuf>, PathBuf) {
    let chrome = sandbox.file("home/.config/google-chrome/Default/Cache/old");
    let pip = with_pip.then(|| sandbox.file("home/.cache/pip/old"));
    let host = fs::read_to_string("/proc/sys/kernel/hostname").unwrap();
    let lock = sandbox
        .root
        .join("home/.config/google-chrome/SingletonLock");
    std::os::unix::fs::symlink(format!("{}-{}", host.trim(), std::process::id()), &lock).unwrap();
    settle_files();
    (chrome, pip, lock)
}

/// The lock there, though it points nowhere (`exists` follows it).
fn there(lock: &Path) -> bool {
    fs::symlink_metadata(lock).is_ok()
}

/// The cleaning confirmed, and the question shown.
fn confirm_and_ask(window: &ui::AppWindow) {
    confirm(window);
    slint::platform::update_timers_and_animations();
}

fn asking(window: &ui::AppWindow) -> bool {
    window.global::<ui::Cleaner>().get_browser_asking()
}

fn no_button(window: &ui::AppWindow, label: &str) -> bool {
    ElementHandle::find_by_accessible_label(window, label)
        .all(|element| element.accessible_role() != Some(AccessibleRole::Button))
}

#[test]
fn an_open_browser_okapi_cannot_vouch_for_can_be_left_out() {
    let sandbox = Sandbox::new();
    let (chrome, pip, _) = chrome_open(&sandbox, true);
    let pip = pip.unwrap();
    let (window, _screen) = on_results(sandbox.read(&sandbox.root.join("state")));
    confirm_and_ask(&window);
    assert!(asking(&window));
    assert!(shows(&window, "Chrome est ouvert"));
    assert!(
        no_button(&window, "Fermer Chrome et continuer"),
        "never signalled"
    );
    assert!(shows_a_text_starting(
        &window,
        "Okapi ne peut pas fermer Chrome"
    ));
    let_the_screen_settle();
    found(&window, "Cache de pip").invoke_accessible_default_action();
    assert_eq!(
        found(&window, "Cache de pip").accessible_checked(),
        Some(true),
        "the results frozen under the question"
    );
    assert_eq!(
        found(&window, "Cache de pip").accessible_enabled(),
        Some(false)
    );
    button(&window, "Ignorer Chrome").invoke_accessible_default_action();
    assert!(!asking(&window));
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!(!pip.exists());
    assert!(chrome.exists(), "left out this time");
    assert_eq!(sandbox.history()[0]["removed"], 1);
}

#[test]
fn okapi_closes_an_open_browser_then_cleans() {
    let sandbox = Sandbox::new();
    let (chrome, _, lock) = chrome_open(&sandbox, false);
    let seams = Seams {
        // A browser that closes when asked: its lock goes.
        browser: Rc::new(|lock| {
            let lock = lock.lock().to_path_buf();
            super::super::browsers::Asked::Closable {
                pid: 1,
                close: Box::new(move || fs::remove_file(lock)),
            }
        }),
        ..sandbox.read(&sandbox.root.join("state"))
    };
    let (window, _screen) = on_results(seams);
    confirm_and_ask(&window);
    assert!(asking(&window));
    button(&window, "Fermer Chrome et continuer").invoke_accessible_default_action();
    assert!(
        there(&lock),
        "the second click of a double click on Supprimer"
    );
    let_the_screen_settle();
    button(&window, "Fermer Chrome et continuer").invoke_accessible_default_action();
    assert!(!there(&lock));
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!(!asking(&window));
    assert!(!chrome.exists(), "cleaned once closed");
}

#[test]
fn a_browser_that_does_not_close_is_said_and_can_be_left_out() {
    let sandbox = Sandbox::new();
    let (chrome, _, lock) = chrome_open(&sandbox, false);
    let seams = Seams {
        browser: Rc::new(|_| super::super::browsers::Asked::Closable {
            pid: 1,
            close: Box::new(|| Ok(())),
        }),
        ..sandbox.read(&sandbox.root.join("state"))
    };
    let (window, _screen) = on_results(seams);
    confirm_and_ask(&window);
    let_the_screen_settle();
    button(&window, "Fermer Chrome et continuer").invoke_accessible_default_action();
    assert!(shows(&window, "Fermeture de Chrome…"));
    for _ in 0..crate::closing::CLOSE_LOOKS {
        i_slint_backend_testing::mock_elapsed_time(crate::closing::CLOSE_LOOK_EVERY);
        slint::platform::update_timers_and_animations();
    }
    assert!(shows(
        &window,
        "Chrome ne s'est pas fermé : fermez-le, puis relancez le nettoyage."
    ));
    assert!(
        no_button(&window, "Fermer Chrome et continuer"),
        "asked once only"
    );
    assert!(there(&lock));
    let_the_screen_settle();
    button(&window, "Ignorer Chrome").invoke_accessible_default_action();
    assert!(!asking(&window));
    assert_eq!(
        step(&window),
        ui::CleanerStep::Results,
        "nothing left to clean"
    );
    assert!(chrome.exists());
    assert_eq!(
        sandbox.history(),
        Vec::<serde_json::Value>::new(),
        "no history line"
    );
}

#[test]
fn escape_at_an_open_browser_cancels_the_cleaning() {
    let sandbox = Sandbox::new();
    let (chrome, pip, _) = chrome_open(&sandbox, true);
    let (window, _screen) = on_results(sandbox.read(&sandbox.root.join("state")));
    confirm_and_ask(&window);
    let_the_screen_settle();
    window.global::<ui::Cleaner>().invoke_cancel_browser();
    assert!(!asking(&window));
    assert_eq!(step(&window), ui::CleanerStep::Results);
    assert!(chrome.exists());
    assert!(pip.unwrap().exists(), "nothing removed");
    assert_eq!(sandbox.history(), Vec::<serde_json::Value>::new());
}

/// "Annuler" at an open browser does what Escape does: the whole
/// cleaning is cancelled.
#[test]
fn annuler_at_an_open_browser_cancels_the_cleaning() {
    let sandbox = Sandbox::new();
    let (chrome, pip, _) = chrome_open(&sandbox, true);
    let (window, _screen) = on_results(sandbox.read(&sandbox.root.join("state")));
    confirm_and_ask(&window);
    let_the_screen_settle();
    button(&window, "Annuler").invoke_accessible_default_action();
    assert!(!asking(&window));
    assert_eq!(step(&window), ui::CleanerStep::Results);
    assert!(chrome.exists());
    assert!(pip.unwrap().exists(), "nothing removed");
    assert_eq!(sandbox.history(), Vec::<serde_json::Value>::new());
}

/// A browser's cache in the sandbox, the browser open (see
/// [`chrome_open`]).
fn open_browser(sandbox: &Sandbox, base: &str, files: usize) -> PathBuf {
    for file in 0..files {
        sandbox.file(&format!("home/.config/{base}/Default/Cache/{file}"));
    }
    let host = fs::read_to_string("/proc/sys/kernel/hostname").unwrap();
    let lock = sandbox
        .root
        .join(format!("home/.config/{base}/SingletonLock"));
    std::os::unix::fs::symlink(format!("{}-{}", host.trim(), std::process::id()), &lock).unwrap();
    lock
}

#[test]
fn two_open_browsers_are_asked_about_one_after_the_other() {
    let sandbox = Sandbox::new();
    // Of sizes apart: what is left is counted by entry, not by group.
    open_browser(&sandbox, "google-chrome", 3);
    let edge = open_browser(&sandbox, "microsoft-edge", 2);
    let pip = sandbox.file("home/.cache/pip/old");
    sandbox.file("home/.cache/pip/second");
    sandbox.file("home/.cache/pip/third");
    settle_files();
    let (window, _screen) = on_results(sandbox.read(&sandbox.root.join("state")));
    confirm_and_ask(&window);
    assert!(shows(&window, "Chrome est ouvert"));
    // The second click of a double click on Supprimer leaves nothing out.
    window.global::<ui::Cleaner>().invoke_ignore_browser();
    assert!(asking(&window));
    assert!(shows(&window, "Chrome est ouvert"));
    let_the_screen_settle();
    // No cleaning starts under the question.
    window.global::<ui::Cleaner>().invoke_clean();
    assert!(!window.global::<ui::Cleaner>().get_confirming());
    assert!(asking(&window));
    button(&window, "Ignorer Chrome").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    assert!(shows(&window, "Edge est ouvert"), "then the next one");
    let_the_screen_settle();
    button(&window, "Ignorer Edge").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!(!pip.exists());
    assert!(there(&edge));
    assert_eq!(sandbox.history()[0]["removed"], 3, "pip alone");
}

#[test]
fn firefox_with_two_profiles_open_is_asked_about_once() {
    let sandbox = Sandbox::new();
    let mut held = Vec::new();
    let mut caches = Vec::new();
    for profile in ["a.default-release", "b.default"] {
        let lock = sandbox.file(&format!(
            "home/.config/mozilla/firefox/{profile}/.parentlock"
        ));
        let file = fs::File::open(&lock).unwrap();
        file.lock().unwrap();
        held.push(file);
        caches.push(sandbox.file(&format!(
            "home/.cache/mozilla/firefox/{profile}/cache2/entry"
        )));
    }
    let pip = sandbox.file("home/.cache/pip/old");
    settle_files();
    let (window, _screen) = on_results(sandbox.read(&sandbox.root.join("state")));
    confirm_and_ask(&window);
    assert!(shows(&window, "Firefox est ouvert"));
    assert!(
        no_button(&window, "Fermer Firefox et continuer"),
        "a lock Okapi holds is never Okapi to close"
    );
    let_the_screen_settle();
    button(&window, "Ignorer Firefox").invoke_accessible_default_action();
    assert!(
        !asking(&window),
        "its other profile's caches are left out already"
    );
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!(!pip.exists());
    assert!(caches.iter().all(|cache| cache.exists()));
    assert_eq!(sandbox.history()[0]["removed"], 1, "pip alone");
}

/// The rules as shipped: the system's targets, the snaps' among them,
/// are not analysed here (`/tmp` is the machine's), their reservation of a
/// browser's caches is the engine's to test.
#[test]
fn firefox_in_a_snap_is_asked_about_as_any_firefox() {
    let sandbox = Sandbox::new();
    let lock = sandbox.file("home/snap/firefox/common/.mozilla/firefox/a.default/.parentlock");
    let held = fs::File::open(&lock).unwrap();
    held.lock().unwrap();
    let cache =
        sandbox.file("home/snap/firefox/common/.cache/mozilla/firefox/a.default/cache2/entry");
    let pip = sandbox.file("home/.cache/pip/old");
    settle_files();
    let (window, _screen) = on_results(sandbox.read(&sandbox.root.join("state")));
    confirm_and_ask(&window);
    assert!(shows(&window, "Firefox est ouvert"));
    let_the_screen_settle();
    button(&window, "Ignorer Firefox").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!(!pip.exists());
    assert!(cache.exists());
    assert_eq!(sandbox.history()[0]["removed"], 1, "pip alone");
    drop(held);
}

#[test]
fn a_browser_closed_meanwhile_is_not_asked_about() {
    let sandbox = Sandbox::new();
    open_browser(&sandbox, "google-chrome", 3);
    let edge = open_browser(&sandbox, "microsoft-edge", 1);
    settle_files();
    let (window, _screen) = on_results(sandbox.read(&sandbox.root.join("state")));
    confirm_and_ask(&window);
    fs::remove_file(&edge).unwrap();
    let_the_screen_settle();
    button(&window, "Ignorer Chrome").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!(!asking(&window));
    assert_eq!(sandbox.history()[0]["removed"], 1, "Edge's cache, closed");
    assert!(
        sandbox
            .root
            .join("home/.config/google-chrome/Default/Cache/0")
            .exists()
    );
    assert!(
        !sandbox
            .root
            .join("home/.config/microsoft-edge/Default/Cache/0")
            .exists()
    );
}

#[test]
fn the_holder_is_asked_again_at_the_click() {
    use std::cell::Cell;

    let sandbox = Sandbox::new();
    open_browser(&sandbox, "google-chrome", 1);
    settle_files();
    let asked = Rc::new(Cell::new(0));
    let signalled = Rc::new(Cell::new(0));
    let (asked_by, signalled_by) = (Rc::clone(&asked), Rc::clone(&signalled));
    let seams = Seams {
        // Vouched for when shown, no more at the click.
        browser: Rc::new(move |_| {
            asked_by.set(asked_by.get() + 1);
            if asked_by.get() == 1 {
                let signalled = Rc::clone(&signalled_by);
                super::super::browsers::Asked::Closable {
                    pid: 1,
                    close: Box::new(move || {
                        signalled.set(signalled.get() + 1);
                        Ok(())
                    }),
                }
            } else {
                super::super::browsers::Asked::Unverified
            }
        }),
        ..sandbox.read(&sandbox.root.join("state"))
    };
    let (window, _screen) = on_results(seams);
    confirm_and_ask(&window);
    let_the_screen_settle();
    button(&window, "Fermer Chrome et continuer").invoke_accessible_default_action();
    assert_eq!(asked.get(), 2, "asked again at the click");
    assert_eq!(signalled.get(), 0, "never signalled");
    assert!(shows_a_text_starting(
        &window,
        "Okapi ne peut pas fermer Chrome"
    ));
}

#[test]
fn a_refused_request_to_close_is_said_at_once() {
    let sandbox = Sandbox::new();
    open_browser(&sandbox, "google-chrome", 1);
    settle_files();
    let seams = Seams {
        browser: Rc::new(|_| super::super::browsers::Asked::Closable {
            pid: 1,
            close: Box::new(|| Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))),
        }),
        ..sandbox.read(&sandbox.root.join("state"))
    };
    let (window, _screen) = on_results(seams);
    confirm_and_ask(&window);
    let_the_screen_settle();
    button(&window, "Fermer Chrome et continuer").invoke_accessible_default_action();
    assert!(shows(
        &window,
        "Le système a refusé de demander à Chrome de se fermer : fermez-le, puis relancez le nettoyage."
    ));
    assert!(asking(&window));
    assert!(no_button(&window, "Fermer Chrome et continuer"));
}

#[test]
fn a_browser_has_its_whole_wait_to_close() {
    use crate::closing::{CLOSE_LOOK_EVERY, CLOSE_LOOKS};

    assert_eq!(
        CLOSE_LOOK_EVERY * CLOSE_LOOKS,
        Duration::from_secs(15),
        "time for a browser to save its session"
    );
    let sandbox = Sandbox::new();
    let lock = open_browser(&sandbox, "google-chrome", 1);
    settle_files();
    let seams = Seams {
        browser: Rc::new(|_| super::super::browsers::Asked::Closable {
            pid: 1,
            close: Box::new(|| Ok(())),
        }),
        ..sandbox.read(&sandbox.root.join("state"))
    };
    let (window, _screen) = on_results(seams);
    confirm_and_ask(&window);
    let_the_screen_settle();
    button(&window, "Fermer Chrome et continuer").invoke_accessible_default_action();
    let one_look = || {
        i_slint_backend_testing::mock_elapsed_time(CLOSE_LOOK_EVERY);
        slint::platform::update_timers_and_animations();
    };
    for _ in 1..CLOSE_LOOKS {
        one_look();
    }
    assert!(shows(&window, "Fermeture de Chrome…"), "still waiting");
    // Closed at the last look: the cleaning goes on.
    fs::remove_file(&lock).unwrap();
    one_look();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert_eq!(sandbox.history()[0]["removed"], 1);
}

#[test]
fn escape_right_after_fermer_still_cancels() {
    let sandbox = Sandbox::new();
    let lock = open_browser(&sandbox, "google-chrome", 1);
    let pip = sandbox.file("home/.cache/pip/old");
    settle_files();
    let seams = Seams {
        browser: Rc::new(|lock| {
            let lock = lock.lock().to_path_buf();
            super::super::browsers::Asked::Closable {
                pid: 1,
                close: Box::new(move || fs::remove_file(lock)),
            }
        }),
        ..sandbox.read(&sandbox.root.join("state"))
    };
    let (window, _screen) = on_results(seams);
    confirm_and_ask(&window);
    let_the_screen_settle();
    button(&window, "Fermer Chrome et continuer").invoke_accessible_default_action();
    assert!(!there(&lock), "asked to close");
    window.global::<ui::Cleaner>().invoke_cancel_browser();
    assert!(!asking(&window));
    for _ in 0..crate::closing::CLOSE_LOOKS {
        i_slint_backend_testing::mock_elapsed_time(crate::closing::CLOSE_LOOK_EVERY);
        slint::platform::update_timers_and_animations();
    }
    assert_eq!(step(&window), ui::CleanerStep::Results, "nothing started");
    assert!(pip.exists());
    assert_eq!(sandbox.history(), Vec::<serde_json::Value>::new());
}

#[test]
fn a_browser_found_closed_when_asked_about_is_skipped() {
    let sandbox = Sandbox::new();
    let chrome = sandbox
        .root
        .join("home/.config/google-chrome/Default/Cache/0");
    open_browser(&sandbox, "google-chrome", 1);
    settle_files();
    let seams = Seams {
        browser: Rc::new(|_| super::super::browsers::Asked::Closed),
        ..sandbox.read(&sandbox.root.join("state"))
    };
    let (window, _screen) = on_results(seams);
    confirm(&window);
    slint::platform::update_timers_and_animations();
    assert!(!asking(&window), "no question");
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!(
        chrome.exists(),
        "its lock still read as held at removal: kept"
    );
}

#[test]
fn the_focus_goes_back_to_ignorer_when_the_buttons_change() {
    use slint::platform::Key;

    let sandbox = Sandbox::new();
    let chrome = sandbox
        .root
        .join("home/.config/google-chrome/Default/Cache/0");
    open_browser(&sandbox, "google-chrome", 1);
    settle_files();
    let shown = Rc::new(std::cell::Cell::new(false));
    let seams = Seams {
        // Vouched for when shown, no more at the click.
        browser: Rc::new(move |_| {
            if shown.replace(true) {
                super::super::browsers::Asked::Unverified
            } else {
                super::super::browsers::Asked::Closable {
                    pid: 1,
                    close: Box::new(|| Ok(())),
                }
            }
        }),
        ..sandbox.read(&sandbox.root.join("state"))
    };
    let (window, _screen) = on_results(seams);
    confirm_and_ask(&window);
    let_the_screen_settle();
    // From Ignorer to Fermer, pressed: Fermer goes away.
    press(&window, Key::Tab);
    press(&window, Key::Return);
    assert!(asking(&window));
    assert!(no_button(&window, "Fermer Chrome et continuer"));
    slint::platform::update_timers_and_animations();
    let_the_screen_settle();
    press(&window, Key::Return);
    assert!(!asking(&window), "Ignorer took the key");
    watch_until(&window, |window| step(window) == ui::CleanerStep::Results);
    assert!(chrome.exists());
}

const CHROME: okapi_rules::BrowserKind =
    okapi_rules::BrowserKind::Chromium(okapi_rules::ChromiumBrowserKind::Chrome);

/// Chrome and Edge open, the second shown after the first; a seam whose
/// answer for each browser `answer` gives, from how many times it was
/// asked about it, and that counts the requests to close.
fn two_browsers(
    answer: fn(okapi_rules::BrowserKind, u32) -> bool,
) -> (Sandbox, Seams, Rc<std::cell::Cell<u32>>) {
    let sandbox = Sandbox::new();
    open_browser(&sandbox, "google-chrome", 1);
    open_browser(&sandbox, "microsoft-edge", 1);
    sandbox.file("home/.cache/pip/old");
    settle_files();
    let signalled = Rc::new(std::cell::Cell::new(0));
    let asked = Rc::new(std::cell::RefCell::new(std::collections::BTreeMap::new()));
    let counted = Rc::clone(&signalled);
    let seams = Seams {
        browser: Rc::new(move |lock| {
            let times = {
                let mut asked = asked.borrow_mut();
                let times = asked.entry(lock.browser()).or_insert(0);
                *times += 1;
                *times
            };
            if answer(lock.browser(), times) {
                let counted = Rc::clone(&counted);
                super::super::browsers::Asked::Closable {
                    pid: if lock.browser() == CHROME { 1 } else { 2 },
                    close: Box::new(move || {
                        counted.set(counted.get() + 1);
                        Ok(())
                    }),
                }
            } else {
                super::super::browsers::Asked::Closed
            }
        }),
        ..sandbox.read(&sandbox.root.join("state"))
    };
    (sandbox, seams, signalled)
}

#[test]
fn a_browser_closed_between_the_question_and_the_click_is_skipped() {
    use slint::platform::Key;

    // Chrome open when shown, closed at the click; Edge open.
    let (sandbox, seams, signalled) =
        two_browsers(|browser, times| browser != CHROME || times == 1);
    let (window, _screen) = on_results(seams);
    confirm_and_ask(&window);
    assert!(shows(&window, "Chrome est ouvert"));
    let_the_screen_settle();
    press(&window, Key::Tab);
    press(&window, Key::Return);
    slint::platform::update_timers_and_animations();
    assert!(shows(&window, "Edge est ouvert"), "Chrome skipped");
    assert_eq!(signalled.get(), 0);
    let_the_screen_settle();
    // The focus went back to Ignorer: Return never closes Edge unseen.
    press(&window, Key::Return);
    assert_eq!(signalled.get(), 0, "Edge never asked to close");
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert_eq!(sandbox.history()[0]["removed"], 1, "pip alone");
}

#[test]
fn ignoring_a_browser_while_it_closes_leaves_the_next_one_whole() {
    let (_sandbox, seams, signalled) = two_browsers(|_, _| true);
    let (window, _screen) = on_results(seams);
    confirm_and_ask(&window);
    let_the_screen_settle();
    button(&window, "Fermer Chrome et continuer").invoke_accessible_default_action();
    assert!(shows(&window, "Fermeture de Chrome…"));
    let_the_screen_settle();
    button(&window, "Ignorer Chrome").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    assert!(shows(&window, "Edge est ouvert"));
    let_the_screen_settle();
    button(&window, "Fermer Edge et continuer").invoke_accessible_default_action();
    assert!(shows(&window, "Fermeture de Edge…"));
    assert_eq!(signalled.get(), 2);
    for _ in 0..crate::closing::CLOSE_LOOKS {
        i_slint_backend_testing::mock_elapsed_time(crate::closing::CLOSE_LOOK_EVERY);
        slint::platform::update_timers_and_animations();
    }
    assert!(shows(
        &window,
        "Edge ne s'est pas fermé : fermez-le, puis relancez le nettoyage."
    ));
    // Never a second request to the same browser, in this question or
    // the next.
    let_the_screen_settle();
    window.global::<ui::Cleaner>().invoke_close_browser();
    assert_eq!(signalled.get(), 2);
    window.global::<ui::Cleaner>().invoke_cancel_browser();
    let_the_screen_settle();
    confirm_and_ask(&window);
    assert!(shows(
        &window,
        "Chrome ne s'est pas fermé : fermez-le, puis relancez le nettoyage."
    ));
    assert!(no_button(&window, "Fermer Chrome et continuer"));
    assert_eq!(signalled.get(), 2);
}

/// What the fake helper was asked: each operation and its request.
type Asked = Arc<std::sync::Mutex<Vec<(okapi_helper::Operation, serde_json::Value)>>>;

/// The embedded rules, the system's targets two that need the
/// administrator in the sandbox: crash reports and core dumps.
fn admin_rules(sandbox: &Sandbox) -> RuleSet {
    admin_rules_with(sandbox, &[])
}

/// [`admin_rules`], and the targets `more`.
fn admin_rules_with(sandbox: &Sandbox, more: &[serde_json::Value]) -> RuleSet {
    let target = |relative: &str, subcategory: &str| {
        serde_json::json!({
            "path": sandbox.root.join(relative),
            "subcategory": subcategory,
            "needsAdmin": true,
        })
    };
    let mut targets = vec![
        target("var/crash", "Crash Reports"),
        target("var/dumps", "Core Dumps"),
    ];
    targets.extend_from_slice(more);
    let system = serde_json::json!({
        "type": "system",
        "cleanTargets": targets,
    });
    RuleSet::embedded_with(
        Os::Linux,
        okapi_rules::RuleFileKind::System,
        &system.to_string(),
    )
    .unwrap()
}

/// The sandbox's settings, its analysis on `rules`, and a helper that
/// answers `answer(operation, request)` as the helper writes it, after
/// saying it is authenticated.
fn admin_seams(
    sandbox: &Sandbox,
    rules: &RuleSet,
    asked: &Asked,
    answer: impl Fn(okapi_helper::Operation, &serde_json::Value) -> (i32, String)
    + Send
    + Sync
    + 'static,
) -> Seams {
    let rules = Arc::new(rules.clone());
    let asked = Arc::clone(asked);
    Seams {
        work: Arc::new(move |job, cancel, progress| {
            okapi_engine::scan_watched(
                &rules,
                &job.variables,
                &job.options,
                &okapi_engine::Watch::new(cancel, Some(progress)),
            )
        }),
        elevate: Arc::new(move |operation, line, _cancel, steps| {
            let request: serde_json::Value = serde_json::from_slice(&line).unwrap();
            let (code, output) = answer(operation, &request);
            asked.lock().unwrap().push((operation, request));
            steps
                .send(crate::elevation::ElevationStep::Authenticated)
                .unwrap();
            okapi_helper::read_reply(operation, Some(code), output.as_bytes())
                .map_err(crate::elevation::ElevationFailure::Reply)
        }),
        ..sandbox.read(&sandbox.root.join("state"))
    }
}

/// The window on the results of an analysis of the system and the
/// applications, the helper's targets those of `rules`.
fn on_admin_results(seams: Seams, rules: &RuleSet) -> (ui::AppWindow, super::super::CleanerScreen) {
    let (window, screen) = on_cleaner(seams);
    screen.use_helper_targets_of(rules);
    checkbox(&window, "Jeux").invoke_accessible_default_action();
    button(&window, "Analyser").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Results);
    let_the_screen_settle();
    (window, screen)
}

/// Asks for the rights and waits for root's scan.
fn obtain_rights(window: &ui::AppWindow) {
    let cleaner = window.global::<ui::Cleaner>();
    cleaner.invoke_obtain_rights();
    assert_ne!(cleaner.get_rights_step(), ui::RightsStep::Idle);
    watch_until(window, |window| {
        window.global::<ui::Cleaner>().get_rights_step() == ui::RightsStep::Idle
    });
    let_the_screen_settle();
}

/// Root's scan: the crash reports offered, nothing of the core dumps.
fn scan_answer(sandbox: &Sandbox) -> String {
    serde_json::json!({
        "version": okapi_helper::PROTOCOL_VERSION,
        "operation": "scan",
        "stops": [],
        "groups": [{ "targets": [sandbox.root.join("var/crash")], "entries": 3, "bytes": 3_000 }],
        "issues": [],
    })
    .to_string()
}

/// An analysis with the setting at `admin_operations`, by a user whose
/// rights are refused when `refused`: nothing that needs the
/// administrator is offered. Gives how many times that was asked.
fn nothing_offered(admin_operations: bool, refused: bool) -> usize {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    sandbox.file("var/crash/core");
    settle_files();
    let rules = admin_rules(&sandbox);
    let asked = Asked::default();
    let inputs = Inputs {
        admin_operations,
        ..sandbox.inputs(Some(&sandbox.root.join("state")))
    };
    let looked = Arc::new(AtomicUsize::new(0));
    let looks = Arc::clone(&looked);
    let seams = Seams {
        read: Rc::new(move || Ok(inputs.clone())),
        rights_refused: Arc::new(move || {
            looks.fetch_add(1, Ordering::Relaxed);
            refused
        }),
        ..admin_seams(&sandbox, &rules, &asked, |_, _| (1, String::new()))
    };
    let (window, _screen) = on_admin_results(seams, &rules);
    assert_eq!(window.global::<ui::Cleaner>().get_rights_waiting(), 0);
    assert_eq!(
        found(&window, "Cache de pip").accessible_checked(),
        Some(true)
    );
    assert!(
        ElementHandle::find_by_accessible_label(&window, "Rapports de plantage")
            .next()
            .is_none()
    );
    assert!(no_button(&window, "Obtenir les droits"));
    assert!(asked.lock().unwrap().is_empty(), "the helper never asked");
    looked.load(Ordering::Relaxed)
}

#[test]
fn turned_off_what_needs_the_administrator_is_never_offered() {
    assert_eq!(nothing_offered(false, false), 0, "polkit needs no asking");
}

#[test]
fn what_needs_rights_the_system_refuses_is_never_offered() {
    assert_eq!(nothing_offered(true, true), 1);
}

#[test]
fn the_rights_unlock_what_roots_scan_offers_and_root_cleans_only_what_is_checked() {
    let sandbox = Sandbox::new();
    let pip = sandbox.file("home/.cache/pip/old");
    let crash = sandbox.file("var/crash/core");
    sandbox.file("var/dumps/core");
    settle_files();
    let rules = admin_rules(&sandbox);
    let asked = Asked::default();
    let crash_name = sandbox.root.join("var/crash").display().to_string();
    let answer = {
        let scan = scan_answer(&sandbox);
        let crash = crash.display().to_string();
        move |operation, _: &serde_json::Value| {
            match operation {
            okapi_helper::Operation::Scan => (0, scan.clone()),
            okapi_helper::Operation::Clean => (
                0,
                serde_json::json!({
                    "version": okapi_helper::PROTOCOL_VERSION,
                    "operation": "clean",
                    "stops": [],
                    "groups": [],
                    "issues": [],
                    "outcomes": [{ "outcome": { "path": crash, "result": "removed", "bytes": 7 }, "scannedBytes": 7 }],
                })
                .to_string(),
            ),
        }
        }
    };
    let seams = admin_seams(&sandbox, &rules, &asked, answer);
    let (window, _screen) = on_admin_results(seams, &rules);
    let cleaner = window.global::<ui::Cleaner>();
    assert_eq!(cleaner.get_rights_waiting(), 2);
    assert_eq!(
        found(&window, "Rapports de plantage").accessible_enabled(),
        Some(false)
    );

    obtain_rights(&window);
    let (operation, request) = asked.lock().unwrap()[0].clone();
    assert_eq!(operation, okapi_helper::Operation::Scan);
    assert_eq!(
        request["minAgeMinutes"], 60,
        "never below the helper's floor"
    );
    assert_eq!(cleaner.get_rights_waiting(), 0);
    let unlocked = found(&window, "Rapports de plantage");
    assert_eq!(unlocked.accessible_enabled(), Some(true));
    assert_eq!(
        unlocked.accessible_checked(),
        Some(false),
        "never checked for the user (invariant 5)"
    );
    assert_eq!(
        found(&window, "Vidages mémoire").accessible_enabled(),
        Some(false),
        "nothing for root to clean"
    );
    // Said by an open padlock beside its name (none beside the group
    // still locked), read with its checkbox after what it holds.
    let said = unlocked.accessible_description();
    assert!(said.is_some_and(|said| said.ends_with(". Droits obtenus")));

    // Its tooltip takes no click: the padlock checks the group, as its
    // name does.
    click(&window, &padlock(&window, "Droits obtenus"));
    assert!(
        shows(&window, "Éléments : 4 sur 4"),
        "root's numbers counted"
    );
    confirm(&window);
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    let (operation, request) = asked.lock().unwrap()[1].clone();
    assert_eq!(operation, okapi_helper::Operation::Clean);
    assert_eq!(
        request["targets"],
        serde_json::json!([crash_name]),
        "the targets checked, no more"
    );
    assert_eq!(request["minAgeMinutes"], 60, "as root's scan was asked");
    assert!(!pip.exists(), "the user's part removed");
    assert!(
        crash.exists(),
        "root's part is root's: never the user's own cleaning"
    );
    assert!(shows(&window, "Nettoyage terminé"));
    let history = sandbox.history();
    assert_eq!(history.len(), 1, "one line for both parts");
    assert_eq!(history[0]["removed"], 2);
    assert_eq!(history[0]["admin"], serde_json::json!({ "done": true }));
    assert_eq!(
        steps_shown(&window),
        [
            (ui::CleanStepKind::Admin, ui::RowState::Done),
            (ui::CleanStepKind::Check, ui::RowState::Done),
            (ui::CleanStepKind::Remove, ui::RowState::Done),
            (ui::CleanStepKind::History, ui::RowState::Done),
        ],
        "root's part first"
    );
    assert_eq!(
        sandbox.deletion_logs()[0][0]["path"],
        crash.display().to_string(),
        "root's first"
    );
}

/// A directory closed to the user running the tests, as
/// `/var/lib/snapd/cache` is; opened again when dropped, a test failing
/// or not, for the sandbox to be removed.
struct Closed(PathBuf);

impl Closed {
    /// `directory` closed; none when the tests run as root, whom
    /// nothing closes it to.
    fn new(directory: &Path) -> Option<Self> {
        use std::os::unix::fs::PermissionsExt as _;
        if okapi_platform::running_as_root() {
            return None;
        }
        fs::set_permissions(directory, fs::Permissions::from_mode(0o000)).unwrap();
        Some(Self(directory.to_path_buf()))
    }
}

impl Drop for Closed {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt as _;
        // A failure here leaves the sandbox behind, which its removal
        // says; a panic while a test panics would abort them all.
        fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755)).ok();
    }
}

/// A target whose root the user cannot read waits for the rights as a
/// group of its own, what it holds unknown; root's scan sets it, and
/// root's cleaning is asked for its target alone, never the user's.
#[test]
fn a_target_only_root_may_read_waits_for_the_rights() {
    let sandbox = Sandbox::new();
    let pip = sandbox.file("home/.cache/pip/old");
    sandbox.file("var/crash/core");
    let dumps = sandbox.root.join("var/dumps");
    sandbox.file("var/dumps/core");
    settle_files();
    let Some(_closed) = Closed::new(&dumps) else {
        return;
    };
    let rules = admin_rules(&sandbox);
    let asked = Asked::default();
    let dumps_name = dumps.display().to_string();
    let answer = {
        let scan = serde_json::json!({
            "version": okapi_helper::PROTOCOL_VERSION,
            "operation": "scan",
            "stops": [],
            "groups": [{ "targets": [dumps_name], "entries": 2, "bytes": 5_000 }],
            "issues": [],
        })
        .to_string();
        let clean = serde_json::json!({
            "version": okapi_helper::PROTOCOL_VERSION,
            "operation": "clean",
            "stops": [],
            "groups": [],
            "issues": [],
            "outcomes": [{ "outcome": { "path": dumps.join("core"), "result": "removed", "bytes": 5_000 }, "scannedBytes": 5_000 }],
        })
        .to_string();
        move |operation, _: &serde_json::Value| match operation {
            okapi_helper::Operation::Scan => (0, scan.clone()),
            okapi_helper::Operation::Clean => (0, clean.clone()),
        }
    };
    let seams = admin_seams(&sandbox, &rules, &asked, answer);
    let (window, _screen) = on_admin_results(seams, &rules);
    let cleaner = window.global::<ui::Cleaner>();
    assert_eq!(cleaner.get_rights_waiting(), 2, "the crash reports and it");
    assert_eq!(
        found(&window, "Vidages mémoire").accessible_enabled(),
        Some(false)
    );
    padlock(&window, "Illisible sans les droits administrateur");
    // The notes are folded: their model says what they would show.
    let notes = cleaner.get_notes();
    assert!(
        (0..slint::Model::row_count(&notes)).all(|row| {
            slint::Model::row_data(&notes, row)
                .is_none_or(|note| note.path != dumps.display().to_string())
        }),
        "its group says it, not a note"
    );

    obtain_rights(&window);
    let (_, request) = asked.lock().unwrap()[0].clone();
    assert!(
        request["targets"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!(dumps_name)),
        "root is asked for it"
    );
    let unlocked = found(&window, "Vidages mémoire");
    assert_eq!(unlocked.accessible_enabled(), Some(true));
    assert_eq!(
        unlocked.accessible_checked(),
        Some(false),
        "never checked for the user (invariant 5)"
    );
    assert!(
        shows(&window, "Trouvé : 5,0 ko. Éléments : 3."),
        "root's numbers counted with the user's file, the crash reports \
         nothing to clean for root"
    );
    unlocked.invoke_accessible_default_action();
    confirm(&window);
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    let (operation, request) = asked.lock().unwrap()[1].clone();
    assert_eq!(operation, okapi_helper::Operation::Clean);
    assert_eq!(
        request["targets"],
        serde_json::json!([dumps_name]),
        "its target alone"
    );
    assert!(!pip.exists(), "the user's part removed");
    let history = sandbox.history();
    assert_eq!(
        (&history[0]["removed"], &history[0]["kept"]),
        (&serde_json::json!(2), &serde_json::json!(0)),
        "the user's file and root's answer, merged in one line"
    );
}

/// The description of the line of the results labelled `label`.
fn description_of(window: &ui::AppWindow, label: &str) -> slint::SharedString {
    let results = window.global::<ui::Cleaner>().get_results();
    (0..slint::Model::row_count(&results))
        .filter_map(|row| slint::Model::row_data(&results, row))
        .find(|row| row.label == label)
        .unwrap()
        .description
}

/// [`admin_rules`], and the journal's vacuum at `journal`, described as
/// the embedded rule.
fn journal_rules(sandbox: &Sandbox, journal: &Path) -> RuleSet {
    let embedded = RuleSet::embedded(Os::Linux).unwrap();
    let description = embedded
        .system()
        .clean_targets()
        .iter()
        .find(|target| target.subcategory().as_str() == "Journal Logs")
        .and_then(|target| target.description())
        .unwrap()
        .to_string();
    admin_rules_with(
        sandbox,
        &[serde_json::json!({
            "path": journal,
            "subcategory": "Journal Logs",
            "needsAdmin": true,
            "cleanupAction": "journal-vacuum",
            "description": description,
        })],
    )
}

/// A journal behind a link, which root never follows: no line waits for
/// rights that would change nothing.
#[test]
fn a_journal_root_would_refuse_is_no_line() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    let real = sandbox.root.join("srv/journal");
    fs::create_dir_all(&real).unwrap();
    fs::create_dir_all(sandbox.root.join("var")).unwrap();
    std::os::unix::fs::symlink(sandbox.root.join("srv"), sandbox.root.join("var/log")).unwrap();
    settle_files();
    let rules = journal_rules(&sandbox, &sandbox.root.join("var/log/journal"));
    let seams = admin_seams(
        &sandbox,
        &rules,
        &Asked::default(),
        |_, _: &serde_json::Value| panic!("no rights asked for"),
    );
    let (window, _screen) = on_admin_results(seams, &rules);
    assert!(!shows(&window, "Journaux de systemd"));
}

/// The journal's vacuum: a line locked until root's scan measures it,
/// never checked for the user; checked, only its path goes to the helper
/// beside the user's own cleaning (invariants 1 and 5), and the receipt
/// and the history count what root removed.
#[test]
fn the_journal_is_measured_and_vacuumed_by_root_alone() {
    let sandbox = Sandbox::new();
    let pip = sandbox.file("home/.cache/pip/old");
    let journal = sandbox.root.join("var/log/journal");
    fs::create_dir_all(&journal).unwrap();
    settle_files();
    let rules = journal_rules(&sandbox, &journal);
    let asked = Asked::default();
    let journal_name = journal.display().to_string();
    let archive = journal.join("machine/system@old.journal");
    let answer = {
        let scan = serde_json::json!({
            "version": okapi_helper::PROTOCOL_VERSION,
            "operation": "scan",
            "stops": [],
            "groups": [{ "targets": [journal_name], "entries": 3, "bytes": 7_000 }],
            "issues": [],
        })
        .to_string();
        let clean = serde_json::json!({
            "version": okapi_helper::PROTOCOL_VERSION,
            "operation": "clean",
            "stops": [],
            "groups": [],
            "issues": [],
            "outcomes": [{ "outcome": { "path": archive, "result": "removed", "bytes": 7_000 }, "scannedBytes": 7_000 }],
        })
        .to_string();
        move |operation, _: &serde_json::Value| match operation {
            okapi_helper::Operation::Scan => (0, scan.clone()),
            okapi_helper::Operation::Clean => (0, clean.clone()),
        }
    };
    let seams = admin_seams(&sandbox, &rules, &asked, answer);
    let (window, _screen) = on_admin_results(seams, &rules);
    let line = found(&window, "Journaux de systemd");
    assert_eq!(line.accessible_enabled(), Some(false), "locked");
    // Docker's and uv's places (the home folder) are there: neither is a
    // maintenance root runs, so no line offers them.
    for other in ["Cache de construction Docker", "Paquets uv inutilisés"] {
        assert!(!shows(&window, other), "{other}");
    }
    let description = description_of(&window, "Journaux de systemd");
    assert!(
        description.contains("plus de 30 jours")
            && description.contains("plus de 1 Go")
            && !description.contains('{'),
        "the helper's limits shown: {description}"
    );

    obtain_rights(&window);
    let (_, request) = asked.lock().unwrap()[0].clone();
    assert!(
        request["targets"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!(journal_name)),
        "root is asked to measure it"
    );
    let unlocked = found(&window, "Journaux de systemd");
    assert_eq!(unlocked.accessible_enabled(), Some(true));
    assert_eq!(
        unlocked.accessible_checked(),
        Some(false),
        "never checked for the user (invariant 5)"
    );
    padlock(&window, "Droits obtenus");
    unlocked.invoke_accessible_default_action();
    confirm(&window);
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    let (operation, request) = asked.lock().unwrap()[1].clone();
    assert_eq!(operation, okapi_helper::Operation::Clean);
    assert_eq!(
        request["targets"],
        serde_json::json!([journal_name]),
        "its path alone, never a file to remove"
    );
    assert!(!pip.exists(), "the user's part removed");
    let history = sandbox.history();
    assert_eq!(
        (&history[0]["removed"], &history[0]["kept"]),
        (&serde_json::json!(2), &serde_json::json!(0)),
        "the user's file and root's archive, in one line"
    );
}

/// What only root may read is found too, though the user's own scan
/// found nothing; never for a category the user left out, whose rules
/// are planned all the same: an ancestor the user cannot cross is noted
/// before any root is chosen.
#[test]
fn a_target_only_root_may_read_is_found_only_in_a_category_chosen() {
    let sandbox = Sandbox::new();
    let var = sandbox.root.join("var");
    sandbox.file("var/dumps/core");
    settle_files();
    let Some(_closed) = Closed::new(&var) else {
        return;
    };
    let rules = admin_rules(&sandbox);
    let asked = Asked::default();
    let seams = admin_seams(&sandbox, &rules, &asked, |_, _: &serde_json::Value| {
        panic!("no rights asked for")
    });
    let (window, screen) = on_cleaner(seams);
    screen.use_helper_targets_of(&rules);
    let ended = |window: &ui::AppWindow| {
        matches!(
            step(window),
            ui::CleanerStep::Results | ui::CleanerStep::Outcome
        )
    };
    button(&window, "Analyser").invoke_accessible_default_action();
    watch_until(&window, ended);
    assert_eq!(step(&window), ui::CleanerStep::Results);
    assert_eq!(
        window.global::<ui::Cleaner>().get_rights_waiting(),
        2,
        "the crash reports and the core dumps wait for the rights"
    );
    let_the_screen_settle();
    button(&window, "Retour au choix des catégories").invoke_accessible_default_action();
    let_the_screen_settle();
    checkbox(&window, "Système").invoke_accessible_default_action();
    button(&window, "Analyser").invoke_accessible_default_action();
    watch_until(&window, ended);
    assert_eq!(
        window.global::<ui::Cleaner>().get_outcome(),
        ui::OutcomeKind::NothingToClean,
        "the system left out: nothing to clean"
    );
    assert!(asked.lock().unwrap().is_empty());
}

/// A permission the system refused is never forced (D-19): it keeps a
/// line of its own, apart from the system's other refusals.
#[test]
fn the_receipt_keeps_a_refused_permission_apart() {
    use std::io::ErrorKind;

    let (window, _screen) = on_cleaner(seams_never_scanning());
    let cleaner = window.global::<ui::Cleaner>();
    let model = Rc::new(slint::VecModel::default());
    cleaner.set_receipt_lines(slint::ModelRc::from(Rc::clone(&model)));
    cleaner.set_step(ui::CleanerStep::Receipt);
    let refused = |kind| crate::receipt::OutcomeFacts {
        result: okapi_engine::CleanResult::Kept(okapi_engine::KeepReason::Failed {
            kind,
            code: None,
        }),
        path: Some(PathBuf::from("/tmp/kept")),
        blocked: None,
        scanned_bytes: Some(1),
    };
    let show = |kinds: &[ErrorKind]| {
        let outcomes: Vec<_> = kinds.iter().map(|kind| refused(*kind)).collect();
        super::show_receipt(&cleaner, &model, &super::Receipt::new(false, &outcomes));
        slint::platform::update_timers_and_animations();
    };
    show(&[ErrorKind::PermissionDenied]);
    // Read by its button, its written name silent.
    assert!(shows(
        &window,
        "Déplier Gardées : permission refusée par le système"
    ));
    assert!(!shows(
        &window,
        "Gardées : permission refusée par le système"
    ));
    for other in [
        ErrorKind::ResourceBusy,
        ErrorKind::NotFound,
        ErrorKind::Other,
    ] {
        show(&[other]);
        assert!(shows(&window, "Déplier Gardées : refus du système"));
    }
    show(&[
        ErrorKind::ResourceBusy,
        ErrorKind::PermissionDenied,
        ErrorKind::PermissionDenied,
    ]);
    assert!(shows(&window, "Déplier Gardées : refus du système"));
    assert!(shows(
        &window,
        "Déplier Gardées : permission refusée par le système"
    ));
}

#[test]
fn a_dismissed_question_cancels_the_whole_cleaning() {
    let sandbox = Sandbox::new();
    let pip = sandbox.file("home/.cache/pip/old");
    sandbox.file("var/crash/core");
    settle_files();
    let rules = admin_rules(&sandbox);
    let asked = Asked::default();
    let answer = {
        let scan = scan_answer(&sandbox);
        move |operation, _: &serde_json::Value| match operation {
            okapi_helper::Operation::Scan => (0, scan.clone()),
            okapi_helper::Operation::Clean => (okapi_helper::PKEXEC_DISMISSED, String::new()),
        }
    };
    let seams = admin_seams(&sandbox, &rules, &asked, answer);
    let (window, _screen) = on_admin_results(seams, &rules);
    obtain_rights(&window);
    found(&window, "Rapports de plantage").invoke_accessible_default_action();
    confirm(&window);
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!(
        pip.exists(),
        "a no to the question: nothing of the user's either"
    );
    assert!(shows(&window, "Nettoyage annulé"));
    assert!(shows_a_text_starting(
        &window,
        "La partie administrateur ne s'est pas terminée"
    ));
    let history = sandbox.history();
    assert_eq!(
        history[0]["admin"],
        serde_json::json!({ "done": false, "reason": "authDismissed" })
    );
    assert_eq!(history[0]["complete"], false);
    assert_eq!(
        steps_shown(&window),
        [
            (ui::CleanStepKind::Admin, ui::RowState::NotDone),
            (ui::CleanStepKind::Check, ui::RowState::NotDone),
            (ui::CleanStepKind::Remove, ui::RowState::NotDone),
            (ui::CleanStepKind::History, ui::RowState::Done),
        ],
        "a no to the question: nothing done but the history line"
    );
    let counted: Vec<_> = {
        use slint::Model as _;
        window
            .global::<ui::Cleaner>()
            .get_clean_steps()
            .iter()
            .map(|step| step.done)
            .collect()
    };
    assert_eq!(
        counted,
        [0, 0, 0, 0],
        "the entries ran through as cancelled: none counted"
    );
}

#[test]
fn a_failed_question_leaves_the_rights_locked_and_says_why() {
    let sandbox = Sandbox::new();
    let pip = sandbox.file("home/.cache/pip/old");
    sandbox.file("var/crash/core");
    settle_files();
    let rules = admin_rules(&sandbox);
    let asked = Asked::default();
    let seams = admin_seams(&sandbox, &rules, &asked, |_, _| {
        (okapi_helper::PKEXEC_DISMISSED, String::new())
    });
    let (window, _screen) = on_admin_results(seams, &rules);
    obtain_rights(&window);
    let cleaner = window.global::<ui::Cleaner>();
    assert_eq!(cleaner.get_rights_problem(), ui::RightsProblem::Dismissed);
    assert_eq!(cleaner.get_rights_waiting(), 1, "nothing unlocked");
    assert_eq!(
        found(&window, "Rapports de plantage").accessible_enabled(),
        Some(false)
    );
    // A cleaning of the user's alone never asks the helper.
    confirm(&window);
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!(!pip.exists());
    assert_eq!(asked.lock().unwrap().len(), 1, "the scan alone");
    assert_eq!(sandbox.history()[0].get("admin"), None, "no root's part");
}

/// An answer of root's cleaning, as the helper writes it.
fn clean_answer(stops: &[&str], outcomes: &serde_json::Value) -> String {
    serde_json::json!({
        "version": okapi_helper::PROTOCOL_VERSION,
        "operation": "clean",
        "stops": stops,
        "groups": [],
        "issues": [],
        "outcomes": outcomes,
    })
    .to_string()
}

#[test]
fn root_cleans_the_one_unlocked_group_checked_with_the_settings_of_its_scan() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    sandbox.file("var/crash/core");
    let dumps = sandbox.file("var/dumps/core");
    settle_files();
    let rules = admin_rules(&sandbox);
    let asked = Asked::default();
    let scan = serde_json::json!({
        "version": okapi_helper::PROTOCOL_VERSION,
        "operation": "scan",
        "stops": [],
        "groups": [
            { "targets": [sandbox.root.join("var/crash")], "entries": 1, "bytes": 7 },
            { "targets": [sandbox.root.join("var/dumps")], "entries": 1, "bytes": 7 },
        ],
        "issues": [],
    })
    .to_string();
    let answer = move |operation, _: &serde_json::Value| match operation {
        okapi_helper::Operation::Scan => (0, scan.clone()),
        okapi_helper::Operation::Clean => (0, clean_answer(&[], &serde_json::json!([]))),
    };
    let keep = sandbox.root.join("var/crash/keep");
    let seams = {
        let mut inputs = sandbox.inputs(Some(&sandbox.root.join("state")));
        inputs.min_age_minutes = Some(0);
        inputs
            .exclusions
            .extend([keep.clone(), "*.tmp".into(), "/srv/elsewhere".into()]);
        Seams {
            read: Rc::new(move || Ok(inputs.clone())),
            ..admin_seams(&sandbox, &rules, &asked, answer)
        }
    };
    let (window, _screen) = on_admin_results(seams, &rules);
    obtain_rights(&window);
    found(&window, "Rapports de plantage").invoke_accessible_default_action();
    confirm(&window);
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    let asked = asked.lock().unwrap();
    let (scan, clean) = (&asked[0].1, &asked[1].1);
    assert_eq!(
        clean["targets"],
        serde_json::json!([sandbox.root.join("var/crash")]),
        "the group checked, never the other unlocked one"
    );
    assert_eq!(
        clean["minAgeMinutes"], 60,
        "the age of the scan that unlocked it"
    );
    assert_eq!(
        clean["exclusions"], scan["exclusions"],
        "its exclusions too"
    );
    let [shared, own] = &Sandbox::volume_trashes();
    assert_eq!(
        clean["exclusions"],
        serde_json::json!([&keep, shared, own, Path::new("*.tmp")]),
        "below a target or a pattern; never one elsewhere"
    );
    assert!(dumps.exists());
}

#[test]
fn settings_changed_since_the_rights_remove_nothing_and_lock_root_again() {
    let sandbox = Sandbox::new();
    let pip = sandbox.file("home/.cache/pip/old");
    let crash = sandbox.file("var/crash/core");
    settle_files();
    let rules = admin_rules(&sandbox);
    let asked = Asked::default();
    let answer = {
        let scan = scan_answer(&sandbox);
        move |operation, _: &serde_json::Value| match operation {
            okapi_helper::Operation::Scan => (0, scan.clone()),
            okapi_helper::Operation::Clean => (0, clean_answer(&[], &serde_json::json!([]))),
        }
    };
    let changed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seams = {
        let first = sandbox.inputs(Some(&sandbox.root.join("state")));
        let mut second = first.clone();
        second.min_age_minutes = Some(500);
        let changed = Arc::clone(&changed);
        Seams {
            read: Rc::new(move || {
                Ok(if changed.load(std::sync::atomic::Ordering::Relaxed) {
                    second.clone()
                } else {
                    first.clone()
                })
            }),
            ..admin_seams(&sandbox, &rules, &asked, answer)
        }
    };
    let (window, _screen) = on_admin_results(seams, &rules);
    obtain_rights(&window);
    found(&window, "Rapports de plantage").invoke_accessible_default_action();
    changed.store(true, std::sync::atomic::Ordering::Relaxed);
    confirm(&window);
    let cleaner = window.global::<ui::Cleaner>();
    // Root's exclusions are read on the cleaning's thread.
    assert_eq!(step(&window), ui::CleanerStep::Cleaning);
    assert_eq!(cleaner.get_problem(), ui::SetupProblem::None);
    // A problem of the settings said meanwhile never hides it: root is
    // locked again.
    cleaner.set_problem(ui::SetupProblem::SettingsSaving);
    watch_until(&window, |window| step(window) == ui::CleanerStep::Results);
    assert_eq!(cleaner.get_problem(), ui::SetupProblem::RightsChanged);
    assert_eq!(asked.lock().unwrap().len(), 1, "root never asked to clean");
    assert!(pip.exists(), "nothing of the user's either");
    assert!(crash.exists());
    assert_eq!(cleaner.get_rights_waiting(), 1, "root's group locked again");
    assert_eq!(
        found(&window, "Rapports de plantage").accessible_enabled(),
        Some(false)
    );
    assert!(sandbox.history().is_empty(), "nothing done, nothing kept");
}

#[test]
fn an_exclusion_refused_is_said_before_the_rights_changed() {
    let sandbox = Sandbox::new();
    let pip = sandbox.file("home/.cache/pip/old");
    let crash = sandbox.file("var/crash/core");
    settle_files();
    let rules = admin_rules(&sandbox);
    let asked = Asked::default();
    let answer = {
        let scan = scan_answer(&sandbox);
        move |operation, _: &serde_json::Value| match operation {
            okapi_helper::Operation::Scan => (0, scan.clone()),
            okapi_helper::Operation::Clean => (0, clean_answer(&[], &serde_json::json!([]))),
        }
    };
    let refused = Rc::new(Cell::new(false));
    let seams = {
        let fine = sandbox.inputs(Some(&sandbox.root.join("state")));
        // Refused by the engine, and one root would be sent: an
        // extension may touch every target.
        let mut wild = fine.clone();
        wild.exclusions.push(PathBuf::from("*.t*"));
        let refused = Rc::clone(&refused);
        Seams {
            read: Rc::new(move || {
                Ok(if refused.get() {
                    wild.clone()
                } else {
                    fine.clone()
                })
            }),
            ..admin_seams(&sandbox, &rules, &asked, answer)
        }
    };
    let (window, _screen) = on_admin_results(seams, &rules);
    obtain_rights(&window);
    found(&window, "Rapports de plantage").invoke_accessible_default_action();
    refused.set(true);
    confirm(&window);
    watch_until(&window, |window| step(window) == ui::CleanerStep::Results);
    let cleaner = window.global::<ui::Cleaner>();
    assert_eq!(cleaner.get_problem(), ui::SetupProblem::Exclusion);
    assert_eq!(asked.lock().unwrap().len(), 1, "root never asked to clean");
    assert!(pip.exists() && crash.exists());
    assert_eq!(
        cleaner.get_rights_waiting(),
        0,
        "the rights kept: nothing changed but an exclusion refused"
    );
    assert!(sandbox.history().is_empty(), "nothing done, nothing kept");
    refused.set(false);
    let_the_screen_settle();
    confirm(&window);
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    let asked = asked.lock().unwrap();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1].0, okapi_helper::Operation::Clean);
    assert!(!pip.exists());
}

/// An exclusion that cannot be located protects something unknown: root
/// is asked for nothing, neither its scan nor its cleaning.
#[test]
fn an_exclusion_that_cannot_be_located_asks_root_for_nothing() {
    let sandbox = Sandbox::new();
    sandbox.file("var/crash/core");
    settle_files();
    let rules = admin_rules(&sandbox);
    let dangling = sandbox.root.join("dangling");
    std::os::unix::fs::symlink(sandbox.root.join("nowhere"), &dangling).unwrap();
    let read = Rc::new(std::cell::RefCell::new(
        sandbox.inputs(Some(&sandbox.root.join("state"))),
    ));
    let asked = Asked::default();
    let seams = {
        let read = Rc::clone(&read);
        Seams {
            read: Rc::new(move || Ok(read.borrow().clone())),
            ..admin_seams(&sandbox, &rules, &asked, |_, _| (0, String::new()))
        }
    };
    let (window, _screen) = on_admin_results(seams, &rules);
    // Lost since the user's own scan, which would have refused it.
    read.borrow_mut().exclusions.push(dangling.join("keep"));
    let inputs = read.borrow().clone();
    obtain_rights(&window);
    let cleaner = window.global::<ui::Cleaner>();
    assert_eq!(cleaner.get_rights_problem(), ui::RightsProblem::Failed);
    assert!(asked.lock().unwrap().is_empty(), "root's scan never asked");
    let crash =
        std::collections::BTreeSet::from([sandbox.root.join("var/crash").display().to_string()]);
    let part = super::RootPart {
        granted: crate::cleaner::rights::Granted {
            minutes: 60,
            exclusions: Vec::new(),
        },
        targets: crash.clone(),
        confirmed: crash,
    };
    assert_eq!(
        part.line(&inputs),
        Err(crate::cleaner::Problem::Exclusion),
        "nor its cleaning"
    );
}

#[test]
fn a_request_root_would_refuse_is_never_sent() {
    use std::os::unix::ffi::OsStrExt as _;

    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    sandbox.file("var/crash/core");
    settle_files();
    let rules = admin_rules(&sandbox);
    let asked = Asked::default();
    let seams = {
        let mut inputs = sandbox.inputs(Some(&sandbox.root.join("state")));
        // Below a target, so sent; not text, so not written.
        inputs.exclusions.push(
            sandbox
                .root
                .join("var/crash")
                .join(std::ffi::OsStr::from_bytes(b"keep\xff")),
        );
        Seams {
            read: Rc::new(move || Ok(inputs.clone())),
            // Sent, it would be noted, whatever it answers.
            ..admin_seams(&sandbox, &rules, &asked, |_, _| (0, String::new()))
        }
    };
    let (window, _screen) = on_admin_results(seams, &rules);
    obtain_rights(&window);
    let cleaner = window.global::<ui::Cleaner>();
    assert_eq!(cleaner.get_rights_problem(), ui::RightsProblem::Failed);
    assert!(asked.lock().unwrap().is_empty());
    assert_eq!(cleaner.get_rights_waiting(), 1, "nothing unlocked");
}

#[test]
fn rights_cancelled_before_the_helper_is_launched_are_given_up() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    sandbox.file("var/crash/core");
    settle_files();
    let rules = admin_rules(&sandbox);
    // Held before anything is launched, as reading where the
    // exclusions lie on a mount that stopped answering would.
    let (release, held) = std::sync::mpsc::channel::<()>();
    let (told, cancelled) = std::sync::mpsc::channel::<bool>();
    let held = std::sync::Mutex::new((held, told));
    let seams = Seams {
        elevate: Arc::new(move |_, _, cancel, _| {
            let held = held.lock().unwrap();
            let _ = held.0.recv();
            // What `Launcher::run` looks at before it launches anything.
            held.1.send(cancel.is_cancelled()).unwrap();
            Err(crate::elevation::ElevationFailure::Cancelled)
        }),
        ..admin_seams(&sandbox, &rules, &Asked::default(), |_, _| {
            unreachable!("never launched")
        })
    };
    let (window, _screen) = on_admin_results(seams, &rules);
    let cleaner = window.global::<ui::Cleaner>();
    cleaner.invoke_obtain_rights();
    assert_eq!(cleaner.get_rights_step(), ui::RightsStep::Preparing);
    assert_eq!(
        button(&window, "Nettoyer").accessible_enabled(),
        Some(false),
        "nothing changes while the rights are asked for"
    );
    // Said once, by its banner: its written words are silent.
    assert_eq!(
        ElementHandle::find_by_accessible_label(&window, "Préparation de la demande des droits…")
            .count(),
        1
    );
    let_the_screen_settle();
    button(&window, "Annuler").invoke_accessible_default_action();
    assert_eq!(cleaner.get_rights_step(), ui::RightsStep::Withdrawing);
    assert!(shows(&window, "Annulation de la demande des droits…"));
    for _ in 1..looks_until_given_up() {
        look_once();
    }
    assert_eq!(
        cleaner.get_rights_step(),
        ui::RightsStep::Withdrawing,
        "waited for until then"
    );
    look_once();
    assert_eq!(cleaner.get_rights_step(), ui::RightsStep::Idle);
    assert_eq!(cleaner.get_rights_problem(), ui::RightsProblem::Cancelled);
    assert_eq!(cleaner.get_rights_waiting(), 1, "nothing unlocked");
    // The screen free again: a cleaning of the user's starts.
    let_the_screen_settle();
    confirm(&window);
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    drop(release);
    assert!(
        cancelled
            .recv_timeout(Duration::from_secs(10))
            .expect("the helper asked"),
        "the thread given up is cancelled: it launches nothing"
    );
}

/// The looks at a task until rights cancelled before the helper was
/// launched are given up.
fn looks_until_given_up() -> u128 {
    super::super::CANCEL_WAIT.as_millis() / super::super::WATCH_EVERY.as_millis()
}

/// One look at the task under way.
fn look_once() {
    i_slint_backend_testing::mock_elapsed_time(super::super::WATCH_EVERY);
    slint::platform::update_timers_and_animations();
}

#[test]
fn rights_launched_after_they_are_cancelled_wait_for_the_question() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    sandbox.file("var/crash/core");
    settle_files();
    let rules = admin_rules(&sandbox);
    // Launched once told to (a launch already under way as the user
    // cancels), then answering once `end` goes.
    let (go, gate) = std::sync::mpsc::channel::<()>();
    let (end, ended) = std::sync::mpsc::channel::<()>();
    let (said, launched) = std::sync::mpsc::channel::<()>();
    let gates = std::sync::Mutex::new((gate, ended, said));
    let seams = Seams {
        elevate: Arc::new(move |_, _, _, steps| {
            let gates = gates.lock().unwrap();
            let _ = gates.0.recv();
            steps
                .send(crate::elevation::ElevationStep::Launched)
                .unwrap();
            gates.2.send(()).unwrap();
            let _ = gates.1.recv();
            Err(crate::elevation::ElevationFailure::Cancelled)
        }),
        ..admin_seams(&sandbox, &rules, &Asked::default(), |_, _| {
            unreachable!("never answered")
        })
    };
    let (window, _screen) = on_admin_results(seams, &rules);
    let cleaner = window.global::<ui::Cleaner>();
    cleaner.invoke_obtain_rights();
    let_the_screen_settle();
    button(&window, "Annuler").invoke_accessible_default_action();
    assert_eq!(cleaner.get_rights_step(), ui::RightsStep::Withdrawing);
    go.send(()).unwrap();
    // Launched before the next look, however slow the machine.
    launched
        .recv_timeout(Duration::from_secs(10))
        .expect("the helper launched");
    watch_until(&window, |window| {
        window.global::<ui::Cleaner>().get_rights_step() == ui::RightsStep::Cancelling
    });
    assert!(shows(
        &window,
        "Fermez la fenêtre du système pour terminer l'annulation."
    ));
    for _ in 0..looks_until_given_up() * 2 {
        look_once();
    }
    assert_eq!(
        cleaner.get_rights_step(),
        ui::RightsStep::Cancelling,
        "launched: never given up, pkexec asks"
    );
    drop(end);
    watch_until(&window, |window| {
        window.global::<ui::Cleaner>().get_rights_step() == ui::RightsStep::Idle
    });
    assert_eq!(cleaner.get_rights_problem(), ui::RightsProblem::Cancelled);
}

/// The window on results whose settings refuse an exclusion while
/// `refused` says so.
fn on_results_refused_when(
    sandbox: &Sandbox,
    refused: &Rc<Cell<bool>>,
) -> (ui::AppWindow, super::super::CleanerScreen) {
    let state = sandbox.root.join("state");
    on_results(Seams {
        read: refused_when(sandbox.inputs(Some(&state)), refused),
        ..sandbox.read(&state)
    })
}

#[test]
fn an_exclusion_refused_at_the_cleaning_removes_nothing() {
    let sandbox = Sandbox::new();
    let old = sandbox.file("home/.cache/pip/old");
    settle_files();
    let refused = Rc::new(Cell::new(false));
    let (window, _screen) = on_results_refused_when(&sandbox, &refused);
    refused.set(true);
    confirm(&window);
    let cleaner = window.global::<ui::Cleaner>();
    // Nothing resolved on the window's thread: the cleaning starts, and
    // its own thread meets the refusal.
    assert_eq!(step(&window), ui::CleanerStep::Cleaning);
    assert_eq!(cleaner.get_problem(), ui::SetupProblem::None);
    watch_until(&window, refused_for_an_exclusion);
    assert_eq!(step(&window), ui::CleanerStep::Results);
    assert!(shows(&window, EXCLUSION_REFUSED));
    assert!(old.exists());
    assert!(sandbox.history().is_empty(), "nothing done, nothing kept");
    // The results held still clean, once the settings are corrected.
    refused.set(false);
    let_the_screen_settle();
    confirm(&window);
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!(!old.exists());
    assert_eq!(sandbox.history().len(), 1);
}

#[test]
#[cfg(unix)]
fn an_exclusion_that_resolves_again_is_no_more_said_once_a_cleaning_starts() {
    use std::os::unix::fs::PermissionsExt as _;
    let sandbox = Sandbox::new();
    let old = sandbox.file("home/.cache/pip/old");
    settle_files();
    let locked = sandbox.root.join("locked");
    fs::create_dir(&locked).unwrap();
    let state = sandbox.root.join("state");
    let mut inputs = sandbox.inputs(Some(&state));
    inputs.exclusions.push(locked.join("keep"));
    let (window, _screen) = on_results(Seams {
        read: Rc::new(move || Ok(inputs.clone())),
        ..sandbox.read(&state)
    });
    // Unresolvable, as a mount that stopped answering would leave it.
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    confirm(&window);
    watch_until(&window, refused_for_an_exclusion);
    // Readable again with the same settings: the cleaning started leaves
    // the refusal behind.
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    let_the_screen_settle();
    confirm(&window);
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!(!old.exists());
    let_the_screen_settle();
    button(&window, "Terminer").invoke_accessible_default_action();
    assert_eq!(
        window.global::<ui::Cleaner>().get_problem(),
        ui::SetupProblem::None
    );
}

#[test]
fn a_minimum_age_beyond_the_clock_is_refused_at_the_confirmation() {
    let sandbox = Sandbox::new();
    let old = sandbox.file("home/.cache/pip/old");
    settle_files();
    let state = sandbox.root.join("state");
    let minutes = Rc::new(Cell::new(Some(0)));
    let read_minutes = Rc::clone(&minutes);
    let inputs = sandbox.inputs(Some(&state));
    let (window, _screen) = on_results(Seams {
        read: Rc::new(move || {
            Ok(Inputs {
                min_age_minutes: read_minutes.get(),
                ..inputs.clone()
            })
        }),
        ..sandbox.read(&state)
    });
    minutes.set(Some(u64::MAX));
    confirm(&window);
    // Said at the click: no cleaning started.
    assert_eq!(step(&window), ui::CleanerStep::Results);
    assert_eq!(
        window.global::<ui::Cleaner>().get_problem(),
        ui::SetupProblem::MinAge
    );
    assert!(old.exists());
}

#[test]
fn closing_asked_during_a_refused_cleaning_closes() {
    let sandbox = Sandbox::new();
    let old = sandbox.file("home/.cache/pip/old");
    settle_files();
    let refused = Rc::new(Cell::new(false));
    let (window, screen) = on_results_refused_when(&sandbox, &refused);
    refused.set(true);
    confirm(&window);
    window.window().show().unwrap();
    assert_eq!(
        screen.close_requested(),
        slint::CloseRequestResponse::KeepWindowShown
    );
    watch_until(&window, refused_for_an_exclusion);
    assert!(!window.window().is_visible(), "nothing to read: it closes");
    assert!(old.exists());
}

#[test]
fn a_refusal_after_an_analysis_that_found_nothing_goes_back_to_choosing() {
    let sandbox = Sandbox::new();
    let old = sandbox.file("home/.cache/pip/old");
    settle_files();
    let refused = Rc::new(Cell::new(false));
    let (window, _screen) = on_results_refused_when(&sandbox, &refused);
    // The analysis after finds nothing: the results before are no more
    // the last ones, and nothing may clean them.
    std::fs::remove_file(&old).unwrap();
    button(&window, "Nouvelle analyse").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Outcome);
    let_the_screen_settle();
    refused.set(true);
    button(&window, "Nouvelle analyse").invoke_accessible_default_action();
    watch_until(&window, refused_for_an_exclusion);
    assert_eq!(step(&window), ui::CleanerStep::Idle);
}

/// Root's scan offers the crash reports, the window holds them unlocked
/// and checked; the settings refuse an exclusion while `refused` says so.
fn on_unlocked_results_refused_when(
    sandbox: &Sandbox,
    asked: &Asked,
    refused: &Rc<Cell<bool>>,
) -> ui::AppWindow {
    let rules = admin_rules(sandbox);
    let answer = {
        let scan = scan_answer(sandbox);
        move |operation, _: &serde_json::Value| match operation {
            okapi_helper::Operation::Scan => (0, scan.clone()),
            okapi_helper::Operation::Clean => (0, clean_answer(&[], &serde_json::json!([]))),
        }
    };
    let seams = Seams {
        read: refused_when(sandbox.inputs(Some(&sandbox.root.join("state"))), refused),
        ..admin_seams(sandbox, &rules, asked, answer)
    };
    let (window, _screen) = on_admin_results(seams, &rules);
    obtain_rights(&window);
    found(&window, "Rapports de plantage").invoke_accessible_default_action();
    window
}

#[test]
fn an_exclusion_refused_never_asks_root_to_clean() {
    let sandbox = Sandbox::new();
    let pip = sandbox.file("home/.cache/pip/old");
    let crash = sandbox.file("var/crash/core");
    settle_files();
    let asked = Asked::default();
    let refused = Rc::new(Cell::new(false));
    let window = on_unlocked_results_refused_when(&sandbox, &asked, &refused);
    refused.set(true);
    confirm(&window);
    watch_until(&window, refused_for_an_exclusion);
    assert_eq!(step(&window), ui::CleanerStep::Results);
    assert_eq!(
        asked.lock().unwrap().len(),
        1,
        "root asked for its scan alone"
    );
    assert!(pip.exists());
    assert!(crash.exists());
    assert!(sandbox.history().is_empty(), "nothing done, nothing kept");
}

#[test]
fn a_new_analysis_refused_from_the_results_keeps_them_and_the_rights() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    sandbox.file("var/crash/core");
    settle_files();
    let asked = Asked::default();
    let refused = Rc::new(Cell::new(false));
    let window = on_unlocked_results_refused_when(&sandbox, &asked, &refused);
    let cleaner = window.global::<ui::Cleaner>();
    let found_before = cleaner.get_found();
    assert_ne!(found_before, crate::shown::size(0));
    refused.set(true);
    button(&window, "Nouvelle analyse").invoke_accessible_default_action();
    assert_eq!(step(&window), ui::CleanerStep::Planning);
    watch_until(&window, refused_for_an_exclusion);
    assert_eq!(step(&window), ui::CleanerStep::Results);
    assert!(shows(&window, EXCLUSION_REFUSED));
    assert_eq!(cleaner.get_found(), found_before, "what the results found");
    assert_eq!(
        cleaner.get_rights_waiting(),
        0,
        "root's group still unlocked"
    );
    assert_eq!(
        button(&window, "Nouvelle analyse").accessible_enabled(),
        Some(true),
        "a mount may answer again: it may be asked for again"
    );
    let crash = found(&window, "Rapports de plantage");
    assert_eq!(crash.accessible_enabled(), Some(true));
    assert_eq!(crash.accessible_checked(), Some(true));
    // The same report cleans, root's part with it.
    refused.set(false);
    let_the_screen_settle();
    confirm(&window);
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    let asked = asked.lock().unwrap();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1].0, okapi_helper::Operation::Clean);
}

/// "Nouvelle analyse", an icon on the results, says when it is greyed.
#[test]
fn a_new_analysis_refused_greys_its_icon_on_the_results() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    settle_files();
    let (window, _screen) = on_results(sandbox.read(&sandbox.root.join("state")));
    let cleaner = window.global::<ui::Cleaner>();
    assert_eq!(
        button(&window, "Nouvelle analyse").accessible_enabled(),
        Some(true)
    );
    cleaner.set_problem(ui::SetupProblem::MinAge);
    assert_eq!(
        button(&window, "Nouvelle analyse").accessible_enabled(),
        Some(false)
    );
}

/// Root's part of a cleaning ends with `code` and `output`: the user's
/// part goes, the receipt says root's was not done, the history why.
fn roots_part_fails(code: i32, output: String, reason: &str) {
    let sandbox = Sandbox::new();
    let pip = sandbox.file("home/.cache/pip/old");
    sandbox.file("var/crash/core");
    settle_files();
    let rules = admin_rules(&sandbox);
    let asked = Asked::default();
    let answer = {
        let scan = scan_answer(&sandbox);
        move |operation, _: &serde_json::Value| match operation {
            okapi_helper::Operation::Scan => (0, scan.clone()),
            okapi_helper::Operation::Clean => (code, output.clone()),
        }
    };
    let seams = admin_seams(&sandbox, &rules, &asked, answer);
    let (window, _screen) = on_admin_results(seams, &rules);
    obtain_rights(&window);
    found(&window, "Rapports de plantage").invoke_accessible_default_action();
    confirm(&window);
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!(!pip.exists(), "{reason}: the user's part goes");
    assert_eq!(
        steps_shown(&window),
        [
            (ui::CleanStepKind::Admin, ui::RowState::NotDone),
            (ui::CleanStepKind::Check, ui::RowState::Done),
            (ui::CleanStepKind::Remove, ui::RowState::Done),
            (ui::CleanStepKind::History, ui::RowState::Done),
        ],
        "{reason}"
    );
    assert!(
        shows_a_text_starting(&window, "La partie administrateur ne s'est pas terminée."),
        "{reason}"
    );
    let history = sandbox.history();
    assert_eq!(
        history[0]["admin"],
        serde_json::json!({ "done": false, "reason": reason })
    );
    assert_eq!(history[0]["complete"], false);
}

#[test]
fn a_refused_part_of_roots_lets_the_users_part_go() {
    roots_part_fails(
        okapi_helper::PKEXEC_NOT_AUTHORIZED,
        String::new(),
        "notAuthorized",
    );
}

#[test]
fn a_stopped_part_of_roots_lets_the_users_part_go() {
    roots_part_fails(
        1,
        clean_answer(&["unsupportedSystem"], &serde_json::json!([])),
        "stopped",
    );
}

#[test]
fn a_group_changed_since_roots_scan_is_said_not_cleaned_whole() {
    // Walked only in part: what root removed of it is said all the same.
    let removed = serde_json::json!([{
        "outcome": { "path": "/var/crash/old", "result": "removed", "bytes": 7 },
        "scannedBytes": 7,
    }]);
    let mut answer: serde_json::Value = serde_json::from_str(&clean_answer(&[], &removed)).unwrap();
    answer["issues"] = serde_json::json!([{
        "kind": "limitReached",
        "targets": ["/var/crash"],
        "path": "/var/crash",
        "detail": "Entries",
    }]);
    roots_part_fails(0, answer.to_string(), "changed");
}

#[test]
fn roots_part_cancelled_on_the_way_is_not_done() {
    let removed_then_cancelled = serde_json::json!([
        { "outcome": { "path": "/var/crash/old", "result": "removed", "bytes": 7 }, "scannedBytes": 7 },
        { "outcome": { "path": "/var/crash/new", "result": "cancelled", "bytes": 0 }, "scannedBytes": 7 },
    ]);
    roots_part_fails(
        1,
        clean_answer(&["cancelled"], &removed_then_cancelled),
        "cancelled",
    );
}

#[test]
fn roots_part_cancelled_before_anything_is_not_done() {
    roots_part_fails(
        1,
        clean_answer(&["cancelled"], &serde_json::json!([])),
        "cancelled",
    );
}

#[test]
fn an_unreadable_part_of_roots_may_have_removed_entries() {
    roots_part_fails(0, "{\"version\": 2".to_owned(), "unknown");
}

/// Root's part, checked alone, ends with `code` and `output`: the
/// receipt is titled `title`.
fn roots_part_alone_ends(code: i32, output: String, title: &str) {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    sandbox.file("var/crash/core");
    settle_files();
    let rules = admin_rules(&sandbox);
    let asked = Asked::default();
    let answer = {
        let scan = scan_answer(&sandbox);
        move |operation, _: &serde_json::Value| match operation {
            okapi_helper::Operation::Scan => (0, scan.clone()),
            okapi_helper::Operation::Clean => (code, output.clone()),
        }
    };
    let seams = admin_seams(&sandbox, &rules, &asked, answer);
    let (window, _screen) = on_admin_results(seams, &rules);
    obtain_rights(&window);
    button(&window, "Tout désélectionner").invoke_accessible_default_action();
    found(&window, "Rapports de plantage").invoke_accessible_default_action();
    confirm(&window);
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!(shows(&window, title));
}

#[test]
fn roots_part_alone_that_fails_ends_stopped() {
    roots_part_alone_ends(
        okapi_helper::PKEXEC_NOT_AUTHORIZED,
        String::new(),
        "Nettoyage arrêté",
    );
}

#[test]
fn roots_part_alone_whose_end_is_unknown_never_says_nothing_was_touched() {
    roots_part_alone_ends(0, "{\"version\": 2".to_owned(), "Nettoyage interrompu");
}

/// The line of Docker's build cache, in French.
const DOCKER: &str = "Cache de construction Docker";

type AgesAsked = Arc<std::sync::Mutex<Vec<Duration>>>;
/// What the screen told the window each cleaning freed.
type FreedTold = Rc<std::cell::RefCell<Vec<Option<u64>>>>;

/// The results of `seams` with a Docker that accepts the user or not
/// (`access`), its prune answering what `answer` makes; the minimum ages
/// asked for land in what is returned last, and what the screen told
/// the window of the cleaning's end (its `freed`) in the one before.
fn on_results_with_docker(
    seams: Seams,
    access: okapi_tools::docker::Access,
    answer: impl Fn(
        &dyn Fn() -> bool,
    ) -> Result<okapi_tools::docker::Pruned, okapi_tools::docker::DockerError>
    + Send
    + Sync
    + 'static,
) -> (
    ui::AppWindow,
    super::super::CleanerScreen,
    FreedTold,
    AgesAsked,
) {
    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (window, screen) = on_results(Seams {
        docker: super::super::docker::tests::fake(access, Arc::clone(&asked), answer),
        ..seams
    });
    let ended = Rc::new(std::cell::RefCell::new(Vec::new()));
    let told = Rc::clone(&ended);
    screen.listen(Rc::new(move |event| {
        if let super::super::CleanerEvent::CleaningDone { freed, .. } = event {
            told.borrow_mut().push(freed);
        }
    }));
    (window, screen, ended, asked)
}

fn pruned(caches: usize, bytes: u64) -> okapi_tools::docker::Pruned {
    okapi_tools::docker::Pruned { caches, bytes }
}

fn sandbox_seams(sandbox: &Sandbox) -> Seams {
    sandbox.read(&sandbox.root.join("state"))
}

#[test]
fn docker_prunes_alone_once_checked_and_confirmed_and_both_receipt_and_history_say_it() {
    let sandbox = Sandbox::new();
    settle_files();
    let (window, _screen, ended, asked) = on_results_with_docker(
        sandbox_seams(&sandbox),
        okapi_tools::docker::Access::Allowed,
        |_| Ok(pruned(3, 3_000)),
    );
    let line = found(&window, DOCKER);
    assert_eq!(
        line.accessible_checked(),
        Some(false),
        "never checked before choosing (invariant 5)"
    );
    let description = {
        use slint::Model as _;
        window
            .global::<ui::Cleaner>()
            .get_results()
            .iter()
            .find(|row| row.label == DOCKER)
            .unwrap()
            .description
    };
    assert!(
        description.contains("7 jours") && !description.contains('{'),
        "its limits filled: {description}"
    );
    let cleaner = window.global::<ui::Cleaner>();
    assert_eq!(cleaner.get_selected_operations(), 0);
    assert_eq!(
        button(&window, "Nettoyer").accessible_enabled(),
        Some(false),
        "nothing checked"
    );
    line.invoke_accessible_default_action();
    assert_eq!(cleaner.get_selected_operations(), 1);
    assert_eq!(cleaner.get_selected_entries(), 0, "no entry of its");
    button(&window, "Nettoyer").invoke_accessible_default_action();
    assert!(cleaner.get_confirming(), "a prune alone is a cleaning");
    assert!(
        asked.lock().unwrap().is_empty(),
        "nothing before the confirmation"
    );
    slint::platform::update_timers_and_animations();
    let_the_screen_settle();
    assert!(shows(
        &window,
        "Docker élaguera son cache de construction : ce qui part n'est connu qu'après."
    ));
    found(&window, "J'ai compris que c'est définitif").invoke_accessible_default_action();
    button(&window, "Supprimer définitivement").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert_eq!(
        *asked.lock().unwrap(),
        [Duration::ZERO],
        "once, with the settings' minimum age"
    );
    assert_eq!(
        steps_shown(&window),
        [
            (ui::CleanStepKind::Docker, ui::RowState::Done),
            (ui::CleanStepKind::History, ui::RowState::Done),
        ]
    );
    assert!(shows(&window, "Nettoyage terminé"));
    assert!(shows_a_text_starting(
        &window,
        "Docker : 3 caches retirés, "
    ));
    assert!(shows(
        &window,
        "Aucun élément n'a été retiré ; ce que Docker a fait est dit ci-dessous."
    ));
    assert_eq!(*ended.borrow(), [Some(3_000)], "its bytes freed, known");
    let history = sandbox.history();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["removedBytes"], 3_000, "its bytes counted");
    assert_eq!(
        history[0]["operations"],
        serde_json::json!([{
            "action": "docker-build-prune",
            "end": "done",
            "entries": 3,
            "bytes": 3_000,
        }])
    );
}

/// The user's part first: what it removes is gone when Docker is
/// asked; both counted.
#[test]
fn docker_prunes_once_the_users_part_is_over() {
    let sandbox = Sandbox::new();
    let old = sandbox.file("home/.cache/pip/old");
    settle_files();
    let seen_gone = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (window, _screen, ended, _) = {
        let old = old.clone();
        let seen_gone = Arc::clone(&seen_gone);
        on_results_with_docker(
            sandbox_seams(&sandbox),
            okapi_tools::docker::Access::Allowed,
            move |_| {
                seen_gone.store(!old.exists(), std::sync::atomic::Ordering::SeqCst);
                Ok(pruned(1, 1_000))
            },
        )
    };
    found(&window, DOCKER).invoke_accessible_default_action();
    confirm(&window);
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!(
        seen_gone.load(std::sync::atomic::Ordering::SeqCst),
        "pip's cache removed before Docker was asked"
    );
    assert_eq!(
        steps_shown(&window),
        [
            (ui::CleanStepKind::Check, ui::RowState::Done),
            (ui::CleanStepKind::Remove, ui::RowState::Done),
            (ui::CleanStepKind::Docker, ui::RowState::Done),
            (ui::CleanStepKind::History, ui::RowState::Done),
        ]
    );
    let removed = sandbox.history()[0]["removedBytes"].as_u64().unwrap();
    assert_eq!(removed, 1_007, "pip's bytes and Docker's");
    assert_eq!(*ended.borrow(), [Some(removed)]);
}

/// Docker never takes younger entries than the settings allow.
#[test]
fn docker_is_asked_for_the_settings_minimum_age() {
    let sandbox = Sandbox::new();
    settle_files();
    let thirty_days_minutes = 30 * 24 * 60;
    let inputs = Inputs {
        min_age_minutes: Some(thirty_days_minutes),
        ..sandbox.inputs(Some(&sandbox.root.join("state")))
    };
    let (window, _screen, _, asked) = on_results_with_docker(
        Seams {
            read: Rc::new(move || Ok(inputs.clone())),
            ..sandbox_seams(&sandbox)
        },
        okapi_tools::docker::Access::Allowed,
        |_| Ok(pruned(0, 0)),
    );
    found(&window, DOCKER).invoke_accessible_default_action();
    confirm(&window);
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert_eq!(
        *asked.lock().unwrap(),
        [Duration::from_mins(thirty_days_minutes)]
    );
    assert!(shows(&window, "Docker : rien à retirer."));
}

#[test]
fn docker_absent_at_the_cleaning_ends_it_stopped_and_freed_nothing() {
    let sandbox = Sandbox::new();
    settle_files();
    let (window, _screen, ended, _) = on_results_with_docker(
        sandbox_seams(&sandbox),
        okapi_tools::docker::Access::Allowed,
        |_| {
            Err(okapi_tools::docker::DockerError::Absent {
                socket: PathBuf::from(super::super::docker::tests::FAKE_SOCKET),
                source: std::io::Error::from(std::io::ErrorKind::ConnectionRefused),
            })
        },
    );
    found(&window, DOCKER).invoke_accessible_default_action();
    confirm(&window);
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!(shows(&window, "Nettoyage arrêté"));
    assert!(shows(
        &window,
        "Docker : rien de retiré, le moteur ne tourne pas."
    ));
    assert_eq!(
        steps_shown(&window)[0],
        (ui::CleanStepKind::Docker, ui::RowState::NotDone)
    );
    assert_eq!(*ended.borrow(), [Some(0)], "nothing went: known");
    let history = sandbox.history();
    assert_eq!(history[0]["removedBytes"], 0);
    assert_eq!(history[0]["complete"], false);
    assert_eq!(
        history[0]["operations"][0],
        serde_json::json!({
            "action": "docker-build-prune",
            "end": "notDone",
            "reason": "absent",
        })
    );
}

/// Docker asked, then silent: it may have pruned, so what was freed is
/// unknown, in the receipt as in the history and on the Home page.
#[test]
fn docker_silent_once_asked_leaves_what_was_freed_unknown() {
    let sandbox = Sandbox::new();
    settle_files();
    let (window, _screen, ended, _) = on_results_with_docker(
        sandbox_seams(&sandbox),
        okapi_tools::docker::Access::Allowed,
        |_| {
            Err(okapi_tools::docker::DockerError::Io(std::io::Error::from(
                std::io::ErrorKind::TimedOut,
            )))
        },
    );
    found(&window, DOCKER).invoke_accessible_default_action();
    confirm(&window);
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!(
        shows(&window, "Nettoyage terminé"),
        "never \"nothing was touched\""
    );
    assert!(shows(&window, "Espace libéré : Inconnu"), "what was freed");
    assert!(window.global::<ui::Cleaner>().get_freed_unknown());
    assert!(shows(
        &window,
        "Docker : sa réponse n'a pas dit ce qui est parti, la place libérée est inconnue. Le détail est dans le journal."
    ));
    assert_eq!(*ended.borrow(), [None]);
    assert_eq!(
        sandbox.history()[0]["operations"][0],
        serde_json::json!({
            "action": "docker-build-prune",
            "end": "unknown",
            "reason": "unanswered",
        })
    );
}

/// Cancelled while Docker works: the wait ends, what went is unknown.
#[test]
fn a_cleaning_cancelled_while_docker_prunes_ends_cancelled_and_unknown() {
    let sandbox = Sandbox::new();
    settle_files();
    let (window, _screen, ended, asked) = on_results_with_docker(
        sandbox_seams(&sandbox),
        okapi_tools::docker::Access::Allowed,
        |cancelled| {
            while !cancelled() {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(okapi_tools::docker::DockerError::Cancelled)
        },
    );
    found(&window, DOCKER).invoke_accessible_default_action();
    confirm(&window);
    watch_until(&window, |window| {
        window.global::<ui::Cleaner>().get_pruning()
    });
    assert!(shows(
        &window,
        "Docker élague son cache de construction ; ce qui part n'est connu qu'à la fin."
    ));
    assert_eq!(
        steps_shown(&window)[0],
        (ui::CleanStepKind::Docker, ui::RowState::Running)
    );
    let_the_screen_settle();
    button(&window, "Annuler le nettoyage").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert_eq!(asked.lock().unwrap().len(), 1);
    assert!(shows(&window, "Nettoyage annulé"));
    assert!(window.global::<ui::Cleaner>().get_freed_unknown());
    assert!(shows(
        &window,
        "Docker : élagage annulé en cours, ce qui est parti est inconnu."
    ));
    assert_eq!(*ended.borrow(), [None]);
    assert_eq!(
        sandbox.history()[0]["operations"][0],
        serde_json::json!({
            "action": "docker-build-prune",
            "end": "unknown",
            "reason": "cancelled",
        })
    );
}

/// Cancelled during the user's part: Docker is never asked.
#[test]
fn a_cleaning_cancelled_before_docker_never_asks_it() {
    let sandbox = Sandbox::new();
    settle_files();
    let seams = sandbox_seams(&sandbox);
    let real = Arc::clone(&seams.clean);
    let (reached_sender, reached) = std::sync::mpsc::channel::<()>();
    let (go, gone) = std::sync::mpsc::channel::<()>();
    let gone = std::sync::Mutex::new(gone);
    let clean: super::super::Clean = Arc::new(move |job, cancel, progress| {
        reached_sender.send(()).unwrap();
        gone.lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(30))
            .unwrap();
        real(job, cancel, progress)
    });
    let (window, _screen, ended, asked) = on_results_with_docker(
        Seams { clean, ..seams },
        okapi_tools::docker::Access::Allowed,
        |_| Ok(pruned(1, 1)),
    );
    found(&window, DOCKER).invoke_accessible_default_action();
    confirm(&window);
    reached.recv_timeout(Duration::from_secs(30)).unwrap();
    let_the_screen_settle();
    button(&window, "Annuler le nettoyage").invoke_accessible_default_action();
    go.send(()).unwrap();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!(asked.lock().unwrap().is_empty(), "never asked");
    assert!(shows(&window, "Nettoyage annulé"));
    assert!(shows(
        &window,
        "Docker : pas demandé, le nettoyage a été annulé avant."
    ));
    assert_eq!(*ended.borrow(), [Some(0)], "nothing went: known");
    assert_eq!(
        sandbox.history()[0]["operations"][0],
        serde_json::json!({
            "action": "docker-build-prune",
            "end": "notDone",
            "reason": "cancelled",
        })
    );
}

/// The browser's cache left out, Docker's prune is still what the
/// cleaning takes.
#[test]
fn ignoring_the_only_browser_still_prunes_docker() {
    let sandbox = Sandbox::new();
    let (chrome, _, _) = chrome_open(&sandbox, false);
    let (window, _screen, _, asked) = on_results_with_docker(
        sandbox_seams(&sandbox),
        okapi_tools::docker::Access::Allowed,
        |_| Ok(pruned(1, 1)),
    );
    found(&window, DOCKER).invoke_accessible_default_action();
    confirm_and_ask(&window);
    assert!(asking(&window));
    let_the_screen_settle();
    button(&window, "Ignorer Chrome").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!(chrome.exists(), "left out");
    assert_eq!(asked.lock().unwrap().len(), 1);
}

#[test]
fn docker_that_refuses_the_user_shows_its_line_that_cannot_be_checked() {
    let sandbox = Sandbox::new();
    settle_files();
    let (window, _screen, _, asked) = on_results_with_docker(
        sandbox_seams(&sandbox),
        okapi_tools::docker::Access::NotAllowed,
        |_| unreachable!("never asked"),
    );
    let line = found(&window, DOCKER);
    assert_eq!(line.accessible_checked(), Some(false));
    // Read by its box, its written note silent.
    let note =
        "Docker refuse votre compte : il faut être dans le groupe docker, puis rouvrir la session.";
    assert_eq!(line.accessible_description().as_deref(), Some(note));
    assert!(!shows(&window, note));
    line.invoke_accessible_default_action();
    assert_eq!(
        line.accessible_checked(),
        Some(false),
        "it cannot be checked"
    );
    found(&window, "Applications").invoke_accessible_default_action();
    found(&window, "Applications").invoke_accessible_default_action();
    assert_eq!(
        line.accessible_checked(),
        Some(false),
        "nor by its category's box"
    );
    assert_eq!(window.global::<ui::Cleaner>().get_selected_operations(), 0);
    assert!(asked.lock().unwrap().is_empty());
}

#[test]
fn without_a_socket_of_docker_there_is_no_line() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    settle_files();
    let (window, _screen) = on_results(sandbox_seams(&sandbox));
    assert!(
        ElementHandle::find_by_accessible_label(&window, DOCKER)
            .next()
            .is_none()
    );
}

/// Docker present but left unchecked (`access` whatever it is): the
/// cleaning never asks it (invariant 5).
fn docker_left_unchecked_is_never_asked(access: okapi_tools::docker::Access) {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    settle_files();
    let (window, _screen, _, asked) =
        on_results_with_docker(sandbox_seams(&sandbox), access, |_| {
            unreachable!("never asked")
        });
    confirm(&window);
    watch_until(&window, |window| step(window) == ui::CleanerStep::Receipt);
    assert!(asked.lock().unwrap().is_empty());
    assert!(
        steps_shown(&window)
            .iter()
            .all(|(kind, _)| *kind != ui::CleanStepKind::Docker)
    );
    assert!(sandbox.history()[0].get("operations").is_none());
}

#[test]
fn docker_accepting_the_user_but_left_unchecked_is_never_asked() {
    docker_left_unchecked_is_never_asked(okapi_tools::docker::Access::Allowed);
}

#[test]
fn docker_refusing_the_user_is_never_asked() {
    docker_left_unchecked_is_never_asked(okapi_tools::docker::Access::NotAllowed);
}

/// A cleaning whose thread died may have pruned once Docker was asked.
#[test]
fn a_cleaning_whose_thread_died_says_docker_may_have_pruned_once_asked() {
    assert_eq!(
        super::docker_shown(None, true).end,
        ui::OperationEnd::Unknown
    );
    assert_eq!(super::docker_shown(None, false).end, ui::OperationEnd::None);
}

/// uv's cache and pnpm's store found: a line each, its box disabled (the
/// rule that it is never checked is `results.rs`'s; here, nothing to
/// clean comes of it), its command shown exactly (no space nor line feed
/// after it, which would run it on a paste), its button pressed, nothing
/// run.
#[test]
fn uv_and_pnpm_show_the_command_the_user_runs_by_hand() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/uv/archive-v0/old");
    sandbox.file("home/.local/share/pnpm/store/v10/files/old");
    settle_files();
    let (window, _screen) = on_results(sandbox_seams(&sandbox));
    let of_line = |label: &str, role: &str| {
        ElementHandle::find_by_accessible_label(&window, role)
            .find(|element| {
                element
                    .accessible_description()
                    .is_some_and(|description| description == label)
            })
            .unwrap_or_else(|| panic!("no {role} for {label}"))
    };
    let note = "À faire vous-même : la commande ci-dessous, dans un terminal.";
    for (label, command) in [
        ("Paquets uv inutilisés", "uv cache prune"),
        ("Paquets pnpm inutilisés", "pnpm store prune"),
    ] {
        let line = found(&window, label);
        assert_eq!(line.accessible_checked(), Some(false), "{label}");
        assert_eq!(line.accessible_description().as_deref(), Some(note));
        line.invoke_accessible_default_action();
        assert_eq!(line.accessible_checked(), Some(false), "a disabled box");
        let field = of_line(label, "Commande à copier");
        assert_eq!(field.accessible_value().as_deref(), Some(command));
        assert_eq!(field.accessible_read_only(), Some(true), "{label}");
        of_line(label, "Copier").invoke_accessible_default_action();
    }
    // Read by each box, its written note silent.
    assert!(!shows(&window, note));
    let cleaner = window.global::<ui::Cleaner>();
    assert_eq!(cleaner.get_selected_operations(), 0);
    assert_eq!(cleaner.get_selected_entries(), 0);
    assert_eq!(
        button(&window, "Nettoyer").accessible_enabled(),
        Some(false),
        "nothing to clean"
    );
}

/// A paste refused in uv's field, then a sort that puts pnpm's line in
/// its place: each field shows its own line's command.
#[test]
fn a_command_follows_its_line_through_a_paste_and_a_sort() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/uv/archive-v0/old");
    sandbox.file("home/.local/share/pnpm/store/v10/files/old");
    settle_files();
    let (window, _screen) = on_results(sandbox_seams(&sandbox));
    let commands = || -> Vec<(String, String)> {
        ElementHandle::find_by_accessible_label(&window, "Commande à copier")
            .map(|field| {
                (
                    field.accessible_description().unwrap().to_string(),
                    field.accessible_value().unwrap().to_string(),
                )
            })
            .collect()
    };
    let uv = ElementHandle::find_by_accessible_label(&window, "Commande à copier")
        .find(|field| field.accessible_description().as_deref() == Some("Paquets uv inutilisés"))
        .unwrap();
    uv.set_accessible_value("rm -rf ~");
    let cleaner = window.global::<ui::Cleaner>();
    let before = commands();
    let_the_screen_settle();
    cleaner.invoke_sort_by(ui::ResultsSort::Name);
    cleaner.invoke_sort_by(ui::ResultsSort::Name);
    // `changed` handlers run on the next turn of the event loop.
    slint::platform::update_timers_and_animations();
    let after = commands();
    assert_ne!(before, after, "the two lines swapped");
    for shown in [before, after] {
        for (label, command) in shown {
            let expected = if label.contains("uv") {
                "uv cache prune"
            } else {
                "pnpm store prune"
            };
            assert_eq!(command, expected, "{label}");
        }
    }
}

/// No cache of uv, and a folder of pnpm without its versioned store: no
/// line of theirs.
#[test]
fn without_their_cache_uv_and_pnpm_have_no_line() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    sandbox.file("home/.local/share/pnpm/store/other/old");
    settle_files();
    let (window, _screen) = on_results(sandbox_seams(&sandbox));
    for label in ["Paquets uv inutilisés", "Paquets pnpm inutilisés"] {
        assert!(
            ElementHandle::find_by_accessible_label(&window, label)
                .next()
                .is_none(),
            "{label}"
        );
    }
}

/// pnpm alone, its store of pnpm 9 and before (`v3`): its line alone,
/// with its own command.
#[test]
fn pnpm_alone_shows_its_line_alone() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.local/share/pnpm/store/v3/files/old");
    settle_files();
    let (window, _screen) = on_results(sandbox_seams(&sandbox));
    assert_eq!(
        found(&window, "Paquets pnpm inutilisés").accessible_checked(),
        Some(false)
    );
    assert!(
        ElementHandle::find_by_accessible_label(&window, "Paquets uv inutilisés")
            .next()
            .is_none()
    );
    let commands: Vec<_> = ElementHandle::find_by_accessible_label(&window, "Commande à copier")
        .filter_map(|field| field.accessible_value())
        .collect();
    assert_eq!(commands, ["pnpm store prune"]);
}
