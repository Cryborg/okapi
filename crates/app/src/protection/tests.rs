use std::cell::Cell;
use std::sync::Mutex;

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use okapi_tools::protection::Setting;
use slint::Model as _;
use slint::platform::Key;

use super::*;
use crate::cleaner::tests::{SIDEBAR_STOPS, button, buttons, press, shows, watch_until};
use crate::history::HistoryScreen;

/// 2026-11-14 at 22:00 UTC, moved by `later`.
const NOW: i64 = 1_794_693_600;

thread_local! {
    static SHIFT: Cell<i64> = const { Cell::new(0) };
    /// Set once a thread, however many windows its test opens.
    static PLATFORM: () = i_slint_backend_testing::init_no_event_loop();
}

fn now() -> Timestamp {
    Timestamp::from_second(NOW + SHIFT.with(Cell::get)).unwrap()
}

fn later(seconds: i64) {
    SHIFT.with(|shift| shift.set(shift.get() + seconds));
}

/// Seams of a machine nothing is read of.
pub fn nothing() -> ProtectionSeams {
    reading(|| Protection::UNREAD)
}

fn reading(read: impl Fn() -> Protection + Send + Sync + 'static) -> ProtectionSeams {
    ProtectionSeams {
        read: Arc::new(move |_| read()),
        now,
        zone: TimeZone::UTC,
    }
}

fn access(name: Name, ports: &[u16], from_network: bool) -> Access {
    Access {
        name,
        ports: ports.to_vec(),
        from_network,
    }
}

fn samba(from_network: bool) -> Access {
    let name = Name::Service {
        title: "Samba SMB Daemon".to_owned(),
        unit: Some("smbd".to_owned()),
    };
    access(name, &[139, 445], from_network)
}

fn calm() -> Protection {
    Protection {
        accesses: Some(Vec::new()),
        firewall: Firewall::UfwOff,
        ufw_installed: true,
        ssh: Ssh::Absent,
        automatic: None,
    }
}

fn exposed(advice: SshAdvice) -> Protection {
    Protection {
        accesses: Some(vec![samba(true)]),
        firewall: Firewall::UfwOffExposed(advice),
        ..calm()
    }
}

/// A window at the mockup's size on the protection page, that screen alone
/// followed, its first reading not taken yet.
fn opened(seams: ProtectionSeams) -> (ui::AppWindow, ProtectionScreen) {
    PLATFORM.with(|()| ());
    let window = ui::AppWindow::new().unwrap();
    slint::select_bundled_translation("").unwrap();
    window
        .window()
        .set_size(slint::PhysicalSize::new(1280, 800));
    let history = HistoryScreen::attach(&window, crate::history::tests::nowhere());
    let updates = UpdatesScreen::attach(&window, crate::updates::tests::nothing(), history);
    let screen = ProtectionScreen::attach(&window, seams, &updates, Language::French);
    window.set_page(ui::Page::Protection);
    screen.page_shown(ui::Page::Protection);
    slint::platform::update_timers_and_animations();
    (window, screen)
}

fn settle(window: &ui::AppWindow, screen: &ProtectionScreen) {
    watch_until(window, |_| screen.0.borrow().reading.is_none());
}

fn shown_as(protection: Protection) -> (ui::AppWindow, ProtectionScreen) {
    let (window, screen) = opened(reading(move || protection.clone()));
    settle(&window, &screen);
    (window, screen)
}

/// What a screen reader reads of a card.
pub fn card(window: &ui::AppWindow, kind: &str) -> String {
    ElementHandle::find_by_element_type_name(window, kind)
        .find(|card| card.accessible_role() == Some(AccessibleRole::Groupbox))
        .and_then(|card| card.accessible_label())
        .unwrap_or_else(|| panic!("no {kind}"))
        .into()
}

fn commands_shown(window: &ui::AppWindow) -> Vec<String> {
    ElementHandle::find_by_accessible_label(window, "Commande à copier")
        .filter_map(|field| field.accessible_value().map(String::from))
        .collect()
}

fn rows(window: &ui::AppWindow) -> Vec<String> {
    ElementHandle::find_by_element_type_name(window, "AccessRow")
        .filter(|row| row.accessible_role() == Some(AccessibleRole::ListItem))
        .filter_map(|row| row.accessible_label().map(String::from))
        .collect()
}

