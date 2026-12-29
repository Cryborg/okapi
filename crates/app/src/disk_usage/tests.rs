//! The disk usage screen in a window: a sandbox's home folder analyzed, its
//! folders browsed with the mouse and the keyboard, the file manager asked
//! through a stand-in.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::rc::Rc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use i_slint_backend_testing::ElementHandle;
use okapi_platform::{Device, Mount, MountClass};
use okapi_tools::monitor::{Command, Sample, Source, Space, Unavailable, VolumeName, VolumeSpace};
use slint::Model as _;

use super::*;
use crate::cleaner::Seams;
use crate::cleaner::tests::{SIDEBAR_STOPS, button, seams_never_scanning, shows};
use crate::dashboard::tests::{GB, Sampler, known, noting, silent, take_in};

/// How long a test waits for an analysis: a fault fails, it never hangs.
const WAIT: Duration = Duration::from_secs(20);

/// `length` bytes no filesystem compresses: sizes on disk stay apart.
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

/// A home folder with a large folder, a small one, and a file.
fn home() -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    fs::create_dir_all(home.path().join("large/inner")).unwrap();
    fs::write(home.path().join("large/inner/data"), noise(1_000_000)).unwrap();
    fs::create_dir(home.path().join("small")).unwrap();
    fs::write(home.path().join("small/data"), noise(10_000)).unwrap();
    fs::write(home.path().join("note"), noise(50_000)).unwrap();
    home
}

fn root(home: &tempfile::TempDir) -> PathBuf {
    home.path().canonicalize().unwrap()
}

/// How the file manager answers: opened or not.
type Answer = Box<dyn FnOnce(bool)>;

/// What the file manager stand-in is asked, and its answers held until the
/// test gives them.
#[derive(Default)]
struct FileManager {
    asked: RefCell<Vec<OpenRequest>>,
    answers: RefCell<Vec<Answer>>,
}

impl FileManager {
    /// Answers the last call.
    fn answer(&self, opened: bool) {
        let answer = self.answers.borrow_mut().pop().unwrap();
        answer(opened);
    }

    /// Answers the first call not answered yet.
    fn answer_oldest(&self, opened: bool) {
        let answer = self.answers.borrow_mut().remove(0);
        answer(opened);
    }
}

/// Seams of a screen analyzing `home`, its caches in `large`, the file
/// manager `manager` (answering at once when `at_once`), the mounts
/// `mounts`.
fn seams_with(
    home: &tempfile::TempDir,
    manager: &Rc<FileManager>,
    at_once: bool,
    mounts: &Rc<RefCell<Option<MountList>>>,
) -> Seams {
    let manager = Rc::clone(manager);
    let mounts = Rc::clone(mounts);
    Seams {
        disk: DiskSeams {
            home: Some(root(home)),
            cache: Some(root(home).join("large")),
            mounts: Rc::new(move || mounts.borrow().clone()),
            open: Rc::new(move |request, done| {
                manager.asked.borrow_mut().push(request.clone());
                if at_once {
                    done(true);
                } else {
                    manager.answers.borrow_mut().push(done);
                }
            }),
            files: Arc::new(UsageScan::files),
            now: Timestamp::now,
            threads: NonZeroUsize::MIN,
        },
        ..seams_never_scanning()
    }
}

/// Seams of a screen analyzing `home`, the file manager answering at once.
fn seams(home: &tempfile::TempDir, manager: &Rc<FileManager>) -> Seams {
    seams_with(home, manager, true, &Rc::new(RefCell::new(None)))
}

/// The window on the disk usage screen.
fn on_disk(seams: Seams) -> (ui::AppWindow, Sampler) {
    let (home, sampler) = noting(None);
    let crate::Screens { window, .. } = crate::wide_window(seams, home, Language::French);
    button(&window, "Espace disque").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    (window, sampler)
}

fn disk(window: &ui::AppWindow) -> ui::DiskUsage<'_> {
    window.global::<ui::DiskUsage>()
}

fn step(window: &ui::AppWindow) -> ui::DiskStep {
    disk(window).get_step()
}

fn read_once() {
    i_slint_backend_testing::mock_elapsed_time(READ_EVERY);
    slint::platform::update_timers_and_animations();
}

