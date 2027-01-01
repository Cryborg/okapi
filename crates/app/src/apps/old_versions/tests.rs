//! The tab of old versions in a window: the search is the library's own on
//! snapd's list given by hand (its report cannot be built elsewhere), the
//! removal a fake that tells what the test says.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

use okapi_rules::Language;
use okapi_store::HistoryUnavailable;
use okapi_tools::apps::debs::removal::DebService;
use okapi_tools::apps::debs::{DebUnread, Debs};
use okapi_tools::apps::kernels::OldKernel;
use okapi_tools::apps::leftovers::InstalledPlaces;
use okapi_tools::apps::old_versions::find;
use okapi_tools::dpkg::Activity;
use okapi_tools::dpkg::database::{DebId, Status};
use okapi_tools::packages::packagekit::{Package, PackageKitError, Removed};
use okapi_tools::packages::snapd::SnapdError;
use serde_json::Value;
use slint::Model as _;

use super::*;
use crate::apps::leftovers::LeftoverSeams;
use crate::apps::leftovers::tests::{gated, one_leftover};
use crate::apps::{AppsSeams, READ_EVERY};
use crate::cleaner::tests::{
    button, checkbox, press, seams_never_scanning, shows, shows_a_text_starting,
};

mod debs;

const WAIT: Duration = Duration::from_secs(20);

/// Neither dpkg nor PackageKit.
struct NoDebs;

impl DebService for NoDebs {
    fn activity(&self) -> std::io::Result<Activity> {
        Ok(Activity::Idle)
    }

    fn read(&self) -> Result<Debs, DebUnread> {
        Err(DebUnread::Absent)
    }

    fn resolve(&self, _: &[&str]) -> Result<Vec<Package>, PackageKitError> {
        Err(PackageKitError::Absent)
    }

    fn simulate(&self, _: &[String]) -> Result<Vec<Package>, PackageKitError> {
        Err(PackageKitError::Absent)
    }

    fn remove(&self, _: &[String], _: &Status, _: &dyn Fn(bool)) -> Removed {
        Removed {
            taken: Vec::new(),
            ended: Err(PackageKitError::Absent),
        }
    }
}

/// No snapd, no flatpak, no dpkg: nothing found.
pub(crate) fn inert() -> OldVersionSeams {
    OldVersionSeams {
        find: Arc::new(|stop| {
            find(
                Err(SnapdError::Absent {
                    socket: PathBuf::from("/run/snapd.socket"),
                    source: std::io::ErrorKind::NotFound.into(),
                }),
                InstalledPlaces::new(PathBuf::from("/nonexistent"), Vec::new(), None),
                Path::new("/nonexistent"),
                &NoDebs,
                stop,
            )
        }),
        retire: Arc::new(|_, _, _| false),
        debs: Arc::new(NoDebs),
    }
}

/// snapd listing two old revisions of Android Studio, and one of core22.
fn listed() -> Value {
    let revision = |name: &str, number: &str, kind: &str, status: &str| {
        serde_json::json!({
            "name": name, "revision": number, "version": format!("v{number}"),
            "type": kind, "status": status, "installed-size": 4096,
        })
    };
    Value::from(vec![
        revision("android-studio", "248", "app", "installed"),
        revision("android-studio", "249", "app", "installed"),
        revision("android-studio", "250", "app", "active"),
        revision("core22", "2987", "base", "installed"),
        revision("core22", "3129", "base", "active"),
    ])
}

/// A search over [`listed`] and a removal that tells each asked as
/// `answer` says, all they were asked counted.
#[derive(Clone)]
struct Fake {
    files: PathBuf,
    answer: Retired,
    /// Each asked, by its rank in the removal, told this instead when set.
    by_rank: Vec<Retired>,
    /// What the removal returns: runtimes' room withheld.
    withheld: bool,
    /// Each removal asked, by its identifiers.
    asked: Arc<Mutex<Vec<Vec<OldVersionId>>>>,
    searches: Arc<AtomicUsize>,
    /// A removal waits for a word here before it ends, when set.
    held: Option<Arc<Mutex<mpsc::Receiver<()>>>>,
    debs: Arc<dyn DebService>,
}

