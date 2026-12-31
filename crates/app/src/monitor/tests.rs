use std::collections::BTreeSet;
use std::io::ErrorKind;

use i_slint_backend_testing::{AccessibleRole, ElementHandle, mock_elapsed_time};
use okapi_rules::Language;
use okapi_tools::monitor::{
    Command, DisksReading, MemoryReading, ProcessesReading, ProcessorReading,
};
use slint::Model as _;
use slint::platform::{Key, WindowEvent};

use super::*;
use crate::cleaner::tests::{button, press, seams_never_scanning, shows};
use crate::dashboard::tests::{Sampler, noting, take_in};

const MB: u64 = 1_000_000;
const GB: u64 = 1_000 * MB;

fn unavailable() -> Unavailable {
    Unavailable {
        kind: ErrorKind::PermissionDenied,
        code: None,
    }
}

/// An application of one process or more: (number, processor in percents,
/// megabytes).
fn application(name: &str, processes: &[(u32, f64, u64)]) -> ApplicationUse {
    let processes: Vec<ProcessUse> = processes
        .iter()
        .map(|&(pid, percent, megabytes)| ProcessUse {
            pid,
            name: format!("p{pid}"),
            processor: Some(percent / 100.0),
            memory_bytes: megabytes * MB,
        })
        .collect();
    ApplicationUse {
        name: ApplicationName::Desktop(name.to_owned()),
        processor: processes.iter().map(|process| process.processor).sum(),
        memory_bytes: processes.iter().map(|process| process.memory_bytes).sum(),
        processes,
    }
}

fn list(applications: &[ApplicationUse]) -> Sample {
    Sample::Processes(Ok(ProcessesReading {
        applications: applications.to_vec(),
        unreadable: 0,
    }))
}

fn usage(usage: Option<f64>) -> Sample {
    Sample::Processor(Ok(ProcessorReading {
        usage,
        load_average: None,
    }))
}

fn memory_of(available: u64, swap_free: u64) -> Sample {
    Sample::Memory(Ok(MemoryReading {
        status: MemoryStatus {
            total: 32 * GB,
            available,
            swap_total: 2 * GB,
            swap_free,
        },
        applications: None,
    }))
}

fn rates(read_per_second: u64, written_per_second: u64) -> Sample {
    Sample::Disks(Ok(DisksReading {
        throughput: Some(Throughput {
            read_per_second,
            written_per_second,
        }),
        unreadable: 0,
    }))
}

/// The window on the monitor, and its sampler.
fn on_monitor() -> (ui::AppWindow, Sampler) {
    let (seams, sampler) = noting(None);
    let crate::Screens { window, .. } =
        crate::wide_window(seams_never_scanning(), seams, Language::French);
    go_to(&window, "Moniteur");
    (window, sampler)
}

fn go_to(window: &ui::AppWindow, page: &str) {
    button(window, page).invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
}

fn send(sampler: &Sampler, readings: impl IntoIterator<Item = Sample>) {
    for sample in readings {
        sampler.sink.as_ref().unwrap().send(sample).unwrap();
    }
    take_in();
}

/// The lines of the list, top to bottom, as a screen reader says them.
fn lines(window: &ui::AppWindow) -> Vec<String> {
    let mut lines: Vec<(f32, String)> = ElementHandle::find_by_element_type_name(window, "Row")
        .filter(|line| line.accessible_role() == Some(AccessibleRole::ListItem))
        .map(|line| {
            (
                line.absolute_position().y,
                line.accessible_label().unwrap_or_default().to_string(),
            )
        })
        .collect();
    lines.sort_by(|left, right| left.0.total_cmp(&right.0));
    lines.into_iter().map(|(_, label)| label).collect()
}

/// The first word of each line.
fn names(window: &ui::AppWindow) -> Vec<String> {
    lines(window)
        .iter()
        .map(|line| line.split(',').next().unwrap_or_default().to_owned())
        .collect()
}

fn card(window: &ui::AppWindow, title: &str) -> String {
    ElementHandle::find_by_accessible_label(window, title)
        .find(|element| element.accessible_role() == Some(AccessibleRole::Groupbox))
        .and_then(|card| card.accessible_description())
        .unwrap_or_else(|| panic!("no card {title}"))
        .to_string()
}

/// Moves the pointer over the first line, by a pixel at each call.
fn point(window: &ui::AppWindow, step: f32) {
    let line = ElementHandle::find_by_element_type_name(window, "Row")
        .next()
        .unwrap();
    let at = line.absolute_position();
    window.window().dispatch_event(WindowEvent::PointerMoved {
        position: slint::LogicalPosition::new(at.x + 50.0 + step, at.y + 10.0),
    });
}

