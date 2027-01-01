use std::cell::Cell;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use okapi_rules::Variable;

use super::*;
use crate::results::Preselection;

/// A group of the administrator's, locked, its rule preselected, which
/// the user's own scan counted.
fn locked() -> GroupFacts {
    GroupFacts {
        label: String::new(),
        label_alone: String::new(),
        description: String::new(),
        browser: None,
        categories: BTreeSet::new(),
        preselection: Preselection::Preselected,
        needs_admin: true,
        targets: Some(BTreeSet::from(["/var/crash".to_owned()])),
        admin: AdminState::Locked,
        checked_by_default: false,
        keys: BTreeSet::new(),
        seen: Seen::Counted {
            entries: 1,
            bytes: 1,
        },
        run_by: None,
    }
}

/// The journal's vacuum, locked.
fn journal() -> GroupFacts {
    GroupFacts {
        preselection: Preselection::ToChoose,
        targets: Some(BTreeSet::from(["/var/log/journal".to_owned()])),
        seen: Seen::Operation,
        ..locked()
    }
}

fn with(base: GroupFacts, change: fn(&mut GroupFacts)) -> GroupFacts {
    let mut group = base;
    change(&mut group);
    group
}

fn assert_notes(cases: Vec<(GroupFacts, ui::ResultBadge, ui::RowNote)>) {
    for (group, badge, note) in cases {
        assert_eq!(
            (badge_of(&group), note_of(&group)),
            (badge, note),
            "{group:?}"
        );
    }
}

/// What a group left to the user says, unlocked ones included: never
/// preselected (invariant 5); a cache reset or the trash is said at the
/// confirmation alone.
#[test]
fn the_arrows_skip_the_lines_folded_away_or_out_of_reach() {
    let line = |hidden, enabled| ui::ResultRow {
        hidden,
        enabled,
        ..Default::default()
    };
    let rows = VecModel::from(vec![
        line(false, true),
        line(true, true),
        line(false, false),
        line(false, true),
    ]);

    assert_eq!(row_beside(&rows, 0, 1), 3);
    assert_eq!(row_beside(&rows, 3, -1), 0);
    assert_eq!(row_beside(&rows, 3, 1), NO_ROW);
    assert_eq!(row_beside(&rows, 0, -1), NO_ROW);
}

#[test]
fn a_note_says_why_a_group_is_left_to_the_user() {
    let ordinary = GroupFacts {
        needs_admin: false,
        targets: None,
        checked_by_default: true,
        ..locked()
    };
    let unlocked = |group: &mut GroupFacts| {
        group.admin = AdminState::Unlocked {
            entries: 1,
            bytes: 1,
        };
    };
    assert_notes(vec![
        (
            ordinary.clone(),
            ui::ResultBadge::Preselected,
            ui::RowNote::None,
        ),
        (
            with(ordinary.clone(), |group| {
                group.preselection = Preselection::CacheReset;
                group.checked_by_default = false;
            }),
            ui::ResultBadge::ToChoose,
            ui::RowNote::None,
        ),
        (
            with(ordinary.clone(), |group| {
                group.preselection = Preselection::ToChoose;
                group.checked_by_default = false;
            }),
            ui::ResultBadge::ToChoose,
            ui::RowNote::None,
        ),
        // The trash: the confirmation, not the line, says it goes for good.
        (
            with(ordinary, |group| {
                group.checked_by_default = false;
                group.preselection = Preselection::GoneForGood;
            }),
            ui::ResultBadge::ToChoose,
            ui::RowNote::None,
        ),
        (
            with(locked(), unlocked),
            ui::ResultBadge::ToChoose,
            ui::RowNote::RightsObtained,
        ),
        (
            with(with(locked(), unlocked), |group| {
                group.preselection = Preselection::CacheReset;
            }),
            ui::ResultBadge::ToChoose,
            ui::RowNote::RightsObtained,
        ),
        // The journal's vacuum, as any group root's scan unlocked.
        (
            with(journal(), unlocked),
            ui::ResultBadge::ToChoose,
            ui::RowNote::RightsObtained,
        ),
    ]);
}

/// Where a group out of reach stands until root's scan.
#[test]
fn a_note_says_where_a_group_out_of_reach_stands() {
    assert_notes(vec![
        (locked(), ui::ResultBadge::Admin, ui::RowNote::Locked),
        (
            with(locked(), |group| group.seen = Seen::Unreadable),
            ui::ResultBadge::Admin,
            ui::RowNote::Unseen,
        ),
        (journal(), ui::ResultBadge::Admin, ui::RowNote::Unmeasured),
        (
            with(locked(), |group| group.targets = None),
            ui::ResultBadge::Admin,
            ui::RowNote::Unreachable,
        ),
        (
            with(journal(), |group| group.admin = AdminState::NothingToClean),
            ui::ResultBadge::Admin,
            ui::RowNote::Nothing,
        ),
    ]);
}

/// A maintenance Okapi does not run: never "Administrator", whether it
/// may be checked or not; its note says who runs it.
#[test]
fn a_note_says_who_runs_a_maintenance_okapi_does_not() {
    let not_okapis = |run_by| GroupFacts {
        needs_admin: false,
        targets: None,
        preselection: Preselection::ToChoose,
        seen: Seen::Operation,
        run_by: Some(run_by),
        ..locked()
    };
    let docker = |access| {
        not_okapis(RunBy::Docker(DaemonOperation {
            socket: PathBuf::from("/run/docker.sock"),
            access,
        }))
    };
    assert_notes(vec![
        (
            not_okapis(RunBy::User {
                command: "uv cache prune",
            }),
            ui::ResultBadge::ToChoose,
            ui::RowNote::ByHand,
        ),
        (
            docker(Access::Allowed),
            ui::ResultBadge::ToChoose,
            ui::RowNote::Daemon,
        ),
        (
            docker(Access::NotAllowed),
            ui::ResultBadge::ToChoose,
            ui::RowNote::DaemonRefused,
        ),
    ]);
}

pub fn defaults() -> Inputs {
    Inputs {
        variables: TemplateVariables::new(),
        min_age_minutes: None,
        exclusions: Vec::new(),
        custom_folders: Vec::new(),
        reference_folders: Vec::new(),
        deletion_log: false,
        admin_operations: true,
        state_directory: None,
    }
}

#[test]
fn each_list_of_the_settings_reaches_its_own_use() {
    let settings = Settings {
        exclusions: vec!["/excluded".to_owned()],
        custom_folders: vec!["/emptied".to_owned()],
        reference_folders: vec!["/kept".to_owned()],
        ..Settings::default()
    };
    let read = inputs(settings, TemplateVariables::new(), None);
    assert_eq!(read.exclusions, [PathBuf::from("/excluded")]);
    assert_eq!(read.custom_folders, [PathBuf::from("/emptied")]);
    assert_eq!(read.reference_folders, [PathBuf::from("/kept")]);
}

/// Seams reading the defaults, whose analysis, if asked for, stops
/// before reading (no variable): nothing of the machine is read.
pub fn seams_never_scanning() -> Seams {
    Seams {
        read: Rc::new(|| Ok(defaults())),
        // polkit is not asked.
        rights_refused: Arc::new(|| false),
        // No home folder to analyze, no file manager to open.
        disk: crate::disk_usage::DiskSeams {
            home: None,
            cache: None,
            mounts: Rc::new(|| None),
            open: Rc::new(|_, done| done(false)),
            files: std::sync::Arc::new(okapi_tools::disk_usage::UsageScan::files),
            now: jiff::Timestamp::now,
            threads: std::num::NonZeroUsize::MIN,
        },
        // No settings read nor written.
        settings: crate::settings::tests::nowhere(),
        // No folder read, no trash opened.
        duplicates: crate::duplicates::inert(),
        large_files: crate::large_files::inert(),
        downloads: crate::user_files::inert(),
        // No trash read.
        trash_bin: crate::trash_bin::inert(),
        // No disk asked of.
        disk_health: crate::disk_health::tests::none(),
        // No reading taken nor kept.
        storage_history: crate::storage_history::inert(),
        // No daemon asked: nothing on this system.
        updates: crate::updates::tests::nothing(),
        // Nothing read, nothing uninstalled.
        apps: crate::apps::tests::inert(),
        // No program of the session read nor turned.
        startup: crate::startup::tests::nowhere(),
        // Nothing asked of the kernel nor of systemd.
        protection: crate::protection::tests::nothing(),
        // No history read.
        history: crate::history::tests::nowhere(),
        // No Docker asked.
        docker: docker::tests::none(),
        ..Seams::system()
    }
}