#[test]
fn the_firewall_card_says_what_it_is_and_what_to_run() {
    const WARNING: &str = "Une fois activé, il bloque les accès listés plus bas. Autorisez d'abord ceux dont vous avez besoin.";
    let off = format!("à regarder, ufw désactivé, {WARNING}");
    let own_port = format!("{off}, Autorisez d'abord le port de votre serveur SSH.");
    let cases: [(Firewall, &str, &[&str]); 13] = [
        (
            Firewall::Unread,
            "inconnu, L'état du pare-feu n'a pas pu être lu",
            &[],
        ),
        (Firewall::Firewalld, "firewalld actif", &[]),
        (Firewall::UfwOn, "bon, ufw actif", &[]),
        (
            Firewall::UfwOpen,
            "à regarder, ufw actif, mais il laisse tout entrer",
            &[],
        ),
        (
            Firewall::UfwUnread,
            "inconnu, L'état d'ufw n'a pas pu être lu",
            &["sudo ufw status"],
        ),
        (
            Firewall::RulesUnread,
            "inconnu, nftables est actif, seul l'administrateur peut lire ses règles",
            &["sudo nft list ruleset"],
        ),
        (Firewall::NoneFound, "Aucun pare-feu trouvé", &[]),
        (Firewall::FirewalldOff, "firewalld arrêté", &[]),
        (
            Firewall::UfwOffUnknown,
            "inconnu, ufw désactivé, les accès n'ont pas pu être lus",
            &[],
        ),
        (Firewall::UfwOff, "ufw désactivé", &[]),
        (
            Firewall::UfwOffExposed(SshAdvice::None),
            &off,
            &["sudo ufw enable"],
        ),
        (
            Firewall::UfwOffExposed(SshAdvice::Allow),
            &off,
            &["sudo ufw allow ssh", "sudo ufw enable"],
        ),
        (
            Firewall::UfwOffExposed(SshAdvice::OwnPort),
            &own_port,
            &["sudo ufw enable"],
        ),
    ];
    let current = Arc::new(Mutex::new(calm()));
    let read = Arc::clone(&current);
    let (window, screen) = opened(reading(move || read.lock().unwrap().clone()));
    for (firewall, said, commands) in cases {
        settle(&window, &screen);
        current.lock().unwrap().firewall = firewall;
        screen.read();
        settle(&window, &screen);
        assert_eq!(card(&window, "FirewallCard"), format!("Pare-feu, {said}"));
        assert_eq!(commands_shown(&window), commands, "{firewall:?}");
    }
}

#[test]
fn the_ssh_card_says_what_its_settings_allow() {
    let setting = |text: &str| Setting {
        text: text.to_owned(),
        file: "/etc/ssh/sshd_config.d/50-exemple.conf".into(),
        line: 3,
    };
    let place = "dans /etc/ssh/sshd_config.d/50-exemple.conf, ligne 3";
    let cases: [(Ssh, &str, &[&str]); 10] = [
        (Ssh::Unread, "inconnu, Son état n'a pas pu être lu", &[]),
        (Ssh::Stopped, "Arrêté", &[]),
        (
            Ssh::Refused,
            "inconnu, Seul l'administrateur peut lire ses réglages",
            &["sudo sshd -T"],
        ),
        (
            Ssh::Unreadable,
            "inconnu, Ses réglages n'ont pas pu être lus",
            &["sudo sshd -T"],
        ),
        (
            Ssh::Varies(setting("Match User exemple")),
            &format!("inconnu, Dépend du compte ou de l'adresse, Match User exemple, {place}"),
            &[],
        ),
        (
            Ssh::Combined(setting("AuthenticationMethods publickey,password")),
            &format!(
                "inconnu, Plusieurs vérifications sont combinées, AuthenticationMethods publickey,password, {place}"
            ),
            &[],
        ),
        (
            Ssh::EmptyPassword(setting("PermitEmptyPasswords yes")),
            &format!(
                "à regarder, Connexion sans mot de passe autorisée, PermitEmptyPasswords yes, {place}"
            ),
            &[],
        ),
        (
            Ssh::RootPassword(setting("PermitRootLogin yes")),
            &format!(
                "à regarder, Connexion de root par mot de passe autorisée, PermitRootLogin yes, {place}"
            ),
            &[],
        ),
        (Ssh::Password, "Connexion par mot de passe autorisée", &[]),
        (Ssh::KeyOnly, "bon, Connexion par clé seulement", &[]),
    ];
    for (ssh, said, commands) in cases {
        let (window, _screen) = shown_as(Protection {
            ssh: ssh.clone(),
            ..calm()
        });
        assert_eq!(card(&window, "SshCard"), format!("Serveur SSH, {said}"));
        assert_eq!(commands_shown(&window), commands, "{ssh:?}");
    }
}