/// The screen's readings, until `done`.
fn read_until(window: &ui::AppWindow, done: impl Fn(&ui::AppWindow) -> bool) {
    let started = Instant::now();
    while !done(window) {
        assert!(
            started.elapsed() < WAIT,
            "never done: {:?}, {:?}",
            step(window),
            names(window)
        );
        read_once();
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn lines(window: &ui::AppWindow) -> Vec<ui::DiskLine> {
    disk(window).get_lines().iter().collect()
}

/// The names of the lines shown, in their order.
fn names(window: &ui::AppWindow) -> Vec<String> {
    lines(window)
        .iter()
        .map(|line| line.name.to_string())
        .collect()
}

fn index_of(window: &ui::AppWindow, name: &str) -> i32 {
    let index = names(window)
        .iter()
        .position(|shown| shown == name)
        .unwrap_or_else(|| panic!("no line {name}"));
    shown(index)
}

/// Analyzed whole, its files read.
fn analyzed(window: &ui::AppWindow) {
    button(window, "Analyser").invoke_accessible_default_action();
    // Drawn before its first reading, as on screen: the page has to see the
    // analysis run to give the focus to the list once it ends.
    i_slint_backend_testing::mock_elapsed_time(Duration::ZERO);
    read_until(window, |window| {
        step(window) == ui::DiskStep::Result && names(window).contains(&"note".to_owned())
    });
}

fn send_volumes(sampler: &Sampler, volumes: Result<Vec<Volume>, Unavailable>) {
    sampler
        .sink
        .as_ref()
        .unwrap()
        .send(Sample::Volumes(volumes))
        .unwrap();
    take_in();
}

fn volume(name: &str, kind: VolumeKind, space: VolumeSpace) -> Volume {
    Volume {
        name: VolumeName::Source(name.to_owned()),
        mount_point: PathBuf::from(format!("/media/{name}")),
        filesystem: "ext4".to_owned(),
        kind,
        space,
    }
}

const SPACE: VolumeSpace = VolumeSpace::Known(Space {
    total: 64 * GB,
    available: 32 * GB,
    used: 32 * GB,
});

#[test]
fn the_sidebar_leads_to_the_start_and_the_volumes_read() {
    let home = home();
    let manager = Rc::default();
    let (window, sampler) = on_disk(seams(&home, &manager));
    assert!(shows(&window, "Dossier personnel"));
    assert_eq!(disk(&window).get_volumes_state(), ui::DiskVolumes::Reading);
    assert!(
        sampler.commands.borrow().ends_with(&[
            Command::Watch(BTreeSet::from([Source::Volumes])),
            Command::Resume
        ]),
        "the volumes read alone, at once: {:?}",
        sampler.commands.borrow()
    );
    let failed = Unavailable {
        kind: std::io::ErrorKind::PermissionDenied,
        code: None,
    };
    send_volumes(
        &sampler,
        Ok(vec![
            volume("share", VolumeKind::Network, SPACE),
            volume("lost", VolumeKind::Local, VolumeSpace::NotResponding),
            volume("broken", VolumeKind::Local, VolumeSpace::Failed(failed)),
            volume("usb", VolumeKind::Removable, SPACE),
            known(VolumeName::System, 39 * GB, 198 * GB),
            silent("nas:/photos", VolumeSpace::NotResponding),
        ]),
    );
    read_until(&window, |window| {
        disk(window).get_volumes_state() == ui::DiskVolumes::Ready
    });
    let offered: Vec<String> = disk(&window)
        .get_volumes()
        .iter()
        .map(|volume| volume.mount_point.to_string())
        .collect();
    assert_eq!(
        offered,
        ["/media/usb", "/okapi-test"],
        "a share, or a disk of unknown space, never offered"
    );
    assert!(shows(&window, "Système"));
    send_volumes(&sampler, Err(failed));
    read_once();
    assert_eq!(
        disk(&window).get_volumes_state(),
        ui::DiskVolumes::Unavailable
    );
    assert_eq!(disk(&window).get_volumes().row_count(), 0);
}

#[test]
fn many_disks_scroll_and_leave_the_button_in_view() {
    const HEIGHT: u16 = 800;
    let home = home();
    let manager = Rc::default();
    let (window, sampler) = on_disk(seams(&home, &manager));
    window
        .window()
        .set_size(slint::PhysicalSize::new(1280, u32::from(HEIGHT)));
    send_volumes(
        &sampler,
        Ok((0..12)
            .map(|index| volume(&format!("disk{index}"), VolumeKind::Local, SPACE))
            .collect()),
    );
    read_until(&window, |window| {
        disk(window).get_volumes().row_count() == 12
    });
    // Top and bottom.
    let edges = |name: &str| {
        let element = ElementHandle::find_by_accessible_label(&window, name)
            .next()
            .unwrap();
        let top = element.absolute_position().y;
        (top, top + element.size().height)
    };
    assert!(edges("Analyser").1 <= f32::from(HEIGHT));
    assert!(
        !shows(&window, "disk11"),
        "more disks than the window holds"
    );
    // Past the sidebar, the home folder then each disk.
    for _ in 0..SIDEBAR_STOPS + 1 + 12 {
        press(&window, slint::platform::Key::Tab);
    }
    let (top, bottom) = edges("disk11");
    assert!(top >= 0.0 && bottom <= edges("Analyser").0, "scrolled to");
    assert!(edges("Analyser").1 <= f32::from(HEIGHT));
}

#[test]
fn volumes_that_never_come_are_said_unreadable() {
    let home = home();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    for _ in 1..VOLUMES_READINGS - 1 {
        read_once();
    }
    assert_eq!(disk(&window).get_volumes_state(), ui::DiskVolumes::Reading);
    read_once();
    assert_eq!(
        disk(&window).get_volumes_state(),
        ui::DiskVolumes::Unavailable
    );
}

#[test]
fn the_home_folder_is_analyzed_its_lines_largest_first() {
    let home = home();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    analyzed(&window);
    assert_eq!(names(&window), ["large", "note", "small"]);
    assert_eq!(disk(&window).get_phase(), ui::DiskPhase::Complete);
    assert_eq!(disk(&window).get_trail().row_count(), 1);
    assert!(!shows(&window, "Que voulez-vous analyser ?"));
    let shown_lines = lines(&window);
    let first = &shown_lines[0];
    assert!(
        first.percent > 50 && first.percent < 100,
        "of the folder, not of the largest: {}",
        first.percent
    );
    assert!((first.bar - 1.0).abs() < f32::EPSILON, "the largest fills");
    assert!(shown_lines[1].bar < 1.0 && shown_lines[1].bar > shown_lines[2].bar);
    // What a screen reader says of a line: its name, size, share, kind.
    let spoken = ElementHandle::find_by_element_type_name(&window, "Row")
        .filter_map(|row| row.accessible_label())
        .map(|label| label.to_string())
        .find(|label| label.starts_with("large, "))
        .unwrap();
    let parts: Vec<&str> = spoken.split(", ").collect();
    assert_eq!(parts.len(), 4, "{spoken}");
    assert_eq!(parts[2], format!("{} %", first.percent), "{spoken}");
    assert_eq!(parts[3], "dossier", "{spoken}");
    // Nothing here deletes, the panel open.
    disk(&window).invoke_choose(0);
    let buttons: Vec<String> = ElementHandle::find_by_element_type_name(&window, "ActionButton")
        .chain(ElementHandle::find_by_element_type_name(
            &window,
            "IconButton",
        ))
        .filter_map(|element| element.accessible_label())
        .map(|label| label.to_lowercase())
        .collect();
    assert!(buttons.contains(&"ouvrir dans le gestionnaire de fichiers".to_owned()));
    for word in ["supprim", "effac", "vider", "corbeille", "nettoyer"] {
        assert!(
            buttons.iter().all(|label| !label.contains(word)),
            "{word}: {buttons:?}"
        );
    }
}

#[test]
fn folders_are_entered_and_left_with_their_files_and_the_trail() {
    let home = home();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    analyzed(&window);
    disk(&window).invoke_enter(index_of(&window, "small"));
    read_until(&window, |window| names(window) == ["data"]);
    assert_eq!(trail(&window), ["", "small"]);
    disk(&window).invoke_up();
    read_until(&window, |window| names(window).len() == 3);
    let current = usize::try_from(disk(&window).get_current()).unwrap();
    assert_eq!(names(&window)[current], "small", "back on the folder left");
    disk(&window).invoke_enter(index_of(&window, "large"));
    read_until(&window, |window| names(window) == ["inner"]);
    disk(&window).invoke_enter(0);
    read_until(&window, |window| names(window) == ["data"]);
    assert_eq!(disk(&window).get_trail().row_count(), 3);
    disk(&window).invoke_go_to(1);
    read_until(&window, |window| names(window) == ["inner"]);
    assert_eq!(disk(&window).get_trail().row_count(), 2);
    disk(&window).invoke_go_to(0);
    read_until(&window, |window| names(window).len() == 3);
    assert_eq!(disk(&window).get_trail().row_count(), 1);
}

#[test]
fn back_and_forward_go_through_the_folders_then_the_screens() {
    let home = home();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    inner_shown(&window);
    window.invoke_back();
    assert_eq!(trail(&window), ["", "large"]);
    window.invoke_back();
    assert_eq!(trail(&window), [""]);
    let current = usize::try_from(disk(&window).get_current()).unwrap();
    assert_eq!(names(&window)[current], "large", "on the folder left");
    window.invoke_forward();
    window.invoke_forward();
    assert_eq!(trail(&window), ["", "large", "inner"]);
    // Up is a move as another: back returns below.
    disk(&window).invoke_up();
    window.invoke_back();
    assert_eq!(trail(&window), ["", "large", "inner"]);
    for _ in 0..3 {
        window.invoke_back();
    }
    assert_eq!(window.get_page(), ui::Page::Home);
}

#[test]
fn back_goes_through_folders_analyzed_again_and_past_one_gone() {
    let home = home();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    inner_shown(&window);
    disk(&window).invoke_go_to(1);
    fs::remove_dir_all(home.path().join("large/inner")).unwrap();
    fs::write(home.path().join("large/left"), noise(10_000)).unwrap();
    disk(&window).invoke_refresh();
    read_until(&window, |window| names(window) == ["left"]);
    window.invoke_back();
    assert_eq!(trail(&window), [""], "past the folder gone");
    window.invoke_forward();
    assert_eq!(trail(&window), ["", "large"]);
}

fn long_folder(level: usize) -> String {
    format!("un dossier au nom vraiment très long, niveau {level}")
}

#[test]
fn a_trail_too_long_keeps_its_root_and_its_last_folders() {
    const DEPTH: usize = 8;
    let home = tempfile::tempdir().unwrap();
    let deepest = (0..DEPTH).fold(home.path().to_path_buf(), |path, level| {
        path.join(long_folder(level))
    });
    fs::create_dir_all(&deepest).unwrap();
    fs::write(deepest.join("data"), noise(1_000)).unwrap();
    fs::write(home.path().join("note"), noise(1_000)).unwrap();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    analyzed(&window);
    for level in 0..DEPTH {
        let name = long_folder(level);
        disk(&window).invoke_enter(index_of(&window, &name));
        read_until(&window, |window| !names(window).contains(&name));
    }
    // The `changed width` handlers run on the next turn of the event loop.
    let resized = |width| {
        window
            .window()
            .set_size(slint::PhysicalSize::new(width, 800));
        read_once();
    };
    // Wide enough for the root and a few folders: those between left out.
    resized(2_400);
    read_until(&window, |window| from_of(window) > 1);
    let from = from_of(&window);
    assert!(from < DEPTH, "some folders kept beside the last: {from}");
    assert!(shows(&window, "Dossiers masqués"));
    assert!(shows(&window, "Dossier personnel"), "the root kept");
    for level in 0..DEPTH {
        // Step `level + 1` of the trail.
        assert_eq!(
            shows(&window, &long_folder(level)),
            level + 1 >= from,
            "{level}"
        );
    }
    // Narrower: the last alone.
    resized(800);
    read_until(&window, |window| from_of(window) == DEPTH);
    assert!(shows(&window, &long_folder(DEPTH - 1)));
    assert!(!shows(&window, &long_folder(DEPTH - 2)));
    // Wide: whole.
    resized(20_000);
    read_until(&window, |window| from_of(window) == 1);
    assert!(!shows(&window, "Dossiers masqués"));
    assert!(shows(&window, &long_folder(0)));
    // Cut again, then back up near the root: the steps gone never count.
    resized(800);
    read_until(&window, |window| from_of(window) == DEPTH);
    disk(&window).invoke_go_to(1);
    read_until(&window, |window| disk(window).get_trail().row_count() == 2);
    read_until(&window, |window| from_of(window) == 1);
    assert!(!shows(&window, "Dossiers masqués"));
    assert!(shows(&window, &long_folder(0)));
}

fn from_of(window: &ui::AppWindow) -> usize {
    usize::try_from(disk(window).get_trail_from()).unwrap()
}

#[test]
fn a_folder_changed_since_the_analysis_says_so() {
    let home = home();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    analyzed(&window);
    fs::remove_dir_all(home.path().join("small")).unwrap();
    disk(&window).invoke_enter(index_of(&window, "small"));
    read_until(&window, |window| {
        disk(window).get_files_state() == ui::DiskFiles::Changed
    });
    disk(&window).invoke_up();
    assert_eq!(disk(&window).get_files_state(), ui::DiskFiles::Listed);
}

/// Analyzed, then back at the top from `small`, the list without the focus:
/// its folders shown at once, its files on their way.
fn back_at_the_top_its_files_coming(window: &ui::AppWindow) {
    analyzed(window);
    disk(window).invoke_enter(index_of(window, "small"));
    read_until(window, |window| names(window) == ["data"]);
    disk(window).invoke_list_focus(false);
    disk(window).invoke_up();
    disk(window).set_current(0);
    assert_eq!(names(window), ["large", "small"]);
}

#[test]
fn a_line_held_keeps_its_rank_when_the_files_come() {
    let home = home();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    back_at_the_top_its_files_coming(&window);
    disk(&window).invoke_point(1);
    read_until(&window, |window| names(window).len() == 3);
    assert_eq!(
        names(&window),
        ["large", "small", "note"],
        "small pointed at"
    );
}

#[test]
fn the_sort_put_off_by_the_pointer_is_made_once_it_leaves() {
    let home = home();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    back_at_the_top_its_files_coming(&window);
    disk(&window).invoke_point(1);
    read_until(&window, |window| names(window).len() == 3);
    assert_eq!(names(&window), ["large", "small", "note"]);
    disk(&window).invoke_point(-1);
    read_once();
    assert_eq!(
        names(&window),
        ["large", "note", "small"],
        "sorted at the next reading, not two seconds later"
    );
}

#[test]
fn a_line_pointed_at_that_cannot_be_held_leaves_the_focus_line_held() {
    let home = home();
    let closed = home.path().join("closed");
    fs::create_dir(&closed).unwrap();
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&closed).is_ok() {
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
        eprintln!("skipped: root reads every folder");
        return;
    }
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    analyzed(&window);
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(names(&window), ["large", "note", "small", "closed"]);
    disk(&window).invoke_list_focus(true);
    disk(&window).invoke_enter(index_of(&window, "small"));
    read_until(&window, |window| names(window) == ["data"]);
    disk(&window).invoke_up();
    assert_eq!(names(&window), ["large", "small", "closed"]);
    // Unreadable, without a size: never held, the focus holds `small`.
    disk(&window).invoke_point(index_of(&window, "closed"));
    read_until(&window, |window| names(window).len() == 4);
    assert_eq!(names(&window), ["large", "small", "note", "closed"]);
}

/// The screen alone on a window, kept: what it holds can be looked at.
fn screen_alone(seams: DiskSeams) -> (ui::AppWindow, DiskUsageScreen) {
    i_slint_backend_testing::init_no_event_loop();
    let window = ui::AppWindow::new().unwrap();
    let screen = DiskUsageScreen::attach(&window, seams, Language::French);
    (window, screen)
}

#[test]
fn a_refusal_at_the_start_lets_the_analysis_running_go() {
    let home = home();
    let manager = Rc::default();
    let (window, screen) = screen_alone(seams(&home, &manager).disk);
    disk(&window).invoke_analyze_home();
    read_until(&window, |window| step(window) != ui::DiskStep::Opening);
    assert!(screen.0.borrow().scan.is_some());
    // « Analyser ce disque » on a line that is no disk offered.
    disk(&window).invoke_analyze_mount(0);
    assert_eq!(step(&window), ui::DiskStep::Start);
    assert_eq!(disk(&window).get_start_refused(), ui::DiskRefusal::Volume);
    assert!(
        screen.0.borrow().scan.is_none(),
        "the analysis given up, stopped"
    );
}

#[test]
fn files_that_never_come_are_given_up_after_their_wait_not_before() {
    let home = home();
    let mut seams = seams(&home, &Rc::default());
    // The files of `small` come only once the test is over.
    let (_over, stuck) = mpsc::channel::<()>();
    let stuck = Mutex::new(stuck);
    seams.disk.files = Arc::new(move |scan: &UsageScan, folder: NodeId| {
        if scan
            .path(folder)
            .is_some_and(|path| path.ends_with("small"))
        {
            let _ = stuck.lock().unwrap().recv();
        }
        scan.files(folder)
    });
    let (window, _sampler) = on_disk(seams);
    analyzed(&window);
    disk(&window).invoke_enter(index_of(&window, "small"));
    for _ in 1..FILES_WAIT.as_millis() / READ_EVERY.as_millis() {
        read_once();
    }
    assert_eq!(
        disk(&window).get_files_state(),
        ui::DiskFiles::Listed,
        "still awaited"
    );
    read_once();
    assert_eq!(
        disk(&window).get_files_state(),
        ui::DiskFiles::Unreadable,
        "given up"
    );
}

#[test]
fn the_line_with_the_focus_keeps_its_rank_and_the_focus_follows_it() {
    let home = home();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    analyzed(&window);
    disk(&window).invoke_list_focus(true);
    disk(&window).invoke_enter(index_of(&window, "small"));
    read_until(&window, |window| names(window) == ["data"]);
    disk(&window).invoke_up();
    assert_eq!(disk(&window).get_current(), 1, "on small, left");
    read_until(&window, |window| names(window).len() == 3);
    assert_eq!(
        names(&window),
        ["large", "small", "note"],
        "small has the focus"
    );
    // Unfocused, the list is sorted again, the focus line followed.
    disk(&window).invoke_list_focus(false);
    disk(&window).invoke_enter(index_of(&window, "small"));
    read_until(&window, |window| names(window) == ["data"]);
    disk(&window).invoke_up();
    read_until(&window, |window| names(window).len() == 3);
    assert_eq!(names(&window), ["large", "note", "small"]);
    assert_eq!(disk(&window).get_current(), 2, "the focus followed small");
}

#[test]
fn the_small_lines_are_gathered_in_others_unfolded_on_enter() {
    let home = home();
    fs::write(home.path().join("tiny1"), b"1").unwrap();
    fs::write(home.path().join("tiny2"), b"2").unwrap();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    analyzed(&window);
    let others = |window: &ui::AppWindow| {
        lines(window)
            .iter()
            .position(|line| line.kind == ui::DiskLineKind::Others)
    };
    read_until(&window, |window| others(window).is_some());
    let at = others(&window).unwrap();
    assert_eq!(lines(&window)[at].count, 2);
    assert_eq!(lines(&window).len(), 4);
    disk(&window).invoke_enter(shown(at));
    let unfolded = lines(&window);
    assert_eq!(unfolded.len(), 6);
    assert!(unfolded[at].expanded);
    assert!(unfolded[at + 1].indented && unfolded[at + 2].indented);
    let mut tiny = vec![
        unfolded[at + 1].name.to_string(),
        unfolded[at + 2].name.to_string(),
    ];
    tiny.sort();
    assert_eq!(tiny, ["tiny1", "tiny2"]);
    disk(&window).invoke_enter(shown(at));
    assert_eq!(lines(&window).len(), 4);
}

/// A mount of `point` on the device `minor`.
fn mount(minor: u32, point: PathBuf) -> Mount {
    Mount {
        id: minor,
        device: Device { major: 8, minor },
        root: PathBuf::from("/"),
        mount_point: point,
        filesystem: "ext4".to_owned(),
        source: format!("/dev/sda{minor}"),
        class: MountClass::Block,
    }
}

/// The analysis of `home` as a volume of `filesystem`, whose disk is
/// mounted there and at `elsewhere`, shown to its end.
fn analyzed_volume(
    home: &tempfile::TempDir,
    filesystem: &str,
    elsewhere: &[&str],
) -> ui::AppWindow {
    let table = std::iter::once(root(home)).chain(elsewhere.iter().map(PathBuf::from));
    let mounts = Rc::new(RefCell::new(Some(MountList {
        mounts: table
            .map(|point| Mount {
                filesystem: filesystem.to_owned(),
                ..mount(1, point)
            })
            .collect(),
        malformed: 0,
    })));
    let (window, sampler) = on_disk(seams_with(home, &Rc::default(), true, &mounts));
    send_volumes(
        &sampler,
        Ok(vec![Volume {
            mount_point: root(home),
            filesystem: filesystem.to_owned(),
            ..volume("home", VolumeKind::Local, RESERVING)
        }]),
    );
    read_until(&window, |window| {
        disk(window).get_volumes_state() == ui::DiskVolumes::Ready
    });
    disk(&window).invoke_analyze_volume(0);
    read_until(&window, |window| {
        step(window) == ui::DiskStep::Result && names(window).contains(&"note".to_owned())
    });
    window
}

/// A volume whose filesystem keeps a reserve: taken, never used nor
/// available.
const RESERVING: VolumeSpace = VolumeSpace::Known(Space {
    total: 1000 * GB,
    available: 300 * GB,
    used: 600 * GB,
});

fn unexplained(window: &ui::AppWindow) -> Option<ui::DiskLine> {
    lines(window)
        .into_iter()
        .find(|line| line.kind == ui::DiskLineKind::Unexplained)
}

#[test]
fn a_volume_mounted_once_tells_the_space_unexplained_at_its_root() {
    let home = home();
    let window = analyzed_volume(&home, "ext4", &[]);
    // What the analysis saw is a few megabytes: under a tenth of a gigabyte.
    let line = unexplained(&window).unwrap();
    assert_eq!(line.size, size(700 * GB - 1));
    assert_eq!(lines(&window).last(), Some(&line));
    assert!(disk(&window).get_volume_bar());
    assert!(disk(&window).get_determinate());
    disk(&window).invoke_enter(index_of(&window, "large"));
    read_until(&window, |window| names(window) == ["inner"]);
    assert_eq!(unexplained(&window), None, "said at the root only");
}

#[test]
fn a_volume_mounted_twice_holds_elsewhere_what_is_not_seen() {
    let window = analyzed_volume(&home(), "ext4", &["/elsewhere"]);
    assert_eq!(unexplained(&window), None);
    assert!(!disk(&window).get_volume_bar());
    assert!(disk(&window).get_determinate());
}

#[test]
fn where_files_share_their_data_no_space_is_unexplained_and_the_progress_is_unknown() {
    let window = analyzed_volume(&home(), "btrfs", &[]);
    assert_eq!(unexplained(&window), None);
    assert!(!disk(&window).get_volume_bar());
    assert!(!disk(&window).get_determinate());
}

#[test]
fn an_analysis_that_opens_shows_no_progress_of_the_one_before() {
    let window = analyzed_volume(&home(), "ext4", &[]);
    disk(&window).invoke_analyze_volume(0);
    assert_eq!(step(&window), ui::DiskStep::Opening);
    assert!(!disk(&window).get_determinate());
    assert!(!disk(&window).get_volume_bar());
}

#[test]
fn stopping_an_analysis_that_opens_waits_for_nothing() {
    let home = home();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    button(&window, "Analyser").invoke_accessible_default_action();
    assert_eq!(step(&window), ui::DiskStep::Opening);
    disk(&window).invoke_stop();
    assert_eq!(step(&window), ui::DiskStep::Start, "nothing waited for");
    // The analysis given up never shows, however late it opens.
    std::thread::sleep(Duration::from_millis(100));
    read_once();
    assert_eq!(step(&window), ui::DiskStep::Start);
}

#[test]
fn the_line_chosen_opens_in_the_file_manager_never_twice_at_once() {
    let home = home();
    std::os::unix::fs::symlink(home.path().join("small"), home.path().join("link")).unwrap();
    let manager: Rc<FileManager> = Rc::default();
    let mounts = Rc::new(RefCell::new(None));
    let (window, _sampler) = on_disk(seams_with(&home, &manager, false, &mounts));
    analyzed(&window);
    read_until(&window, |window| names(window).contains(&"link".to_owned()));
    let identity = |path: &Path| okapi_platform::open_path(path, true).unwrap().1.identity;
    disk(&window).invoke_choose(index_of(&window, "large"));
    let detail = disk(&window).get_detail();
    assert_eq!(detail.name, "large");
    assert!(detail.cache, "a folder of caches is sent to the Cleaner");
    assert!(detail.openable);
    disk(&window).invoke_open_chosen();
    disk(&window).invoke_open_chosen();
    assert_eq!(manager.asked.borrow().len(), 1, "one call at a time");
    assert!(disk(&window).get_opening());
    let request = manager.asked.borrow()[0].clone();
    assert_eq!(request.path, root(&home).join("large"));
    assert!(request.folder);
    assert_eq!(
        request.expected,
        Some(identity(&root(&home).join("large"))),
        "the folder read, checked again"
    );
    manager.answer(true);
    assert!(!disk(&window).get_opening());
    assert!(!disk(&window).get_open_refused());
    // A file is chosen in its folder.
    disk(&window).invoke_choose(index_of(&window, "note"));
    assert!(!disk(&window).get_detail().cache);
    disk(&window).invoke_open_chosen();
    let request = manager.asked.borrow()[1].clone();
    assert!(!request.folder);
    assert_eq!(request.path, root(&home).join("note"));
    assert_eq!(request.expected, None);
    manager.answer(false);
    assert!(disk(&window).get_open_refused(), "a refusal is said");
    disk(&window).invoke_choose(index_of(&window, "small"));
    assert!(!disk(&window).get_open_refused(), "of the line chosen only");
    // A link is never followed: its folder is opened.
    disk(&window).invoke_choose(index_of(&window, "link"));
    disk(&window).invoke_open_chosen();
    let request = manager.asked.borrow()[2].clone();
    assert_eq!(request.path, root(&home));
    assert!(request.folder);
    assert_eq!(request.expected, Some(identity(&root(&home))));
    // A file manager that never answers frees the button, saying nothing
    // it does not know.
    i_slint_backend_testing::mock_elapsed_time(crate::file_manager::OPEN_WAIT);
    slint::platform::update_timers_and_animations();
    assert!(!disk(&window).get_opening());
    assert!(!disk(&window).get_open_refused());
    disk(&window).invoke_open_chosen();
    assert_eq!(manager.asked.borrow().len(), 4, "asked again");
    manager.answer_oldest(false);
    assert!(
        disk(&window).get_opening() && !disk(&window).get_open_refused(),
        "the answer of a call no longer awaited is dropped"
    );
    manager.answer(true);
    assert!(!disk(&window).get_opening());
}

#[test]
fn a_file_manager_refusing_at_once_is_said() {
    let home = home();
    let mut seams = seams(&home, &Rc::default());
    // Refused before any call: a folder replaced, a portal not reached.
    seams.disk.open = Rc::new(|_, done| done(false));
    let (window, _sampler) = on_disk(seams);
    analyzed(&window);
    disk(&window).invoke_choose(index_of(&window, "large"));
    disk(&window).invoke_open_chosen();
    assert!(!disk(&window).get_opening());
    assert!(disk(&window).get_open_refused());
}

#[test]
fn a_folder_that_cannot_be_opened_is_said_on_the_start() {
    let home = home();
    let manager = Rc::default();
    let gone = home.path().join("gone");
    let seams = Seams {
        disk: DiskSeams {
            home: Some(gone),
            ..seams(&home, &manager).disk
        },
        ..seams_never_scanning()
    };
    let (window, _sampler) = on_disk(seams);
    button(&window, "Analyser").invoke_accessible_default_action();
    read_until(&window, |window| step(window) == ui::DiskStep::Start);
    assert_eq!(disk(&window).get_start_refused(), ui::DiskRefusal::Folder);
    assert!(shows(
        &window,
        "Ce dossier n'a pas pu être ouvert : rien n'a été analysé."
    ));
}

#[test]
fn analyzed_again_the_home_folder_shows_what_it_holds_now() {
    let home = home();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    analyzed(&window);
    fs::write(home.path().join("new"), noise(4_000_000)).unwrap();
    disk(&window).invoke_again();
    read_until(&window, |window| {
        step(window) == ui::DiskStep::Result && names(window).contains(&"new".to_owned())
    });
    // The focus the screen gave the list holds nothing.
    assert_eq!(names(&window), ["new", "large", "note", "small"]);
    assert_eq!(disk(&window).get_start_refused(), ui::DiskRefusal::None);
}

fn trail(window: &ui::AppWindow) -> Vec<String> {
    disk(window)
        .get_trail()
        .iter()
        .map(|name| name.to_string())
        .collect()
}

/// Analyzed, then `large/inner` shown.
fn inner_shown(window: &ui::AppWindow) {
    analyzed(window);
    disk(window).invoke_enter(index_of(window, "large"));
    read_until(window, |window| names(window) == ["inner"]);
    disk(window).invoke_enter(0);
    read_until(window, |window| names(window) == ["data"]);
}

#[test]
fn analyzed_again_the_folder_shown_is_reopened_as_it_is_now() {
    let home = home();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    inner_shown(&window);
    fs::write(home.path().join("large/inner/new"), noise(4_000_000)).unwrap();
    disk(&window).invoke_again();
    // As between two readings: the page told it runs, « Arrêter » shown
    // takes the focus.
    slint::platform::update_timers_and_animations();
    button(&window, "Arrêter");
    read_until(&window, |window| {
        step(window) == ui::DiskStep::Result && names(window) == ["new", "data"]
    });
    assert_eq!(trail(&window), ["", "large", "inner"]);
    assert_eq!(disk(&window).get_current(), 0);
    // « Arrêter » gone, the list has the focus.
    press(&window, slint::platform::Key::DownArrow);
    assert_eq!(disk(&window).get_current(), 1);
    press(&window, slint::platform::Key::Backspace);
    read_until(&window, |window| names(window) == ["inner"]);
}

#[test]
fn analyzed_again_a_folder_gone_gives_way_to_the_nearest_above_it() {
    let home = home();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    inner_shown(&window);
    fs::remove_dir_all(home.path().join("large/inner")).unwrap();
    fs::write(home.path().join("large/left"), noise(10_000)).unwrap();
    disk(&window).invoke_again();
    read_until(&window, |window| {
        step(window) == ui::DiskStep::Result && names(window) == ["left"]
    });
    assert_eq!(trail(&window), ["", "large"]);
}

#[test]
fn an_analysis_chosen_on_the_start_shows_its_root() {
    let home = home();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    inner_shown(&window);
    disk(&window).invoke_again();
    disk(&window).invoke_change();
    analyzed(&window);
    assert_eq!(trail(&window), [""]);
}

#[test]
fn the_user_who_moves_first_is_left_where_they_are() {
    let home = home();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    inner_shown(&window);
    disk(&window).invoke_again();
    disk(&window).invoke_list_focus(true);
    read_until(&window, |window| {
        step(window) == ui::DiskStep::Result && names(window).contains(&"note".to_owned())
    });
    assert_eq!(trail(&window), [""]);
}

#[test]
fn a_folder_not_reopened_yet_stays_wanted_until_a_line_is_chosen() {
    let home = home();
    let manager = Rc::default();
    let (window, screen) = screen_alone(seams(&home, &manager).disk);
    let analyzed_at = |expected: &[&str]| {
        read_until(&window, |window| {
            step(window) == ui::DiskStep::Result && !names(window).is_empty()
        });
        assert_eq!(trail(&window), expected);
    };
    disk(&window).invoke_analyze_home();
    analyzed_at(&[""]);
    // As an analysis stopped before it read the folder leaves it.
    let wanted = Some(root(&home).join("large"));
    screen.0.borrow_mut().reopening.clone_from(&wanted);
    disk(&window).invoke_again();
    analyzed_at(&["", "large"]);
    disk(&window).invoke_up();
    screen.0.borrow_mut().reopening = wanted;
    disk(&window).invoke_choose(index_of(&window, "large"));
    disk(&window).invoke_again();
    analyzed_at(&[""]);
}

#[test]
fn a_volume_no_longer_read_is_not_analyzed_again() {
    let home = home();
    let manager = Rc::default();
    let (window, sampler) = on_disk(seams(&home, &manager));
    let mounted = Volume {
        mount_point: root(&home),
        ..volume("home", VolumeKind::Local, SPACE)
    };
    send_volumes(&sampler, Ok(vec![mounted]));
    read_until(&window, |window| {
        disk(window).get_volumes_state() == ui::DiskVolumes::Ready
    });
    disk(&window).invoke_analyze_volume(0);
    read_until(&window, |window| {
        step(window) == ui::DiskStep::Result && names(window).contains(&"note".to_owned())
    });
    // Failing since: still mounted, its space unknown.
    send_volumes(
        &sampler,
        Ok(vec![Volume {
            mount_point: root(&home),
            ..volume("home", VolumeKind::Local, VolumeSpace::NotResponding)
        }]),
    );
    disk(&window).invoke_again();
    assert_eq!(step(&window), ui::DiskStep::Start);
    assert_eq!(disk(&window).get_start_refused(), ui::DiskRefusal::Volume);
    assert_eq!(
        disk(&window).get_volumes().row_count(),
        0,
        "the volumes read again"
    );
}

fn press(window: &ui::AppWindow, key: slint::platform::Key) {
    let text = SharedString::from(key);
    window
        .window()
        .dispatch_event(slint::platform::WindowEvent::KeyPressed { text: text.clone() });
    window
        .window()
        .dispatch_event(slint::platform::WindowEvent::KeyReleased { text });
}

#[test]
fn the_pages_move_the_focus_by_what_the_list_shows() {
    let home = home();
    fs::create_dir(home.path().join("many")).unwrap();
    for index in 0..60 {
        fs::write(
            home.path().join(format!("many/file{index:02}")),
            noise(8_000),
        )
        .unwrap();
    }
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    analyzed(&window);
    disk(&window).invoke_enter(index_of(&window, "many"));
    read_until(&window, |window| names(window).len() == 60);
    press(&window, slint::platform::Key::PageDown);
    let page = disk(&window).get_current();
    assert!(page > 1 && page < 30, "a page of lines: {page}");
    press(&window, slint::platform::Key::PageDown);
    assert_eq!(disk(&window).get_current(), 2 * page);
    press(&window, slint::platform::Key::PageUp);
    assert_eq!(disk(&window).get_current(), page);
    press(&window, slint::platform::Key::PageUp);
    press(&window, slint::platform::Key::PageUp);
    assert_eq!(disk(&window).get_current(), 0, "never above the first");
}

/// Whether the line with the focus shows whole in the list.
fn focus_in_view(window: &ui::AppWindow) -> bool {
    let list = ElementHandle::find_by_element_type_name(window, "Lines")
        .next()
        .unwrap();
    let edges = |element: &ElementHandle| {
        let top = element.absolute_position().y;
        (top, top + element.size().height)
    };
    let (top, bottom) = edges(&list);
    let focused = usize::try_from(disk(window).get_current()).unwrap();
    let name = names(window)[focused].clone();
    ElementHandle::find_by_element_type_name(window, "Row")
        .find(|line| {
            line.accessible_label()
                .is_some_and(|label| label.starts_with(&name))
        })
        .is_some_and(|line| {
            let line = edges(&line);
            line.0 > top - 1.0 && line.1 < bottom + 1.0
        })
}

/// The list of a folder of `count` files, each there under two names: one of
/// the two is counted elsewhere, said below its name.
fn twins_shown(
    home: &tempfile::TempDir,
    manager: &Rc<FileManager>,
    count: usize,
) -> (ui::AppWindow, Sampler) {
    let many = home.path().join("many");
    fs::create_dir(&many).unwrap();
    for index in 0..count {
        let file = many.join(format!("file{index:03}"));
        fs::write(&file, noise(8_000)).unwrap();
        fs::hard_link(&file, many.join(format!("twin{index:03}"))).unwrap();
    }
    let (window, sampler) = on_disk(seams(home, manager));
    analyzed(&window);
    disk(&window).invoke_enter(index_of(&window, "many"));
    read_until(&window, |window| names(window).len() == 2 * count);
    let elsewhere = lines(&window)
        .iter()
        .filter(|line| line.state == ui::DiskLineState::CountedElsewhere)
        .count();
    assert_eq!(elsewhere, count);
    slint::platform::update_timers_and_animations();
    (window, sampler)
}

#[test]
fn the_focus_stays_in_view_among_lines_of_every_state() {
    use slint::platform::Key;

    let home = home();
    let manager = Rc::default();
    let (window, _sampler) = twins_shown(&home, &manager, 20);
    for (key, times, last) in [
        (Key::DownArrow, 39, 39),
        (Key::UpArrow, 39, 0),
        (Key::PageDown, 4, 39),
        (Key::PageUp, 4, 0),
        (Key::End, 1, 39),
        (Key::Home, 1, 0),
    ] {
        for _ in 0..times {
            press(&window, key);
            slint::platform::update_timers_and_animations();
            let current = disk(&window).get_current();
            assert!(focus_in_view(&window), "{key:?}, line {current}");
        }
        assert_eq!(disk(&window).get_current(), last, "{key:?}");
    }
}

#[test]
fn the_focus_comes_back_whole_to_a_list_scrolled_between_two_lines() {
    use slint::platform::{Key, WindowEvent};

    let home = home();
    let manager = Rc::default();
    let (window, _sampler) = twins_shown(&home, &manager, 40);
    let list = ElementHandle::find_by_element_type_name(&window, "Lines")
        .next()
        .unwrap()
        .absolute_position();
    let scroll = |delta_y: f32| {
        window
            .window()
            .dispatch_event(WindowEvent::PointerScrolled {
                position: slint::LogicalPosition::new(list.x + 50.0, list.y + 50.0),
                delta_x: 0.0,
                delta_y,
            });
        i_slint_backend_testing::mock_elapsed_time(Duration::from_secs(1));
        slint::platform::update_timers_and_animations();
        focus_in_view(&window)
    };
    for step in 1_u8..=20 {
        let notch = f32::from(step) * 1.37;
        press(&window, Key::Home);
        assert!(!scroll(-(notch + 100.0)), "scrolled off the first line");
        press(&window, Key::End);
        slint::platform::update_timers_and_animations();
        assert!(focus_in_view(&window), "End after {notch}");
        assert!(!scroll(notch + 1500.0), "scrolled off the last line");
        press(&window, Key::UpArrow);
        slint::platform::update_timers_and_animations();
        assert!(focus_in_view(&window), "Up after {notch}");
    }
}

#[test]
fn a_name_cut_short_is_said_whole_under_the_focus() {
    let home = home();
    let long = "a".repeat(200);
    fs::write(home.path().join(&long), b"1").unwrap();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    analyzed(&window);
    read_until(&window, |window| names(window).contains(&long));
    let tips = || ElementHandle::find_by_element_type_name(&window, "NameTip").count();
    assert_eq!(tips(), 0);
    press(&window, slint::platform::Key::End);
    assert_eq!(names(&window).last(), Some(&long));
    // `changed` handlers run on the next turn of the event loop.
    slint::platform::update_timers_and_animations();
    assert_eq!(tips(), 1, "its name said whole");
    press(&window, slint::platform::Key::Home);
    slint::platform::update_timers_and_animations();
    assert_eq!(tips(), 0, "a name shown whole needs none");
}

#[test]
fn others_says_its_count_in_the_singular_and_the_plural() {
    let home = home();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    disk(&window).set_step(ui::DiskStep::Result);
    let others = |count| ui::DiskLine {
        kind: ui::DiskLineKind::Others,
        has_size: true,
        count,
        ..ui::DiskLine::default()
    };
    disk(&window).set_lines(ModelRc::new(VecModel::from(vec![others(1), others(2)])));
    slint::platform::update_timers_and_animations();
    assert_eq!(
        ElementHandle::find_by_element_id(&window, "Row::below").count(),
        2
    );
    let says = |text: &str| {
        ElementHandle::find_by_element_type_name(&window, "Row")
            .filter_map(|row| row.accessible_label())
            .any(|label| label.contains(text))
    };
    assert!(says("1 élément, moins de 1 % chacun"));
    assert!(says("2 éléments, moins de 1 % chacun"));
    slint::select_bundled_translation("en").unwrap();
    assert!(says("1 item, under 1% each"));
    assert!(says("2 items, under 1% each"));
}

#[test]
fn a_partial_size_is_said_at_least_once_the_analysis_stopped() {
    let home = home();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    disk(&window).set_step(ui::DiskStep::Result);
    let partial = ui::DiskLine {
        kind: ui::DiskLineKind::Folder,
        state: ui::DiskLineState::Partial,
        name: "partiel".into(),
        has_size: true,
        size: ui::Size {
            whole: 1,
            tenths: 0,
            has_tenths: true,
            unit: ui::SizeUnit::Gigabyte,
        },
        ..ui::DiskLine::default()
    };
    disk(&window).set_lines(ModelRc::new(VecModel::from(vec![partial])));
    disk(&window).set_phase(ui::DiskPhase::Running);
    slint::platform::update_timers_and_animations();
    let stopped = "Analyse arrêtée : tailles partielles. Les dossiers pas encore parcourus ne sont pas comptés.";
    // Running: its icon says it grows, no banner.
    assert!(shows(&window, "En cours, la taille va encore grandir"));
    assert!(!shows(&window, stopped));
    disk(&window).set_phase(ui::DiskPhase::Stopped);
    slint::platform::update_timers_and_animations();
    // Stopped: no icon, the banner says it for the screen and « au moins »
    // by its size, read aloud with its line (the size column, read with its
    // line, is no element a test reaches: the snapshot shows it).
    assert!(!shows(&window, "En cours, la taille va encore grandir"));
    assert!(!shows(
        &window,
        "Taille partielle : l'analyse a été arrêtée"
    ));
    assert!(shows(&window, stopped));
    assert!(
        ElementHandle::find_by_element_type_name(&window, "Row")
            .filter_map(|row| row.accessible_label())
            .any(|label| label.starts_with("partiel, au moins 1,0 Go, ")
                && label.contains("Taille partielle : l'analyse a été arrêtée"))
    );
}

#[test]
fn of_the_states_a_hard_link_alone_is_said_below_its_name() {
    let home = home();
    fs::hard_link(home.path().join("note"), home.path().join("twin")).unwrap();
    let closed = home.path().join("closed");
    fs::create_dir(&closed).unwrap();
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&closed).is_ok() {
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
        eprintln!("skipped: root reads every folder");
        return;
    }
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    analyzed(&window);
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
    let shown_lines = lines(&window);
    for state in [
        ui::DiskLineState::CountedElsewhere,
        ui::DiskLineState::Unreadable,
    ] {
        assert!(shown_lines.iter().any(|line| line.state == state));
    }
    let within_rows = |id: &str| ElementHandle::find_by_element_id(&window, id).count();
    assert_eq!(within_rows("Row::below"), 1, "the hard link");
    assert_eq!(within_rows("Row::beside"), 1, "the folder closed");
}