/// Every variable set, to paths nobody reads: a scan cancelled
/// beforehand stops before any.
fn every_variable() -> TemplateVariables {
    let mut variables = TemplateVariables::new();
    for variable in Variable::ALL {
        variables
            .insert(variable, PathBuf::from("/okapi-test").join(variable.name()))
            .unwrap();
    }
    variables
}

fn embedded() -> RuleSet {
    RuleSet::embedded(Os::Linux).unwrap()
}

#[test]
fn choices_follow_the_rules_and_leave_resets_to_the_user() {
    let rules = embedded();
    let mut choices = Choices::of(Some(&rules));
    let all_but_gpu = BTreeSet::from([
        Category::System,
        Category::Browsers,
        Category::Apps,
        Category::Gaming,
    ]);
    assert_eq!(choices.chosen(), all_but_gpu, "never a reset (invariant 5)");
    choices.toggle(4);
    assert!(choices.chosen().contains(&Category::Gpu));
    choices.toggle(4);
    choices.toggle(Category::ALL.len());
    assert_eq!(choices.chosen(), all_but_gpu, "beyond the list: nothing");
    assert!(
        Choices::of(None).chosen().is_empty(),
        "no rules, nothing checked"
    );
}

#[test]
fn the_view_follows_the_roots_of_the_categories_chosen() {
    let mut view = ScanView::new(&BTreeSet::from([
        Category::Gaming,
        Category::System,
        Category::Apps,
    ]));
    assert_eq!(view.state(0), ui::RowState::Waiting, "nothing planned yet");
    assert!((view.progress() - 0.0).abs() < f32::EPSILON);
    view.apply(Progress::Planned {
        roots: BTreeMap::from([
            (Category::System, 2),
            (Category::Apps, 1),
            (Category::Gpu, 1),
        ]),
        total: 3,
    });
    let states = |view: &ScanView| (0..3).map(|index| view.state(index)).collect::<Vec<_>>();
    assert_eq!(
        states(&view),
        [
            ui::RowState::Running,
            ui::RowState::Waiting,
            ui::RowState::Done
        ],
        "in the order of the rules; a category without root is done at once"
    );
    view.apply(Progress::Walking {
        path: PathBuf::from("/data/x"),
        issues: 2,
    });
    assert_eq!(view.path.as_deref(), Some(std::path::Path::new("/data/x")));
    assert_eq!(view.issues, 2);
    let done = |categories: &[Category], entries, bytes| Progress::RootDone {
        categories: categories.iter().copied().collect(),
        entries,
        bytes,
        issues: 3,
    };
    view.apply(done(&[Category::System], 2, 10));
    assert_eq!(view.path, None, "reached in a root now done");
    assert_eq!(states(&view)[0], ui::RowState::Running, "one root of two");
    assert!(
        (view.progress() - 1.0 / 3.0).abs() < f32::EPSILON,
        "a third"
    );
    // A root shared with a category left out counts once in all.
    view.apply(done(&[Category::Apps, Category::Gpu], 1, 5));
    assert_eq!(
        states(&view),
        [
            ui::RowState::Running,
            ui::RowState::Done,
            ui::RowState::Done
        ]
    );
    assert_eq!(view.rows_done(), 2);
    view.apply(done(&[Category::System], 3, 7));
    assert_eq!(view.rows_done(), 3);
    assert!((view.progress() - 1.0).abs() < f32::EPSILON);
    assert_eq!(view.found_bytes, 22, "the sum over roots");
    assert_eq!((view.rows[0].entries, view.rows[0].bytes), (5, 17));
    assert_eq!((view.rows[1].entries, view.rows[1].bytes), (1, 5));
    assert_eq!(view.issues, 3);
}

#[test]
fn the_category_under_way_is_the_first_not_done() {
    let mut view = ScanView::new(&BTreeSet::from([
        Category::System,
        Category::Apps,
        Category::Gaming,
    ]));
    view.apply(Progress::Planned {
        roots: BTreeMap::from([
            (Category::System, 1),
            (Category::Apps, 3),
            (Category::Gaming, 1),
        ]),
        total: 5,
    });
    view.apply(Progress::RootDone {
        categories: BTreeSet::from([Category::System]),
        entries: 1,
        bytes: 1,
        issues: 0,
    });
    assert_eq!(
        (0..3).map(|index| view.state(index)).collect::<Vec<_>>(),
        [
            ui::RowState::Done,
            ui::RowState::Running,
            ui::RowState::Waiting
        ]
    );
    assert!((view.progress() - 0.2).abs() < f32::EPSILON);
}

#[test]
fn every_stop_is_said_with_its_variable() {
    let home = Variable::ALL[0];
    let other = Variable::ALL[1];
    let said = [
        Stop::UnsupportedSystem,
        Stop::MissingVariable { variable: home },
        Stop::UnreadableVariable {
            variable: other,
            path: PathBuf::from("/x"),
            error: std::io::ErrorKind::PermissionDenied,
        },
        Stop::MinAgeBeyondClock,
    ]
    .iter()
    .map(|stop| stop_shown(stop).map(|shown| (shown.reason, shown.variable.to_string())))
    .collect::<Vec<_>>();
    assert_eq!(
        said,
        [
            Some((ui::StopReason::UnsupportedSystem, String::new())),
            Some((ui::StopReason::MissingVariable, home.name().to_owned())),
            Some((ui::StopReason::UnreadableVariable, other.name().to_owned())),
            Some((ui::StopReason::MinAgeBeyondClock, String::new())),
        ]
    );
    assert_eq!(stop_shown(&Stop::Cancelled), None, "never an ending");
}

#[test]
fn the_options_take_the_settings_read() {
    let now = SystemTime::now();
    let exclusion = PathBuf::from("/okapi-test/keep");
    let inputs = Inputs {
        min_age_minutes: Some(7),
        exclusions: vec![exclusion.clone()],
        admin_operations: false,
        ..defaults()
    };
    let chosen = BTreeSet::from([Category::Gaming]);
    assert_eq!(
        options(&inputs, now, chosen.clone()),
        Ok(ScanOptions::new(
            now,
            Duration::from_mins(7),
            Exclusions::new([exclusion]).unwrap()
        )
        .with_categories(chosen.clone())
        .with_admin(false))
    );
    let refused = Inputs {
        exclusions: vec![PathBuf::from("relative")],
        ..defaults()
    };
    assert_eq!(options(&refused, now, chosen), Err(Problem::Exclusion));
}

#[test]
fn a_scan_that_looked_at_nothing_never_ends_as_nothing_to_clean() {
    let missing = Stop::MissingVariable {
        variable: Variable::ALL[0],
    };
    let excluded = |path: &str| ScanIssue::Excluded {
        origins: Vec::new(),
        path: PathBuf::from(path),
    };
    assert_eq!(
        ending(
            &[
                ScanIssue::Stopped(missing.clone()),
                ScanIssue::Stopped(Stop::Cancelled)
            ],
            0,
            0
        ),
        None,
        "cancelled: no ending"
    );
    assert_eq!(
        ending(
            &[
                ScanIssue::Stopped(Stop::Cancelled),
                ScanIssue::Stopped(missing.clone())
            ],
            0,
            0
        ),
        None,
        "cancelled, wherever it is said"
    );
    assert_eq!(
        ending(&[excluded("/a"), ScanIssue::Stopped(missing.clone())], 0, 0),
        Some(Outcome::NothingLooked(vec![missing]))
    );
    assert_eq!(
        ending(&[excluded("/a"), excluded("/b")], 0, 0),
        Some(Outcome::NothingToClean { issues: 2 }),
        "with what it could not look at"
    );
    assert_eq!(
        ending(&[excluded("/a")], 2, 7),
        Some(Outcome::Found {
            groups: 2,
            bytes: 7,
            issues: 1
        })
    );
}

pub fn checkbox(window: &ui::AppWindow, label: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(window, label)
        .find(|element| element.accessible_role() == Some(AccessibleRole::Checkbox))
        .unwrap_or_else(|| panic!("no checkbox {label}"))
}

pub fn button(window: &ui::AppWindow, label: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(window, label)
        .find(|element| element.accessible_role() == Some(AccessibleRole::Button))
        .unwrap_or_else(|| panic!("no button {label}"))
}

/// The buttons labelled `label` shown.
pub fn buttons(window: &ui::AppWindow, label: &str) -> usize {
    ElementHandle::find_by_accessible_label(window, label)
        .filter(|element| element.accessible_role() == Some(AccessibleRole::Button))
        .count()
}

/// Images a screen reader would read without a name.
pub fn unnamed_images(window: &ui::AppWindow) -> usize {
    ElementHandle::find_by_element_type_name(window, "Image")
        .filter(|image| {
            image.accessible_role() == Some(AccessibleRole::Image)
                && image
                    .accessible_label()
                    .is_none_or(|label| label.is_empty())
        })
        .count()
}