#[test]
fn no_ssh_card_without_a_server_nor_before_it_is_known() {
    let cards = |window: &ui::AppWindow| {
        slint::platform::update_timers_and_animations();
        ElementHandle::find_by_element_type_name(window, "SshCard").count()
    };
    let (window, _screen) = shown_as(calm());
    assert_eq!(cards(&window), 0);
    let (window, screen) = opened(nothing());
    assert_eq!(cards(&window), 0);
    settle(&window, &screen);
    assert_eq!(cards(&window), 1);
}

#[test]
fn each_program_is_a_line_said_whole_the_local_ones_folded() {
    let docker = |published| Name::Docker { published };
    let (window, _screen) = shown_as(Protection {
        accesses: Some(vec![
            access(docker(true), &[8080], true),
            access(docker(false), &[9090], true),
            samba(true),
            access(Name::Unknown, &[5432], true),
            access(docker(true), &[81], false),
        ]),
        firewall: Firewall::UfwOn,
        ..calm()
    });
    assert_eq!(
        card(&window, "AccessCard"),
        "Accès depuis le réseau, Le pare-feu en bloque peut-être une partie."
    );
    let from_network = [
        "Docker, port 8080, joignable depuis le réseau, ufw ne bloque pas cet accès",
        "Docker, port 9090, joignable depuis le réseau",
        "Samba SMB Daemon, ports 139, 445, joignable depuis le réseau, smbd",
        "Programme inconnu, port 5432, joignable depuis le réseau",
    ];
    assert_eq!(rows(&window), from_network);
    let fold = button(&window, "Réservés à cet ordinateur : 1");
    assert_eq!(fold.accessible_expanded(), Some(false));
    fold.invoke_accessible_default_action();
    assert_eq!(fold.accessible_expanded(), Some(true));
    assert_eq!(
        rows(&window)[4],
        "Docker, port 81, réservé à cet ordinateur"
    );
}

#[test]
fn the_access_card_doubts_only_behind_a_firewall_that_runs() {
    let (window, _screen) = shown_as(exposed(SshAdvice::None));
    assert_eq!(card(&window, "AccessCard"), "Accès depuis le réseau");
}

#[test]
fn it_reads_again_each_time_it_shows() {
    let (told, readings) = mpsc::channel();
    let (window, screen) = opened(reading(move || {
        told.send(()).unwrap();
        calm()
    }));
    settle(&window, &screen);
    screen.page_shown(ui::Page::Home);
    screen.page_shown(ui::Page::Protection);
    settle(&window, &screen);
    assert_eq!(readings.try_iter().count(), 2);
}

#[test]
fn a_list_unread_is_never_an_empty_one() {
    let (window, _screen) = shown_as(calm());
    let said = || card(&window, "AccessCard");
    assert_eq!(said(), "Accès depuis le réseau, Aucun programme joignable");
    let (window, _screen) = shown_as(Protection::UNREAD);
    assert_eq!(
        card(&window, "AccessCard"),
        "Accès depuis le réseau, inconnu, La liste n'a pas pu être lue. Le détail est dans le journal."
    );
}

#[test]
fn a_reading_that_dies_leaves_everything_unknown() {
    let (window, screen) = opened(reading(|| panic!("the reading dies")));
    settle(&window, &screen);
    for kind in ["FirewallCard", "AccessCard"] {
        let said = card(&window, kind);
        assert!(said.contains("inconnu"), "{said}");
    }
}

#[test]
fn wheels_turn_until_the_first_reading_and_what_was_read_stays_after() {
    let (go, wait) = mpsc::channel::<()>();
    let wait = Mutex::new(wait);
    let (window, screen) = opened(reading(move || {
        wait.lock().unwrap().recv().unwrap();
        exposed(SshAdvice::None)
    }));
    let again = || button(&window, "Vérifier à nouveau");
    assert_eq!(card(&window, "FirewallCard"), "Pare-feu");
    assert!(shows(&window, "Lecture en cours"));
    assert_eq!(again().accessible_enabled(), Some(false));
    let width = again().size().width;
    go.send(()).unwrap();
    settle(&window, &screen);
    assert_eq!(again().size().width, width, "busy, it keeps its size");
    let said = card(&window, "FirewallCard");
    screen.read();
    slint::platform::update_timers_and_animations();
    assert!(screen.0.borrow().reading.is_some());
    assert_eq!(card(&window, "FirewallCard"), said);
    go.send(()).unwrap();
    settle(&window, &screen);
}