#[test]
fn folders_are_entered_and_left_with_the_keyboard() {
    let home = home();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    analyzed(&window);
    // The list has the focus once the analysis ends.
    press(&window, slint::platform::Key::DownArrow);
    press(&window, slint::platform::Key::DownArrow);
    assert_eq!(names(&window)[2], "small");
    assert_eq!(disk(&window).get_current(), 2);
    press(&window, slint::platform::Key::Return);
    read_until(&window, |window| names(window) == ["data"]);
    press(&window, slint::platform::Key::Backspace);
    read_until(&window, |window| names(window).len() == 3);
    assert_eq!(
        names(&window),
        ["large", "small", "note"],
        "the line the user is on keeps its place"
    );
    assert_eq!(disk(&window).get_current(), 1, "back on the folder left");
    press(&window, slint::platform::Key::Space);
    assert_eq!(
        disk(&window).get_detail().name,
        "small",
        "chosen for the panel"
    );
}

#[test]
fn escape_stops_the_analysis_its_stop_button_focused() {
    let home = home();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    button(&window, "Analyser").invoke_accessible_default_action();
    assert_eq!(step(&window), ui::DiskStep::Opening);
    // Shown, « Arrêter » takes the focus: Escape reaches the page.
    button(&window, "Arrêter");
    press(&window, slint::platform::Key::Escape);
    assert_eq!(step(&window), ui::DiskStep::Start);
}