/// Where `text` starts: on a page, after the sidebar and the page's
/// margin.
pub fn start_of(window: &ui::AppWindow, text: &str) -> f32 {
    ElementHandle::find_by_accessible_label(window, text)
        .find(|element| element.accessible_role() == Some(AccessibleRole::Text))
        .unwrap_or_else(|| panic!("no text {text}"))
        .absolute_position()
        .x
}

/// Sets the window's width, its height kept, and lets its `changed`
/// handlers run.
pub fn resize(window: &ui::AppWindow, width: u32) {
    let height = window.window().size().height;
    window
        .window()
        .set_size(slint::PhysicalSize::new(width, height));
    slint::platform::update_timers_and_animations();
}

pub fn shows(window: &ui::AppWindow, text: &str) -> bool {
    ElementHandle::find_by_accessible_label(window, text)
        .next()
        .is_some()
}

/// Every label read in the window, whatever reads it.
pub fn labels_read(window: &ui::AppWindow) -> Vec<String> {
    use i_slint_backend_testing::ElementRoot as _;
    window
        .root_element()
        .query_descendants()
        .find_all()
        .into_iter()
        .filter_map(|element| element.accessible_label().map(String::from))
        .collect()
}

/// Whether a box in the window, whichever, is said enabled.
pub fn any_box_enabled(window: &ui::AppWindow) -> bool {
    use i_slint_backend_testing::ElementRoot as _;
    window
        .root_element()
        .query_descendants()
        .find_all()
        .into_iter()
        .filter(|element| element.accessible_role() == Some(AccessibleRole::Checkbox))
        .any(|element| element.accessible_enabled() == Some(true))
}

pub fn shows_a_text_starting(window: &ui::AppWindow, start: &str) -> bool {
    ElementHandle::find_by_element_type_name(window, "Text").any(|text| {
        text.accessible_label()
            .is_some_and(|label| label.starts_with(start))
    })
}

/// `seams`, the instant each analysis started from sent.
fn noting_starts(seams: Seams) -> (Seams, Receiver<SystemTime>) {
    let (start, starts) = mpsc::channel();
    let work = Arc::clone(&seams.work);
    let seams = Seams {
        work: Arc::new(move |job, cancel, progress| {
            start.send(job.options.now()).unwrap();
            work(job, cancel, progress)
        }),
        ..seams
    };
    (seams, starts)
}

/// A summary no analysis of a sandbox can make.
const EARLIER: LastAnalysis = LastAnalysis {
    time: 1,
    reclaimable_bytes: 2,
    entries: 3,
};

fn summary(sandbox: &Sandbox) -> Option<LastAnalysis> {
    LastAnalysis::load(&sandbox.root.join("state")).unwrap()
}

#[test]
fn an_analysis_of_the_default_categories_keeps_its_summary() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    sandbox.file("home/.cache/pip/older");
    settle_files();
    EARLIER.save(&sandbox.root.join("state")).unwrap();
    let (seams, starts) = noting_starts(sandbox.read(&sandbox.root.join("state")));
    let (window, _screen) = on_cleaner(seams);
    button(&window, "Analyser").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Results);
    let kept = summary(&sandbox).unwrap();
    assert_eq!(kept.time, okapi_store::seconds(starts.recv().unwrap()));
    assert_eq!(
        (kept.reclaimable_bytes, kept.entries),
        (14, 2),
        "two files of 7 bytes"
    );
}

#[test]
fn an_analysis_of_more_categories_than_the_default_ones_keeps_its_summary() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    settle_files();
    EARLIER.save(&sandbox.root.join("state")).unwrap();
    let (window, _screen) = on_cleaner(sandbox.read(&sandbox.root.join("state")));
    checkbox(&window, "Caches GPU").invoke_accessible_default_action();
    button(&window, "Analyser").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Results);
    assert_eq!(summary(&sandbox).map(|kept| kept.entries), Some(1));
}

#[test]
fn an_analysis_stopped_before_reading_keeps_the_summary_before() {
    let sandbox = Sandbox::new();
    EARLIER.save(&sandbox.root.join("state")).unwrap();
    let inputs = Inputs {
        variables: TemplateVariables::new(),
        ..sandbox.inputs(Some(&sandbox.root.join("state")))
    };
    let (window, _screen) = on_cleaner(Seams {
        read: Rc::new(move || Ok(inputs.clone())),
        ..seams_never_scanning()
    });
    button(&window, "Analyser").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Outcome);
    assert_eq!(
        window.global::<ui::Cleaner>().get_outcome(),
        ui::OutcomeKind::NothingLooked
    );
    assert_eq!(summary(&sandbox), Some(EARLIER));
}

#[test]
fn an_analysis_without_a_state_directory_shows_its_results() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    settle_files();
    let inputs = sandbox.inputs(None);
    let (window, _screen) = on_cleaner(Seams {
        read: Rc::new(move || Ok(inputs.clone())),
        ..seams_never_scanning()
    });
    button(&window, "Analyser").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Results);
}

/// The entries of the groups found something in, in their order.
fn entries_shown(window: &ui::AppWindow) -> Vec<i32> {
    window
        .global::<ui::Cleaner>()
        .get_results()
        .iter()
        .filter(|row| row.kind == ui::RowKind::Group && row.entries > 0)
        .map(|row| row.entries)
        .collect()
}

#[test]
fn a_header_sorts_the_groups_and_a_line_checks_the_group_it_shows() {
    // Yarn's two files, pip's one: « Cache de pip » before « Cache de
    // Yarn » by name, after it by entries and by size.
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/yarn/old");
    sandbox.file("home/.cache/yarn/older");
    sandbox.file("home/.cache/pip/old");
    settle_files();
    let inputs = sandbox.inputs(None);
    let (window, _screen) = on_cleaner(Seams {
        read: Rc::new(move || Ok(inputs.clone())),
        ..seams_never_scanning()
    });
    button(&window, "Analyser").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Results);
    let cleaner = window.global::<ui::Cleaner>();
    assert!(!cleaner.get_sorted(), "in the order of the rules");
    let_the_screen_settle();
    let sorted = |column| {
        cleaner.invoke_sort_by(column);
        (
            cleaner.get_sort(),
            cleaner.get_descending(),
            entries_shown(&window),
        )
    };
    assert_eq!(
        sorted(ui::ResultsSort::Name),
        (ui::ResultsSort::Name, false, vec![1, 2])
    );
    assert!(cleaner.get_sorted());
    assert_eq!(
        sorted(ui::ResultsSort::Name),
        (ui::ResultsSort::Name, true, vec![2, 1])
    );
    assert_eq!(
        sorted(ui::ResultsSort::Entries),
        (ui::ResultsSort::Entries, true, vec![2, 1])
    );
    assert_eq!(
        sorted(ui::ResultsSort::Size),
        (ui::ResultsSort::Size, true, vec![2, 1])
    );
    assert_eq!(
        sorted(ui::ResultsSort::Size),
        (ui::ResultsSort::Size, false, vec![1, 2])
    );
    // The line checked is the group it shows, sorted.
    let pip = cleaner
        .get_results()
        .iter()
        .position(|row| row.kind == ui::RowKind::Group && row.entries == 1)
        .unwrap();
    let before = cleaner.get_results().row_data(pip).unwrap().state;
    cleaner.invoke_toggle_result(i32::try_from(pip).unwrap());
    let after = cleaner.get_results().row_data(pip).unwrap();
    assert_eq!(after.entries, 1);
    assert_ne!(after.state, before);
    // A new analysis: in the order of the rules again.
    cleaner.invoke_analyze();
    watch_until(&window, |window| {
        step(window) == ui::CleanerStep::Results && !window.global::<ui::Cleaner>().get_sorted()
    });
}

#[test]
fn an_analysis_with_nothing_to_clean_keeps_a_summary_at_zero() {
    let sandbox = Sandbox::new();
    EARLIER.save(&sandbox.root.join("state")).unwrap();
    let (window, _screen) = on_cleaner(sandbox.read(&sandbox.root.join("state")));
    button(&window, "Analyser").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Outcome);
    assert_eq!(
        window.global::<ui::Cleaner>().get_outcome(),
        ui::OutcomeKind::NothingToClean
    );
    let kept = summary(&sandbox).unwrap();
    assert_eq!((kept.reclaimable_bytes, kept.entries), (0, 0));
}

