//! The user's consent to the automatic cleaning, given once. It is state, not
//! a setting: settings copied to another machine (dotfiles) never carry it.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{StoreError, file};

const AUTOMATIC_FILE: &str = "automatic.json";
/// The format this Okapi reads.
const AUTOMATIC_VERSION: u32 = 1;

/// Whether Okapi may clean by itself. A missing file means no.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomaticConsent {
    /// The settings file in use when the consent was given; none without
    /// consent. Another one may lack the user's exclusions: the consent is
    /// not for it.
    pub settings_file: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RawAutomaticConsent {
    #[expect(dead_code, reason = "checked by `file::check_version` first")]
    version: u32,
    /// Required, though it may be `null`: serde would take a missing one for
    /// a consent never given.
    #[serde(deserialize_with = "Option::deserialize")]
    settings_file: Option<PathBuf>,
}

impl AutomaticConsent {
    /// The file the consent of `directory` lives in.
    #[must_use]
    pub fn path(directory: &Path) -> PathBuf {
        directory.join(AUTOMATIC_FILE)
    }

    /// Reads the consent kept in `directory`; none when there is no file.
    ///
    /// # Errors
    ///
    /// [`StoreError::Unreadable`], [`StoreError::BrokenLink`],
    /// [`StoreError::NotAFile`], [`StoreError::TooLarge`],
    /// [`StoreError::UnsupportedVersion`] or [`StoreError::Invalid`].
    pub fn load(directory: &Path) -> Result<Self, StoreError> {
        let path = Self::path(directory);
        let settings_file = file::read_versioned::<RawAutomaticConsent>(&path, AUTOMATIC_VERSION)?
            .and_then(|raw| raw.settings_file);
        tracing::info!(path = %path.display(), ?settings_file, "automatic cleaning consent loaded");
        Ok(Self { settings_file })
    }

    /// Keeps the consent in `directory`, replacing the one there, unless
    /// that one cannot be read: it is then left as it is.
    ///
    /// # Errors
    ///
    /// Those of [`Self::load`] for a consent there that cannot be read, and
    /// those of an atomic write: [`StoreError::BrokenLink`],
    /// [`StoreError::NotAFile`] (a link there is never written through) or
    /// [`StoreError::Unwritable`] (also for a settings file whose name is
    /// not UTF-8).
    pub fn save(&self, directory: &Path) -> Result<(), StoreError> {
        file::replaceable(Self::load(directory))?;
        file::write_versioned(directory, AUTOMATIC_FILE, AUTOMATIC_VERSION, self)?;
        tracing::info!(path = %Self::path(directory).display(), settings_file = ?self.settings_file, "automatic cleaning consent kept");
        Ok(())
    }

    /// Whether the consent was given with the settings of `settings_file`.
    #[must_use]
    pub fn granted_for(&self, settings_file: &Path) -> bool {
        self.settings_file.as_deref() == Some(settings_file)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    const SETTINGS: &str = "/home/ana/.config/okapi/settings.json";

    fn given() -> AutomaticConsent {
        AutomaticConsent {
            settings_file: Some(PathBuf::from(SETTINGS)),
        }
    }

    #[test]
    fn a_consent_comes_back_as_it_was_kept_in_the_documented_form() {
        let directory = tempfile::tempdir().unwrap();
        given().save(directory.path()).unwrap();
        assert_eq!(AutomaticConsent::load(directory.path()).unwrap(), given());
        let text = fs::read_to_string(AutomaticConsent::path(directory.path())).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&text).unwrap(),
            serde_json::json!({"version": 1, "settingsFile": SETTINGS})
        );
    }

    #[test]
    fn consent_given_with_other_settings_is_none() {
        assert!(given().granted_for(Path::new(SETTINGS)));
        assert!(!given().granted_for(Path::new("/home/ana/.dotfiles/okapi/settings.json")));
    }

    #[test]
    fn no_file_or_a_consent_withdrawn_is_no_consent() {
        let directory = tempfile::tempdir().unwrap();
        let granted = || {
            AutomaticConsent::load(directory.path())
                .unwrap()
                .granted_for(Path::new(SETTINGS))
        };
        assert!(!granted(), "no file");
        given().save(directory.path()).unwrap();
        assert!(granted());
        AutomaticConsent::default().save(directory.path()).unwrap();
        assert!(!granted(), "withdrawn");
    }

    #[test]
    fn a_consent_that_cannot_be_read_is_an_error_never_replaced() {
        let directory = tempfile::tempdir().unwrap();
        let path = AutomaticConsent::path(directory.path());
        for text in [
            "{",
            r#"{"version": 1}"#,
            r#"{"settingsFile": "/s"}"#,
            r#"{"version": 1, "settingsFile": true}"#,
            r#"{"version": 1, "settingsFile": "/s", "weekly": true}"#,
            r#"{"version": 2, "settingsFile": "/s"}"#,
        ] {
            fs::write(&path, text).unwrap();
            assert!(AutomaticConsent::load(directory.path()).is_err(), "{text}");
            assert!(given().save(directory.path()).is_err(), "{text}");
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
        }
    }
}