impl Fake {
    fn new(files: &Path, answer: Retired) -> Self {
        Self {
            files: files.to_path_buf(),
            answer,
            by_rank: Vec::new(),
            withheld: false,
            asked: Arc::default(),
            searches: Arc::default(),
            held: None,
            debs: Arc::new(NoDebs),
        }
    }

    fn seams(&self) -> OldVersionSeams {
        let searched = self.clone();
        let removing = self.clone();
        OldVersionSeams {
            find: Arc::new(move |stop| {
                searched.searches.fetch_add(1, Ordering::Relaxed);
                find(
                    Ok(listed()),
                    InstalledPlaces::new(searched.files.clone(), Vec::new(), None),
                    Path::new("/nonexistent"),
                    &*searched.debs,
                    stop,
                )
            }),
            retire: Arc::new(move |report, ids, told| {
                removing.asked.lock().unwrap().push(ids.to_vec());
                if let Some(held) = &removing.held {
                    let _ = held.lock().unwrap().recv();
                }
                for (rank, id) in ids.iter().enumerate() {
                    let answer = removing.by_rank.get(rank).unwrap_or(&removing.answer);
                    told(report.find(*id).unwrap(), answer);
                }
                removing.withheld
            }),
            debs: Arc::clone(&self.debs),
        }
    }

    fn searches(&self) -> usize {
        self.searches.load(Ordering::Relaxed)
    }
}

fn read_once() {
    i_slint_backend_testing::mock_elapsed_time(READ_EVERY);
    slint::platform::update_timers_and_animations();
}

fn tab(window: &ui::AppWindow) -> ui::OldVersions<'_> {
    window.global::<ui::OldVersions>()
}

/// Whether the question before a removal is open.
fn asking(window: &ui::AppWindow) -> bool {
    tab(window).get_ask() != ui::OldAsk::None
}