#[test]
fn an_analysis_of_fewer_categories_than_the_default_ones_keeps_the_summary_before() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    settle_files();
    EARLIER.save(&sandbox.root.join("state")).unwrap();
    let (window, _screen) = on_cleaner(sandbox.read(&sandbox.root.join("state")));
    checkbox(&window, "Jeux").invoke_accessible_default_action();
    button(&window, "Analyser").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Results);
    assert_eq!(summary(&sandbox), Some(EARLIER));
}

#[test]
fn a_cancelled_analysis_keeps_the_summary_before() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    settle_files();
    EARLIER.save(&sandbox.root.join("state")).unwrap();
    let (seams, scan) = scripted(Vec::new());
    let (window, _screen) = on_cleaner(Seams {
        read: sandbox.read(&sandbox.root.join("state")).read,
        ..seams
    });
    button(&window, "Analyser").invoke_accessible_default_action();
    scan.started.recv().unwrap();
    let_the_screen_settle();
    button(&window, "Annuler l'analyse").invoke_accessible_default_action();
    assert_eq!(step(&window), ui::CleanerStep::Cancelling);
    scan.go.send(()).unwrap();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Idle);
    assert_eq!(summary(&sandbox), Some(EARLIER));
}

#[test]
fn a_summary_that_cannot_be_kept_leaves_the_results_shown() {
    let sandbox = Sandbox::new();
    sandbox.file("home/.cache/pip/old");
    let not_a_directory = sandbox.file("state-is-a-file");
    settle_files();
    let (window, _screen) = on_cleaner(sandbox.read(&not_a_directory));
    button(&window, "Analyser").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Results);
    assert_eq!(
        fs::read(&not_a_directory).unwrap(),
        b"content",
        "nothing written over it"
    );
}

/// A home, a temporary directory and a state directory below the build
/// directory, never below a target of the rules (`/tmp` is one), with
/// what [`Self::excluded`] names excluded: the analysis and the cleaning
/// reach nothing of the machine.
pub struct Sandbox {
    _directory: tempfile::TempDir,
    pub root: PathBuf,
}

impl Sandbox {
    pub fn new() -> Self {
        let directory = tempfile::TempDir::new_in(env!("OUT_DIR")).unwrap();
        let root = fs::canonicalize(directory.path()).unwrap();
        for target in Self::excluded() {
            assert!(
                !root.starts_with(&target),
                "the sandbox {} lies below {}",
                root.display(),
                target.display()
            );
        }
        for directory in [
            "home/.cache",
            "home/.config",
            "home/.local/share",
            "tmp",
            "state",
        ] {
            fs::create_dir_all(root.join(directory)).unwrap();
        }
        Self {
            _directory: directory,
            root,
        }
    }

    /// The absolute targets of the rules, and [`Self::volume_trashes`].
    pub fn excluded() -> Vec<PathBuf> {
        let mut excluded = RuleSet::embedded(Os::Linux)
            .unwrap()
            .absolute_targets(false);
        excluded.extend(Self::volume_trashes());
        excluded
    }

    /// The trashes of the volumes mounted on the machine, as patterns.
    pub fn volume_trashes() -> [PathBuf; 2] {
        let user = okapi_platform::effective_user().unwrap();
        okapi_platform::VolumeTrash::ALL.map(|trash| {
            let folder = trash.folders(user).swap_remove(0);
            PathBuf::from(format!("*{}", folder.display()))
        })
    }