fn wait(duration: Duration) {
    mock_elapsed_time(duration);
    slint::platform::update_timers_and_animations();
}

/// The keyboard on the list: after its three headers.
fn focus_list(window: &ui::AppWindow) {
    for _ in 0..crate::cleaner::tests::SIDEBAR_STOPS + 4 {
        press(window, Key::Tab);
    }
}

/// The list reached, the mouse used since: its lines are held for a while
/// alone, by the keys pressed too.
fn focus_list_then_use_the_mouse(window: &ui::AppWindow) {
    focus_list(window);
    use_the_mouse(window);
}

/// What `main` tells of a press of the mouse.
fn use_the_mouse(window: &ui::AppWindow) {
    window.global::<ui::LastInput>().set_keyboard(false);
    slint::platform::update_timers_and_animations();
}

#[test]
fn the_cards_say_what_was_read_and_the_first_reading_waits() {
    let (window, sampler) = on_monitor();
    for title in ["Processeur", "Mémoire", "Disques"] {
        assert_eq!(card(&window, title), "Lecture en cours", "{title}");
    }
    assert!(shows(&window, "Lecture des applications en cours"));
    send(&sampler, [usage(None)]);
    assert_eq!(
        card(&window, "Processeur"),
        "Lecture en cours",
        "measures nothing"
    );
    send(&sampler, [usage(Some(0.344))]);
    send(
        &sampler,
        [memory_of(22 * GB, 2 * GB), rates(12 * MB, 400_000)],
    );
    assert_eq!(card(&window, "Processeur"), "34 %");
    assert_eq!(card(&window, "Mémoire"), "10,0 Go sur 32,0 Go");
    assert_eq!(
        card(&window, "Disques"),
        "Lecture 12 Mo/s, Écriture 0,4 Mo/s"
    );
    send(&sampler, [memory_of(22 * GB, GB)]);
    assert_eq!(
        card(&window, "Mémoire"),
        "10,0 Go sur 32,0 Go, Swap : 1,0 Go",
        "said once it is used"
    );
    let monitor = window.global::<ui::Monitor>();
    assert_eq!(
        monitor.get_memory().line,
        "M58 68.8 L59 68.8",
        "what is used"
    );
    send(&sampler, [usage(Some(0.1)), rates(MB, MB)]);
    assert_eq!(monitor.get_processor().line, "M58 65.6 L59 90.0");
    assert!(monitor.get_processor().area.ends_with('Z'));
    assert!(!monitor.get_disks().written_line.is_empty());
}

#[test]
fn the_list_waits_for_the_processor_then_shows_the_most_used_first() {
    let (window, sampler) = on_monitor();
    let mut unmeasured = application("Firefox", &[(1, 0.0, 10)]);
    unmeasured.processor = None;
    let unmeasured = list(&[unmeasured]);
    send(&sampler, [unmeasured.clone()]);
    assert_eq!(lines(&window), Vec::<String>::new());

    send(
        &sampler,
        [list(&[
            application("Agenda", &[(1, 0.04, 96)]),
            application("Bureau", &[(2, 0.0, 412)]),
            application("Firefox", &[(3, 8.0, 1_000), (4, 4.2, 1_100)]),
            application("Studio", &[(5, 9.44, 3_800)]),
        ])],
    );
    assert_eq!(
        lines(&window),
        [
            "Firefox, processeur 12 %, mémoire 2,1 Go, 2 processus",
            "Studio, processeur 9,4 %, mémoire 3,8 Go",
            // Both round to zero: the memory tells them apart.
            "Bureau, processeur 0 %, mémoire 412,0 Mo",
            "Agenda, processeur 0 %, mémoire 96,0 Mo",
        ]
    );
    send(&sampler, [unmeasured]);
    assert_eq!(lines(&window).len(), 4, "the last one measured stays");
}

#[test]
fn a_header_sorts_the_list_even_while_it_is_held() {
    let (window, sampler) = on_monitor();
    let first = [
        application("Alpha", &[(1, 1.0, 300)]),
        application("Beta", &[(2, 2.0, 100)]),
        application("Gamma", &[(3, 3.0, 200)]),
    ];
    send(&sampler, [list(&first)]);
    assert_eq!(names(&window), ["Gamma", "Beta", "Alpha"]);
    point(&window, 0.0);
    button(&window, "Mémoire").invoke_accessible_default_action();
    assert_eq!(names(&window), ["Alpha", "Gamma", "Beta"]);
    assert!(shows(&window, "Mémoire, trié par ordre décroissant"));
    button(&window, "Nom").invoke_accessible_default_action();
    assert_eq!(names(&window), ["Alpha", "Beta", "Gamma"]);
    button(&window, "Nom, trié par ordre croissant").invoke_accessible_default_action();
    assert_eq!(names(&window), ["Gamma", "Beta", "Alpha"]);
}