fn read_until(window: &ui::AppWindow, done: impl Fn(&ui::AppWindow) -> bool) {
    let started = Instant::now();
    while !done(window) {
        assert!(started.elapsed() < WAIT, "never came");
        read_once();
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Waits for the leftovers' analysis too: it holds the old versions back.
fn settled(window: &ui::AppWindow) {
    read_until(window, |window| {
        !tab(window).get_finding()
            && !tab(window).get_retiring()
            && !window.global::<ui::Leftovers>().get_analysing()
    });
}

/// The history lines written; none when it cannot be written.
type Recorded = Arc<Mutex<Option<Vec<UninstallEntry>>>>;

fn writable() -> Recorded {
    Arc::new(Mutex::new(Some(Vec::new())))
}

/// The window on the applications page, on the old versions' tab; the
/// tab's seams `seams`, the history lines written kept in `recorded`.
fn on_page(seams: OldVersionSeams, recorded: Recorded) -> (ui::AppWindow, crate::apps::AppsScreen) {
    on_page_beside(seams, crate::apps::leftovers::tests::inert(), recorded)
}

/// [`on_page`], the leftovers' seams `leftovers`, their first analysis over.
fn on_page_beside(
    seams: OldVersionSeams,
    leftovers: LeftoverSeams,
    recorded: Recorded,
) -> (ui::AppWindow, crate::apps::AppsScreen) {
    let cleaner = seams_never_scanning();
    let seams = crate::cleaner::Seams {
        apps: AppsSeams {
            read: Rc::new(|_, sink, _| {
                for arrival in crate::apps::tests::arrivals() {
                    sink.send(arrival).unwrap();
                }
            }),
            old_versions: seams,
            leftovers,
            record: Arc::new(move |entry| {
                let mut recorded = recorded.lock().unwrap();
                let lines = recorded.as_mut().ok_or(HistoryUnavailable::NoDirectory)?;
                lines.push(entry.clone());
                Ok(())
            }),
            ..crate::apps::tests::inert()
        },
        ..cleaner
    };
    let crate::Screens {
        window,
        apps: screen,
        ..
    } = crate::wide_window(seams, crate::dashboard::tests::inert(), Language::French);
    button(&window, "Applications").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    settled(&window);
    window
        .global::<ui::Apps>()
        .set_tab(ui::AppsTab::OldVersions);
    (window, screen)
}

/// The snaps' folder of a test: Android Studio's 248 alone, its 249 shared
/// with the download cache, twice as large; core22's not there.
fn snap_files() -> tempfile::TempDir {
    let files = tempfile::tempdir().unwrap();
    std::fs::write(files.path().join("android-studio_248.snap"), [1; 8192]).unwrap();
    let cached = files.path().join("android-studio_249.snap");
    std::fs::write(&cached, [1; 16384]).unwrap();
    std::fs::hard_link(&cached, files.path().join("cache-entry")).unwrap();
    files
}

/// Whether the tests cannot see the system as it is (a container): the
/// library then proposes nothing at all, and the tests that need a version
/// say so and pass over.
fn confined() -> bool {
    let confined = okapi_platform::confinement().is_some();
    if confined {
        eprintln!("confined: no old version can be found here, the test passes over");
    }
    confined
}

/// Removes what is checked, once confirmed, and waits for the end.
fn remove(window: &ui::AppWindow) {
    tab(window).invoke_retire();
    tab(window).invoke_confirm();
    settled(window);
}

#[test]
fn the_old_versions_are_found_with_the_list_none_checked_and_their_room_told() {
    // Catches a search that waits for the tab, a version checked
    // beforehand (invariant 5), and the room of a file the cache shares
    // told freed at once.
    if confined() {
        return;
    }
    let files = snap_files();
    let (window, _) = on_page(
        Fake::new(files.path(), Retired::Removed).seams(),
        writable(),
    );
    let lines: Vec<(String, String, ui::OldRoom, bool)> = tab(&window)
        .get_snaps()
        .iter()
        .map(|line| {
            (
                line.name.to_string(),
                line.revision.to_string(),
                line.room,
                line.checked,
            )
        })
        .collect();
    let line =
        |name: &str, revision: &str, room| (name.to_owned(), revision.to_owned(), room, false);
    assert_eq!(
        lines,
        [
            line("Android Studio", "248", ui::OldRoom::Now),
            line("Android Studio", "249", ui::OldRoom::Later),
            line("core22", "2987", ui::OldRoom::Unknown),
        ]
    );
    assert_eq!(tab(&window).get_flatpaks().row_count(), 0);
    assert_eq!(tab(&window).get_checked_count(), 0);
    assert!(tab(&window).get_has_total(), "the badge says the room");
    // Its revision read with its line, written below its name silent.
    assert!(
        i_slint_backend_testing::ElementHandle::find_by_element_type_name(&window, "OldRow")
            .filter_map(|line| line.accessible_label())
            .any(|label| label.contains("Révision 248"))
    );
    assert!(!shows_a_text_starting(&window, "Révision"));
}

#[test]
fn a_revision_says_since_when_the_one_in_use_is() {
    // Catches « depuis le 0 décembre »: the moment of today or yesterday
    // has no day of the month.
    let (window, _) = on_page(inert(), writable());
    let line = |day, day_of_month| ui::OldVersionLine {
        kind: ui::OldCardKind::Snaps,
        revision: "29".into(),
        has_since: true,
        since: ui::Moment {
            day,
            day_of_month,
            month: 12,
            ..ui::Moment::default()
        },
        ..ui::OldVersionLine::default()
    };
    tab(&window).set_snaps(ModelRc::from([
        line(ui::DayKind::Today, 0),
        line(ui::DayKind::Yesterday, 0),
        line(ui::DayKind::Other, 5),
    ]));
    let said: Vec<String> =
        i_slint_backend_testing::ElementHandle::find_by_element_type_name(&window, "OldRow")
            .filter_map(|line| line.accessible_label())
            .map(String::from)
            .collect();
    assert_eq!(said.len(), 3);
    for (label, since) in said.iter().zip(["aujourd'hui", "hier", "le 5 décembre"]) {
        assert!(
            label.contains(&format!("version actuelle depuis {since},")),
            "{label}"
        );
    }
}

#[test]
fn the_list_of_applications_shown_leaves_the_confirmation_the_keyboard() {
    if confined() {
        return;
    }
    let files = snap_files();
    let fake = Fake::new(files.path(), Retired::Removed);
    let (window, _) = on_page(fake.seams(), writable());
    tab(&window).invoke_toggle(0);
    tab(&window).invoke_retire();
    slint::platform::update_timers_and_animations();
    assert!(asking(&window));
    // A screen reader's action on the tabs, behind the confirmation.
    let apps = window.global::<ui::Apps>();
    apps.set_tab(ui::AppsTab::Installed);
    slint::platform::update_timers_and_animations();
    let current = apps.get_current();
    press(&window, slint::platform::Key::DownArrow);
    assert_eq!(apps.get_current(), current, "the list has no focus");
    press(&window, slint::platform::Key::Return);
    slint::platform::update_timers_and_animations();
    assert!(!asking(&window), "« Annuler » has it");
}

#[test]
fn nothing_goes_unchecked_and_what_is_checked_goes_once_confirmed_each_in_the_history() {
    // Catches a removal without its yes, identifiers not those checked, the
    // two rooms swapped in the question, a version gone without its history
    // line or named by another's rank, boxes left checked after it, and the
    // tab not looked at again.
    if confined() {
        return;
    }
    let files = snap_files();
    let fake = Fake::new(files.path(), Retired::Removed);
    let recorded = writable();
    let (window, _) = on_page(fake.seams(), Arc::clone(&recorded));
    tab(&window).invoke_retire();
    assert!(!asking(&window), "nothing checked: nothing asked");
    tab(&window).invoke_toggle(0);
    tab(&window).invoke_toggle(1);
    tab(&window).invoke_toggle(2);
    assert_eq!(tab(&window).get_checked_count(), 3);
    let lines_enabled = || {
        i_slint_backend_testing::ElementHandle::find_by_element_type_name(&window, "OldRow")
            .map(|line| line.accessible_enabled())
            .collect::<Vec<_>>()
    };
    assert_eq!(lines_enabled(), [Some(true); 3]);
    tab(&window).invoke_retire();
    assert!(asking(&window));
    slint::platform::update_timers_and_animations();
    assert_eq!(lines_enabled(), [Some(false); 3]);
    assert_eq!(
        button(&window, "Retirer la sélection").accessible_enabled(),
        Some(false)
    );
    let going: Vec<(String, String)> = tab(&window)
        .get_going()
        .iter()
        .map(|line| (line.name.to_string(), line.version.to_string()))
        .collect();
    let named = |name: &str, version: &str| (name.to_owned(), version.to_owned());
    assert_eq!(
        going,
        [
            named("Android Studio", "v248"),
            named("Android Studio", "v249"),
            named("core22", "v2987"),
        ],
        "each named"
    );
    assert_eq!(tab(&window).get_checked_now(), crate::shown::size(8192));
    assert_eq!(tab(&window).get_checked_later(), crate::shown::size(16384));
    tab(&window).invoke_cancel();
    assert!(!asking(&window));
    assert!(
        fake.asked.lock().unwrap().is_empty(),
        "cancelled: nothing asked"
    );
    let searches = fake.searches();
    remove(&window);
    let asked = fake.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].len(), 3);
    let recorded = recorded.lock().unwrap().clone().unwrap();
    let [alone, cached, unknown] = recorded.as_slice() else {
        panic!("one line each: {recorded:?}");
    };
    assert_eq!(alone.name, "Android Studio v248");
    assert_eq!(alone.packages, ["android-studio 248"]);
    assert_eq!(alone.part, UninstallPart::OldVersion);
    assert!(alone.data_removed, "its data of that version went");
    assert!(
        alone.freed_bytes.is_some_and(|bytes| bytes > 0) && alone.later_bytes.is_none(),
        "freed at once"
    );
    assert_eq!(
        cached.freed_bytes,
        Some(0),
        "the cache holds it: nothing freed yet"
    );
    assert!(cached.later_bytes.is_some(), "given back later");
    assert_eq!(unknown.name, "core22 v2987");
    assert_eq!(unknown.freed_bytes, None, "its room unknown");
    assert_eq!(tab(&window).get_outcome(), ui::OldOutcome::Done);
    assert_eq!(tab(&window).get_removed(), 3);
    assert!(shows(&window, "3 éléments retirés."));
    assert_eq!(tab(&window).get_checked_count(), 0, "nothing checked after");
    assert!(
        tab(&window).get_snaps().iter().all(|line| !line.checked),
        "no line checked after"
    );
    assert!(fake.searches() > searches, "the tab looked at again");
}