    pub fn file(&self, relative: &str) -> PathBuf {
        let path = self.root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"content").unwrap();
        path
    }

    pub fn variables(&self) -> TemplateVariables {
        let mut variables = TemplateVariables::new();
        for (variable, relative) in [
            (Variable::Home, "home"),
            (Variable::TempDirectory, "tmp"),
            (Variable::Config, "home/.config"),
            (Variable::Cache, "home/.cache"),
            (Variable::LocalShare, "home/.local/share"),
        ] {
            variables
                .insert(variable, self.root.join(relative))
                .unwrap();
        }
        variables
    }

    /// The settings: no minimum age (the files are fresh), what
    /// [`Self::excluded`] names, a deletion log, and the history here.
    pub fn inputs(&self, state_directory: Option<&Path>) -> Inputs {
        Inputs {
            variables: self.variables(),
            min_age_minutes: Some(0),
            exclusions: Self::excluded(),
            custom_folders: Vec::new(),
            reference_folders: Vec::new(),
            deletion_log: true,
            admin_operations: true,
            state_directory: state_directory.map(Path::to_path_buf),
        }
    }

    pub fn read(&self, state_directory: &Path) -> Seams {
        let inputs = self.inputs(Some(state_directory));
        Seams {
            read: Rc::new(move || Ok(inputs.clone())),
            ..seams_never_scanning()
        }
    }

    /// The cleaning lines of the history (their deletion logs, on the
    /// lines before them, are [`Self::deletion_logs`]).
    pub fn history(&self) -> Vec<serde_json::Value> {
        self.history_lines()
            .into_iter()
            .filter(|line| line.get("kind").is_none())
            .collect()
    }

    /// The entries of the deletion log of each cleaning, in order.
    pub fn deletion_logs(&self) -> Vec<serde_json::Value> {
        let lines = self.history_lines();
        assert!(
            lines.last().is_none_or(|line| line["kind"] != "deletions"),
            "a deletion log without its cleaning line"
        );
        lines
            .iter()
            .zip(lines.iter().skip(1))
            .filter(|(line, _)| line["kind"] == "deletions")
            .map(|(log, cleaning)| {
                assert_eq!(log["time"], cleaning["time"], "its cleaning's, next");
                assert_eq!(cleaning.get("kind"), None);
                log["entries"].clone()
            })
            .collect()
    }

    fn history_lines(&self) -> Vec<serde_json::Value> {
        fs::read_to_string(self.root.join("state/history.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

/// File dates follow a coarse clock: a pause puts what was just written
/// before the analysis's own `now`.
pub fn settle_files() {
    std::thread::sleep(Duration::from_millis(50));
}

/// The window on the cleaner, in French, reading and scanning with
/// `seams`.
pub fn on_cleaner(seams: Seams) -> (ui::AppWindow, CleanerScreen) {
    on_cleaner_in(seams, Language::French)
}

/// The window on the cleaner, in `language`.
pub fn on_cleaner_in(seams: Seams, language: Language) -> (ui::AppWindow, CleanerScreen) {
    let crate::Screens {
        window,
        cleaner: screen,
        ..
    } = crate::wide_window(seams, crate::dashboard::tests::inert(), language);
    let cleaner = match language {
        Language::French => "Nettoyeur",
        Language::English => "Cleaner",
    };
    button(&window, cleaner).invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    (window, screen)
}

pub fn step(window: &ui::AppWindow) -> ui::CleanerStep {
    window.global::<ui::Cleaner>().get_step()
}

#[test]
fn the_categories_offered_leave_cache_resets_unchecked() {
    let (window, _screen) = on_cleaner(seams_never_scanning());
    for label in ["Système", "Navigateurs", "Applications", "Jeux"] {
        assert_eq!(
            checkbox(&window, label).accessible_checked(),
            Some(true),
            "{label}"
        );
    }
    let gpu = checkbox(&window, "Caches GPU");
    assert_eq!(gpu.accessible_checked(), Some(false), "invariant 5");
    // Its consequence is said with the results, never beside its box.
    assert_eq!(
        gpu.accessible_description().as_deref(),
        Some("Shaders Mesa et NVIDIA.")
    );
    // Said once, by its box: written below its name, silent.
    assert!(!shows(&window, "Shaders Mesa et NVIDIA."));
    assert!(shows(
        &window,
        "Toujours épargnés : fichiers modifiés depuis moins de 60 min."
    ));
    gpu.invoke_accessible_default_action();
    assert_eq!(gpu.accessible_checked(), Some(true), "the user's to check");
    gpu.invoke_accessible_default_action();

    for label in ["Système", "Navigateurs", "Applications", "Jeux"] {
        checkbox(&window, label).invoke_accessible_default_action();
    }
    assert!(shows(&window, "Aucune catégorie sélectionnée"));
    assert_eq!(
        button(&window, "Analyser").accessible_enabled(),
        Some(false)
    );
    // Rust refuses too: no analysis without a category.
    window.global::<ui::Cleaner>().invoke_analyze();
    assert_eq!(step(&window), ui::CleanerStep::Idle);

    assert_eq!(unnamed_images(&window), 0);
}

#[test]
fn unreadable_settings_keep_the_analysis_from_starting() {
    let (window, _screen) = on_cleaner(Seams {
        read: Rc::new(|| Err(Problem::Settings)),
        ..seams_never_scanning()
    });
    assert!(shows(
        &window,
        "Les réglages sont illisibles : rien ne peut démarrer. Le détail est dans le journal."
    ));
    assert_eq!(
        button(&window, "Analyser").accessible_enabled(),
        Some(false)
    );
    assert!(!shows_a_text_starting(&window, "Toujours épargnés"));
    window.global::<ui::Cleaner>().invoke_analyze();
    assert_eq!(step(&window), ui::CleanerStep::Idle);
}

#[test]
fn the_settings_are_read_again_on_coming_back() {
    let minutes = Rc::new(Cell::new(Some(5)));
    let read_minutes = Rc::clone(&minutes);
    let (window, _screen) = on_cleaner(Seams {
        read: Rc::new(move || {
            Ok(Inputs {
                min_age_minutes: read_minutes.get(),
                exclusions: vec![PathBuf::from("/okapi-test/a"), PathBuf::from("*.log")],
                ..defaults()
            })
        }),
        ..seams_never_scanning()
    });
    assert!(shows(
        &window,
        "Toujours épargnés : fichiers modifiés depuis moins de 5 min. Exclusions : 2."
    ));
    minutes.set(Some(u64::MAX));
    button(&window, "Accueil").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    button(&window, "Nettoyeur").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    assert_eq!(
        window.global::<ui::Cleaner>().get_problem(),
        ui::SetupProblem::MinAge,
        "an age beyond the clock is the settings' fault"
    );
    assert!(
        !shows_a_text_starting(&window, "Toujours épargnés"),
        "nothing said of settings that cannot be used"
    );
}

/// Lets the window look at the analysis, until `done` or a bound: the
/// thread sends its report when it likes.
pub fn watch_until(window: &ui::AppWindow, done: impl Fn(&ui::AppWindow) -> bool) {
    for _ in 0..200 {
        i_slint_backend_testing::mock_elapsed_time(WATCH_EVERY);
        slint::platform::update_timers_and_animations();
        if done(window) {
            return;
        }
        thread::sleep(STOP_POLL);
    }
    panic!("the window never got there: still at {:?}", step(window));
}

/// Lets the time of a double click pass after the screen changed.
pub fn let_the_screen_settle() {
    i_slint_backend_testing::mock_elapsed_time(SECOND_CLICK);
    slint::platform::update_timers_and_animations();
}

#[test]
fn a_double_click_never_crosses_a_change_of_screen() {
    let (seams, scan) = scripted(Vec::new());
    let (window, _screen) = on_cleaner(Seams {
        read: Rc::new(|| {
            Ok(Inputs {
                variables: every_variable(),
                exclusions: vec![PathBuf::from("/")],
                ..defaults()
            })
        }),
        ..seams
    });
    // On "Analyser": its second click lands on "Annuler l'analyse".
    button(&window, "Analyser").invoke_accessible_default_action();
    scan.started.recv().unwrap();
    button(&window, "Annuler l'analyse").invoke_accessible_default_action();
    assert_eq!(step(&window), ui::CleanerStep::Planning, "not cancelled");
    let_the_screen_settle();
    // On "Annuler l'analyse": its second click lands on "Analyser".
    button(&window, "Annuler l'analyse").invoke_accessible_default_action();
    scan.go.send(()).unwrap();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Idle);
    button(&window, "Analyser").invoke_accessible_default_action();
    assert_eq!(step(&window), ui::CleanerStep::Idle, "not started again");
    let_the_screen_settle();
    button(&window, "Analyser").invoke_accessible_default_action();
    assert_eq!(step(&window), ui::CleanerStep::Planning);
    scan.go.send(()).unwrap();
}

/// A scan run by the test: it says it started (with its options), then
/// waits for each go to send the next progress, and at the last one ends
/// as the real scan does with the variables read.
pub struct Scripted {
    pub go: Sender<()>,
    pub started: Receiver<ScanOptions>,
    sent: Receiver<()>,
}

pub fn scripted(script: Vec<Progress>) -> (Seams, Scripted) {
    let (go, gone) = mpsc::channel();
    let (start, started) = mpsc::channel();
    let (said, sent) = mpsc::channel();
    let shared = Mutex::new((gone, start, said));
    let work: Work = Arc::new(move |job, cancel, progress| {
        let channels = shared.lock().unwrap();
        let (gone, start, said) = &*channels;
        start.send(job.options.clone()).unwrap();
        for step in script.clone() {
            gone.recv().unwrap();
            progress.send(step).unwrap();
            said.send(()).unwrap();
        }
        gone.recv().unwrap();
        let report = scan_watched(
            &job.rules,
            &job.variables,
            &job.options,
            &Watch::new(cancel, None),
        );
        // Its report is next; a test that gave the scan up may be gone.
        if said.send(()).is_err() {
            tracing::debug!("scripted scan ended after its test");
        }
        report
    });
    (
        Seams {
            read: Rc::new(|| Ok(defaults())),
            work,
            ..seams_never_scanning()
        },
        Scripted { go, started, sent },
    )
}

/// `seams`, its reads of the settings counted.
fn counting_reads(seams: Seams) -> (Seams, Rc<Cell<usize>>) {
    let reads = Rc::new(Cell::new(0));
    let counted = Rc::clone(&reads);
    let read = Rc::clone(&seams.read);
    let seams = Seams {
        read: Rc::new(move || {
            counted.set(counted.get() + 1);
            read()
        }),
        ..seams
    };
    (seams, reads)
}

/// The entry each row shows as reached.
fn paths(window: &ui::AppWindow) -> Vec<String> {
    window
        .global::<ui::Cleaner>()
        .get_rows()
        .iter()
        .map(|row| row.path.to_string())
        .collect()
}

fn rows(window: &ui::AppWindow) -> Vec<(ui::CategoryKind, ui::RowState)> {
    window
        .global::<ui::Cleaner>()
        .get_rows()
        .iter()
        .map(|row| (row.kind, row.state))
        .collect()
}

#[test]
fn an_analysis_shows_its_categories_then_how_it_ended() {
    let (seams, scan) = scripted(vec![
        Progress::Planned {
            roots: BTreeMap::from([(Category::System, 1), (Category::Gpu, 1)]),
            total: 1,
        },
        Progress::Walking {
            path: PathBuf::from("/okapi-test/walked"),
            issues: 0,
        },
        Progress::RootDone {
            categories: BTreeSet::from([Category::System]),
            entries: 4,
            bytes: 1_500,
            issues: 1,
        },
    ]);
    let (seams, reads) = counting_reads(seams);
    let (window, _screen) = on_cleaner(seams);
    let before = reads.get();
    button(&window, "Analyser").invoke_accessible_default_action();
    let options = scan.started.recv().unwrap();
    assert_eq!(reads.get(), before + 1, "the settings read at the click");
    // Neither a reset nor the user's folders, none of which is named.
    let by_default = Category::ALL
        .into_iter()
        .filter(|category| ![Category::Gpu, Category::Custom].contains(category));
    assert_eq!(*options.categories(), by_default.collect());
    assert_eq!(step(&window), ui::CleanerStep::Planning);
    assert_eq!(
        rows(&window),
        [
            (ui::CategoryKind::System, ui::RowState::Waiting),
            (ui::CategoryKind::Browsers, ui::RowState::Waiting),
            (ui::CategoryKind::Apps, ui::RowState::Waiting),
            (ui::CategoryKind::Gaming, ui::RowState::Waiting),
        ]
    );

    scan.go.send(()).unwrap();
    scan.sent.recv().unwrap();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Scanning);
    assert_eq!(
        rows(&window),
        [
            (ui::CategoryKind::System, ui::RowState::Running),
            (ui::CategoryKind::Browsers, ui::RowState::Done),
            (ui::CategoryKind::Apps, ui::RowState::Done),
            (ui::CategoryKind::Gaming, ui::RowState::Done),
        ]
    );
    assert!(shows(&window, "Catégories terminées : 3 sur 4."));
    assert!(window.global::<ui::Cleaner>().get_progress().abs() < f32::EPSILON);

    scan.go.send(()).unwrap();
    scan.sent.recv().unwrap();
    watch_until(&window, |window| {
        !window
            .global::<ui::Cleaner>()
            .get_rows()
            .row_data(0)
            .unwrap()
            .path
            .is_empty()
    });
    assert_eq!(
        paths(&window),
        ["/okapi-test/walked", "", "", ""],
        "on the category under way only"
    );

    scan.go.send(()).unwrap();
    scan.sent.recv().unwrap();
    watch_until(&window, |window| {
        window.global::<ui::Cleaner>().get_rows_done() == 4
    });
    assert!(shows(&window, "Remarques de l'analyse : 1"));
    assert!(shows(&window, "1,5 ko"), "found so far");
    let system = ElementHandle::find_by_accessible_label(&window, "Système")
        .find(|element| element.accessible_role() == Some(AccessibleRole::ListItem))
        .unwrap();
    assert_eq!(
        system.accessible_description().as_deref(),
        Some("Terminé : éléments : 4, 1,5 ko")
    );
    // Said by its line, its written count silent.
    assert!(!shows(&window, "Éléments : 4"));

    // The variables read are empty: the real scan stops before reading.
    scan.go.send(()).unwrap();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Outcome);
    assert_eq!(
        window.global::<ui::Cleaner>().get_outcome(),
        ui::OutcomeKind::NothingLooked
    );
    assert!(shows(&window, "Rien n'a été regardé"));
    assert!(shows(
        &window,
        "La variable HOME n'est pas définie : ce qu'elle protège ne peut pas être garanti."
    ));
    button(&window, "Choisir d'autres catégories").invoke_accessible_default_action();
    assert_eq!(step(&window), ui::CleanerStep::Idle);
}