#[test]
fn the_lines_keep_their_place_three_seconds_after_the_pointer_moved() {
    let (window, sampler) = on_monitor();
    send(
        &sampler,
        [list(&[
            application("Alpha", &[(1, 5.0, 100)]),
            application("Beta", &[(2, 3.0, 100)]),
            application("Gamma", &[(3, 1.0, 100)]),
        ])],
    );
    let later = list(&[
        application("Aaa", &[(4, 50.0, 100)]),
        application("Alpha", &[(1, 1.0, 100)]),
        application("Gamma", &[(3, 9.0, 100)]),
    ]);
    point(&window, 0.0);
    send(&sampler, [later]);
    assert_eq!(
        lines(&window),
        [
            "Alpha, processeur 1,0 %, mémoire 100,0 Mo",
            "",
            "Gamma, processeur 9,0 %, mémoire 100,0 Mo",
            "Aaa, processeur 50 %, mémoire 100,0 Mo",
        ],
        "new figures, the line of Beta empty, the new one last"
    );
    // Moved again: three seconds from there.
    wait(Duration::from_millis(1_500));
    point(&window, 1.0);
    wait(Duration::from_millis(2_900));
    assert_eq!(names(&window), ["Alpha", "", "Gamma", "Aaa"]);
    // The pointer still there, not moving.
    wait(Duration::from_millis(200));
    assert_eq!(names(&window), ["Aaa", "Gamma", "Alpha"]);
}

#[test]
fn an_application_unfolds_on_its_processes_by_the_keyboard() {
    let (window, sampler) = on_monitor();
    let applications = |first: f64| {
        list(&[
            application(
                "Firefox",
                &[(41, first, 500), (42, 3.0, 400), (43, 0.0, 50)],
            ),
            application("Studio", &[(5, 1.0, 100)]),
        ])
    };
    send(&sampler, [applications(2.0)]);
    focus_list_then_use_the_mouse(&window);
    press(&window, Key::RightArrow);
    let unfolded = [
        "Firefox, processeur 5,0 %, mémoire 950,0 Mo, 3 processus",
        "p42, numéro 42, processeur 3,0 %, mémoire 400,0 Mo",
        "p41, numéro 41, processeur 2,0 %, mémoire 500,0 Mo",
        "p43, numéro 43, processeur 0 %, mémoire 50,0 Mo",
        "Studio, processeur 1,0 %, mémoire 100,0 Mo",
    ];
    assert_eq!(lines(&window), unfolded);
    // Held after the key: the processes keep their place too.
    send(&sampler, [applications(4.0)]);
    assert_eq!(names(&window), ["Firefox", "p42", "p41", "p43", "Studio"]);
    // Then sorted again, the keyboard following its line.
    press(&window, Key::DownArrow);
    wait(HOLD);
    assert_eq!(names(&window), ["Firefox", "p41", "p42", "p43", "Studio"]);
    let monitor = window.global::<ui::Monitor>();
    assert_eq!(monitor.get_current(), 2, "on p42 still");
    press(&window, Key::LeftArrow);
    assert_eq!(names(&window), ["Firefox", "Studio"]);
    assert_eq!(monitor.get_current(), 0, "on the application folded");
    press(&window, Key::LeftArrow);
    assert_eq!(lines(&window).len(), 2, "folded already");
    press(&window, Key::Return);
    press(&window, Key::RightArrow);
    assert_eq!(lines(&window).len(), 5, "unfolded already");
    // One process only: nothing to unfold.
    press(&window, Key::End);
    assert_eq!(monitor.get_current(), 4);
    press(&window, Key::RightArrow);
    wait(HOLD);
    send(
        &sampler,
        [list(&[application(
            "Studio",
            &[(5, 1.0, 100), (6, 1.0, 100)],
        )])],
    );
    assert_eq!(names(&window), ["Studio"], "nor by itself at its second");
}