#[test]
fn all_is_checked_then_unchecked_at_once_and_never_behind_the_confirmation() {
    // Catches a box that inverts each line, one that empties a part already
    // checked, and what goes changed behind the question.
    if confined() {
        return;
    }
    let files = snap_files();
    let fake = Fake::new(files.path(), Retired::Removed);
    let (window, _) = on_page(fake.seams(), writable());
    let all = || checkbox(&window, "Tout cocher : Anciennes versions des snaps");
    let count = || tab(&window).get_checked_count();
    tab(&window).invoke_toggle(1);
    assert_eq!(tab(&window).get_snaps_state(), ui::CheckState::Partial);
    assert_eq!(all().accessible_checked(), Some(false));
    all().invoke_accessible_default_action();
    assert_eq!(count(), 3, "a part checked: the rest is too");
    assert_eq!(all().accessible_checked(), Some(true));
    tab(&window).invoke_retire();
    tab(&window).invoke_toggle_all(ui::OldCardKind::Snaps);
    assert_eq!(count(), 3, "nothing changes behind the question");
    tab(&window).invoke_cancel();
    all().invoke_accessible_default_action();
    assert_eq!(count(), 0);
    assert_eq!(tab(&window).get_snaps_state(), ui::CheckState::Unchecked);
}

#[test]
fn the_cards_take_the_height_of_the_window_and_scroll_to_the_keyboard() {
    // Catches a list a few rows high in a tall window, the button pushed out
    // of a low one, and a line reached by Tab out of sight.
    use i_slint_backend_testing::ElementHandle;

    const LINES: usize = 20;
    /// More than Tab has stops in the window.
    const STOPS: usize = 100;
    let (window, _) = on_page(inert(), writable());
    tab(&window).set_snaps(ModelRc::from(std::array::from_fn::<_, LINES, _>(|rank| {
        ui::OldVersionLine {
            kind: ui::OldCardKind::Snaps,
            revision: format!("r{rank}.").into(),
            ..ui::OldVersionLine::default()
        }
    })));
    let shown_at = |height: u16| {
        window
            .window()
            .set_size(slint::PhysicalSize::new(1280, u32::from(height)));
        slint::platform::update_timers_and_animations();
        let view = ElementHandle::find_by_element_id(&window, "OldVersionsView::view")
            .next()
            .unwrap();
        let retire = button(&window, "Retirer la sélection");
        let retire_end = retire.absolute_position().y + retire.size().height;
        assert!(retire_end <= f32::from(height), "the button in the window");
        (
            view.absolute_position().y,
            view.absolute_position().y + view.size().height,
        )
    };
    let (top, low_end) = shown_at(640);
    let (_, high_end) = shown_at(1000);
    assert!(
        (high_end - low_end - 360.0).abs() < 1.0,
        "all the height gained goes to the cards: {low_end}, {high_end}"
    );
    let (_, end) = shown_at(640);
    // Only what shows is found.
    let last = || {
        let revision = format!("r{}.", LINES - 1);
        ElementHandle::find_by_element_type_name(&window, "OldRow").find(|line| {
            line.accessible_label()
                .is_some_and(|label| label.contains(&revision))
        })
    };
    let shows_whole = |line: &ElementHandle| {
        let line_top = line.absolute_position().y;
        line_top >= top && line_top + line.size().height <= end + 1.0
    };
    assert!(last().is_none(), "below what shows");
    for _ in 0..STOPS {
        press(&window, slint::platform::Key::Tab);
        slint::platform::update_timers_and_animations();
        if last().is_some_and(|line| shows_whole(&line)) {
            break;
        }
    }
    assert!(
        last().is_some_and(|line| shows_whole(&line)),
        "reached by Tab, it shows whole"
    );
}

