//! The automatic cleaning (`okapi automatic`), launched each week with
//! nobody watching: what it may remove, from the user's consent, settings
//! and choices. In doubt nothing goes, and the reason is traced.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use okapi_engine::{AUTOMATIC_MIN_AGE, CleanReceipt, CleanResult, OriginKey};
use okapi_store::{AutomaticConsent, Selections, Settings, StoreError};

/// Whether the user never turned it on, or turned it off: the run then ends
/// before it opens its journal, as it is launched each week for everyone. A
/// consent that cannot be read is not off: the run says why it stops.
pub fn is_off() -> bool {
    okapi_platform::state_directory().is_some_and(|state| {
        AutomaticConsent::load(&state).is_ok_and(|consent| consent.settings_file.is_none())
    })
}

/// `age`, that of an ordinary cleaning, raised to [`AUTOMATIC_MIN_AGE`] when
/// younger.
pub fn min_age(age: Duration) -> Duration {
    age.max(AUTOMATIC_MIN_AGE)
}

/// Whether the cleaning of `receipt` removed something, even in part: only
/// then does it get a history line, which else would become the last
/// cleaning shown to the user, having freed nothing.
pub fn removed_any(receipt: &CleanReceipt) -> bool {
    let removed = receipt
        .outcomes()
        .iter()
        .any(|outcome| removed_part(outcome.result()));
    if !removed {
        tracing::info!("nothing removed: no history line");
    }
    removed
}

const fn removed_part(result: CleanResult) -> bool {
    matches!(
        result,
        CleanResult::Removed { .. } | CleanResult::Partial { .. }
    )
}

/// Why nothing may be removed.
#[derive(Debug)]
pub enum Refusal {
    NoStateDirectory,
    /// The consent, the settings or the choices kept, at `path`.
    Unreadable {
        path: PathBuf,
        #[expect(dead_code, reason = "traced, through `Debug`")]
        error: StoreError,
    },
    /// The consent was given with the settings of this file.
    OtherSettings(PathBuf),
    /// The settings the consent was given with, once at this path, are gone,
    /// and the user's exclusions with them (D-77).
    NoSettings(PathBuf),
    /// The consent was withdrawn since [`is_off`].
    Withdrawn,
}

/// What the user agreed to, as read before the analysis.
#[derive(Debug, PartialEq, Eq)]
pub struct Agreement {
    config: PathBuf,
    state: PathBuf,
    settings: Settings,
    selections: Selections,
}

impl Agreement {
    /// The agreement of the user whose `settings` were just read in
    /// `config` (`None` when there are none), their consent and choices
    /// being kept in `state`.
    ///
    /// # Errors
    ///
    /// [`Refusal`], when the consent is not for these settings, when they
    /// are gone or when something cannot be read.
    pub fn read(
        config: &Path,
        state: Option<&Path>,
        settings: Option<Settings>,
    ) -> Result<Self, Refusal> {
        let state = state.ok_or(Refusal::NoStateDirectory)?;
        let consent = AutomaticConsent::load(state).map_err(|error| Refusal::Unreadable {
            path: AutomaticConsent::path(state),
            error,
        })?;
        if !consent.granted_for(&Settings::path(config)) {
            return Err(consent
                .settings_file
                .map_or(Refusal::Withdrawn, Refusal::OtherSettings));
        }
        let settings = settings.ok_or_else(|| Refusal::NoSettings(Settings::path(config)))?;
        let selections = Selections::load(state).map_err(|error| Refusal::Unreadable {
            path: Selections::path(state),
            error,
        })?;
        tracing::info!(
            unchecked = selections.unchecked.len(),
            "automatic cleaning agreed to"
        );
        Ok(Self {
            config: config.to_owned(),
            state: state.to_owned(),
            settings,
            selections,
        })
    }

    /// The rules the user unchecked among the Cleaner's results.
    pub const fn unchecked(&self) -> &BTreeSet<OriginKey> {
        &self.selections.unchecked
    }