#[test]
fn a_source_unreadable_leaves_the_others() {
    let (window, sampler) = on_monitor();
    send(
        &sampler,
        [
            usage(Some(0.5)),
            memory_of(GB, 2 * GB),
            Sample::Disks(Err(unavailable())),
            Sample::Processes(Err(unavailable())),
        ],
    );
    assert_eq!(card(&window, "Disques"), "Indisponible");
    assert!(shows(&window, "Applications : indisponible"));
    assert_eq!(card(&window, "Processeur"), "50 %");
    send(
        &sampler,
        [rates(0, 0), list(&[application("Alpha", &[(1, 5.0, 100)])])],
    );
    assert_eq!(card(&window, "Disques"), "Lecture 0 Mo/s, Écriture 0 Mo/s");
    assert_eq!(names(&window), ["Alpha"], "read again");
}

#[test]
fn readings_cut_off_make_everything_unavailable() {
    let (window, mut sampler) = on_monitor();
    send(
        &sampler,
        [
            usage(Some(0.5)),
            list(&[application("Alpha", &[(1, 5.0, 100)])]),
        ],
    );
    drop(sampler.sink.take());
    take_in();
    for title in ["Processeur", "Mémoire", "Disques"] {
        assert_eq!(card(&window, title), "Indisponible", "{title}");
    }
    assert!(shows(&window, "Applications : indisponible"));
}

#[test]
fn coming_back_starts_from_a_first_reading() {
    let (window, sampler) = on_monitor();
    let read = || {
        [
            usage(Some(0.5)),
            memory_of(GB, 2 * GB),
            rates(MB, MB),
            list(&[application("Alpha", &[(1, 5.0, 100)])]),
        ]
    };
    send(&sampler, read());
    assert_eq!(names(&window), ["Alpha"]);
    window.global::<ui::Monitor>().set_current(3);
    go_to(&window, "À propos");
    // Read before the pause, not taken in yet.
    for sample in read() {
        sampler.sink.as_ref().unwrap().send(sample).unwrap();
    }
    go_to(&window, "Moniteur");
    take_in();
    for title in ["Processeur", "Mémoire", "Disques"] {
        assert_eq!(card(&window, title), "Lecture en cours", "{title}");
    }
    assert!(shows(&window, "Lecture des applications en cours"));
    assert_eq!(window.global::<ui::Monitor>().get_current(), 0);
}

#[test]
fn each_page_follows_its_own_sources_after_the_monitor() {
    let (seams, sampler) = noting(None);
    let crate::Screens { window, .. } =
        crate::wide_window(seams_never_scanning(), seams, Language::French);
    let home = sampler
        .commands
        .borrow()
        .iter()
        .find_map(|command| match command {
            Command::Watch(sources) => Some(sources.clone()),
            _ => None,
        })
        .unwrap();
    let monitor = BTreeSet::from([
        Source::Processor,
        Source::Memory,
        Source::Disks,
        Source::Processes,
    ]);
    assert_ne!(home, monitor);
    let volumes = BTreeSet::from([Source::Volumes]);
    let told = |page: &str| {
        sampler.commands.borrow_mut().clear();
        go_to(&window, page);
        sampler.commands.borrow().clone()
    };
    let reads = |sources: &BTreeSet<Source>| vec![Command::Watch(sources.clone()), Command::Resume];
    assert_eq!(told("Moniteur"), reads(&monitor));
    assert_eq!(told("Accueil"), reads(&home));
    send(&sampler, [usage(Some(0.7))]);
    assert_eq!(
        window.global::<ui::Dashboard>().get_processor().percent,
        70,
        "the Home page is given its readings again"
    );
    assert_eq!(told("Moniteur"), reads(&monitor));
    assert_eq!(told("Nettoyeur"), [Command::Pause]);
    assert_eq!(told("Accueil"), reads(&home));
    assert_eq!(told("Moniteur"), reads(&monitor));
    assert_eq!(told("Espace disque"), reads(&volumes));
}

#[test]
fn the_disks_curves_share_a_scale_never_below_ten_megabytes() {
    let mut track = Track::default();
    let rate = |read_per_second, written_per_second| {
        Ok(Some(Throughput {
            read_per_second,
            written_per_second,
        }))
    };
    track.take(rate(MB, 0));
    track.take(rate(5 * MB, 0));
    assert_eq!(disks(&track, 59.0, 100.0).read_line, "M58 90.0 L59 50.0");
    // The highest, written, sets the scale of both.
    track.take(rate(5 * MB, 20 * MB));
    let shown = disks(&track, 59.0, 100.0);
    assert_eq!(shown.read_line, "M57 95.0 L58 75.0 L59 75.0");
    assert!(
        shown.written_line.ends_with(" 0.0"),
        "{}",
        shown.written_line
    );
    // Read, past its peak: the two minutes count, not the last reading.
    track.take(rate(40 * MB, MB));
    track.take(rate(MB, MB));
    assert_eq!(
        disks(&track, 59.0, 100.0).read_line,
        "M55 97.5 L56 87.5 L57 87.5 L58 0.0 L59 97.5"
    );
}

