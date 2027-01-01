//! The old kernels and the packages no longer needed on the tab: dpkg's
//! files are a folder's, `PackageKit` a fake that changes them.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::sync::atomic::AtomicUsize;

use okapi_tools::apps::DebPlaces;
use okapi_tools::apps::debs::read;
use okapi_tools::packages::packagekit::{error_code, info};

use super::*;

const RUNNING: &str = "7.0.0-48";
const NEWEST: &str = "7.0.0-56";
const OLD: [&str; 2] = ["7.0.0-41", "7.0.0-44"];
const LARGE: &str = "libllvm19";
const SMALL: &str = "python3-lxml";
const MIDDLE: &str = "libwebkit2gtk";

/// What a simulation or a removal answers in place of what it does.
type Answer = Mutex<Option<PackageKitError>>;

/// A computer whose dpkg knows five kernels' worth of packages: two old
/// kernels, the one running, the newest, and three packages nothing needs.
struct Computer {
    root: tempfile::TempDir,
    /// Each package's size in kilobytes, as dpkg says it, by name.
    packages: Mutex<BTreeMap<String, u32>>,
    /// The packages left half installed.
    unsettled: Mutex<Vec<String>>,
    activity: Mutex<Activity>,
    /// Gone with whatever is asked, though not asked.
    goes_too: Mutex<Vec<String>>,
    /// Gone at the removal without the simulation having said so.
    unseen: Mutex<Vec<String>>,
    /// Asked, but staying at the removal.
    stays: Mutex<Vec<String>>,
    simulation_fails: Answer,
    removal_fails: Answer,
    /// A simulation or a removal waits for a word here, when set.
    held: Mutex<Option<mpsc::Receiver<()>>>,
    simulations: AtomicUsize,
    removals: AtomicUsize,
}

fn image(version: &str) -> String {
    format!("linux-image-{version}-generic")
}

fn failed(code: u32) -> PackageKitError {
    PackageKitError::Failed {
        code,
        details: "why".to_owned(),
    }
}

impl Computer {
    fn new() -> Arc<Self> {
        let computer = Self {
            root: tempfile::tempdir().unwrap(),
            packages: Mutex::default(),
            unsettled: Mutex::default(),
            activity: Mutex::new(Activity::Idle),
            goes_too: Mutex::default(),
            unseen: Mutex::default(),
            stays: Mutex::default(),
            simulation_fails: Answer::default(),
            removal_fails: Answer::default(),
            held: Mutex::default(),
            simulations: AtomicUsize::default(),
            removals: AtomicUsize::default(),
        };
        computer.write("proc/sys/kernel/osrelease", &format!("{RUNNING}-generic\n"));
        computer.write("etc/apt/apt.conf.d/50other", "Other \"value\";\n");
        fs::create_dir_all(computer.root.path().join("var/lib/dpkg/updates")).unwrap();
        for version in [OLD[0], OLD[1], RUNNING, NEWEST] {
            computer.write(&format!("boot/vmlinuz-{version}-generic"), "image");
            computer.write(&format!("boot/initrd.img-{version}-generic"), "initrd");
        }
        computer.installed([(image(OLD[0]), 300), (image(OLD[1]), 300)]);
        computer.installed([(image(RUNNING), 300), (image(NEWEST), 300)]);
        computer.installed([
            (SMALL.to_owned(), 5),
            (LARGE.to_owned(), 128),
            (MIDDLE.to_owned(), 104),
        ]);
        Arc::new(computer)
    }