#[test]
fn the_volume_chosen_stays_chosen_across_a_gap_in_the_readings() {
    let home = home();
    let manager = Rc::default();
    let (window, sampler) = on_disk(seams(&home, &manager));
    let usb = |name: &str| volume(name, VolumeKind::Removable, SPACE);
    send_volumes(&sampler, Ok(vec![usb("a"), usb("b")]));
    read_once();
    disk(&window).set_choice(1);
    // Away and back: the list is read again, not there for a while.
    button(&window, "Accueil").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    button(&window, "Espace disque").invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    assert_eq!(disk(&window).get_volumes_state(), ui::DiskVolumes::Reading);
    assert_eq!(disk(&window).get_choice(), 1, "nothing known to change it");
    send_volumes(&sampler, Ok(vec![usb("b")]));
    read_once();
    assert_eq!(disk(&window).get_choice(), 0, "b, wherever it now is");
    send_volumes(&sampler, Ok(vec![usb("c")]));
    read_once();
    assert_eq!(disk(&window).get_choice(), -1, "gone: the home folder");
}

#[test]
fn a_volume_analyzed_again_is_read_again() {
    let home = home();
    let manager: Rc<FileManager> = Rc::default();
    let mounts = Rc::new(RefCell::new(None));
    let (window, sampler) = on_disk(seams_with(&home, &manager, false, &mounts));
    let mounted = |total| Volume {
        mount_point: root(&home),
        space: VolumeSpace::Known(Space {
            total,
            available: total / 2,
            used: total / 2,
        }),
        ..volume("home", VolumeKind::Local, SPACE)
    };
    send_volumes(
        &sampler,
        Ok(vec![
            volume("a", VolumeKind::Removable, SPACE),
            mounted(64 * GB),
        ]),
    );
    read_once();
    disk(&window).invoke_analyze_volume(1);
    read_until(&window, |window| {
        step(window) == ui::DiskStep::Result && names(window).contains(&"note".to_owned())
    });
    assert_eq!(
        disk(&window).get_target_path(),
        root(&home).display().to_string()
    );
    assert_eq!(disk(&window).get_total(), size(64 * GB));
    // A call to the file manager awaited: given up with the analysis.
    disk(&window).invoke_choose(index_of(&window, "large"));
    disk(&window).invoke_open_chosen();
    assert!(disk(&window).get_opening());
    send_volumes(&sampler, Ok(vec![mounted(128 * GB)]));
    disk(&window).invoke_again();
    assert!(!disk(&window).get_opening(), "no longer awaited");
    read_until(&window, |window| {
        step(window) == ui::DiskStep::Result && names(window).contains(&"note".to_owned())
    });
    assert_eq!(
        disk(&window).get_total(),
        size(128 * GB),
        "its space read again"
    );
    manager.answer(false);
    assert!(
        !disk(&window).get_open_refused(),
        "the answer of the analysis before"
    );
    disk(&window).invoke_choose(index_of(&window, "large"));
    disk(&window).invoke_open_chosen();
    assert_eq!(manager.asked.borrow().len(), 2);
}

