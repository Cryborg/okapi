use serde::Deserialize;

use crate::rule_set::{RuleFileKind, steam_kind};
use crate::template::TemplatePath;
use crate::values::UniqueList;

/// The content of `steam.json`: where Steam libraries usually are.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SteamRules {
    #[serde(rename = "type", deserialize_with = "steam_kind")]
    pub(crate) kind: RuleFileKind,
    libraries: UniqueList<TemplatePath>,
}

impl SteamRules {
    /// The usual locations of Steam libraries.
    #[must_use]
    pub fn libraries(&self) -> &[TemplatePath] {
        &self.libraries
    }

    pub(crate) fn template_paths(&self) -> impl Iterator<Item = &TemplatePath> {
        self.libraries.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error_of(json: &str) -> String {
        serde_json::from_str::<SteamRules>(json)
            .unwrap_err()
            .to_string()
    }

    #[test]
    fn rejects_repeated_entries_and_unknown_fields() {
        for (json, expected) in [
            (
                r#"{"type": "steam", "libraries": ["${HOME}/s", "${HOME}/s"]}"#,
                "duplicate value `${HOME}/s`",
            ),
            (
                r#"{"type": "steam", "libraries": [], "redistPatterns": []}"#,
                "unknown field `redistPatterns`",
            ),
            (
                r#"{"type": "steam", "libraries": [], "command": "x"}"#,
                "unknown field `command`",
            ),
        ] {
            let error = error_of(json);
            assert!(error.starts_with(expected), "{json}: {error}");
        }
    }
}