    fn write(&self, path: &str, content: &str) {
        let path = self.root.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn installed(&self, packages: impl IntoIterator<Item = (String, u32)>) {
        self.packages.lock().unwrap().extend(packages);
        self.write_state();
    }

    fn gone(&self, name: &str) {
        self.packages.lock().unwrap().remove(name);
        self.write_state();
    }

    fn half_installed(&self, name: &str) {
        self.unsettled.lock().unwrap().push(name.to_owned());
        self.write_state();
    }

    /// Writes dpkg's state: all came as dependencies, none asked for.
    fn write_state(&self) {
        let (mut status, mut brought) = (String::new(), String::new());
        let packages = self.packages.lock().unwrap();
        let unsettled = self.unsettled.lock().unwrap();
        let all = packages
            .iter()
            .map(|(name, kilobytes)| (name, *kilobytes, "installed"))
            .chain(unsettled.iter().map(|name| (name, 1, "unpacked")));
        for (name, kilobytes, state) in all {
            let _ = write!(
                status,
                "Package: {name}\nStatus: install ok {state}\nArchitecture: amd64\nVersion: 1\nInstalled-Size: {kilobytes}\n\n"
            );
            let _ = write!(
                brought,
                "Package: {name}\nArchitecture: amd64\nAuto-Installed: 1\n\n"
            );
            self.write(&format!("var/lib/dpkg/info/{name}.list"), "/.\n");
        }
        self.write("var/lib/dpkg/status", &status);
        self.write("var/lib/apt/extended_states", &brought);
    }

    fn wait_when_held(&self) {
        if let Some(held) = &*self.held.lock().unwrap() {
            let _ = held.recv();
        }
    }

    /// Holds the next answers until what is returned speaks.
    fn hold(&self) -> mpsc::Sender<()> {
        let (release, held) = mpsc::channel();
        *self.held.lock().unwrap() = Some(held);
        release
    }

    fn times(counter: &AtomicUsize) -> usize {
        counter.load(Ordering::Relaxed)
    }
}

fn package(info: u32, name: &str) -> Package {
    Package {
        info,
        id: format!("{name};1;amd64;installed:ubuntu"),
        summary: format!("What {name} is"),
    }
}

impl DebService for Computer {
    fn activity(&self) -> std::io::Result<Activity> {
        Ok(*self.activity.lock().unwrap())
    }

    fn read(&self) -> Result<Debs, DebUnread> {
        let root = self.root.path();
        read(&DebPlaces {
            dpkg: root.join("var/lib/dpkg"),
            extended_states: root.join("var/lib/apt/extended_states"),
            root: root.to_owned(),
        })
    }

    fn resolve(&self, names: &[&str]) -> Result<Vec<Package>, PackageKitError> {
        let packages = self.packages.lock().unwrap();
        Ok(names
            .iter()
            .filter(|&&name| packages.contains_key(name))
            .map(|name| package(info::INSTALLED, name))
            .collect())
    }

    fn simulate(&self, ids: &[String]) -> Result<Vec<Package>, PackageKitError> {
        self.simulations.fetch_add(1, Ordering::Relaxed);
        self.wait_when_held();
        if let Some(error) = self.simulation_fails.lock().unwrap().take() {
            return Err(error);
        }
        let asked = ids.iter().map(|id| Package {
            info: info::REMOVING,
            id: id.clone(),
            summary: String::new(),
        });
        let too = self.goes_too.lock().unwrap();
        let too = too
            .iter()
            .map(|name| package(info::REMOVING, name))
            .filter(|package| !ids.contains(&package.id));
        Ok(asked.chain(too).collect())
    }

    fn remove(&self, ids: &[String], _known: &Status, waiting: &dyn Fn(bool)) -> Removed {
        self.removals.fetch_add(1, Ordering::Relaxed);
        waiting(true);
        self.wait_when_held();
        waiting(false);
        let refused = self.removal_fails.lock().unwrap().take();
        if let Some(error) = refused {
            return Removed {
                taken: Vec::new(),
                ended: Err(error),
            };
        }
        let stays = self.stays.lock().unwrap().clone();
        for name in ids.iter().map(|id| id.split(';').next().unwrap()) {
            if !stays.iter().any(|stays| stays == name) {
                self.gone(name);
            }
        }
        let unseen = self.unseen.lock().unwrap().clone();
        for name in &unseen {
            self.gone(name);
        }
        Removed {
            taken: Vec::new(),
            ended: Ok(()),
        }
    }
}

/// The tab over `computer` and the snaps of [`Fake`].
struct Shown {
    window: ui::AppWindow,
    screen: crate::apps::AppsScreen,
    snaps: Fake,
    recorded: Recorded,
    _files: tempfile::TempDir,
}

impl Shown {
    fn new(computer: &Arc<Computer>) -> Self {
        let files = snap_files();
        let snaps = Fake {
            debs: Arc::<Computer>::clone(computer),
            ..Fake::new(files.path(), Retired::Removed)
        };
        let recorded = writable();
        let (window, screen) = on_page(snaps.seams(), Arc::clone(&recorded));
        Self {
            window,
            screen,
            snaps,
            recorded,
            _files: files,
        }
    }

    fn tab(&self) -> ui::OldVersions<'_> {
        tab(&self.window)
    }

    fn toggle(&self, name: &str) {
        let line = self
            .tab()
            .get_kernels()
            .iter()
            .chain(self.tab().get_packages().iter())
            .chain(self.tab().get_snaps().iter())
            .find(|line| line.name == name || line.revision == name)
            .unwrap_or_else(|| panic!("no line {name}"));
        self.tab().invoke_toggle(line.index);
    }

    /// Asks for the removal of what is checked, and waits for the look at the
    /// packages.
    fn ask(&self) {
        button(&self.window, "Retirer la sélection").invoke_accessible_default_action();
        self.looked();
    }