#[test]
fn a_search_never_comes_under_what_is_checked() {
    // Catches a new report put under the boxes the user ticked: they would
    // name other versions, or be lost.
    if confined() {
        return;
    }
    let files = snap_files();
    let fake = Fake::new(files.path(), Retired::Removed);
    let (window, _) = on_page(fake.seams(), writable());
    tab(&window).invoke_toggle(1);
    let searches = fake.searches();
    window.global::<ui::Apps>().invoke_refresh();
    for _ in 0..10 {
        read_once();
    }
    assert_eq!(fake.searches(), searches, "held while a box is checked");
    assert_eq!(tab(&window).get_checked_count(), 1);
    assert!(tab(&window).get_snaps().row_data(1).unwrap().checked);
    settled(&window);
    tab(&window).invoke_toggle(1);
    read_until(&window, |_| fake.searches() > searches);
}

#[test]
fn while_old_versions_go_nothing_else_on_the_screen_starts() {
    // Catches a removal of old versions beside a move of leftovers, a
    // forgetting or an uninstallation: two windows of polkit, two daemons
    // asked at once; and a leftover ticked meanwhile, its box shown inactive.
    if confined() {
        return;
    }
    let files = snap_files();
    let (release, waiting) = mpsc::channel();
    let fake = Fake {
        held: Some(Arc::new(Mutex::new(waiting))),
        ..Fake::new(files.path(), Retired::Removed)
    };
    let (window, _) = on_page_beside(fake.seams(), one_leftover(), writable());
    tab(&window).invoke_toggle(0);
    tab(&window).invoke_retire();
    tab(&window).invoke_confirm();
    read_until(&window, |window| tab(window).get_retiring());
    let leftovers = window.global::<ui::Leftovers>();
    assert!(leftovers.get_busy());
    leftovers.invoke_toggle(0);
    assert_eq!(leftovers.get_checked_count(), 0, "refused while they go");
    assert!(window.global::<ui::Apps>().get_busy());
    assert!(tab(&window).get_busy());
    release.send(()).unwrap();
    settled(&window);
    assert!(!leftovers.get_busy());
    leftovers.invoke_toggle(0);
    assert_eq!(leftovers.get_checked_count(), 1);
}