#[test]
fn a_track_keeps_two_minutes_and_starts_again_after_a_failure() {
    let mut track = Track::default();
    for index in 0..=CURVE_READINGS {
        track.take(Ok(Some(index)));
    }
    assert_eq!(track.readings.len(), CURVE_READINGS);
    assert_eq!(track.readings.front(), Some(&1));
    track.take(Err(unavailable()));
    assert_eq!(track.last(), Err(ui::ReadingState::Unavailable));
    track.take(Ok(Some(7)));
    assert_eq!(track.readings, [7]);
}

#[test]
fn a_figure_has_a_decimal_below_ten_alone() {
    let written = |value| {
        let shown = decimal(value);
        (shown.whole, shown.has_tenths.then_some(shown.tenths))
    };
    assert_eq!(written(0.04), (0, None));
    assert_eq!(written(0.06), (0, Some(1)));
    assert_eq!(written(9.94), (9, Some(9)));
    assert_eq!(written(9.96), (10, None));
    assert_eq!(written(10.46), (10, None), "rounded once");
}

#[test]
fn the_lines_are_held_by_any_key_and_only_once_there_are_some() {
    let (window, sampler) = on_monitor();
    let ordered = |alpha: f64, beta: f64| {
        list(&[
            application("Alpha", &[(1, alpha, 100)]),
            application("Beta", &[(2, beta, 100)]),
        ])
    };
    window.global::<ui::Monitor>().invoke_touched();
    send(&sampler, [ordered(2.0, 1.0)]);
    send(&sampler, [ordered(1.0, 2.0)]);
    assert_eq!(names(&window), ["Beta", "Alpha"], "nothing was held");
    focus_list_then_use_the_mouse(&window);
    press(&window, Key::DownArrow);
    send(&sampler, [ordered(2.0, 1.0)]);
    assert_eq!(names(&window), ["Beta", "Alpha"], "held by an arrow");
    // The line under the keyboard gone for good: the one now in its place.
    wait(HOLD);
    press(&window, Key::End);
    send(&sampler, [list(&[application("Alpha", &[(1, 2.0, 100)])])]);
    assert_eq!(names(&window), ["Alpha", ""]);
    wait(HOLD);
    assert_eq!(names(&window), ["Alpha"]);
    assert_eq!(window.global::<ui::Monitor>().get_current(), 0);
}

#[test]
fn what_leaves_an_unfolded_application_keeps_its_line_while_held() {
    let (window, sampler) = on_monitor();
    let studio = || application("Studio", &[(5, 1.0, 100)]);
    send(
        &sampler,
        [list(&[
            application("Firefox", &[(41, 3.0, 500), (42, 4.0, 400), (43, 2.0, 50)]),
            studio(),
        ])],
    );
    focus_list_then_use_the_mouse(&window);
    press(&window, Key::RightArrow);
    send(
        &sampler,
        [list(&[
            application("Firefox", &[(41, 3.0, 500), (44, 9.0, 50)]),
            studio(),
        ])],
    );
    assert_eq!(
        names(&window),
        ["Firefox", "", "p41", "", "Studio"],
        "42 and 43 gone, 44 waits: nothing below moves"
    );
    wait(HOLD);
    assert_eq!(names(&window), ["Firefox", "p44", "p41", "Studio"]);
    press(&window, Key::DownArrow);
    send(&sampler, [list(&[studio()])]);
    assert_eq!(names(&window), ["", "", "", "Studio"]);
    wait(HOLD);
    assert_eq!(names(&window), ["Studio"]);
}

#[test]
fn equal_lines_are_told_apart_the_same_way_in_every_column() {
    let (window, sampler) = on_monitor();
    let mut lowercase = application("écran", &[(1, 1.0, 100)]);
    lowercase.name = ApplicationName::Process("écran".to_owned());
    send(
        &sampler,
        [list(&[
            application("Zoom", &[(2, 1.0, 100)]),
            lowercase,
            application("Big", &[(3, 0.5, 400), (4, 2.5, 200)]),
            application("Busy", &[(5, 9.0, 100)]),
        ])],
    );
    assert_eq!(names(&window), ["Busy", "Big", "écran", "Zoom"]);
    button(&window, "Mémoire").invoke_accessible_default_action();
    assert_eq!(names(&window), ["Big", "Busy", "écran", "Zoom"]);
    window.global::<ui::Monitor>().invoke_unfold(0);
    assert_eq!(
        names(&window)[..3],
        ["Big", "p3", "p4"],
        "by the memory too"
    );
}