    fn looked(&self) {
        read_until(&self.window, |window| {
            tab(window).get_ask() != ui::OldAsk::Checking
        });
        slint::platform::update_timers_and_animations();
    }

    /// Says yes, and waits for the end.
    fn confirm(&self) {
        button(&self.window, "Retirer").invoke_accessible_default_action();
        settled(&self.window);
        slint::platform::update_timers_and_animations();
    }

    fn going(&self) -> Vec<(String, bool)> {
        self.tab()
            .get_going()
            .iter()
            .map(|line| (line.name.to_string(), line.dependent))
            .collect()
    }

    fn shows(&self, text: &str) -> bool {
        shows(&self.window, text)
    }

    /// Whether the keyboard is on the button of the question that closes it:
    /// Return, pressed, closes it.
    fn closes_by_return(&self) -> bool {
        press(&self.window, slint::platform::Key::Return);
        slint::platform::update_timers_and_animations();
        !asking(&self.window)
    }

    fn history(&self) -> Vec<UninstallEntry> {
        self.recorded.lock().unwrap().clone().unwrap()
    }
}

fn named(names: &[(&str, bool)]) -> Vec<(String, bool)> {
    names
        .iter()
        .map(|&(name, dependent)| (name.to_owned(), dependent))
        .collect()
}

/// Runs `case` on a thread of its own: a thread has a single window system.
fn apart(case: impl FnOnce() + Send + 'static) {
    std::thread::spawn(case).join().unwrap();
}

fn row_labels(window: &ui::AppWindow, component: &str) -> Vec<String> {
    i_slint_backend_testing::ElementHandle::find_by_element_type_name(window, component)
        .filter_map(|line| line.accessible_label())
        .map(String::from)
        .collect()
}

#[test]
fn no_kernel_nor_package_is_checked_nor_after_a_new_search() {
    // Catches a package checked beforehand (invariant 5), the packages in
    // another order than the largest first, and a total that is not that of
    // what the cards show.
    if confined() {
        return;
    }
    let shown = Shown::new(&Computer::new());
    let names = |lines: ModelRc<ui::OldVersionLine>| -> Vec<String> {
        lines.iter().map(|line| line.name.to_string()).collect()
    };
    for _ in 0..2 {
        assert_eq!(names(shown.tab().get_kernels()), OLD);
        assert_eq!(names(shown.tab().get_packages()), [LARGE, MIDDLE, SMALL]);
        assert_eq!(shown.tab().get_checked_count(), 0);
        shown.window.global::<ui::Apps>().invoke_refresh();
        settled(&shown.window);
    }
    let packages = (5 + 128 + 104) * 1024;
    assert_eq!(
        shown.tab().get_packages_total(),
        crate::shown::size(packages)
    );
    let kernels = 2 * (300 * 1024 + 6);
    assert_eq!(
        shown.tab().get_total(),
        crate::shown::size(packages + kernels + 8192 + 16384),
        "the snaps' two revisions with it"
    );
    let rows = row_labels(&shown.window, "OldRow");
    assert!(rows[0].starts_with("Noyau 7.0.0-41, "), "{rows:?}");
    assert!(
        rows[2].starts_with("libllvm19, What libllvm19 is, "),
        "{rows:?}"
    );
}

#[test]
fn check_all_of_the_packages_leaves_the_other_cards() {
    if confined() {
        return;
    }
    let shown = Shown::new(&Computer::new());
    checkbox(&shown.window, "Tout cocher : Paquets devenus inutiles")
        .invoke_accessible_default_action();
    assert_eq!(shown.tab().get_checked_count(), 3);
    assert!(shown.tab().get_packages().iter().all(|line| line.checked));
    assert_eq!(shown.tab().get_packages_state(), ui::CheckState::Checked);
    assert_eq!(shown.tab().get_snaps_state(), ui::CheckState::Unchecked);
}