#[test]
fn a_cancelled_analysis_goes_back_to_choosing() {
    let (seams, scan) = scripted(Vec::new());
    let (window, _screen) = on_cleaner(Seams {
        read: Rc::new(|| {
            Ok(Inputs {
                variables: every_variable(),
                ..defaults()
            })
        }),
        ..seams
    });
    button(&window, "Analyser").invoke_accessible_default_action();
    scan.started.recv().unwrap();
    // The focus went to the cancel button: Enter cancels.
    let_the_screen_settle();
    press(&window, slint::platform::Key::Return);
    assert_eq!(step(&window), ui::CleanerStep::Cancelling);
    assert_eq!(
        button(&window, "Annuler l'analyse").accessible_enabled(),
        Some(false),
        "asked once"
    );
    assert!(shows(&window, "Annulation de l'analyse"));
    // The token reached the scan: cancelled before reading anything.
    scan.go.send(()).unwrap();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Idle);
    assert_eq!(
        checkbox(&window, "Système").accessible_checked(),
        Some(true)
    );
    // The focus is back on the first category.
    press(&window, slint::platform::Key::Space);
    assert_eq!(
        checkbox(&window, "Système").accessible_checked(),
        Some(false)
    );
    // A held key repeats: it toggles once.
    window
        .window()
        .dispatch_event(slint::platform::WindowEvent::KeyPressRepeated {
            text: slint::platform::Key::Space.into(),
        });
    assert_eq!(
        checkbox(&window, "Système").accessible_checked(),
        Some(false)
    );
    // Once only: coming back from the sidebar leaves the focus alone.
    button(&window, "Accueil").invoke_accessible_default_action();
    button(&window, "Nettoyeur").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    assert!(!window.global::<ui::Cleaner>().get_back_from_analysis());
}

#[test]
fn a_cancellation_after_the_scan_ended_shows_its_report() {
    // The variables read are empty: the scan stops before it could see
    // the token.
    let (seams, scan) = scripted(Vec::new());
    let (window, _screen) = on_cleaner(seams);
    button(&window, "Analyser").invoke_accessible_default_action();
    scan.started.recv().unwrap();
    let_the_screen_settle();
    button(&window, "Annuler l'analyse").invoke_accessible_default_action();
    scan.go.send(()).unwrap();
    scan.sent.recv().unwrap();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Outcome);
    assert!(shows(&window, "Rien n'a été regardé"));
}

#[test]
fn the_analysis_and_its_end_narrow_their_margins_in_a_narrow_window() {
    let (seams, scan) = scripted(Vec::new());
    let (window, _screen) = on_cleaner(seams);
    button(&window, "Analyser").invoke_accessible_default_action();
    scan.started.recv().unwrap();
    let_the_screen_settle();
    let wide = start_of(&window, "Analyse en cours");
    assert!((wide - (248.0 + 32.0)).abs() < 1.0, "{wide}");
    // Narrowed while it is shown: the sidebar folded, the narrow margin.
    resize(&window, 1000);
    let narrow = start_of(&window, "Analyse en cours");
    assert!((narrow - (64.0 + 24.0)).abs() < 1.0, "{narrow}");
    scan.go.send(()).unwrap();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Outcome);
    assert!((start_of(&window, "Nettoyeur") - (64.0 + 24.0)).abs() < 1.0);
}

#[test]
fn a_cancelled_analysis_that_never_stops_is_given_up() {
    let (seams, scan) = scripted(Vec::new());
    let (window, _screen) = on_cleaner(seams);
    button(&window, "Analyser").invoke_accessible_default_action();
    scan.started.recv().unwrap();
    let_the_screen_settle();
    button(&window, "Annuler l'analyse").invoke_accessible_default_action();
    // The scan waits for a go that only comes after.
    let looks = usize::try_from(CANCEL_WAIT.as_millis() / WATCH_EVERY.as_millis()).unwrap();
    for _ in 1..looks {
        i_slint_backend_testing::mock_elapsed_time(WATCH_EVERY);
        slint::platform::update_timers_and_animations();
    }
    assert_eq!(step(&window), ui::CleanerStep::Cancelling, "not before");
    watch_until(&window, |window| step(window) == ui::CleanerStep::Idle);
    scan.go.send(()).unwrap();
}

#[test]
fn the_endings_say_what_was_noted() {
    let (window, screen) = on_cleaner(seams_never_scanning());
    screen.end(Some(Outcome::NothingToClean { issues: 2 }));
    assert_eq!(step(&window), ui::CleanerStep::Outcome);
    assert!(shows(&window, "Rien à nettoyer"));
    assert!(shows(
        &window,
        "Remarques de l'analyse : 2. Le détail est dans le journal."
    ));
    screen.end(Some(Outcome::NothingToClean { issues: 0 }));
    assert!(!shows_a_text_starting(&window, "Remarques de l'analyse"));
}

pub const EXCLUSION_REFUSED: &str =
    "Une exclusion des réglages est refusée : rien n'a démarré. Le détail est dans le journal.";

/// The settings `inputs`, an exclusion the engine refuses added while
/// `refused` says so.
pub fn refused_when(inputs: Inputs, refused: &Rc<Cell<bool>>) -> Read {
    let refused = Rc::clone(refused);
    Rc::new(move || {
        let mut read = inputs.clone();
        if refused.get() {
            read.exclusions.push(PathBuf::from("relative"));
        }
        Ok(read)
    })
}

/// A scan that only counts how often it is run.
fn counted_work(runs: &Arc<AtomicUsize>) -> Work {
    let runs = Arc::clone(runs);
    Arc::new(move |job, cancel, progress| {
        runs.fetch_add(1, Ordering::SeqCst);
        scan_watched(
            &job.rules,
            &job.variables,
            &job.options,
            &Watch::new(cancel, Some(progress)),
        )
    })
}

#[test]
fn a_new_analysis_refused_says_why_on_the_ending() {
    let refused = Rc::new(Cell::new(false));
    let minutes = Rc::new(Cell::new(None));
    let read_minutes = Rc::clone(&minutes);
    let read_refused = refused_when(defaults(), &refused);
    let (window, screen) = on_cleaner(Seams {
        read: Rc::new(move || {
            read_refused().map(|inputs| Inputs {
                min_age_minutes: read_minutes.get(),
                ..inputs
            })
        }),
        ..seams_never_scanning()
    });
    screen.end(Some(Outcome::NothingToClean { issues: 0 }));
    minutes.set(Some(u64::MAX));
    screen.refresh();
    show_page(&window, "Accueil");
    show_page(&window, "Nettoyeur");
    assert_eq!(step(&window), ui::CleanerStep::Outcome);
    // "Nouvelle analyse" greyed (a minimum age beyond the clock), the
    // focus goes to the button that still works.
    press(&window, slint::platform::Key::Return);
    assert_eq!(step(&window), ui::CleanerStep::Idle);
    assert!(shows(
        &window,
        "L'âge minimal des réglages remonte avant l'horloge : rien ne serait assez ancien."
    ));
    // An exclusion refused is only met on the analysis's thread, which
    // goes back to choosing to say it.
    minutes.set(None);
    refused.set(true);
    show_page(&window, "Accueil");
    show_page(&window, "Nettoyeur");
    screen.end(Some(Outcome::NothingToClean { issues: 0 }));
    let_the_screen_settle();
    button(&window, "Nouvelle analyse").invoke_accessible_default_action();
    assert_eq!(step(&window), ui::CleanerStep::Planning);
    watch_until(&window, refused_for_an_exclusion);
    assert_eq!(step(&window), ui::CleanerStep::Idle);
    assert!(shows(&window, EXCLUSION_REFUSED));
}

/// Shows the page of the sidebar's entry `label`, and lets the window
/// hear it (a change of page is told on the next turn).
pub fn show_page(window: &ui::AppWindow, label: &str) {
    button(window, label).invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
}