    /// Whether the consent, the settings and the choices, read again just
    /// before the cleaning, are still those the analysis was made with.
    ///
    /// # Errors
    ///
    /// [`Refusal::NoSettings`], when the settings are gone since: unlike a
    /// change, the next run would not take it into account by itself.
    pub fn still_holds(&self) -> Result<bool, Refusal> {
        let now = match Settings::load_if_any(&self.config) {
            Ok(settings) => Self::read(&self.config, Some(&self.state), settings),
            Err(error) => Err(Refusal::Unreadable {
                path: Settings::path(&self.config),
                error,
            }),
        };
        match now {
            Ok(now) if now == *self => Ok(true),
            Err(gone @ Refusal::NoSettings(_)) => Err(gone),
            now => {
                tracing::warn!(before = ?self, ?now, "changed during the analysis: nothing is cleaned");
                Ok(false)
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::fs;

    use okapi_engine::KeepReason;
    use okapi_platform::AUTOMATIC_TIMER_PATH;

    use super::*;
    use crate::exit;

    /// The directories of a user who gave their consent, with settings and
    /// choices of their own.
    pub(crate) struct User {
        _directory: tempfile::TempDir,
        config: PathBuf,
        state: PathBuf,
    }

    impl User {
        pub(crate) fn new() -> Self {
            let directory = tempfile::tempdir().unwrap();
            let user = Self {
                config: directory.path().join("config"),
                state: directory.path().join("state"),
                _directory: directory,
            };
            fs::create_dir(&user.config).unwrap();
            user.write_settings(r#"{"version": 1, "exclusions": ["*.keep"]}"#);
            user.consent(Some(Settings::path(&user.config)));
            user.uncheck(&["pip"]);
            user
        }

        fn write_settings(&self, text: &str) {
            fs::write(Settings::path(&self.config), text).unwrap();
        }

        fn consent(&self, settings_file: Option<PathBuf>) {
            AutomaticConsent { settings_file }
                .save(&self.state)
                .unwrap();
        }

        pub(crate) fn lose_settings(&self) {
            fs::remove_file(Settings::path(&self.config)).unwrap();
        }

        pub(crate) fn uncheck(&self, applications: &[&str]) {
            let unchecked = applications
                .iter()
                .map(|id| vec!["app".to_owned(), (*id).to_owned()])
                .collect();
            Selections { unchecked }.save(&self.state).unwrap();
        }

        pub(crate) fn agreement(&self) -> Result<Agreement, Refusal> {
            let settings = Settings::load_if_any(&self.config).unwrap();
            Agreement::read(&self.config, Some(&self.state), settings)
        }
    }

    #[test]
    fn the_automatic_age_is_the_stricter_of_the_two() {
        let days = |days: u64| Duration::from_hours(days * 24);
        assert_eq!(min_age(days(1)), days(30));
        assert_eq!(min_age(days(60)), days(60));
    }

    #[test]
    fn a_partial_removal_counts_as_one() {
        let reason = KeepReason::Changed;
        assert!(removed_part(CleanResult::Removed { bytes: 0 }));
        assert!(removed_part(CleanResult::Partial { bytes: 0, reason }));
        assert!(!removed_part(CleanResult::Gone));
        assert!(!removed_part(CleanResult::Kept(reason)));
    }

    #[test]
    fn a_change_during_the_analysis_stops_the_cleaning() {
        type Change = (&'static str, fn(&User));
        let changes: [Change; 7] = [
            ("consent withdrawn", |user| user.consent(None)),
            ("consent for other settings", |user| {
                user.consent(Some(PathBuf::from("/elsewhere/settings.json")));
            }),
            ("consent unreadable", |user| {
                fs::write(AutomaticConsent::path(&user.state), "{").unwrap();
            }),
            ("exclusion added", |user| {
                user.write_settings(r#"{"version": 1, "exclusions": ["*.keep", "/data"]}"#);
            }),
            ("settings unreadable", |user| user.write_settings("{")),
            ("line unchecked", |user| user.uncheck(&["pip", "npm"])),
            ("choices unreadable", |user| {
                fs::write(Selections::path(&user.state), "{").unwrap();
            }),
        ];
        for (name, change) in changes {
            let user = User::new();
            let agreement = user.agreement().unwrap();
            assert!(
                agreement.still_holds().unwrap(),
                "nothing changed yet: {name}"
            );
            change(&user);
            assert!(!agreement.still_holds().unwrap(), "{name}");
        }
    }

    #[test]
    fn nothing_is_agreed_to_once_the_settings_are_gone() {
        let user = User::new();
        let agreement = user.agreement().unwrap();
        user.lose_settings();
        let gone = Settings::path(&user.config);
        assert!(
            matches!(user.agreement(), Err(Refusal::NoSettings(path)) if path == gone),
            "before the analysis"
        );
        assert!(
            matches!(agreement.still_holds(), Err(Refusal::NoSettings(path)) if path == gone),
            "just before the cleaning"
        );
        user.consent(None);
        assert!(
            matches!(user.agreement(), Err(Refusal::Withdrawn)),
            "turned off: no settings are needed"
        );
    }

    #[test]
    fn nothing_is_agreed_to_without_a_consent_for_these_settings_and_readable_choices() {
        let user = User::new();
        let agreement = user.agreement().unwrap();
        assert_eq!(
            *agreement.unchecked(),
            BTreeSet::from([vec!["app".to_owned(), "pip".to_owned()]])
        );
        assert!(matches!(
            Agreement::read(&user.config, None, Some(Settings::default())),
            Err(Refusal::NoStateDirectory)
        ));
        fs::write(Selections::path(&user.state), "{").unwrap();
        assert!(matches!(
            user.agreement(),
            Err(Refusal::Unreadable { path, .. }) if path == Selections::path(&user.state)
        ));
        let other = PathBuf::from("/elsewhere/settings.json");
        user.consent(Some(other.clone()));
        assert!(matches!(
            user.agreement(),
            Err(Refusal::OtherSettings(path)) if path == other
        ));
        user.consent(None);
        assert!(matches!(user.agreement(), Err(Refusal::Withdrawn)));
        fs::write(AutomaticConsent::path(&user.state), "{").unwrap();
        assert!(matches!(
            user.agreement(),
            Err(Refusal::Unreadable { path, .. }) if path == AutomaticConsent::path(&user.state)
        ));
    }

    /// The values `unit` gives `key`.
    fn values<'a>(unit: &'a str, key: &str) -> Vec<&'a str> {
        unit.lines()
            .filter_map(|line| line.strip_prefix(key)?.strip_prefix('='))
            .collect()
    }

    /// The package installs the timer where Okapi looks for it, and its
    /// service runs this command line, ends it as [`crate::interrupt`]
    /// expects and takes its exit codes for what they say.
    #[test]
    fn the_packaged_units_run_the_automatic_cleaning() {
        let package = include_str!("../../../packaging/linux/deb/assemble.sh");
        assert!(package.contains(&format!("\nreadonly TIMER={AUTOMATIC_TIMER_PATH}\n")));

        let service = include_str!("../../../packaging/linux/okapi-automatic.service");
        assert_eq!(values(service, "ExecStart"), ["/usr/bin/okapi automatic"]);
        assert!(package.contains("\"$built/okapi\" \"$root/usr/bin/okapi\"\n"));
        assert_eq!(values(service, "KillSignal"), ["SIGINT"]);
        let no_failure = [
            exit::PERMISSION_DENIED,
            exit::PARTIAL,
            exit::NOTHING_FOUND,
            exit::INTERRUPTED,
        ]
        .map(|code| code.to_string())
        .join(" ");
        assert_eq!(values(service, "SuccessExitStatus"), [no_failure]);
    }
}