#[test]
fn old_versions_wait_for_what_is_under_way_on_the_leftovers() {
    // Catches an old version ticked, or its removal offered, while the
    // leftovers are analysed or wait for their yes.
    if confined() {
        return;
    }
    let files = snap_files();
    let (leftovers_seams, gate) = gated(one_leftover());
    let (window, screen) = on_page_beside(
        Fake::new(files.path(), Retired::Removed).seams(),
        leftovers_seams,
        writable(),
    );
    let leftovers = window.global::<ui::Leftovers>();
    tab(&window).invoke_toggle(0);
    assert_eq!(tab(&window).get_checked_count(), 1);

    screen.analyse_leftovers();
    assert!(leftovers.get_analysing());
    assert!(tab(&window).get_busy());
    tab(&window).invoke_toggle(1);
    assert_eq!(
        tab(&window).get_checked_count(),
        1,
        "refused while analysed"
    );
    gate.send(()).unwrap();
    settled(&window);
    assert!(!tab(&window).get_busy());

    leftovers.invoke_toggle(0);
    leftovers.invoke_trash();
    assert!(leftovers.get_confirming());
    assert!(tab(&window).get_busy(), "the button inactive");
    tab(&window).invoke_toggle(1);
    assert_eq!(tab(&window).get_checked_count(), 1, "refused until the yes");
    tab(&window).invoke_retire();
    assert!(!asking(&window));

    leftovers.invoke_cancel();
    assert!(!tab(&window).get_busy());
    tab(&window).invoke_toggle(1);
    assert_eq!(tab(&window).get_checked_count(), 2);
}

#[test]
fn the_rights_refused_say_so_and_write_nothing() {
    // Catches the ones not asked after the refusal counted as failures of
    // their own: the outcome would no longer say the rights.
    if confined() {
        return;
    }
    let files = snap_files();
    let recorded = writable();
    let fake = Fake {
        by_rank: vec![Retired::Failed(Why::NotAuthorized), Retired::NotAsked],
        ..Fake::new(files.path(), Retired::Removed)
    };
    let (window, _) = on_page(fake.seams(), Arc::clone(&recorded));
    tab(&window).invoke_toggle(0);
    tab(&window).invoke_toggle(1);
    remove(&window);
    assert_eq!(tab(&window).get_outcome(), ui::OldOutcome::Refused);
    assert_eq!(recorded.lock().unwrap().as_deref(), Some(&[][..]));
    assert!(shows(
        &window,
        "Rien n'a été retiré : les droits n'ont pas été donnés."
    ));
}

