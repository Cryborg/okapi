//! Whether the session starts a file, as GNOME Session, Cinnamon's, systemd's
//! generator and snapd judge it.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use okapi_platform::DesktopEntry;

use super::Places;

const GNOME: &str = "GNOME";
/// Those whose session starts the files itself: GNOME Session, and
/// Cinnamon's, drawn from it.
const GNOME_SESSIONS: [&str; 3] = [GNOME, "Cinnamon", "X-Cinnamon"];
/// The only phase GNOME Session still starts, and the one of programs under
/// Cinnamon.
const APPLICATION_PHASE: &str = "Application";
/// The bits of a mode that let someone execute the file.
const EXECUTABLE: u32 = 0o111;

/// Why a file is left out of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Refusal {
    Gone,
    Unreadable,
    NotAnApplication,
    NoName,
    NoCommand,
    OtherDesktop,
    SessionManaged,
    NoProgram,
    /// In a snap's folder, but the snap names no such file.
    NotDeclared,
    Link,
}

impl Places {
    /// GNOME itself, not Cinnamon ([`Self::on_gnome_session`]).
    pub(super) fn on_gnome(&self) -> bool {
        self.on(GNOME)
    }

    /// Whether the session is GNOME's or drawn from it: it reads
    /// `X-GNOME-Autostart-enabled`, and passes over a file it cannot load.
    pub(super) fn on_gnome_session(&self) -> bool {
        GNOME_SESSIONS.iter().any(|desktop| self.on(desktop))
    }

    fn on(&self, desktop: &str) -> bool {
        self.desktops.iter().any(|name| name == desktop)
    }

    /// Whether a session of [`Self::on_gnome_session`] loads the file: it
    /// takes the next one of that name otherwise, whatever this one says
    /// (`gsm_app_new`, `csm_autostart_app_new`, and `GLib`'s
    /// `g_desktop_app_info_new_from_filename`, which asks for no `Name`).
    /// Cinnamon's loads every phase. A file `GLib` refuses for its form (a
    /// line without `=`) is taken for one it loads.
    pub(super) fn gnome_session_loads(&self, entry: &DesktopEntry) -> bool {
        entry.application && self.program_found(entry) && !(self.on_gnome() && other_phase(entry))
    }

    /// Why the session would not start `entry` even turned on, or why it is
    /// not the user's to turn off.
    pub(super) fn refusal(&self, entry: &DesktopEntry) -> Option<Refusal> {
        if !entry.application {
            return Some(Refusal::NotAnApplication);
        }
        if let Some(refusal) = unshowable(entry) {
            return Some(refusal);
        }
        if !entry.wanted_in(&self.desktops) || entry.refused_in(&self.desktops) {
            return Some(Refusal::OtherDesktop);
        }
        if entry.autostart.session_managed || other_phase(entry) {
            return Some(Refusal::SessionManaged);
        }
        (!self.program_found(entry)).then_some(Refusal::NoProgram)
    }

    /// [`Self::refusal`] as snapd judges the file of a snap: neither its
    /// type, its program (it runs the snap's own command), the keys of
    /// session managers nor `NotShowIn` (it reads `NotShownIn`).
    pub(super) fn snap_refusal(&self, entry: &DesktopEntry) -> Option<Refusal> {
        unshowable(entry)
            .or_else(|| (!entry.wanted_in(&self.desktops)).then_some(Refusal::OtherDesktop))
    }

    /// Whether the programs of `TryExec` and `Exec` are there; an empty one
    /// asks for none.
    fn program_found(&self, entry: &DesktopEntry) -> bool {
        entry
            .try_exec
            .as_deref()
            .is_none_or(|program| self.finds(program))
            && entry
                .exec
                .as_deref()
                .is_none_or(|command| program_of(command).is_some_and(|name| self.finds(&name)))
    }

    /// Whether `program`, a path or a name looked for in `PATH`, may be
    /// executed.
    fn finds(&self, program: &str) -> bool {
        if program.contains('/') {
            let path = Path::new(program);
            return path.is_absolute() && executable(path);
        }
        !program.is_empty()
            && self
                .programs
                .iter()
                .any(|folder| executable(&folder.join(program)))
    }
}

/// Whether `entry` lacks what a line of the list shows.
fn unshowable(entry: &DesktopEntry) -> Option<Refusal> {
    if entry.name.is_none() {
        Some(Refusal::NoName)
    } else if entry.exec.is_none() {
        Some(Refusal::NoCommand)
    } else {
        None
    }
}

fn other_phase(entry: &DesktopEntry) -> bool {
    entry
        .autostart
        .phase
        .as_deref()
        .is_some_and(|phase| phase != APPLICATION_PHASE)
}

fn executable(path: &Path) -> bool {
    fs::metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & EXECUTABLE != 0)
}

/// The program `command` names: its first word, once the whole is split as
/// `GLib` does (`g_shell_parse_argv`), which refuses a quote left open; `None`
/// then, or when there is no word.
fn program_of(command: &str) -> Option<String> {
    let mut program = String::new();
    let mut quote = None;
    let mut in_word = false;
    let mut complete = false;
    let mut characters = command.chars();
    while let Some(character) = characters.next() {
        let mut taken = None;
        match (quote, character) {
            (Some(open), _) if character == open => quote = None,
            (Some('"'), '\\') => {
                let escaped = characters.next()?;
                if !matches!(escaped, '"' | '\\' | '`' | '$') && !complete {
                    program.push('\\');
                }
                taken = Some(escaped);
            }
            (Some(_), _) => taken = Some(character),
            (None, ' ' | '\t') => {
                complete |= in_word;
                in_word = false;
            }
            // A comment, to the end.
            (None, '#') if !in_word => break,
            (None, '"' | '\'') => {
                quote = Some(character);
                in_word = true;
            }
            (None, '\\') => {
                taken = Some(characters.next()?);
                in_word = true;
            }
            (None, _) => {
                taken = Some(character);
                in_word = true;
            }
        }
        if !complete {
            program.extend(taken);
        }
    }
    (quote.is_none() && (complete || in_word)).then_some(program)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_is_the_first_word_of_a_command_split_whole() {
        for (command, program) in [
            ("solaar --window=hide", Some("solaar")),
            ("  '/opt/My App/run' %U", Some("/opt/My App/run")),
            (r#""/opt/a \"b\"/run" x"#, Some(r#"/opt/a "b"/run"#)),
            (r"/opt/My\ App/run", Some("/opt/My App/run")),
            (r#""a\b""#, Some(r"a\b")),
            ("a'b'c d", Some("abc")),
            ("run # \"a", Some("run")),
            // GLib loads neither.
            ("run \"a", None),
            ("'run", None),
            ("run a\\", None),
            (r#"run "x\y""#, Some("run")),
            ("run\t-x", Some("run")),
            ("a#b c", Some("a#b")),
            ("   ", None),
            ("# run", None),
        ] {
            assert_eq!(program_of(command).as_deref(), program, "{command}");
        }
    }
}