/// The home folder analyzed, `large` shown.
fn large_shown(window: &ui::AppWindow) {
    analyzed(window);
    disk(window).invoke_enter(index_of(window, "large"));
    read_until(window, |window| names(window) == ["inner"]);
}

const REFRESH: &str = "Réanalyser ce dossier";

#[test]
fn the_folder_shown_is_analyzed_again_alone_its_place_and_the_line_chosen_kept() {
    let home = home();
    fs::create_dir(home.path().join("large/second")).unwrap();
    fs::write(home.path().join("large/second/data"), noise(200_000)).unwrap();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    analyzed(&window);
    assert!(!shows(&window, REFRESH), "the whole again does it there");
    disk(&window).invoke_enter(index_of(&window, "large"));
    read_until(&window, |window| names(window) == ["inner", "second"]);
    disk(&window).invoke_choose(1);
    press(&window, slint::platform::Key::DownArrow);
    assert_eq!(disk(&window).get_current(), 1);
    let before = disk(&window).get_folder_size();

    // `second` becomes the largest; `note`, outside, is not read again.
    fs::write(home.path().join("large/second/new"), noise(4_000_000)).unwrap();
    fs::write(home.path().join("large/file"), noise(300_000)).unwrap();
    fs::remove_file(home.path().join("note")).unwrap();
    button(&window, REFRESH).invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    assert!(disk(&window).get_refreshing());
    assert!(!shows(&window, REFRESH), "never asked twice");
    assert_eq!(
        button(&window, "Réanalyse en cours").accessible_enabled(),
        Some(false)
    );
    assert!(!shows(&window, "Analyser à nouveau"), "stopped first");
    assert_eq!(step(&window), ui::DiskStep::Result);
    assert_eq!(names(&window), ["inner", "second"], "shown meanwhile");
    // The list keeps the focus, « Arrêter » come above it.
    press(&window, slint::platform::Key::UpArrow);
    assert_eq!(disk(&window).get_current(), 0);
    press(&window, slint::platform::Key::DownArrow);
    assert_eq!(disk(&window).get_current(), 1);
    assert_eq!(disk(&window).get_folder_size(), before);
    read_until(&window, |window| {
        !disk(window).get_refreshing() && names(window).contains(&"file".to_owned())
    });
    assert_eq!(trail(&window), ["", "large"]);
    assert_eq!(
        disk(&window).get_refresh_refused(),
        ui::DiskRefreshRefusal::None
    );
    // The line chosen, the one with the focus, held where it was.
    assert_eq!(disk(&window).get_detail().name, "second");
    assert_eq!(disk(&window).get_chosen(), index_of(&window, "second"));
    assert_eq!(disk(&window).get_current(), index_of(&window, "second"));
    let after = disk(&window).get_folder_size();
    assert_ne!(after, before);
    button(&window, REFRESH);

    let inner = index_of(&window, "inner");
    disk(&window).invoke_enter(inner);
    read_until(&window, |window| names(window) == ["data"]);
    press(&window, slint::platform::Key::Backspace);
    assert_eq!(disk(&window).get_current(), index_of(&window, "inner"));
    press(&window, slint::platform::Key::Backspace);
    read_until(&window, |window| {
        names(window).contains(&"small".to_owned())
    });
    let large = lines(&window)
        .into_iter()
        .find(|line| line.name == "large")
        .unwrap();
    assert_eq!(large.size, after, "its ancestors follow");
}