#[test]
fn a_kernel_kept_is_shown_with_its_reason_and_never_checked() {
    if confined() {
        return;
    }
    let shown = Shown::new(&Computer::new());
    assert_eq!(
        row_labels(&shown.window, "KeptRow"),
        [
            "Noyau 7.0.0-56, le plus récent, gardé",
            "Noyau 7.0.0-48, en cours, gardé"
        ]
    );
    let press = |key| {
        press(&shown.window, key);
        slint::platform::update_timers_and_animations();
    };
    let kept =
        i_slint_backend_testing::ElementHandle::find_by_element_type_name(&shown.window, "KeptRow")
            .next()
            .unwrap();
    let (corner, size) = (kept.absolute_position(), kept.size());
    let position =
        slint::LogicalPosition::new(corner.x + size.width / 2.0, corner.y + size.height / 2.0);
    let button = slint::platform::PointerEventButton::Left;
    for event in [
        slint::platform::WindowEvent::PointerPressed { position, button },
        slint::platform::WindowEvent::PointerReleased { position, button },
    ] {
        shown.window.window().dispatch_event(event);
    }
    press(slint::platform::Key::Space);
    assert_eq!(shown.tab().get_checked_count(), 0, "a kept one ignores it");
    // The last old kernel is just before it.
    press(slint::platform::Key::Backtab);
    press(slint::platform::Key::Space);
    assert!(shown.tab().get_kernels().row_data(1).unwrap().checked);
    press(slint::platform::Key::Tab);
    press(slint::platform::Key::Space);
    assert_eq!(
        shown.tab().get_checked_count(),
        1,
        "reached, and ignores it"
    );
}

#[test]
fn the_keyboard_reaches_the_last_of_hundreds_of_packages() {
    // Catches a line never laid out that Tab or the arrows miss, or one
    // reached out of sight in a low window, and all of them laid out at once.
    use i_slint_backend_testing::ElementHandle;

    const PACKAGES: i32 = 600;
    const LOW: u16 = 640;
    /// More than Tab has stops in the window, a stop for each package apart.
    const STOPS: usize = 60;
    let (window, _) = on_page(inert(), writable());
    window
        .window()
        .set_size(slint::PhysicalSize::new(960, u32::from(LOW)));
    let packages: Vec<_> = (0..PACKAGES)
        .map(|index| ui::OldVersionLine {
            index,
            kind: ui::OldCardKind::Packages,
            name: format!("package-{index}.").into(),
            ..ui::OldVersionLine::default()
        })
        .collect();
    tab(&window).set_packages(ModelRc::new(VecModel::from(packages)));
    let ticked = Arc::new(Mutex::new(Vec::new()));
    let noted = Arc::clone(&ticked);
    tab(&window).on_toggle(move |index| noted.lock().unwrap().push(index));
    let press = |key| {
        press(&window, key);
        slint::platform::update_timers_and_animations();
    };
    let name = format!("package-{}.", PACKAGES - 1);
    let rows = || ElementHandle::find_by_element_type_name(&window, "OldRow").collect::<Vec<_>>();
    let last = || {
        rows()
            .into_iter()
            .find(|row| row.accessible_label().unwrap().contains(&name))
    };
    for _ in 0..STOPS {
        press(slint::platform::Key::Tab);
        press(slint::platform::Key::End);
        if last().is_some() {
            break;
        }
    }
    press(slint::platform::Key::Space);
    assert_eq!(*ticked.lock().unwrap(), [PACKAGES - 1]);
    let laid_out = rows().len();
    assert!(laid_out < 20, "{laid_out} lines laid out");
    let view = ElementHandle::find_by_element_id(&window, "OldVersionsView::view")
        .next()
        .unwrap();
    let (top, end) = (
        view.absolute_position().y,
        view.absolute_position().y + view.size().height,
    );
    let last = last().expect("laid out");
    let place = last.absolute_position().y;
    assert!(
        place >= top - 1.0 && place + last.size().height <= end + 1.0,
        "{place} within {top}, {end}"
    );
    crate::keyboard_list::KeyboardList {
        window: &window,
        view: "PackageLines::view",
        lines: usize::try_from(PACKAGES).unwrap(),
        words: &|line| format!("package-{line}."),
    }
    .says_the_place_of_each_line();
}

#[test]
fn each_reason_to_keep_a_kernel_has_its_words() {
    let (window, _) = on_page(inert(), writable());
    let kept = |reason| ui::KeptKernelLine {
        name: "6.17".into(),
        reason,
        needed_by: "linux-image-oem-24.04".into(),
    };
    tab(&window).set_kernels(ModelRc::from([kernel_line(&OldKernel {
        version: "6.8".to_owned(),
        shown: "6.8".to_owned(),
        packages: Vec::new(),
        bytes: 1,
    })]));
    tab(&window).set_kept_kernels(ModelRc::from(
        [
            ui::KeptReason::Fallback,
            ui::KeptReason::Held,
            ui::KeptReason::Needed,
        ]
        .map(kept),
    ));
    assert_eq!(
        row_labels(&window, "KeptRow"),
        [
            "Noyau 6.17, de secours, gardé",
            "Noyau 6.17, retenu, gardé",
            "Noyau 6.17, demandé par linux-image-oem-24.04, gardé"
        ]
    );
}

