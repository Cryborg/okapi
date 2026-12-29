//! The directories the browsers keep their data in, as the rules name them,
//! read once here for a scan and for the screen that adds a folder to clean.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use okapi_platform::FileIdentity;
use okapi_rules::{BrowserRules, TemplatePath, TemplateVariables};

use crate::paths::{NotADirectory, real_directory};
use crate::roots::BrowserRule;
use crate::walk::IdentityReader;

/// The directories that hold the profiles and the caches of the browsers, in
/// each of their installations: only a browser's own rules, which wait for
/// its lock, may empty them or anything below them. One absent or
/// unreadable is not among them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct BrowserFolders {
    /// By identity, each at its real place.
    directories: BTreeMap<FileIdentity, PathBuf>,
    /// Where a link in the place of one leads, with the link: no rule of a
    /// browser's reads it, but its profiles may well be there.
    linked: BTreeMap<FileIdentity, PathBuf>,
}

impl BrowserFolders {
    /// Those of every browser `rules` know.
    pub(crate) fn of_rules(
        rules: &BrowserRules,
        variables: &TemplateVariables,
        identity_of: IdentityReader,
    ) -> Self {
        let chromium = rules.chromium().iter().map(BrowserRule::Chromium);
        let firefox = rules.firefox().iter().map(BrowserRule::Firefox);
        Self::read(chromium.chain(firefox), variables, identity_of)
    }

    pub(crate) fn read<'a>(
        browsers: impl IntoIterator<Item = BrowserRule<'a>>,
        variables: &TemplateVariables,
        identity_of: IdentityReader,
    ) -> Self {
        let mut folders = Self::default();
        for browser in browsers {
            let templates: Vec<&TemplatePath> = match browser {
                BrowserRule::Chromium(chromium) => chromium.template_paths().collect(),
                BrowserRule::Firefox(firefox) => firefox.template_paths().collect(),
            };
            for template in templates {
                match template.resolve(variables) {
                    Ok(path) => folders.add(browser, &path, identity_of),
                    Err(error) => {
                        tracing::debug!(browser = browser.kind().key(), %template, %error, "browser folder not resolved: not reserved");
                    }
                }
            }
        }
        folders
    }

    fn add(&mut self, browser: BrowserRule<'_>, path: &Path, identity_of: IdentityReader) {
        let browser = browser.kind().key();
        match real_directory(path, identity_of) {
            Ok((real, metadata)) => {
                let Some(identity) = identity_of(&metadata) else {
                    tracing::debug!(browser, directory = %real.display(), "browser data without an identity: not reserved");
                    return;
                };
                tracing::debug!(browser, directory = %real.display(), "browser data reserved");
                self.directories.insert(identity, real);
            }
            Err(NotADirectory::Absent) => {}
            Err(NotADirectory::Link) => match fs::metadata(path) {
                Ok(metadata) => {
                    let Some(identity) = identity_of(&metadata) else {
                        tracing::debug!(browser, link = %path.display(), "browser folder a link to one without an identity: not reserved");
                        return;
                    };
                    tracing::debug!(browser, link = %path.display(), "browser folder a link: where it leads is reserved");
                    self.linked.insert(identity, path.to_path_buf());
                }
                Err(error) => {
                    tracing::debug!(browser, link = %path.display(), %error, "browser folder a link that leads nowhere readable");
                }
            },
            Err(refused) => {
                tracing::info!(browser, directory = %path.display(), ?refused, "browser folder not read: not reserved");
            }
        }
    }

    /// The one that is the directory of identity `identity` at the real path
    /// `real`, or holds it.
    pub(crate) fn holding(&self, identity: FileIdentity, real: &Path) -> Option<&Path> {
        self.directories
            .get(&identity)
            .or_else(|| {
                self.directories
                    .values()
                    .find(|directory| real.starts_with(directory))
            })
            .map(PathBuf::as_path)
    }

    /// The one of identity `identity`, or the link in the place of one that
    /// leads there.
    pub(crate) fn of_identity(&self, identity: FileIdentity) -> Option<&Path> {
        self.directories
            .get(&identity)
            .or_else(|| self.linked.get(&identity))
            .map(PathBuf::as_path)
    }

    /// What no walk enters from above: each of them, and where the links in
    /// the place of one lead.
    pub(crate) fn identities(&self) -> impl Iterator<Item = FileIdentity> {
        self.directories.keys().chain(self.linked.keys()).copied()
    }
}