#[test]
fn a_history_line_lost_or_a_room_withheld_is_said() {
    // Catches a removal said whole when its history line could not be
    // written, and runtimes' room said given back when flatpak did not
    // prune its repository.
    if confined() {
        return;
    }
    let files = snap_files();
    let fake = Fake {
        withheld: true,
        ..Fake::new(files.path(), Retired::Removed)
    };
    let (window, _) = on_page(fake.seams(), Arc::new(Mutex::new(None)));
    tab(&window).invoke_toggle(0);
    remove(&window);
    assert!(tab(&window).get_unrecorded());
    assert!(tab(&window).get_unpruned());
    assert!(shows(
        &window,
        "Un élément retiré. Flatpak n'a pas encore rendu la place des environnements. L'historique n'a pas pu tout garder."
    ));
}

#[test]
fn nothing_found_says_so() {
    let (window, _) = on_page(inert(), writable());
    assert!(tab(&window).get_searched());
    assert!(shows(&window, "Aucune ancienne version à retirer"));
    assert!(!tab(&window).get_has_total());
}

#[test]
fn closing_follows_a_removal_under_way_to_its_end() {
    // Catches a process stopped on a removal at once: the version in a
    // daemon's hands would leave no history line, the next never be asked.
    if confined() {
        return;
    }
    let files = snap_files();
    let (release, waiting) = mpsc::channel();
    let fake = Fake {
        held: Some(Arc::new(Mutex::new(waiting))),
        ..Fake::new(files.path(), Retired::Removed)
    };
    let recorded = writable();
    let (window, screen) = on_page(fake.seams(), Arc::clone(&recorded));
    tab(&window).invoke_toggle(0);
    tab(&window).invoke_toggle(1);
    tab(&window).invoke_retire();
    tab(&window).invoke_confirm();
    assert!(tab(&window).get_retiring());
    let later = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        release.send(()).unwrap();
    });
    screen.shut_down();
    screen.wait_for_old_versions();
    assert_eq!(
        recorded.lock().unwrap().as_ref().map(Vec::len),
        Some(2),
        "a history line each"
    );
    later.join().unwrap();
}

#[test]
fn the_history_open_is_read_again_once_old_versions_are_gone() {
    if confined() {
        return;
    }
    let files = snap_files();
    let (release, waiting) = mpsc::channel();
    let fake = Fake {
        held: Some(Arc::new(Mutex::new(waiting))),
        ..Fake::new(files.path(), Retired::Removed)
    };
    let (window, _screen) = on_page(fake.seams(), writable());
    tab(&window).invoke_toggle(0);
    tab(&window).invoke_retire();
    tab(&window).invoke_confirm();
    button(&window, "Activité").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    // These seams know no history: each reading says it unreadable.
    let history = window.global::<ui::History>();
    assert_eq!(history.get_reading(), ui::HistoryReading::Unreadable);
    history.set_reading(ui::HistoryReading::Read);
    release.send(()).unwrap();
    read_until(&window, |window| !tab(window).get_retiring());
    assert_eq!(history.get_reading(), ui::HistoryReading::Unreadable);
}

/// The rank of `name` among the applications listed.
fn line_of_app(window: &ui::AppWindow, name: &str) -> i32 {
    let rank = window
        .global::<ui::Apps>()
        .get_lines()
        .iter()
        .position(|line| line.name == name)
        .unwrap();
    i32::try_from(rank).unwrap()
}

#[test]
fn an_uninstallation_and_a_removal_of_old_versions_never_run_together() {
    // Catches, both ways, two daemons asked at once and two windows of
    // polkit: an uninstallation started while old versions go, and old
    // versions asked while an uninstallation is under way.
    if confined() {
        return;
    }
    let files = snap_files();
    let (release, waiting) = mpsc::channel();
    let fake = Fake {
        held: Some(Arc::new(Mutex::new(waiting))),
        ..Fake::new(files.path(), Retired::Removed)
    };
    let (window, _) = on_page(fake.seams(), writable());
    let apps = window.global::<ui::Apps>();
    tab(&window).invoke_toggle(0);
    tab(&window).invoke_retire();
    tab(&window).invoke_confirm();
    read_until(&window, |window| tab(window).get_retiring());
    apps.invoke_choose(line_of_app(&window, "Android Studio"));
    apps.invoke_uninstall();
    assert_eq!(
        apps.get_step(),
        ui::UninstallStep::Closed,
        "refused while old versions go"
    );
    release.send(()).unwrap();
    settled(&window);

    tab(&window).invoke_toggle(0);
    apps.invoke_choose(line_of_app(&window, "Android Studio"));
    apps.invoke_uninstall();
    assert_ne!(apps.get_step(), ui::UninstallStep::Closed);
    tab(&window).invoke_toggle(1);
    assert_eq!(
        tab(&window).get_checked_count(),
        1,
        "none ticked while an uninstallation is open"
    );
    tab(&window).invoke_retire();
    assert!(!asking(&window), "refused while an uninstallation is open");
}