#[test]
fn without_an_old_kernel_the_card_is_absent_though_some_are_kept() {
    if confined() {
        return;
    }
    let computer = Computer::new();
    for old in OLD {
        computer.gone(&image(old));
    }
    let shown = Shown::new(&computer);
    assert_eq!(shown.tab().get_kept_kernels().row_count(), 2);
    assert!(!shown.shows("Anciens noyaux"));
    assert!(shown.shows("Paquets devenus inutiles"));
}

#[test]
fn why_the_packages_were_not_looked_for_is_said() {
    let (window, _) = on_page(inert(), writable());
    assert!(shows(&window, "Aucune ancienne version à retirer"));
    for (debs, words) in [
        (
            ui::OldDebs::Unread,
            "Les paquets devenus inutiles n'ont pas pu être cherchés.",
        ),
        (
            ui::OldDebs::Interrupted,
            "Une installation précédente a été interrompue.",
        ),
        (
            ui::OldDebs::Busy,
            "Une autre installation est en cours. Réessayez dans un moment.",
        ),
    ] {
        tab(&window).set_debs(debs);
        assert!(
            crate::cleaner::tests::labels_read(&window)
                .iter()
                .any(|label| label.starts_with(words)),
            "{words}"
        );
        assert!(
            !shows(&window, "Aucune ancienne version à retirer"),
            "not known"
        );
    }
}

#[test]
fn the_check_runs_before_anything_is_shown_and_cancel_asks_nothing() {
    // Catches a question asked before the look at the packages, a yes given
    // meanwhile, and a look that comes back once cancelled.
    if confined() {
        return;
    }
    let computer = Computer::new();
    let shown = Shown::new(&computer);
    shown.toggle(LARGE);
    let release = computer.hold();
    button(&shown.window, "Retirer la sélection").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    assert_eq!(shown.tab().get_ask(), ui::OldAsk::Checking);
    assert_eq!(shown.going(), []);
    assert!(!shown.shows("Retirer un élément ?"));
    shown.tab().invoke_confirm();
    assert_eq!(Computer::times(&computer.removals), 0);
    assert!(!asking(&shown.window), "a yes to nothing shown closes");

    button(&shown.window, "Retirer la sélection").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    assert!(shown.closes_by_return(), "« Annuler » has the keyboard");
    release.send(()).unwrap();
    release.send(()).unwrap();
    for _ in 0..10 {
        read_once();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!asking(&shown.window));
    assert_eq!(Computer::times(&computer.removals), 0);
    assert_eq!(shown.tab().get_checked_count(), 1, "still checked");
}

#[test]
fn every_package_that_goes_is_named_those_not_checked_marked() {
    if confined() {
        return;
    }
    let computer = Computer::new();
    computer.goes_too.lock().unwrap().push(MIDDLE.to_owned());
    let shown = Shown::new(&computer);
    for name in [SMALL, LARGE, OLD[0]] {
        shown.toggle(name);
    }
    shown.ask();
    assert_eq!(shown.tab().get_ask(), ui::OldAsk::Ready);
    assert_eq!(
        shown.going(),
        named(&[
            (OLD[0], false),
            (LARGE, false),
            (SMALL, false),
            (MIDDLE, true)
        ])
    );
    assert!(shown.shows("Retirer 4 éléments ?"));
    assert!(shown.shows("En dépend"));
    assert!(shown.shows("1 paquet"));
    assert!(shown.shows("Un logiciel installé à la main peut encore en avoir besoin."));
    assert!(shown.closes_by_return(), "« Annuler » has the keyboard");
}

#[test]
fn a_kernel_alone_says_nothing_of_software_installed_by_hand() {
    if confined() {
        return;
    }
    let shown = Shown::new(&Computer::new());
    shown.toggle(OLD[0]);
    shown.ask();
    assert!(shown.shows("Retirer un élément ?"));
    assert!(!shown.shows("Un logiciel installé à la main peut encore en avoir besoin."));
}

/// Breaks a computer once its packages were shown.
type Breaks = fn(&Computer);

