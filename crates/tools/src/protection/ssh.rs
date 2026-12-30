//! What the SSH server asks of whoever signs in, as its settings are written
//! (`sshd_config`), read as sshd reads them. What may have been read wrong is
//! unknown, never good.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::firewall::ssh_may_run;
use super::{Sources, Units, settings};
use crate::one_line;

const SETTINGS: &str = "sshd_config";
/// The files included one from another beyond which sshd refuses to start.
const MOST_LEVELS: usize = 16;
/// What parts a keyword from its value.
const BLANKS: [char; 4] = [' ', '\t', '\r', '\n'];
/// What parts the words of a value.
const SPACES: [char; 2] = [' ', '\t'];

/// What the SSH server is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ssh {
    /// Not installed.
    Absent,
    /// systemd did not answer.
    Unread,
    /// It does not run: its settings were not read.
    Stopped,
    /// The administrator alone reads its settings.
    Refused,
    /// Its settings were not read, or not understood.
    Unreadable,
    /// A block of settings changes them for some accounts or addresses.
    Varies(Setting),
    /// Several checks are asked for in a row.
    Combined(Setting),
    /// An account without a password signs in.
    EmptyPassword(Setting),
    /// root signs in with its password.
    RootPassword(Setting),
    Password,
    KeyOnly,
}

/// A setting as it is written, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setting {
    pub text: String,
    pub file: PathBuf,
    /// From 1.
    pub line: usize,
}

/// Why the settings were not read whole.
#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("{} is read by the administrator alone", path.display())]
    Refused { path: PathBuf },
    #[error("{}: {reason}", path.display())]
    Unreadable {
        path: PathBuf,
        line: Option<usize>,
        reason: Reason,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum Reason {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("a line is not understood")]
    Syntax,
    #[error("a pattern of files to include is not understood")]
    Pattern,
    #[error("files are included one from another too many times")]
    TooDeep,
}

/// A setting that changes how one signs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Password,
    KeyboardInteractive,
    Pam,
    Root,
    EmptyPassword,
    Methods,
}

impl Key {
    /// The key of a keyword, whose case sshd ignores.
    fn of(keyword: &str) -> Option<Self> {
        match keyword.to_ascii_lowercase().as_str() {
            "passwordauthentication" => Some(Self::Password),
            "kbdinteractiveauthentication"
            | "challengeresponseauthentication"
            | "skeyauthentication" => Some(Self::KeyboardInteractive),
            "usepam" => Some(Self::Pam),
            "permitrootlogin" => Some(Self::Root),
            "permitemptypasswords" => Some(Self::EmptyPassword),
            "authenticationmethods" => Some(Self::Methods),
            _ => None,
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Password => "PasswordAuthentication",
            Self::KeyboardInteractive => "KbdInteractiveAuthentication",
            Self::Pam => "UsePAM",
            Self::Root => "PermitRootLogin",
            Self::EmptyPassword => "PermitEmptyPasswords",
            Self::Methods => "AuthenticationMethods",
        }
    }