/// Whether the window says an exclusion was refused.
pub fn refused_for_an_exclusion(window: &ui::AppWindow) -> bool {
    window.global::<ui::Cleaner>().get_problem() == ui::SetupProblem::Exclusion
}

#[test]
fn a_refusal_met_on_a_thread_stays_said_while_the_exclusions_are_the_same() {
    let refused = Rc::new(Cell::new(true));
    let (window, screen) = on_cleaner(Seams {
        read: refused_when(defaults(), &refused),
        ..seams_never_scanning()
    });
    button(&window, "Analyser").invoke_accessible_default_action();
    show_page(&window, "Accueil");
    watch_until(&window, refused_for_an_exclusion);
    // Each reading of the settings (the page shown, a setting written)
    // says it again while they hold the same exclusions, whatever page
    // was shown when it came.
    for _ in 0..2 {
        show_page(&window, "Nettoyeur");
        assert!(shows(&window, EXCLUSION_REFUSED));
        show_page(&window, "Accueil");
    }
    screen.refresh();
    assert!(refused_for_an_exclusion(&window));
    // Other exclusions read: it is no more said.
    refused.set(false);
    screen.refresh();
    assert_eq!(
        window.global::<ui::Cleaner>().get_problem(),
        ui::SetupProblem::None
    );
}

#[test]
fn a_refusal_met_on_a_thread_outlives_a_reading_that_fails() {
    let refused = Rc::new(Cell::new(true));
    let saving = Rc::new(Cell::new(false));
    let read_saving = Rc::clone(&saving);
    let read_refused = refused_when(defaults(), &refused);
    let (window, screen) = on_cleaner(Seams {
        read: Rc::new(move || {
            if read_saving.get() {
                Err(Problem::SettingsSaving)
            } else {
                read_refused()
            }
        }),
        ..seams_never_scanning()
    });
    button(&window, "Analyser").invoke_accessible_default_action();
    watch_until(&window, refused_for_an_exclusion);
    // Unread, the exclusions may be the same: the refusal waits.
    saving.set(true);
    screen.refresh();
    assert_eq!(
        window.global::<ui::Cleaner>().get_problem(),
        ui::SetupProblem::SettingsSaving
    );
    saving.set(false);
    screen.refresh();
    assert!(refused_for_an_exclusion(&window));
}

#[test]
fn a_problem_of_the_settings_comes_before_a_refusal_met_on_a_thread() {
    let refused = Rc::new(Cell::new(true));
    let minutes = Rc::new(Cell::new(None));
    let read_minutes = Rc::clone(&minutes);
    let read_refused = refused_when(defaults(), &refused);
    let (window, screen) = on_cleaner(Seams {
        read: Rc::new(move || {
            read_refused().map(|inputs| Inputs {
                min_age_minutes: read_minutes.get(),
                ..inputs
            })
        }),
        ..seams_never_scanning()
    });
    button(&window, "Analyser").invoke_accessible_default_action();
    // The settings read again while the thread resolves: their own
    // problem is said, and the refusal does not cover it.
    minutes.set(Some(u64::MAX));
    screen.refresh();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Idle);
    assert_eq!(
        window.global::<ui::Cleaner>().get_problem(),
        ui::SetupProblem::MinAge
    );
    // Read again with both standing: the settings' own problem first.
    screen.refresh();
    assert_eq!(
        window.global::<ui::Cleaner>().get_problem(),
        ui::SetupProblem::MinAge
    );
    // Kept, the refusal is said once the settings' own problem is over.
    minutes.set(None);
    screen.refresh();
    assert!(refused_for_an_exclusion(&window));
}

#[test]
#[cfg(unix)]
fn an_exclusion_that_resolves_again_is_no_more_said_once_an_analysis_starts() {
    use std::os::unix::fs::PermissionsExt as _;
    let folder = tempfile::tempdir().unwrap();
    let locked = folder.path().join("locked");
    fs::create_dir(&locked).unwrap();
    // Unresolvable, as a mount that stopped answering would leave it.
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let exclusion = locked.join("keep");
    let (window, _screen) = on_cleaner(Seams {
        read: Rc::new(move || {
            Ok(Inputs {
                exclusions: vec![exclusion.clone()],
                ..defaults()
            })
        }),
        ..seams_never_scanning()
    });
    button(&window, "Analyser").invoke_accessible_default_action();
    watch_until(&window, refused_for_an_exclusion);
    // Readable again with the same settings: the analysis started leaves
    // the refusal behind.
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    let_the_screen_settle();
    button(&window, "Analyser").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Outcome);
    show_page(&window, "Accueil");
    show_page(&window, "Nettoyeur");
    assert_eq!(
        window.global::<ui::Cleaner>().get_problem(),
        ui::SetupProblem::None
    );
}

#[test]
fn an_exclusion_refused_starts_no_analysis() {
    let refused = Rc::new(Cell::new(true));
    let runs = Arc::new(AtomicUsize::new(0));
    let (window, _screen) = on_cleaner(Seams {
        read: refused_when(defaults(), &refused),
        work: counted_work(&runs),
        ..seams_never_scanning()
    });
    let cleaner = window.global::<ui::Cleaner>();
    // Nothing resolved on the window's thread: the analysis starts, and
    // its own thread meets the refusal.
    assert_eq!(cleaner.get_problem(), ui::SetupProblem::None);
    button(&window, "Analyser").invoke_accessible_default_action();
    assert_eq!(step(&window), ui::CleanerStep::Planning);
    assert_eq!(cleaner.get_problem(), ui::SetupProblem::None);
    watch_until(&window, refused_for_an_exclusion);
    assert_eq!(step(&window), ui::CleanerStep::Idle);
    assert!(shows(&window, EXCLUSION_REFUSED));
    assert_eq!(runs.load(Ordering::SeqCst), 0, "nothing scanned");
    // A mount may answer again: the analysis may be asked for at once.
    refused.set(false);
    let_the_screen_settle();
    button(&window, "Analyser").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Outcome);
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    // Started, the analysis left the refusal behind.
    show_page(&window, "Accueil");
    show_page(&window, "Nettoyeur");
    assert_eq!(cleaner.get_problem(), ui::SetupProblem::None);
}

#[test]
fn an_exclusion_refused_after_cancelling_is_said_back_at_choosing() {
    let refused = Rc::new(Cell::new(true));
    let (window, screen) = on_cleaner(Seams {
        read: refused_when(defaults(), &refused),
        ..seams_never_scanning()
    });
    button(&window, "Analyser").invoke_accessible_default_action();
    // Cancelled before its thread is looked at: the double click guard
    // lifted by hand, as no time may pass.
    screen.0.borrow().settling.stop();
    screen.cancel();
    assert_eq!(step(&window), ui::CleanerStep::Cancelling);
    watch_until(&window, refused_for_an_exclusion);
    assert_eq!(step(&window), ui::CleanerStep::Idle);
}

#[test]
fn a_minimum_age_beyond_the_clock_is_refused_at_the_click() {
    let minutes = Rc::new(Cell::new(None));
    let read_minutes = Rc::clone(&minutes);
    let runs = Arc::new(AtomicUsize::new(0));
    let (window, _screen) = on_cleaner(Seams {
        read: Rc::new(move || {
            Ok(Inputs {
                min_age_minutes: read_minutes.get(),
                ..defaults()
            })
        }),
        work: counted_work(&runs),
        ..seams_never_scanning()
    });
    // Changed since the page was shown: said at the click, nothing run.
    minutes.set(Some(u64::MAX));
    button(&window, "Analyser").invoke_accessible_default_action();
    assert_eq!(step(&window), ui::CleanerStep::Idle);
    assert_eq!(
        window.global::<ui::Cleaner>().get_problem(),
        ui::SetupProblem::MinAge
    );
    assert_eq!(runs.load(Ordering::SeqCst), 0);
}

#[test]
fn an_analysis_whose_thread_dies_says_it_failed() {
    let (window, _screen) = on_cleaner(Seams {
        work: Arc::new(|_, _, _| panic!("the analysis thread dies, as a test asks")),
        ..seams_never_scanning()
    });
    button(&window, "Analyser").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Outcome);
    assert_eq!(
        window.global::<ui::Cleaner>().get_outcome(),
        ui::OutcomeKind::Failed
    );
    assert!(shows(&window, "L'analyse a échoué"));
    // The focus went to a new analysis: Enter starts one.
    let_the_screen_settle();
    press(&window, slint::platform::Key::Return);
    assert_eq!(step(&window), ui::CleanerStep::Planning);
    watch_until(&window, |window| step(window) == ui::CleanerStep::Outcome);
}