#[test]
fn a_folder_analyzed_again_stopped_changes_nothing() {
    let home = home();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    large_shown(&window);
    fs::write(home.path().join("large/new"), noise(4_000_000)).unwrap();
    let before = (lines(&window), disk(&window).get_folder_size());
    disk(&window).invoke_refresh();
    slint::platform::update_timers_and_animations();
    button(&window, "Arrêter");
    press(&window, slint::platform::Key::Escape);
    assert!(
        !disk(&window).get_refreshing(),
        "the focus left in the page"
    );
    for _ in 0..20 {
        read_once();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!((lines(&window), disk(&window).get_folder_size()), before);
    assert_eq!(
        disk(&window).get_refresh_refused(),
        ui::DiskRefreshRefusal::None
    );
    assert_eq!(disk(&window).get_phase(), ui::DiskPhase::Complete);
    // Stopped with « Arrêter » itself, gone with the focus: the list's.
    disk(&window).invoke_refresh();
    slint::platform::update_timers_and_animations();
    for _ in 0..2 {
        press(&window, slint::platform::Key::Backtab);
    }
    press(&window, slint::platform::Key::Return);
    assert!(!disk(&window).get_refreshing());
    slint::platform::update_timers_and_animations();
    disk(&window).invoke_refresh();
    read_until(&window, |window| names(window) == ["new", "inner"]);
    let was = disk(&window).get_current();
    let key = if was == 0 {
        slint::platform::Key::DownArrow
    } else {
        slint::platform::Key::UpArrow
    };
    press(&window, key);
    assert_ne!(disk(&window).get_current(), was);
    // Another analysis chosen meanwhile: this one let go.
    disk(&window).invoke_refresh();
    assert!(disk(&window).get_refreshing());
    disk(&window).invoke_change();
    assert!(!disk(&window).get_refreshing());
}

#[test]
fn a_folder_gone_is_not_analyzed_again_and_what_it_held_stays_shown() {
    let home = home();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    large_shown(&window);
    let before = (lines(&window), disk(&window).get_folder_size());
    fs::remove_dir_all(home.path().join("large")).unwrap();
    disk(&window).invoke_refresh();
    read_until(&window, |window| !disk(window).get_refreshing());
    assert_eq!(
        disk(&window).get_refresh_refused(),
        ui::DiskRefreshRefusal::Changed
    );
    slint::platform::update_timers_and_animations();
    assert!(shows(
        &window,
        "Ce dossier a été supprimé ou remplacé depuis l'analyse. Réanalysez le dossier qui le contient."
    ));
    assert!(
        !shows(
            &window,
            "Ce dossier a changé depuis l'analyse : ses fichiers ne sont plus listés."
        ),
        "said once"
    );
    assert_eq!((lines(&window), disk(&window).get_folder_size()), before);
    disk(&window).invoke_up();
    assert_eq!(
        disk(&window).get_refresh_refused(),
        ui::DiskRefreshRefusal::None
    );
    assert!(names(&window).contains(&"large".to_owned()));
    // Left before the answer: not said of the folder above it.
    disk(&window).invoke_enter(index_of(&window, "large"));
    disk(&window).invoke_refresh();
    assert!(disk(&window).get_refreshing());
    assert!(disk(&window).get_refreshing_here());
    disk(&window).invoke_up();
    assert!(disk(&window).get_refreshing());
    assert!(!disk(&window).get_refreshing_here());
    slint::platform::update_timers_and_animations();
    assert!(!shows(&window, "Réanalyse en cours"), "not this folder");
    button(&window, "Arrêter");
    read_until(&window, |window| !disk(window).get_refreshing());
    assert_eq!(
        disk(&window).get_refresh_refused(),
        ui::DiskRefreshRefusal::None
    );
}

#[cfg(unix)]
#[test]
fn a_folder_no_longer_readable_is_said_so_and_what_it_held_stays_shown() {
    use std::os::unix::fs::PermissionsExt as _;

    let home = home();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    large_shown(&window);
    let before = (lines(&window), disk(&window).get_folder_size());
    let large = home.path().join("large");
    fs::set_permissions(&large, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&large).is_ok() {
        eprintln!("skipped: root reads every folder");
        return;
    }
    disk(&window).invoke_refresh();
    read_until(&window, |window| !disk(window).get_refreshing());
    fs::set_permissions(&large, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        disk(&window).get_refresh_refused(),
        ui::DiskRefreshRefusal::Unreadable
    );
    assert_eq!((lines(&window), disk(&window).get_folder_size()), before);
}

/// `large` analyzed again while the user goes into `inner`, changed by
/// `change` before: the lines and the trail to come.
fn gone_deeper_meanwhile(change: fn(&Path), expected: &[&str], way: &[&str]) {
    let home = home();
    let manager = Rc::default();
    let (window, _sampler) = on_disk(seams(&home, &manager));
    large_shown(&window);
    change(&home.path().join("large/inner"));
    fs::write(home.path().join("large/left"), noise(10_000)).unwrap();
    disk(&window).invoke_refresh();
    disk(&window).invoke_enter(0);
    assert_eq!(trail(&window), ["", "large", "inner"]);
    let before = disk(&window).get_folder_size();
    read_until(&window, |window| {
        !disk(window).get_refreshing() && names(window) == expected
    });
    assert_eq!(trail(&window), way);
    assert_ne!(disk(&window).get_folder_size(), before);
}

#[test]
fn the_user_gone_deeper_meanwhile_stays_there() {
    let change = |inner: &Path| fs::write(inner.join("new"), noise(4_000_000)).unwrap();
    gone_deeper_meanwhile(change, &["new", "data"], &["", "large", "inner"]);
}

#[test]
fn the_user_gone_into_a_folder_no_longer_there_is_back_above_it() {
    let change = |inner: &Path| fs::remove_dir_all(inner).unwrap();
    gone_deeper_meanwhile(change, &["left"], &["", "large"]);
}

#[test]
fn the_space_of_a_volume_is_read_with_its_folder_analyzed_again() {
    let home = home();
    let manager = Rc::default();
    let mounts = Rc::new(RefCell::new(None));
    let (window, sampler) = on_disk(seams_with(&home, &manager, true, &mounts));
    let mounted = Volume {
        mount_point: root(&home),
        ..volume("home", VolumeKind::Local, SPACE)
    };
    send_volumes(&sampler, Ok(vec![mounted]));
    read_once();
    disk(&window).invoke_analyze_volume(0);
    read_until(&window, |window| {
        step(window) == ui::DiskStep::Result && names(window).contains(&"note".to_owned())
    });
    assert_eq!(disk(&window).get_total(), size(64 * GB));
    let free = disk(&window).get_free();
    disk(&window).invoke_enter(index_of(&window, "large"));
    disk(&window).invoke_refresh();
    read_until(&window, |window| !disk(window).get_refreshing());
    let now = okapi_platform::space(&root(&home)).unwrap();
    assert_eq!(disk(&window).get_total(), size(now.total));
    assert_ne!(disk(&window).get_free(), free);
}

/// What the panel says of the line `name`, chosen.
fn chosen(window: &ui::AppWindow, name: &str) -> ui::DiskDetail {
    disk(window).invoke_choose(index_of(window, name));
    slint::platform::update_timers_and_animations();
    disk(window).get_detail()
}

const FREED: &str = "Place libérée si vous le supprimez : ";

/// Whether the panel says what a removal frees, `text` after its words.
fn says_freed(window: &ui::AppWindow, text: &str) -> bool {
    ElementHandle::find_by_element_type_name(window, "Detail")
        .filter_map(|detail| detail.accessible_label())
        .any(|label| label.starts_with(&format!("{FREED}{text}")))
}

#[test]
fn the_panel_says_what_removing_a_folder_frees_when_it_is_not_its_size() {
    let home = home();
    fs::create_dir(home.path().join("twins")).unwrap();
    fs::hard_link(
        home.path().join("large/inner/data"),
        home.path().join("twins/data"),
    )
    .unwrap();
    fs::hard_link(home.path().join("note"), home.path().join("twins/note")).unwrap();
    let (window, _sampler) = on_disk(seams(&home, &Rc::default()));
    analyzed(&window);
    read_until(&window, |window| lines(window).len() == 4);

    let large = chosen(&window, "large");
    assert!(large.freed_told);
    assert_ne!(large.freed, large.allocated);
    assert!(says_freed(&window, "") && !says_freed(&window, "au moins"));
    // Of a file, one name: the others keep it.
    let note = chosen(&window, "note");
    assert_eq!(note.freed, size(0));
    assert!(says_freed(&window, "0 o"));
    let small = chosen(&window, "small");
    assert!(!small.freed_told, "all of it freed: its size says it");
    assert!(!says_freed(&window, ""));

    chosen(&window, "note");
    slint::select_bundled_translation("en").unwrap();
    assert!(shows(&window, "Space freed if you delete it: 0 B"));
}

#[test]
fn what_a_partial_folder_frees_is_said_at_least() {
    let home = home();
    fs::hard_link(
        home.path().join("large/inner/data"),
        home.path().join("twin"),
    )
    .unwrap();
    let closed = home.path().join("large/closed");
    fs::create_dir(&closed).unwrap();
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&closed).is_ok() {
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
        eprintln!("skipped: root reads every folder");
        return;
    }
    let (window, _sampler) = on_disk(seams(&home, &Rc::default()));
    analyzed(&window);
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(chosen(&window, "large").freed_told);
    assert!(says_freed(&window, "au moins "));
    slint::select_bundled_translation("en").unwrap();
    assert!(
        ElementHandle::find_by_element_type_name(&window, "Detail")
            .filter_map(|detail| detail.accessible_label())
            .any(|label| label.starts_with("Space freed if you delete it: at least "))
    );
}