/// Whether the line the keyboard is on shows whole in the list.
fn current_in_view(window: &ui::AppWindow) -> bool {
    let list = ElementHandle::find_by_element_type_name(window, "Rows")
        .next()
        .unwrap();
    let edges = |element: &ElementHandle| {
        let top = element.absolute_position().y;
        (top, top + element.size().height)
    };
    let (top, bottom) = edges(&list);
    ElementHandle::find_by_element_type_name(window, "Row")
        .find(|line| line.accessible_item_selected() == Some(true))
        .is_some_and(|line| {
            let line = edges(&line);
            line.0 > top - 1.0 && line.1 < bottom + 1.0
        })
}

/// Forty applications of one process, and « Aaa » first, of thirty.
fn many(first: f64) -> Sample {
    let mut applications: Vec<ApplicationUse> = (100..140)
        .map(|index| application(&format!("App {index}"), &[(index, 1.0, 100)]))
        .collect();
    let processes: Vec<(u32, f64, u64)> = (1..=30).map(|pid| (pid, first, 100)).collect();
    applications.push(application("Aaa", &processes));
    list(&applications)
}

#[test]
fn the_keyboard_s_line_stays_in_view_past_shorter_ones() {
    let (window, sampler) = on_monitor();
    send(&sampler, [many(2.0)]);
    focus_list(&window);
    press(&window, Key::RightArrow);
    let monitor = window.global::<ui::Monitor>();
    press(&window, Key::PageDown);
    let page = monitor.get_current();
    assert!(page > 3, "{page}");
    press(&window, Key::PageUp);
    assert_eq!(monitor.get_current(), 0);
    let mut edges: Vec<(f32, f32)> = ElementHandle::find_by_element_type_name(&window, "Row")
        .map(|line| {
            let top = line.absolute_position().y;
            (top, top + line.size().height)
        })
        .collect();
    edges.sort_by(|left, right| left.0.total_cmp(&right.0));
    assert!(edges.len() > 3, "{edges:?}");
    for lines in edges.windows(2) {
        assert!((lines[0].1 - lines[1].0).abs() < 0.01, "no gap: {edges:?}");
    }
    for key in [Key::DownArrow, Key::UpArrow] {
        for _ in 0..70 {
            press(&window, key);
            slint::platform::update_timers_and_animations();
            assert!(
                current_in_view(&window),
                "{key:?} {}",
                monitor.get_current()
            );
        }
    }
    press(&window, Key::End);
    assert_eq!(monitor.get_current(), 70);
    assert!(current_in_view(&window));
    // Folded, the list ends well above.
    monitor.invoke_fold(0);
    slint::platform::update_timers_and_animations();
    assert!(current_in_view(&window));
}

#[test]
fn the_list_follows_the_keyboard_s_line_sorted_elsewhere() {
    let (window, sampler) = on_monitor();
    send(&sampler, [many(2.0)]);
    focus_list_then_use_the_mouse(&window);
    wait(HOLD);
    send(&sampler, [many(0.0)]);
    slint::platform::update_timers_and_animations();
    assert_eq!(window.global::<ui::Monitor>().get_current(), 40);
    assert!(current_in_view(&window));
}

#[test]
fn a_click_unfolds_an_application() {
    let (window, sampler) = on_monitor();
    send(
        &sampler,
        [list(&[application("Alpha", &[(1, 1.0, 1), (2, 2.0, 1)])])],
    );
    point(&window, 0.0);
    let line = ElementHandle::find_by_element_type_name(&window, "Row")
        .next()
        .unwrap()
        .absolute_position();
    let position = slint::LogicalPosition::new(line.x + 50.0, line.y + 10.0);
    let button = slint::platform::PointerEventButton::Left;
    window
        .window()
        .dispatch_event(WindowEvent::PointerPressed { position, button });
    window
        .window()
        .dispatch_event(WindowEvent::PointerReleased { position, button });
    assert_eq!(names(&window), ["Alpha", "p2", "p1"]);
    press(&window, Key::DownArrow);
    assert_eq!(
        window.global::<ui::Monitor>().get_current(),
        1,
        "the keyboard goes on from there"
    );
}