#[test]
fn closing_during_an_analysis_cancels_it() {
    let (saw, seen) = mpsc::channel();
    let saw = Mutex::new(saw);
    let (window, screen) = on_cleaner(Seams {
        work: Arc::new(move |job, cancel, _| {
            let started = Instant::now();
            while !cancel.is_cancelled() && started.elapsed() < STOP_WAIT * 5 {
                thread::sleep(STOP_POLL);
            }
            saw.lock().unwrap().send(cancel.is_cancelled()).unwrap();
            scan_watched(
                &job.rules,
                &job.variables,
                &job.options,
                &Watch::new(cancel, None),
            )
        }),
        ..seams_never_scanning()
    });
    button(&window, "Analyser").invoke_accessible_default_action();
    screen.shut_down();
    assert_eq!(seen.try_recv(), Ok(true), "cancelled, and waited for");
}

#[test]
fn closing_waits_a_bounded_time_for_an_analysis_that_never_stops() {
    let (seams, scan) = scripted(Vec::new());
    let (window, screen) = on_cleaner(seams);
    button(&window, "Analyser").invoke_accessible_default_action();
    scan.started.recv().unwrap();
    let started = Instant::now();
    screen.shut_down();
    assert!(started.elapsed() < STOP_WAIT * 3, "{:?}", started.elapsed());
    scan.go.send(()).unwrap();
}

/// The screens the unfolded sidebar leads to, each a stop of Tab.
pub const SIDEBAR_ENTRIES: usize = 17;
/// The groups' titles of the unfolded sidebar, each a stop of Tab.
pub const SIDEBAR_GROUPS: usize = okapi_store::SidebarGroup::ALL.len();
/// The stops of Tab in the sidebar of a wide window, every group open:
/// its fold button, then its entries and its groups' titles.
pub const SIDEBAR_STOPS: usize = 1 + SIDEBAR_ENTRIES + SIDEBAR_GROUPS;

pub fn press(window: &ui::AppWindow, key: slint::platform::Key) {
    let text = slint::SharedString::from(key);
    window
        .window()
        .dispatch_event(slint::platform::WindowEvent::KeyPressed { text: text.clone() });
    window
        .window()
        .dispatch_event(slint::platform::WindowEvent::KeyReleased { text });
}

#[test]
fn the_categories_are_chosen_with_the_keyboard() {
    use slint::platform::Key;

    let (window, _screen) = on_cleaner(seams_never_scanning());
    // The sidebar, then the first category.
    for _ in 0..=SIDEBAR_STOPS {
        press(&window, Key::Tab);
    }
    press(&window, Key::Space);
    assert_eq!(
        checkbox(&window, "Système").accessible_checked(),
        Some(false)
    );
    press(&window, Key::Return);
    assert_eq!(
        checkbox(&window, "Système").accessible_checked(),
        Some(false),
        "a checkbox takes Space only"
    );
    press(&window, Key::Space);
    assert_eq!(
        checkbox(&window, "Système").accessible_checked(),
        Some(true)
    );
}

#[test]
fn the_keyboard_reaches_analyser_and_a_held_enter_never_cancels() {
    use slint::platform::Key;

    let (seams, scan) = scripted(Vec::new());
    let (window, _screen) = on_cleaner(seams);
    // The sidebar, then a stop per category (five) and "Analyser".
    for _ in 0..SIDEBAR_STOPS + 6 {
        press(&window, Key::Tab);
    }
    press(&window, Key::Return);
    assert_eq!(step(&window), ui::CleanerStep::Planning);
    let_the_screen_settle();
    // Enter held: its repeats reach the cancel button, now focused.
    window
        .window()
        .dispatch_event(slint::platform::WindowEvent::KeyPressRepeated {
            text: Key::Return.into(),
        });
    assert_eq!(step(&window), ui::CleanerStep::Planning, "not cancelled");
    scan.go.send(()).unwrap();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Outcome);
}

#[test]
fn the_progress_is_a_named_live_region() {
    let (seams, scan) = scripted(Vec::new());
    let (window, _screen) = on_cleaner(seams);
    button(&window, "Analyser").invoke_accessible_default_action();
    scan.started.recv().unwrap();
    let bar = ElementHandle::find_by_accessible_label(&window, "Progression de l'analyse")
        .next()
        .unwrap();
    assert_eq!(
        bar.accessible_role(),
        Some(AccessibleRole::ProgressIndicator)
    );
    let live = ElementHandle::find_by_element_type_name(&window, "Text").any(|text| {
        text.accessible_live_region()
            .is_some_and(|liveness| liveness != i_slint_backend_testing::AccessibleLiveness::Off)
            && text
                .accessible_label()
                .is_some_and(|label| label.starts_with("Catégories terminées"))
    });
    assert!(live, "the categories done are said as they change");
    scan.go.send(()).unwrap();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Outcome);
}

#[test]
fn the_user_s_folders_are_offered_unchecked_only_when_the_settings_name_some() {
    let rules = embedded();
    let mut choices = Choices::of(Some(&rules));
    let by_default = choices.chosen();
    assert_eq!(choices.0.len(), Category::ALL.len() - 1, "none named");
    choices.offer_custom_folders(true);
    choices.offer_custom_folders(true);
    assert_eq!(choices.0.len(), Category::ALL.len(), "offered once");
    assert_eq!(choices.chosen(), by_default, "never chosen beforehand");
    choices.toggle(Category::ALL.len() - 1);
    assert!(choices.chosen().contains(&Category::Custom));
    choices.offer_custom_folders(false);
    assert_eq!(choices.chosen(), by_default, "withdrawn, not chosen");
}

#[test]
fn a_folder_to_clean_not_written_absolute_stops_everything() {
    let inputs = |folders: &[&str]| Inputs {
        custom_folders: folders.iter().map(PathBuf::from).collect(),
        ..defaults()
    };
    let now = SystemTime::now();
    assert_eq!(settings_problem(&inputs(&["/data/build"]), now), None);
    for written in ["relatif", "/data/../etc", ""] {
        let refused = inputs(&["/data/build", written]);
        assert_eq!(
            settings_problem(&refused, now),
            Some(Problem::CustomFolder),
            "{written}"
        );
        assert_eq!(
            options(&refused, now, BTreeSet::new()),
            Err(Problem::CustomFolder)
        );
    }
    let (window, screen) = on_cleaner(Seams {
        read: Rc::new(move || Ok(inputs(&["relatif"]))),
        ..seams_never_scanning()
    });
    screen.refresh();
    let cleaner = window.global::<ui::Cleaner>();
    assert_eq!(cleaner.get_problem(), ui::SetupProblem::CustomFolder);
    assert!(!cleaner.get_analysis_allowed());
    assert_eq!(
        cleaner.get_choices().row_count(),
        Category::ALL.len(),
        "its card offered, to be seen with the problem"
    );
}

#[test]
fn a_folder_to_clean_shows_by_its_path_unchecked_and_outside_the_estimate() {
    let sandbox = Sandbox::new();
    sandbox.file("work/build/old.o");
    let build = sandbox.root.join("work/build");
    settle_files();
    let inputs = Inputs {
        custom_folders: vec![build],
        ..sandbox.inputs(Some(&sandbox.root.join("state")))
    };
    let never = seams_never_scanning();
    let (window, screen) = on_cleaner(Seams {
        read: Rc::new(move || Ok(inputs.clone())),
        // `~` is the folder above it.
        disk: crate::disk_usage::DiskSeams {
            home: Some(sandbox.root.join("work")),
            ..never.disk.clone()
        },
        ..never
    });
    screen.refresh();
    let cleaner = window.global::<ui::Cleaner>();
    let custom = Category::ALL.len() - 1;
    assert_eq!(
        cleaner
            .get_choices()
            .row_data(custom)
            .map(|choice| choice.kind),
        Some(ui::CategoryKind::Custom)
    );
    cleaner.invoke_toggle(i32::try_from(custom).unwrap());
    button(&window, "Analyser").invoke_accessible_default_action();
    watch_until(&window, |window| step(window) == ui::CleanerStep::Results);
    let row = cleaner
        .get_results()
        .iter()
        .find(|row| row.kind == ui::RowKind::Group && row.category == ui::CategoryKind::Custom)
        .expect("the folder's group");
    assert_eq!(row.label, "~/build", "its path, never translated");
    assert_eq!(row.badge, ui::ResultBadge::ToChoose);
    assert_eq!(row.note, ui::RowNote::None, "nothing said under its line");
    assert_eq!(
        row.state,
        ui::CheckState::Unchecked,
        "nothing checked beforehand"
    );
    assert!(row.enabled, "the user's to check");
    // No estimate kept from an analysis of them.
    assert_eq!(summary(&sandbox), None);
}