    /// Whether `words` turn it on: for root, that its password is accepted;
    /// for the methods, that some are asked for. `None` when sshd would
    /// refuse them.
    fn turned_on(self, words: &[String]) -> Option<bool> {
        if self == Self::Methods {
            return match words {
                [] => None,
                [any] if any == "any" => Some(false),
                _ => Some(true),
            };
        }
        let [value] = words else { return None };
        match value.to_ascii_lowercase().as_str() {
            "yes" => Some(true),
            "no" => Some(false),
            "prohibit-password" | "without-password" | "forced-commands-only"
                if self == Self::Root =>
            {
                Some(false)
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Written {
    on: bool,
    setting: Setting,
}

/// How one signs in, as the settings are written.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Logins {
    /// The first value of each, the one sshd keeps.
    first: BTreeMap<Key, Written>,
    /// The first block that changes one of them.
    block: Option<Setting>,
}

impl Logins {
    /// Whether `key` is on, OpenSSH's own `default` where nothing is written.
    fn is_on(&self, key: Key, default: bool) -> bool {
        self.first.get(&key).map_or(default, |written| written.on)
    }

    fn turned_on(&mut self, key: Key) -> Option<Setting> {
        self.first
            .remove(&key)
            .filter(|written| written.on)
            .map(|written| written.setting)
    }
}

/// The SSH server, `units` being what systemd says of its own.
pub(super) fn read(sources: &dyn Sources, units: Option<&Units>) -> Ssh {
    if !sources.ssh_installed() {
        return Ssh::Absent;
    }
    let Some(units) = units else {
        return Ssh::Unread;
    };
    if !ssh_may_run(units) {
        tracing::info!("SSH server stopped, settings not read");
        return Ssh::Stopped;
    }
    match sources.ssh_logins() {
        Ok(logins) => verdict(logins),
        Err(SettingsError::Refused { path }) => {
            tracing::info!(path = %path.display(), "settings of the SSH server read by the administrator alone");
            Ssh::Refused
        }
        Err(SettingsError::Unreadable { path, line, reason }) => {
            let code = match &reason {
                Reason::Io(error) => error.raw_os_error(),
                Reason::Syntax | Reason::Pattern | Reason::TooDeep => None,
            };
            tracing::warn!(path = %path.display(), line, %reason, code, "settings of the SSH server not read");
            Ssh::Unreadable
        }
    }
}

fn verdict(mut logins: Logins) -> Ssh {
    if let Some(block) = logins.block {
        return Ssh::Varies(block);
    }
    if let Some(methods) = logins.turned_on(Key::Methods) {
        return Ssh::Combined(methods);
    }
    // Through PAM, the keyboard asks for the account's password too.
    let password = logins.is_on(Key::Password, true)
        || logins.is_on(Key::KeyboardInteractive, true) && logins.is_on(Key::Pam, false);
    if !password {
        return Ssh::KeyOnly;
    }
    if let Some(empty) = logins.turned_on(Key::EmptyPassword) {
        return Ssh::EmptyPassword(empty);
    }
    logins
        .turned_on(Key::Root)
        .map_or(Ssh::Password, Ssh::RootPassword)
}

/// How one signs in, by the settings in `directory` and those they include.
///
/// # Errors
/// A file or a folder not read, or a line that matters not understood.
pub(super) fn logins(directory: &Path) -> Result<Logins, SettingsError> {
    let mut reader = Reader {
        directory,
        logins: Logins::default(),
        files: 0,
    };
    reader.file(&directory.join(SETTINGS), 0, None)?;
    let Reader { logins, files, .. } = reader;
    for Written { setting, .. } in logins.first.values() {
        tracing::info!(setting = setting.text, file = %setting.file.display(), line = setting.line, "setting of the SSH server");
    }
    if let Some(block) = &logins.block {
        tracing::info!(block = block.text, file = %block.file.display(), line = block.line, "block that changes how one signs in");
    }
    tracing::info!(files, "settings of the SSH server read");
    Ok(logins)
}

struct Reader<'a> {
    directory: &'a Path,
    logins: Logins,
    files: usize,
}

impl Reader<'_> {
    /// Reads the file at `path`, `level` files deep, from inside `block`.
    fn file(
        &mut self,
        path: &Path,
        level: usize,
        block: Option<&Setting>,
    ) -> Result<(), SettingsError> {
        if level > MOST_LEVELS {
            return Err(unreadable(path, None, Reason::TooDeep));
        }
        let text = settings(path).map_err(|error| not_read(path, None, error))?;
        self.files += 1;
        let mut block = block.cloned();
        for (line, number) in text.lines().zip(1..) {
            let Some((keyword, value)) = keyword(line) else {
                continue;
            };
            let words = || {
                words(value)
                    .filter(|words| !words.is_empty())
                    .ok_or_else(|| unreadable(path, Some(number), Reason::Syntax))
            };
            let setting = |text: &str| Setting {
                text: one_line(text),
                file: path.to_owned(),
                line: number,
            };
            if keyword.eq_ignore_ascii_case("Include") {
                for pattern in words()? {
                    let files = included(self.directory, &pattern)
                        .map_err(|refusal| refusal.at(path, number))?;
                    tracing::debug!(
                        pattern,
                        files = files.len(),
                        "settings of the SSH server included"
                    );
                    for file in files {
                        self.file(&file, level + 1, block.as_ref())?;
                    }
                }
            } else if keyword.eq_ignore_ascii_case("Match") {
                words()?;
                block = Some(setting(line));
            } else if let Some(key) = Key::of(keyword) {
                let words = words()?;
                let on = key
                    .turned_on(&words)
                    .ok_or_else(|| unreadable(path, Some(number), Reason::Syntax))?;
                if let Some(block) = &block {
                    self.logins.block.get_or_insert_with(|| block.clone());
                } else if let Entry::Vacant(first) = self.logins.first.entry(key) {
                    let setting = setting(&format!("{} {}", key.name(), words.join(" ")));
                    first.insert(Written { on, setting });
                }
            }
        }
        Ok(())
    }
}

fn unreadable(path: &Path, line: Option<usize>, reason: Reason) -> SettingsError {
    SettingsError::Unreadable {
        path: path.to_owned(),
        line,
        reason,
    }
}

fn not_read(path: &Path, line: Option<usize>, error: io::Error) -> SettingsError {
    if error.kind() == io::ErrorKind::PermissionDenied {
        SettingsError::Refused {
            path: path.to_owned(),
        }
    } else {
        unreadable(path, line, error.into())
    }
}

/// The keyword of a line and what follows it, as `strdelim` parts them: by
/// blanks, or a single `=`. `None` for a line that says nothing.
fn keyword(line: &str) -> Option<(&str, &str)> {
    let line = line
        .trim_end_matches(|character| BLANKS.contains(&character) || character == '\x0c')
        .trim_start_matches(BLANKS);
    if line.starts_with('#') {
        return None;
    }
    if let Some(quoted) = line.strip_prefix('"') {
        let (keyword, value) = quoted.split_once('"')?;
        return Some((keyword, value.trim_start_matches(BLANKS)));
    }
    let end = line
        .find(|character| BLANKS.contains(&character) || character == '=')
        .unwrap_or(line.len());
    let (keyword, value) = line.split_at(end);
    let value = value.trim_start_matches(BLANKS);
    let value = value.strip_prefix('=').unwrap_or(value);
    (!keyword.is_empty()).then(|| (keyword, value.trim_start_matches(BLANKS)))
}

/// The words of a value, as `argv_split` parts them, up to a comment. `None`
/// for a quote left open, or a backslash, which few write and none is judged
/// by.
fn words(value: &str) -> Option<Vec<String>> {
    if value.contains('\\') {
        return None;
    }
    let mut words = Vec::new();
    let mut rest = value.trim_start_matches(SPACES);
    while !rest.is_empty() && !rest.starts_with('#') {
        let mut word = String::new();
        while let Some(character) = rest.chars().next().filter(|next| !SPACES.contains(next)) {
            rest = &rest[character.len_utf8()..];
            if matches!(character, '"' | '\'') {
                let (quoted, after) = rest.split_once(character)?;
                word.push_str(quoted);
                rest = after;
            } else {
                word.push(character);
            }
        }
        words.push(word);
        rest = rest.trim_start_matches(SPACES);
    }
    Some(words)
}

/// Why the files of an `Include` are not known.
#[derive(Debug)]
enum IncludeRefusal {
    Pattern,
    Folder(PathBuf, io::Error),
}

impl IncludeRefusal {
    /// The error of the `Include` at this line of `path`.
    fn at(self, path: &Path, line: usize) -> SettingsError {
        match self {
            Self::Pattern => unreadable(path, Some(line), Reason::Pattern),
            Self::Folder(folder, error) => not_read(&folder, None, error),
        }
    }
}

/// The files `pattern` names, in the order sshd reads them. Its last part
/// alone may hold a `*`: another pattern is not guessed at.
fn included(directory: &Path, pattern: &str) -> Result<Vec<PathBuf>, IncludeRefusal> {
    if pattern.is_empty() || pattern.starts_with('~') || pattern.contains(['?', '[']) {
        return Err(IncludeRefusal::Pattern);
    }
    let path = directory.join(pattern);
    if !pattern.contains('*') {
        return match fs::symlink_metadata(&path) {
            Ok(_) => Ok(vec![path]),
            Err(error) if is_missing(&error) => Ok(Vec::new()),
            Err(error) => Err(IncludeRefusal::Folder(path, error)),
        };
    }
    let (folder, name) = pattern.rsplit_once('/').unwrap_or(("", pattern));
    if folder.contains('*') {
        return Err(IncludeRefusal::Pattern);
    }
    let folder = if pattern.starts_with('/') {
        Path::new("/").join(folder)
    } else {
        directory.join(folder)
    };
    let listed = fs::read_dir(&folder).and_then(|entries| {
        entries
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<io::Result<Vec<_>>>()
    });
    let mut names = match listed {
        Ok(names) => names,
        Err(error) if is_missing(&error) => Vec::new(),
        Err(error) => return Err(IncludeRefusal::Folder(folder, error)),
    };
    names.retain(|found| {
        let found = found.to_string_lossy();
        (name.starts_with('.') || !found.starts_with('.')) && fits(name, &found)
    });
    names.sort();
    Ok(names.into_iter().map(|name| folder.join(name)).collect())
}

/// Whether sshd takes `error` for a pattern without a file.
fn is_missing(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// Whether `name` is what `pattern` says, each `*` standing for anything.
fn fits(pattern: &str, name: &str) -> bool {
    let Some((start, others)) = pattern.split_once('*') else {
        return name == pattern;
    };
    let (middles, end) = others.rsplit_once('*').unwrap_or(("", others));
    name.strip_prefix(start)
        .and_then(|rest| rest.strip_suffix(end))
        .and_then(|rest| {
            middles.split('*').try_fold(rest, |rest, middle| {
                rest.split_once(middle).map(|(_, after)| after)
            })
        })
        .is_some()
}

#[cfg(test)]
mod tests;