/// The place of the first line drawn, and what it says.
fn first_line(window: &ui::AppWindow) -> (f32, String) {
    let line = ElementHandle::find_by_element_type_name(window, "Row")
        .next()
        .unwrap();
    (
        line.absolute_position().y,
        line.accessible_label().unwrap_or_default().to_string(),
    )
}

#[test]
fn the_list_stays_where_it_was_scrolled_to() {
    let (window, sampler) = on_monitor();
    send(&sampler, [many(2.0)]);
    focus_list_then_use_the_mouse(&window);
    let (y, _) = first_line(&window);
    let position = slint::LogicalPosition::new(600.0, y + 10.0);
    window
        .window()
        .dispatch_event(WindowEvent::PointerScrolled {
            position,
            delta_x: 0.0,
            delta_y: -400.0,
        });
    for _ in 0..5 {
        wait(Duration::from_millis(100));
    }
    let scrolled = first_line(&window);
    assert_ne!(scrolled.1, "", "scrolled to {scrolled:?}");
    assert!(!current_in_view(&window));
    for active in [false, true] {
        window
            .window()
            .dispatch_event(WindowEvent::WindowActiveChanged(active));
        slint::platform::update_timers_and_animations();
    }
    assert_eq!(first_line(&window), scrolled, "back to the window");
    wait(HOLD);
    send(&sampler, [many(0.0)]);
    slint::platform::update_timers_and_animations();
    assert_eq!(window.global::<ui::Monitor>().get_current(), 40);
    assert!(
        (first_line(&window).0 - scrolled.0).abs() < 1.0,
        "sorted, the place in the list is the same"
    );
    assert_ne!(first_line(&window).1, "");
    assert!(!current_in_view(&window));
}

#[test]
fn the_list_follows_its_line_on_a_screen_scaled_by_a_fraction() {
    let (window, sampler) = on_monitor();
    // 1601 by 1001 pixels at 125 %.
    window.window().dispatch_event(WindowEvent::Resized {
        size: slint::LogicalSize::new(1_280.8, 800.8),
    });
    send(&sampler, [many(2.0)]);
    focus_list_then_use_the_mouse(&window);
    // From the thirty-seventh line on, rounding puts its bottom under the list's.
    for place in 35_u8..39 {
        wait(HOLD);
        send(&sampler, [many(2.0)]);
        press(&window, Key::Home);
        for _ in 0..place {
            press(&window, Key::DownArrow);
        }
        slint::platform::update_timers_and_animations();
        wait(HOLD);
        // Its processor falls: the last of the list.
        let fallen = 99 + u32::from(place);
        let applications: Vec<ApplicationUse> = (100..140)
            .map(|index| {
                let percent = if index == fallen { 0.0 } else { 1.0 };
                application(&format!("App {index}"), &[(index, percent, 100)])
            })
            .collect();
        send(&sampler, [list(&applications)]);
        slint::platform::update_timers_and_animations();
        assert_eq!(window.global::<ui::Monitor>().get_current(), 39, "{place}");
        assert!(current_in_view(&window), "{place}");
    }
}

/// « Alpha », of one process, and « Beta », of two.
fn two(alpha: f64, beta: f64) -> Sample {
    list(&[
        application("Alpha", &[(1, alpha, 100)]),
        application("Beta", &[(2, beta, 100), (3, 0.0, 100)]),
    ])
}

#[test]
fn the_lines_keep_their_place_as_long_as_the_keyboard_is_in_the_list() {
    let (window, sampler) = on_monitor();
    send(&sampler, [two(2.0, 1.0)]);
    focus_list(&window);
    wait(HOLD);
    wait(HOLD);
    send(&sampler, [two(1.0, 2.0)]);
    assert_eq!(names(&window), ["Alpha", "Beta"], "long after the last key");
    use_the_mouse(&window);
    assert_eq!(names(&window), ["Alpha", "Beta"], "not under the click");
    wait(HOLD);
    assert_eq!(names(&window), ["Beta", "Alpha"], "sorted for the mouse");

    window.global::<ui::LastInput>().set_keyboard(true);
    wait(HOLD);
    send(&sampler, [two(2.0, 1.0)]);
    assert_eq!(names(&window), ["Beta", "Alpha"], "the keyboard is back");
    press(&window, Key::Tab);
    wait(HOLD);
    assert_eq!(names(&window), ["Alpha", "Beta"], "sorted once it left");
}