#[test]
fn what_went_what_was_kept_and_what_was_gone_already_are_told_apart() {
    // Catches a version gone before the asking counted removed (and
    // written in the history), one not asked counted otherwise than for
    // the rights, and everything gone already told as a failure.
    if confined() {
        return;
    }
    let files = snap_files();
    let fake = Fake {
        by_rank: vec![Retired::Removed, Retired::Gone, Retired::NotAsked],
        ..Fake::new(files.path(), Retired::Removed)
    };
    let recorded = writable();
    let (window, _) = on_page(fake.seams(), Arc::clone(&recorded));
    for index in 0..3 {
        tab(&window).invoke_toggle(index);
    }
    remove(&window);
    assert_eq!(tab(&window).get_outcome(), ui::OldOutcome::Partly);
    assert_eq!(tab(&window).get_removed(), 1);
    assert_eq!(tab(&window).get_kept(), 1);
    assert_eq!(recorded.lock().unwrap().as_ref().map(Vec::len), Some(1));
}

#[test]
fn everything_gone_already_is_no_failure() {
    // Catches versions gone before the asking (snapd's own refresh) told as
    // a removal that failed.
    if confined() {
        return;
    }
    let files = snap_files();
    let fake = Fake::new(files.path(), Retired::Gone);
    let (window, _) = on_page(fake.seams(), writable());
    tab(&window).invoke_toggle(0);
    remove(&window);
    assert_eq!(
        tab(&window).get_outcome(),
        ui::OldOutcome::None,
        "gone already: nothing to say but the list read again"
    );
}

#[test]
fn a_kernel_gone_writes_its_line_and_the_packages_one_for_all() {
    let id = |name: &str| DebId {
        name: name.to_owned(),
        architecture: "amd64".to_owned(),
        version: "44".to_owned(),
    };
    let kernel = OldKind::Kernel(OldKernel {
        version: "7.0.0-44-generic".to_owned(),
        shown: "7.0.0-44".to_owned(),
        packages: vec![
            id("linux-image-7.0.0-44-generic"),
            id("linux-modules-7.0.0-44-generic"),
        ],
        bytes: 700,
    });
    let line = entry_of(&kernel, "7.0.0-44", 5);
    assert_eq!(
        (line.part, line.source),
        (UninstallPart::OldKernel, PackageSource::Deb)
    );
    assert_eq!(
        (line.name.as_str(), line.freed_bytes),
        ("7.0.0-44", Some(700))
    );
    assert_eq!(line.packages.len(), 2);

    let line = packages_entry(
        &[
            ("libsmall", Some(3)),
            ("libbig", Some(9)),
            ("libtiny", Some(1)),
        ],
        5,
    );
    assert_eq!(line.part, UninstallPart::UnneededPackage);
    assert_eq!((line.name.as_str(), line.freed_bytes), ("libbig", Some(13)));
    assert_eq!(line.packages, ["libsmall", "libbig", "libtiny"]);
    let line = packages_entry(&[("libsmall", None), ("libbig", Some(9))], 5);
    assert_eq!(line.freed_bytes, None, "a size is not known");
}

#[test]
fn the_repair_removes_the_kernels_asked_first_when_there_are_some() {
    assert_eq!(repair_command(&[]), "sudo apt --fix-broken install");
    let kernels = [
        "linux-image-7.0.0-42-generic",
        "linux-modules-7.0.0-42-generic",
    ]
    .map(|name| PackageName::checked(name).unwrap());
    assert_eq!(
        repair_command(&kernels),
        "sudo dpkg --remove linux-image-7.0.0-42-generic linux-modules-7.0.0-42-generic && sudo apt --fix-broken install"
    );
}