#[test]
fn each_refusal_has_its_words_and_only_closes() {
    if confined() {
        return;
    }
    let unfinished: Breaks = |computer| {
        computer.half_installed("linux-virtual");
        *computer.simulation_fails.lock().unwrap() = Some(PackageKitError::NotOnlyRemoving {
            packages: Vec::new(),
        });
    };
    let cases: [(&str, Breaks, ui::OldAsk, &'static [&str]); 6] = [
        (
            LARGE,
            |computer| {
                computer.goes_too.lock().unwrap().push(image(RUNNING));
            },
            ui::OldAsk::Refused,
            &[
                "Le système retirerait aussi des paquets utiles.",
                "Rien n'a été modifié.",
                "linux-image-7.0.0-48-generic",
            ],
        ),
        (
            LARGE,
            unfinished,
            ui::OldAsk::Unfinished,
            &[
                "Une installation est restée inachevée.",
                "Lancez cette commande dans un terminal :",
            ],
        ),
        (
            OLD[0],
            unfinished,
            ui::OldAsk::Unfinished,
            &[
                "Lancez cette commande dans un terminal. Elle retire les noyaux cochés, puis termine l'installation :",
            ],
        ),
        (
            LARGE,
            |computer| *computer.activity.lock().unwrap() = Activity::CutShort,
            ui::OldAsk::Interrupted,
            &[
                "Une installation précédente a été interrompue. Elle doit être terminée avant toute autre : lancez « sudo dpkg --configure -a » dans un terminal.",
            ],
        ),
        (
            LARGE,
            |computer| *computer.activity.lock().unwrap() = Activity::AtWork,
            ui::OldAsk::Busy,
            &["Une autre installation est en cours. Réessayez dans un moment."],
        ),
        (
            LARGE,
            |computer| {
                *computer.simulation_fails.lock().unwrap() =
                    Some(PackageKitError::Ended { exit: 2 });
            },
            ui::OldAsk::Failed,
            &[
                "Les paquets n'ont pas pu être vérifiés. Rien n'a été modifié. Le détail est dans le journal.",
            ],
        ),
    ];
    for (asked, breaks, ask, words) in cases {
        apart(move || {
            let computer = Computer::new();
            let shown = Shown::new(&computer);
            shown.toggle(asked);
            breaks(&computer);
            shown.ask();
            assert_eq!(shown.tab().get_ask(), ask);
            for words in words {
                assert!(shown.shows(words), "{ask:?}: {words}");
            }
            assert_eq!(crate::cleaner::tests::buttons(&shown.window, "Retirer"), 0);
            if ask == ui::OldAsk::Unfinished {
                let repair = "sudo apt --fix-broken install";
                let expected = if asked == LARGE {
                    repair.to_owned()
                } else {
                    format!("sudo dpkg --remove {} && {repair}", image(OLD[0]))
                };
                assert_eq!(shown.tab().get_repair_command(), expected.as_str());
            }
            button(&shown.window, "Fermer");
            assert!(shown.closes_by_return(), "{ask:?}: « Fermer » has it");
            assert_eq!(Computer::times(&computer.removals), 0, "{ask:?}");
            assert!(shown.history().is_empty(), "{ask:?}");
        });
    }
}

#[test]
fn a_list_that_changed_is_asked_again_and_nothing_went() {
    // Catches a removal of more than what was shown, and one of the snaps
    // while the packages wait for a second yes.
    if confined() {
        return;
    }
    let computer = Computer::new();
    let shown = Shown::new(&computer);
    shown.toggle(LARGE);
    shown.toggle("248");
    shown.ask();
    assert_eq!(shown.going().len(), 2);
    computer.goes_too.lock().unwrap().push(MIDDLE.to_owned());
    shown.confirm();
    assert_eq!(Computer::times(&computer.removals), 0);
    assert!(shown.snaps.asked.lock().unwrap().is_empty());
    assert_eq!(shown.tab().get_ask(), ui::OldAsk::Ready);
    assert_eq!(shown.tab().get_outcome(), ui::OldOutcome::None);
    assert_eq!(
        shown.going(),
        named(&[(LARGE, false), (MIDDLE, true), ("Android Studio", false)])
    );
    shown.confirm();
    assert_eq!(Computer::times(&computer.removals), 1);
    assert_eq!(shown.snaps.asked.lock().unwrap().len(), 1);
    assert_eq!(shown.tab().get_outcome(), ui::OldOutcome::Done);
}

#[test]
fn nothing_left_closes_the_dialog_and_says_nothing_went() {
    if confined() {
        return;
    }
    for gone_after_the_question in [false, true] {
        apart(move || {
            let computer = Computer::new();
            let shown = Shown::new(&computer);
            shown.toggle(LARGE);
            let searches = shown.snaps.searches();
            if gone_after_the_question {
                shown.ask();
                computer.gone(LARGE);
                shown.confirm();
            } else {
                computer.gone(LARGE);
                shown.ask();
            }
            assert!(!asking(&shown.window));
            read_until(&shown.window, |_| shown.snaps.searches() > searches);
            settled(&shown.window);
            assert!(shown.shows("Rien n'a été retiré. Le détail est dans le journal."));
            assert_eq!(shown.tab().get_packages().row_count(), 2, "read again");
            assert_eq!(Computer::times(&computer.removals), 0);
        });
    }
}

#[test]
fn nothing_left_but_snaps_asks_for_them_alone() {
    if confined() {
        return;
    }
    for gone_after_the_question in [false, true] {
        apart(move || {
            let computer = Computer::new();
            let shown = Shown::new(&computer);
            shown.toggle(LARGE);
            shown.toggle("248");
            if gone_after_the_question {
                shown.ask();
                computer.gone(LARGE);
                shown.confirm();
                assert!(shown.snaps.asked.lock().unwrap().is_empty());
            } else {
                computer.gone(LARGE);
                shown.ask();
            }
            assert_eq!(shown.tab().get_ask(), ui::OldAsk::Ready);
            assert_eq!(shown.going(), named(&[("Android Studio", false)]));
            shown.confirm();
            assert_eq!(shown.snaps.asked.lock().unwrap()[0].len(), 1);
            assert_eq!(Computer::times(&computer.removals), 0);
        });
    }
}

#[test]
fn snaps_alone_open_the_dialog_without_a_check() {
    if confined() {
        return;
    }
    let computer = Computer::new();
    let shown = Shown::new(&computer);
    shown.toggle("248");
    shown.tab().invoke_retire();
    assert_eq!(shown.tab().get_ask(), ui::OldAsk::Ready);
    assert_eq!(Computer::times(&computer.simulations), 0);
}

#[test]
fn a_removal_writes_a_line_for_each_kernel_and_one_for_the_packages() {
    // Catches the packages that went with those asked left out of the
    // history, and one line for each of them.
    if confined() {
        return;
    }
    let computer = Computer::new();
    computer.goes_too.lock().unwrap().push(MIDDLE.to_owned());
    let shown = Shown::new(&computer);
    for name in [OLD[0], OLD[1], LARGE, "248"] {
        shown.toggle(name);
    }
    shown.ask();
    shown.confirm();
    let lines: Vec<(UninstallPart, String, usize)> = shown
        .history()
        .into_iter()
        .map(|line| (line.part, line.name, line.packages.len()))
        .collect();
    assert_eq!(
        lines,
        [
            (UninstallPart::OldKernel, OLD[0].to_owned(), 1),
            (UninstallPart::OldKernel, OLD[1].to_owned(), 1),
            (UninstallPart::UnneededPackage, LARGE.to_owned(), 2),
            (
                UninstallPart::OldVersion,
                "Android Studio v248".to_owned(),
                1
            ),
        ]
    );
    assert!(shown.shows("4 éléments retirés."), "those checked");
    assert_eq!(shown.tab().get_kernels().row_count(), 0, "read again");
    assert_eq!(shown.tab().get_checked_count(), 0);
}

#[test]
fn a_removal_cut_halfway_is_not_said_to_have_removed_nothing() {
    if confined() {
        return;
    }
    let modules = format!("linux-modules-{}-generic", OLD[0]);
    let computer = Computer::new();
    computer.installed([(modules.clone(), 10)]);
    computer.stays.lock().unwrap().push(modules);
    let shown = Shown::new(&computer);
    shown.toggle(OLD[0]);
    shown.ask();
    shown.confirm();
    assert_eq!(shown.tab().get_outcome(), ui::OldOutcome::Interrupted);
    assert!(shown.history().is_empty(), "the kernel is not gone");
}

#[test]
fn the_packages_gone_before_a_cut_are_in_the_history() {
    if confined() {
        return;
    }
    let computer = Computer::new();
    computer.stays.lock().unwrap().push(MIDDLE.to_owned());
    let shown = Shown::new(&computer);
    shown.toggle(LARGE);
    shown.toggle(MIDDLE);
    shown.ask();
    shown.confirm();
    assert_eq!(shown.tab().get_outcome(), ui::OldOutcome::Interrupted);
    assert_eq!(shown.history().len(), 1);
    assert_eq!(shown.history()[0].packages, [LARGE]);
}

#[test]
fn a_refusal_after_the_yes_removes_nothing_the_snaps_included() {
    if confined() {
        return;
    }
    let computer = Computer::new();
    let shown = Shown::new(&computer);
    shown.toggle(LARGE);
    shown.toggle("248");
    shown.ask();
    *computer.activity.lock().unwrap() = Activity::AtWork;
    shown.confirm();
    assert_eq!(shown.tab().get_ask(), ui::OldAsk::Busy);
    assert_eq!(Computer::times(&computer.removals), 0);
    assert!(shown.snaps.asked.lock().unwrap().is_empty());
    assert_eq!(shown.history(), []);
}

#[test]
fn the_keyboard_scrolls_all_that_goes_before_the_yes() {
    // Catches a yes given by the keyboard with lines never seen.
    use i_slint_backend_testing::ElementHandle;

    const LINES: i32 = 30;
    let (window, _) = on_page(inert(), writable());
    let going: Vec<_> = (0..LINES)
        .map(|index| ui::OldVersionLine {
            index,
            kind: ui::OldCardKind::Packages,
            name: format!("package-{index}.").into(),
            ..ui::OldVersionLine::default()
        })
        .collect();
    tab(&window).set_going(ModelRc::new(VecModel::from(going)));
    tab(&window).set_ask(ui::OldAsk::Ready);
    let last = format!("package-{}.", LINES - 1);
    let press = |key| {
        press(&window, key);
        slint::platform::update_timers_and_animations();
    };
    slint::platform::update_timers_and_animations();
    let list_end = || {
        let shown = ElementHandle::find_by_element_type_name(&window, "Sunken")
            .next()
            .unwrap();
        shown.absolute_position().y + shown.size().height
    };
    let shows_last = || {
        ElementHandle::find_by_accessible_label(&window, &last)
            .any(|line| line.absolute_position().y + line.size().height <= list_end() + 1.0)
    };
    assert!(!shows_last());
    // « Annuler » has it first; the list comes before it.
    press(slint::platform::Key::Backtab);
    press(slint::platform::Key::End);
    assert!(shows_last());
}

#[test]
fn the_rights_refused_for_the_packages_leave_the_snaps_asked() {
    if confined() {
        return;
    }
    let computer = Computer::new();
    *computer.removal_fails.lock().unwrap() = Some(failed(error_code::NOT_AUTHORIZED));
    let shown = Shown::new(&computer);
    shown.toggle(LARGE);
    shown.toggle("248");
    shown.ask();
    shown.confirm();
    assert_eq!(shown.tab().get_outcome(), ui::OldOutcome::Partly);
    assert_eq!(shown.tab().get_removed(), 1);
    assert_eq!(shown.tab().get_kept(), 1);
}

#[test]
fn the_room_is_said_once() {
    // Catches two sums for the same moment.
    if confined() {
        return;
    }
    let shown = Shown::new(&Computer::new());
    shown.toggle(LARGE);
    shown.ask();
    let large = 128 * 1024;
    assert!(shown.tab().get_has_freed());
    assert_eq!(shown.tab().get_freed(), crate::shown::size(large));
    assert!(!shown.tab().get_has_now());
    shown.tab().invoke_cancel();
    shown.toggle("248");
    shown.ask();
    assert!(!shown.tab().get_has_freed());
    assert_eq!(
        shown.tab().get_checked_now(),
        crate::shown::size(large + 8192)
    );
}

#[test]
fn what_the_system_took_too_is_said() {
    if confined() {
        return;
    }
    let computer = Computer::new();
    computer.unseen.lock().unwrap().push(SMALL.to_owned());
    let shown = Shown::new(&computer);
    shown.toggle(LARGE);
    shown.ask();
    shown.confirm();
    assert!(shown.shows("Un élément retiré. Le système a aussi retiré : python3-lxml."));
    assert_eq!(shown.history()[0].packages, [LARGE, SMALL]);
}

#[test]
fn a_removal_that_waits_its_turn_says_so() {
    if confined() {
        return;
    }
    let waits = "Une autre installation est en cours : Okapi attend son tour.";
    let computer = Computer::new();
    let shown = Shown::new(&computer);
    shown.toggle(LARGE);
    shown.ask();
    let release = computer.hold();
    button(&shown.window, "Retirer").invoke_accessible_default_action();
    // The look made again, then the removal.
    release.send(()).unwrap();
    read_until(&shown.window, |window| tab(window).get_waiting());
    assert!(shown.shows(waits));
    release.send(()).unwrap();
    settled(&shown.window);
    assert!(!shown.tab().get_waiting());
    assert!(!shown.shows(waits));
}

#[test]
fn closing_follows_a_removal_of_packages_past_its_wait() {
    // Catches a removal left at its first word, that it waits its turn.
    if confined() {
        return;
    }
    let computer = Computer::new();
    let shown = Shown::new(&computer);
    shown.toggle(LARGE);
    shown.ask();
    let release = computer.hold();
    shown.tab().invoke_confirm();
    let later = std::thread::spawn(move || {
        release.send(()).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        release.send(()).unwrap();
    });
    shown.screen.shut_down();
    shown.screen.wait_for_old_versions();
    assert_eq!(shown.history().len(), 1);
    later.join().unwrap();
}