#[test]
fn the_moment_said_is_the_oldest_reading_s_and_follows_the_clock() {
    let (window, screen) = shown_as(calm());
    let updates = window.global::<ui::Updates>();
    updates.set_has_read(true);
    updates.set_minutes(0);
    assert!(shows(&window, "à l'instant"));
    later(120);
    i_slint_backend_testing::mock_elapsed_time(MINUTES_EVERY);
    slint::platform::update_timers_and_animations();
    assert!(shows(&window, "il y a 2 min"));
    updates.set_minutes(4);
    assert!(shows(&window, "il y a 4 min"));
    screen.page_shown(ui::Page::Home);
    assert!(!screen.0.borrow().minutes_timer.running());
}

/// How the updates screen stands after a reading with nothing to report.
fn fine(updates: &ui::Updates<'_>) {
    updates.set_install_step(ui::InstallStep::Idle);
    updates.set_step(ui::UpdatesStep::Read);
    updates.set_has_read(true);
    updates.set_previous_shown(false);
    updates.set_system_state(ui::SourceState::Read);
    updates.set_snaps_state(ui::SourceState::Read);
    updates.set_snap_lines(ModelRc::default());
    updates.set_system_count(0);
    updates.set_system_security(0);
    updates.set_system_held(0);
    updates.set_refresh_failed(false);
    updates.set_lists_old(false);
    updates.set_has_listed_at(true);
    updates.set_listed_at(ui::Moment {
        day: ui::DayKind::Other,
        day_of_month: 5,
        month: 12,
        ..ui::Moment::default()
    });
    updates.set_reboot(ui::RebootState::None);
}

/// What the updates card says, whether it leads to the updates, and what
/// makes it so.
type UpdatesCase = (&'static str, bool, fn(&ui::Updates<'_>));

fn updates_cases() -> [UpdatesCase; 18] {
    use ui::{InstallStep, RebootState, SourceFailure, SourceState, UpdatesStep};
    [
        ("bon, À jour", false, |_| {}),
        ("Installation…", true, |updates| {
            updates.set_install_step(InstallStep::Verifying);
        }),
        ("", false, |updates| updates.set_step(UpdatesStep::Idle)),
        // Its sources tell one by one: an old reading of the restart beside
        // a new one of the packages.
        ("", false, |updates| {
            updates.set_step(UpdatesStep::Searching);
        }),
        ("bon, À jour", false, |updates| {
            updates.set_step(UpdatesStep::Searching);
            updates.set_previous_shown(true);
        }),
        ("inconnu, PackageKit n'est pas installé", true, |updates| {
            updates.set_system_state(SourceState::Absent);
        }),
        (
            "inconnu, Le gestionnaire de mises à jour ne répond pas.",
            true,
            |updates| {
                updates.set_system_state(SourceState::Failed);
                updates.set_system_failure(SourceFailure::Unanswered);
            },
        ),
        (
            "à regarder, Des mises à jour de sécurité attendent, Redémarrage nécessaire",
            true,
            |updates| {
                updates.set_system_count(3);
                updates.set_system_security(1);
                updates.set_reboot(RebootState::Awaited);
            },
        ),
        ("12 mises à jour en attente", true, |updates| {
            updates.set_system_count(12);
        }),
        ("1 mise à jour en attente", true, |updates| {
            updates.set_snap_lines(ModelRc::new(VecModel::from(vec![ui::SnapLine::default()])));
        }),
        ("1 mise à jour retenue par le système", true, |updates| {
            updates.set_system_held(1);
        }),
        (
            "inconnu, La recherche n'a pas pu joindre Internet.",
            true,
            |updates| {
                updates.set_snaps_state(SourceState::Failed);
                updates.set_snaps_failure(SourceFailure::Offline);
            },
        ),
        (
            "inconnu, La recherche n'a pas pu joindre Internet.",
            true,
            |updates| {
                updates.set_refresh_failed(true);
                updates.set_refresh_failure(SourceFailure::Offline);
            },
        ),
        (
            "inconnu, Dernière recherche le 5 décembre",
            true,
            |updates| updates.set_lists_old(true),
        ),
        (
            "inconnu, Date de la dernière recherche inconnue",
            true,
            |updates| {
                updates.set_lists_old(true);
                updates.set_has_listed_at(false);
            },
        ),
        ("à regarder, Redémarrage nécessaire", false, |updates| {
            updates.set_reboot(RebootState::Awaited);
        }),
        (
            "inconnu, Impossible de savoir si un redémarrage est nécessaire",
            false,
            |updates| updates.set_reboot(RebootState::Unknown),
        ),
        ("bon, À jour", false, |updates| {
            updates.set_snaps_state(SourceState::Absent);
        }),
    ]
}

