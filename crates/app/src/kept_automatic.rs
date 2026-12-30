//! The user's consent to the automatic cleaning (`okapi_store::AutomaticConsent`),
//! as the settings screen shows and changes it: read as the screen shows,
//! written off the interface's thread. The switch moves at once; a write that
//! fails puts it back to what the disk holds, and that is said.

use std::path::{Path, PathBuf};

use okapi_store::{AutomaticConsent, Replaced, Settings};

use crate::saving::{LastWrite, Saver};

/// The thread that writes the consent.
pub(crate) const SAVER_NAME: &str = "okapi-automatic-save";

/// Whether the package's timer is installed: without it nothing would ever
/// clean, so the screen offers nothing.
pub(crate) fn timer_installed() -> bool {
    #[cfg(target_os = "linux")]
    let installed = Path::new(okapi_platform::AUTOMATIC_TIMER_PATH).is_file();
    #[cfg(not(target_os = "linux"))]
    let installed = false;
    tracing::info!(installed, "automatic cleaning timer looked for");
    installed
}

/// The consent's two directories, and the thread that writes it.
pub struct KeptAutomatic {
    directories: Option<Directories>,
    /// None without the directories, when the thread did not start, or once
    /// it died.
    saver: Option<Saver<bool>>,
}

#[derive(Debug, Clone)]
struct Directories {
    config: PathBuf,
    state: PathBuf,
}

impl std::fmt::Debug for KeptAutomatic {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("KeptAutomatic")
            .field("directories", &self.directories)
            .finish_non_exhaustive()
    }
}

impl KeptAutomatic {
    pub(crate) fn start(config: Option<PathBuf>, state: Option<PathBuf>) -> Self {
        let Some(directories) = config
            .zip(state)
            .map(|(config, state)| Directories { config, state })
        else {
            tracing::warn!("no settings or state directory: automatic cleaning cannot be changed");
            return Self {
                directories: None,
                saver: None,
            };
        };
        let written = directories.clone();
        let saver = Saver::start(SAVER_NAME, Box::new(move |&on: &bool| keep(on, &written)))
            .inspect_err(|error| {
                tracing::error!(%error, "consent writer not started: automatic cleaning cannot be changed");
            })
            .ok();
        Self {
            directories: Some(directories),
            saver,
        }
    }

    /// Whether a choice can be written.
    pub(crate) fn writable(&self) -> bool {
        self.saver.is_some()
    }

    /// Whether the automatic cleaning is on, as the disk holds it; none when
    /// it cannot be told (traced).
    pub(crate) fn read(&self) -> Option<bool> {
        let directories = self.directories.as_ref()?;
        AutomaticConsent::load(&directories.state)
            .inspect_err(|error| {
                tracing::warn!(%error, "automatic cleaning consent unreadable: left as it is");
            })
            .ok()
            .map(|consent| consent.granted_for(&Settings::path(&directories.config)))
    }

    /// Hands the thread what the user chose; false when nothing can write it.
    pub(crate) fn choose(&self, on: bool) -> bool {
        self.saver.as_ref().is_some_and(|saver| saver.save(on))
    }

    /// What the writes done since the last look said.
    pub(crate) fn last_write(&self) -> LastWrite {
        self.saver
            .as_ref()
            .map_or(LastWrite::Gone, Saver::last_write)
    }

    /// Forgets a writer that died.
    pub(crate) fn drop_writer(&mut self) {
        self.saver = None;
    }

    /// Whether a choice is still being written.
    pub(crate) fn writing(&self) -> bool {
        self.saver.as_ref().is_some_and(Saver::writing)
    }

    /// Waits a little for the writes under way, and says how they ended.
    pub(crate) fn settle(&self) -> LastWrite {
        self.saver
            .as_ref()
            .map_or(LastWrite::Nothing, Saver::settle)
    }

    /// Lets the last choice be written, and waits for it a little.
    pub(crate) fn shut_down(&mut self) {
        if let Some(saver) = &mut self.saver {
            saver.shut_down();
        }
    }
}