#[test]
fn the_list_back_after_a_failure_is_sorted_again() {
    let (window, sampler) = on_monitor();
    send(&sampler, [two(2.0, 1.0)]);
    focus_list(&window);
    wait(HOLD);
    send(&sampler, [Sample::Processes(Err(unavailable()))]);
    assert!(shows(&window, "Applications : indisponible"));
    send(&sampler, [two(1.0, 2.0)]);
    assert_eq!(names(&window), ["Beta", "Alpha"]);
}

#[test]
fn the_keyboard_s_line_says_its_figures_of_the_last_key() {
    let (window, sampler) = on_monitor();
    send(&sampler, [two(2.0, 1.0)]);
    focus_list(&window);
    let alpha = |percent| format!("Alpha, processeur {percent} %, mémoire 100,0 Mo");
    let beta = |percent| format!("Beta, processeur {percent} %, mémoire 200,0 Mo, 2 processus");
    send(&sampler, [two(3.0, 4.0)]);
    assert_eq!(
        lines(&window),
        [alpha("2,0"), beta("4,0")],
        "the other line says those of now"
    );
    assert_eq!(
        window
            .global::<ui::Monitor>()
            .get_rows()
            .row_data(0)
            .unwrap()
            .processor
            .whole,
        3,
        "shown as they are"
    );
    // Nothing to unfold: only said again.
    press(&window, Key::Return);
    assert_eq!(lines(&window)[0], alpha("3,0"));
    press(&window, Key::DownArrow);
    send(&sampler, [two(5.0, 6.0)]);
    assert_eq!(lines(&window), [alpha("5,0"), beta("4,0")]);
    use_the_mouse(&window);
    assert!(lines(&window).contains(&beta("6,0")));
    // Clicked, then a key the list has no use for.
    window.global::<ui::Monitor>().set_current(0);
    window.global::<ui::LastInput>().set_keyboard(true);
    press(&window, Key::Insert);
    assert_eq!(
        lines(&window),
        [alpha("5,0"), beta("6,0")],
        "the line clicked, not the one before"
    );
}

#[test]
fn what_is_gone_leaves_the_list_at_the_next_key() {
    let (window, sampler) = on_monitor();
    let studio = || application("Studio", &[(5, 1.0, 100)]);
    let firefox = |processes: &[(u32, f64, u64)]| application("Firefox", processes);
    let first = [(41, 3.0, 100), (42, 2.0, 100), (43, 1.0, 100)];
    send(
        &sampler,
        [list(&[
            application("Brief", &[(1, 9.0, 100)]),
            firefox(&first),
            studio(),
        ])],
    );
    focus_list(&window);
    press(&window, Key::DownArrow);
    press(&window, Key::RightArrow);
    wait(HOLD);
    send(
        &sampler,
        [list(&[firefox(&[first[0], first[2]]), studio()])],
    );
    assert_eq!(names(&window), ["", "Firefox", "p41", "", "p43", "Studio"]);
    press(&window, Key::DownArrow);
    assert_eq!(names(&window), ["Firefox", "p41", "p43", "Studio"]);
    assert_eq!(
        window.global::<ui::Monitor>().get_current(),
        1,
        "one line below Firefox"
    );
}

#[test]
fn an_application_left_with_one_process_held_lists_those_it_has_now() {
    let (window, sampler) = on_monitor();
    let firefox = |processes: &[(u32, f64, u64)]| list(&[application("Firefox", processes)]);
    let (first, second, third) = ((41, 3.0, 100), (42, 2.0, 100), (43, 1.0, 100));
    send(&sampler, [firefox(&[first, second])]);
    focus_list(&window);
    press(&window, Key::RightArrow);
    send(&sampler, [firefox(&[first, third])]);
    press(&window, Key::DownArrow);
    assert_eq!(names(&window), ["Firefox", "p41", "p43"]);
    // Down to one, it folds, and stays so at its second.
    send(&sampler, [firefox(&[first])]);
    press(&window, Key::Home);
    send(&sampler, [firefox(&[first, second])]);
    assert_eq!(names(&window), ["Firefox"]);
    press(&window, Key::RightArrow);
    assert_eq!(names(&window), ["Firefox", "p41", "p42"]);
}

#[test]
fn a_screen_reader_finds_the_line_of_the_keyboard() {
    let (window, sampler) = on_monitor();
    send(&sampler, [many(2.0)]);
    focus_list(&window);
    crate::keyboard_list::KeyboardList {
        window: &window,
        view: "Rows::view",
        lines: 41,
        words: &|line| match line {
            0 => "Aaa,".to_owned(),
            line => format!("App {},", 99 + line),
        },
    }
    .says_the_place_of_each_line();
}