#[test]
fn the_updates_card_says_the_first_thing_that_matters() {
    let (window, _screen) = shown_as(calm());
    let updates = window.global::<ui::Updates>();
    for (said, leads, change) in updates_cases() {
        fine(&updates);
        change(&updates);
        let expected = if said.is_empty() {
            "Mises à jour".to_owned()
        } else {
            format!("Mises à jour, {said}")
        };
        assert_eq!(card(&window, "UpdatesCard"), expected);
        let button = buttons(&window, "Ouvrir les mises à jour");
        assert_eq!(button, usize::from(leads), "{expected}");
    }
    // What the card says besides is no sign of an installation.
    let global = window.global::<ui::Protection>();
    global.set_has_automatic(true);
    for (step, awaited) in [
        (ui::InstallStep::Idle, "Lecture en cours"),
        (ui::InstallStep::Running, "Installation en cours"),
    ] {
        fine(&updates);
        updates.set_step(ui::UpdatesStep::Idle);
        updates.set_install_step(step);
        assert!(shows(&window, awaited), "{awaited}");
    }
    fine(&updates);
    updates.set_system_count(1);
    button(&window, "Ouvrir les mises à jour").invoke_accessible_default_action();
    assert_eq!(window.get_page(), ui::Page::Updates);
}

#[test]
fn the_last_automatic_update_is_said_by_its_day_when_known() {
    let day = 24 * 3600;
    for (ago, said) in [
        (0, "aujourd'hui"),
        (day, "hier"),
        (9 * day, "le 5 novembre"),
    ] {
        let at = Timestamp::from_second(NOW - ago).unwrap();
        let (window, _screen) = shown_as(Protection {
            automatic: Some(at.into()),
            ..calm()
        });
        fine(&window.global::<ui::Updates>());
        assert_eq!(
            card(&window, "UpdatesCard"),
            format!("Mises à jour, bon, À jour, Installation automatique : dernier passage {said}")
        );
    }
}

#[test]
fn a_command_copied_says_so_a_moment_at_the_same_width() {
    let (window, screen) = shown_as(exposed(SshAdvice::Allow));
    // Its words are for the eye alone: told apart by their width.
    let words = || {
        slint::platform::update_timers_and_animations();
        button(&window, "Copier")
            .query_descendants()
            .match_id("ActionButton::label")
            .find_all()[0]
            .size()
            .width
    };
    let copy = || button(&window, "Copier");
    let (width, to_copy) = (copy().size().width, words());
    copy().invoke_accessible_default_action();
    assert_ne!(words(), to_copy);
    assert_eq!(copy().size().width, width);
    // Named the same for a screen reader.
    assert_eq!(buttons(&window, "Copier"), 2);
    i_slint_backend_testing::mock_elapsed_time(Duration::from_secs(2));
    assert_eq!(words(), to_copy);
    // Another command on the same line was not copied.
    copy().invoke_accessible_default_action();
    assert_ne!(words(), to_copy);
    screen.0.borrow().commands.set_row_data(0, SAY_UFW.into());
    assert_eq!(words(), to_copy);
}

#[test]
fn the_keyboard_goes_from_card_to_card_and_scrolls_to_what_it_reaches() {
    let mut protection = exposed(SshAdvice::None);
    let many = (0..30).map(|port| access(Name::Unknown, &[port], true));
    protection.accesses = Some(many.chain([samba(false)]).collect());
    protection.ssh = Ssh::Refused;
    let (window, _screen) = shown_as(protection);
    let updates = window.global::<ui::Updates>();
    fine(&updates);
    updates.set_system_count(1);
    let fold = || buttons(&window, "Réservés à cet ordinateur : 1");
    assert_eq!(fold(), 0, "below what shows");
    // Past the sidebar: check again, the list, the updates, the command,
    // its button, then the fold.
    for _ in 0..SIDEBAR_STOPS + 6 {
        press(&window, Key::Tab);
    }
    slint::platform::update_timers_and_animations();
    assert_eq!(fold(), 1);
    press(&window, Key::Space);
    assert!(window.global::<ui::Protection>().get_local_open());
    // Slint passes over the command, clipped below the window, to its button.
    let copied = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&copied);
    window
        .global::<ui::Protection>()
        .on_command_copied(move |command| record.borrow_mut().push(command));
    assert_eq!(commands_shown(&window), [""; 0], "below what shows");
    slint::platform::update_timers_and_animations();
    press(&window, Key::Tab);
    slint::platform::update_timers_and_animations();
    assert_eq!(commands_shown(&window), [SAY_SSH]);
    press(&window, Key::Space);
    assert_eq!(*copied.borrow(), [SAY_SSH]);
}