/// Writes the consent, given (`on`) or withdrawn; whether it is kept.
fn keep(on: bool, directories: &Directories) -> bool {
    // D-77: the automatic cleaning removes nothing without settings, so they
    // exist before anything is agreed to.
    if on && !settings_kept(&directories.config) {
        tracing::info!("consent not given: the settings could not be written");
        return false;
    }
    let consent = AutomaticConsent {
        settings_file: on.then(|| Settings::path(&directories.config)),
    };
    // Traced by the store, with the step that failed.
    let kept = consent.save(&directories.state).is_ok();
    tracing::info!(on, kept, "automatic cleaning consent chosen");
    kept
}

/// Whether there are settings in `directory`, the defaults written when
/// there were none.
fn settings_kept(directory: &Path) -> bool {
    match Settings::load_if_any(directory) {
        Ok(Some(_)) => true,
        // Changed elsewhere: written by another since, so there are some.
        Ok(None) => matches!(
            Settings::default().save(directory, &Settings::default()),
            Ok(Replaced::Written | Replaced::ChangedElsewhere)
        ),
        Err(error) => {
            tracing::warn!(%error, "settings unreadable");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs::{self, Permissions};
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use i_slint_backend_testing::{AccessibleRole, ElementHandle};
    use okapi_rules::Language;
    use slint::ComponentHandle as _;
    use slint::platform::Key;

    use super::*;
    use crate::cleaner::Seams;
    use crate::cleaner::tests::{button, defaults, press, seams_never_scanning, shows};
    use crate::folder_chooser::Chosen;
    use crate::saving::WRITE_CHECK;
    use crate::settings::SettingsSeams;
    use crate::{Screens, ui};

    const NAME: &str = "Nettoyage automatique";

    /// A home folder, its state directory not made yet.
    struct Sandbox {
        home: tempfile::TempDir,
        installed: bool,
    }

    impl Sandbox {
        fn new() -> Self {
            Self {
                home: tempfile::tempdir().unwrap(),
                installed: true,
            }
        }

        fn config(&self) -> PathBuf {
            self.home.path().join(".config/okapi")
        }

        fn state(&self) -> PathBuf {
            self.home.path().join(".local/state/okapi")
        }

        fn seams(&self) -> SettingsSeams {
            let settings = crate::settings::tests::below(
                self.home.path(),
                Rc::new(|_, done| done(Chosen::Unavailable)),
            );
            SettingsSeams {
                state_directory: Some(self.state()),
                automatic_installed: self.installed,
                ..settings
            }
        }

        /// The window on the settings screen.
        fn window(&self) -> (ui::AppWindow, Screens) {
            let seams = Seams {
                read: Rc::new(|| Ok(defaults())),
                settings: self.seams(),
                ..seams_never_scanning()
            };
            let screens =
                crate::wide_window(seams, crate::dashboard::tests::inert(), Language::French);
            let window = screens.window.clone_strong();
            button(&window, "Réglages").invoke_accessible_default_action();
            slint::platform::update_timers_and_animations();
            assert!(shows(&window, "Okapi ne touche jamais à ce qui est ici."));
            (window, screens)
        }

        fn consented(&self) -> bool {
            AutomaticConsent::load(&self.state())
                .unwrap()
                .granted_for(&Settings::path(&self.config()))
        }

        fn consent_written(&self) -> bool {
            AutomaticConsent::path(&self.state()).exists()
        }
    }

    fn switch(window: &ui::AppWindow) -> Option<ElementHandle> {
        ElementHandle::find_by_accessible_label(window, NAME)
            .find(|element| element.accessible_role() == Some(AccessibleRole::Switch))
    }

    fn on(window: &ui::AppWindow) -> bool {
        switch(window).unwrap().accessible_checked().unwrap()
    }

    fn turn(window: &ui::AppWindow) {
        switch(window).unwrap().invoke_accessible_default_action();
        slint::platform::update_timers_and_animations();
    }

    fn act(window: &ui::AppWindow, label: &str) {
        button(window, label).invoke_accessible_default_action();
        slint::platform::update_timers_and_animations();
    }

    fn asked(window: &ui::AppWindow) -> bool {
        shows(window, "Activer le nettoyage automatique ?")
    }

    fn refused(window: &ui::AppWindow) -> bool {
        window.global::<ui::Preferences>().get_save_refused() == ui::SaveRefusal::Failed
    }

    /// Lets the screen's own clock see how the write ended.
    fn until_said(said: impl Fn() -> bool) {
        let begun = Instant::now();
        while !said() {
            assert!(begun.elapsed() < Duration::from_secs(10), "never said");
            std::thread::sleep(Duration::from_millis(5));
            i_slint_backend_testing::mock_elapsed_time(WRITE_CHECK);
            slint::platform::update_timers_and_animations();
        }
    }

    /// Waits for the writes under way, as the screen does when read again.
    fn written(window: &ui::AppWindow) {
        window.global::<ui::Preferences>().invoke_reload();
        slint::platform::update_timers_and_animations();
    }

    #[test]
    fn turning_it_on_asks_first() {
        let sandbox = Sandbox::new();
        let (window, _screens) = sandbox.window();
        assert!(!on(&window));
        assert!(shows(
            &window,
            "Okapi nettoie chaque semaine ce qui n'a pas changé depuis 30 jours."
        ));
        turn(&window);
        assert!(asked(&window));
        assert!(!on(&window), "the switch waits for the answer");
        act(&window, "Annuler");
        assert!(!asked(&window));
        turn(&window);
        assert!(asked(&window));
        press(&window, Key::Escape);
        assert!(!asked(&window));
        // The focus is on « Annuler »: Return agrees to nothing.
        turn(&window);
        press(&window, Key::Return);
        assert!(!asked(&window));
        written(&window);
        assert!(!on(&window));
        assert!(!sandbox.consent_written());
        assert!(!Settings::path(&sandbox.config()).exists());

        turn(&window);
        act(&window, "Activer");
        assert!(!asked(&window));
        assert!(on(&window));
        written(&window);
        assert!(on(&window));
        assert!(sandbox.consented());
    }

    #[test]
    fn turning_it_on_writes_the_settings_when_there_are_none() {
        let sandbox = Sandbox::new();
        let (window, _screens) = sandbox.window();
        turn(&window);
        act(&window, "Activer");
        written(&window);
        assert_eq!(
            Settings::load_if_any(&sandbox.config()).unwrap(),
            Some(Settings::default())
        );
        assert!(sandbox.consented());
    }

    #[test]
    fn turning_it_off_does_not_ask() {
        let sandbox = Sandbox::new();
        AutomaticConsent {
            settings_file: Some(Settings::path(&sandbox.config())),
        }
        .save(&sandbox.state())
        .unwrap();
        let (window, _screens) = sandbox.window();
        assert!(on(&window));
        turn(&window);
        assert!(!asked(&window));
        assert!(!on(&window));
        written(&window);
        assert!(!sandbox.consented());
    }

    #[test]
    fn the_row_is_absent_without_the_timer() {
        let sandbox = Sandbox {
            installed: false,
            ..Sandbox::new()
        };
        let (window, _screens) = sandbox.window();
        assert!(switch(&window).is_none());
        assert!(!shows(&window, NAME));
    }

    #[test]
    fn a_consent_that_cannot_be_read_locks_the_switch_off() {
        let sandbox = Sandbox::new();
        fs::create_dir_all(sandbox.state()).unwrap();
        fs::write(AutomaticConsent::path(&sandbox.state()), "{").unwrap();
        let (window, _screens) = sandbox.window();
        assert!(!on(&window));
        assert_eq!(switch(&window).unwrap().accessible_enabled(), Some(false));
    }

    #[test]
    fn a_write_that_fails_puts_the_switch_back() {
        let sandbox = Sandbox::new();
        let (window, _screens) = sandbox.window();
        // A link leading nowhere: no settings can be written there, so no
        // consent is given.
        symlink("/nonexistent", Settings::path(&sandbox.config())).unwrap();
        turn(&window);
        act(&window, "Activer");
        assert!(on(&window), "moved at once");
        until_said(|| refused(&window));
        assert!(!on(&window));
        assert!(!sandbox.consent_written());
        assert!(shows(
            &window,
            "Ce réglage n'a pas pu être enregistré (le détail est dans le journal)."
        ));
    }

    fn consent_for(sandbox: &Sandbox, settings_file: PathBuf) {
        AutomaticConsent {
            settings_file: Some(settings_file),
        }
        .save(&sandbox.state())
        .unwrap();
    }

    #[test]
    fn settings_that_cannot_be_written_give_no_consent() {
        let sandbox = Sandbox::new();
        let (window, _screens) = sandbox.window();
        // No settings directory, and none can be made.
        let parent = sandbox.home.path().join(".config");
        fs::remove_dir(sandbox.config()).unwrap();
        fs::set_permissions(&parent, Permissions::from_mode(0o500)).unwrap();
        turn(&window);
        act(&window, "Activer");
        until_said(|| refused(&window));
        fs::set_permissions(&parent, Permissions::from_mode(0o700)).unwrap();
        assert!(!on(&window));
        assert!(!sandbox.consent_written());
    }

    #[test]
    fn a_withdrawal_that_fails_leaves_the_switch_on() {
        let sandbox = Sandbox::new();
        consent_for(&sandbox, Settings::path(&sandbox.config()));
        // A link is read through and never written through.
        let file = AutomaticConsent::path(&sandbox.state());
        let kept = sandbox.state().join("kept.json");
        fs::rename(&file, &kept).unwrap();
        symlink(&kept, &file).unwrap();
        let (window, _screens) = sandbox.window();
        turn(&window);
        until_said(|| refused(&window));
        assert!(on(&window));
        assert!(sandbox.consented());

        // The next write that succeeds takes back what this switch said.
        fs::remove_file(&file).unwrap();
        fs::rename(&kept, &file).unwrap();
        turn(&window);
        until_said(|| !refused(&window));
        assert!(!on(&window));
    }

    #[test]
    fn unreadable_settings_do_not_keep_it_on() {
        let sandbox = Sandbox::new();
        consent_for(&sandbox, Settings::path(&sandbox.config()));
        fs::create_dir_all(sandbox.config()).unwrap();
        fs::write(Settings::path(&sandbox.config()), "{").unwrap();
        let (window, _screens) = sandbox.window();
        turn(&window);
        written(&window);
        assert!(!on(&window));
        assert!(!sandbox.consented());
    }

    #[test]
    fn linked_settings_leave_the_switch_usable_and_untouched() {
        let sandbox = Sandbox::new();
        let target = sandbox.home.path().join("dotfiles");
        let settings = Settings {
            deletion_log: true,
            ..Settings::default()
        };
        assert_eq!(
            settings.save(&target, &Settings::default()).unwrap(),
            Replaced::Written
        );
        fs::create_dir_all(sandbox.config()).unwrap();
        symlink(Settings::path(&target), Settings::path(&sandbox.config())).unwrap();
        let (window, _screens) = sandbox.window();
        turn(&window);
        act(&window, "Activer");
        written(&window);
        assert!(on(&window));
        assert!(sandbox.consented());
        assert_eq!(Settings::load_if_any(&target).unwrap(), Some(settings));
    }

    #[test]
    fn a_consent_given_for_other_settings_is_shown_off() {
        let sandbox = Sandbox::new();
        consent_for(
            &sandbox,
            sandbox.home.path().join("elsewhere/settings.json"),
        );
        let (window, _screens) = sandbox.window();
        assert!(!on(&window));
        turn(&window);
        act(&window, "Activer");
        written(&window);
        assert!(sandbox.consented());
    }
}
