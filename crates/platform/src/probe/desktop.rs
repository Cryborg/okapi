use std::borrow::Cow;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use okapi_rules::Language;

use super::capped::{read_capped, read_capped_bytes, read_up_to};

/// Far beyond any `.desktop` file.
const DESKTOP_LIMIT: usize = 1024 * 1024;
/// The group that describes the application (its actions have their own
/// names).
const ENTRY_GROUP: &str = "[Desktop Entry]";
/// The names a flatpak's launcher had before it was renamed.
const KEY_RENAMED_FROM: &str = "X-Flatpak-RenamedFrom";

/// The name of the application whose `.desktop` identifier is `identifier`
/// (`google-chrome`), from the first folder of applications whose file
/// gives one, in `language` when it has it, else its plain `Name`. `None`
/// when no file gives one.
///
/// # Errors
///
/// The last error met reading a file that exists, when none gave a name
/// (the system's, or [`io::ErrorKind::InvalidData`]).
pub fn application_name(identifier: &str, language: Language) -> io::Result<Option<String>> {
    application_name_in(&data_directories(), identifier, names_in(language))
}

/// The `Name[...]` keys of `language`, the most precise first.
const fn names_in(language: Language) -> &'static [&'static str] {
    match language {
        Language::French => &["fr_FR", "fr"],
        // The plain `Name` is in English.
        Language::English => &[],
    }
}

fn application_name_in(
    directories: &[PathBuf],
    identifier: &str,
    languages: &[&str],
) -> io::Result<Option<String>> {
    if !super::names_a_file(identifier) {
        return Ok(None);
    }
    let mut failure = None;
    for directory in directories {
        for file in launcher_files(directory, identifier) {
            match desktop_name(&file, languages) {
                Ok(Some(name)) => return Ok(Some(name)),
                Ok(None) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => failure = Some(error),
            }
        }
    }
    failure.map_or(Ok(None), Err)
}

/// The files `identifier` may name in `directory`: at its top, then in the
/// subfolders it has, each `/` of their path a `-` of the identifier
/// (`kde-foo` is `kde-foo.desktop` or `kde/foo.desktop`).
fn launcher_files(directory: &Path, identifier: &str) -> Vec<PathBuf> {
    let mut files = vec![directory.join(format!("{identifier}.desktop"))];
    for (dash, separator) in identifier.match_indices('-') {
        let folder = &identifier[..dash];
        let subfolder = directory.join(folder);
        if super::names_a_file(folder) && subfolder.is_dir() {
            files.extend(launcher_files(
                &subfolder,
                &identifier[dash + separator.len()..],
            ));
        }
    }
    files
}

/// The name a `.desktop` file gives its application.
fn desktop_name(path: &Path, languages: &[&str]) -> io::Result<Option<String>> {
    read_capped(path, DESKTOP_LIMIT).map(|text| parse_desktop_name(&text, languages))
}

pub(crate) fn parse_desktop_name(text: &str, languages: &[&str]) -> Option<String> {
    parse_desktop_entry(text, languages).name
}

/// What a `.desktop` file says of its application, read as data: its
/// command (`Exec`) is a text to show and to look its program up, never run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DesktopEntry {
    /// In the language asked when the file has it, else its plain `Name`.
    pub name: Option<String>,
    /// Its plain `Name`, in no language.
    pub plain_name: Option<String>,
    /// `StartupWMClass`: the class its windows say.
    pub wm_class: Option<String>,
    /// `X-Flatpak-RenamedFrom`: the launchers' names it had before being
    /// renamed (`<old-id>.desktop`), as flatpak writes them.
    pub renamed_from: Vec<String>,
    /// A name in the icon theme, or a path.
    pub icon: Option<String>,
    /// `Type=Application`.
    pub application: bool,
    pub no_display: bool,
    pub hidden: bool,
    pub only_show_in: Vec<String>,
    pub not_show_in: Vec<String>,
    /// `Comment`, in the language asked when the file has it, else the plain
    /// one.
    pub comment: Option<String>,
    /// `Exec`, as written.
    pub exec: Option<String>,
    /// `TryExec`: the program without which the entry is ignored.
    pub try_exec: Option<String>,
    pub autostart: AutostartKeys,
}

/// The keys of desktops and session managers read only in a file of an
/// `autostart` folder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AutostartKeys {
    /// `X-GNOME-Autostart-enabled`, there and not true: GNOME and Cinnamon do
    /// not start it.
    pub gnome_off: bool,
    /// `X-systemd-skip` or `X-GNOME-HiddenUnderSystemd`: the session starts it
    /// by its own means.
    pub session_managed: bool,
    /// `X-GNOME-Autostart-Phase`.
    pub phase: Option<String>,
}

impl DesktopEntry {
    /// The key that says a file is to be taken as deleted.
    pub const HIDDEN_KEY: &str = "Hidden";
    /// The key of GNOME that says whether it starts with the session.
    pub const GNOME_ENABLED_KEY: &str = "X-GNOME-Autostart-enabled";

    /// Whether the menu of a session on `desktops` (`XDG_CURRENT_DESKTOP`)
    /// shows it: an application, neither hidden nor kept from the menu,
    /// meant for one of them if it names any, for none it refuses.
    #[must_use]
    pub fn shown_in(&self, desktops: &[String]) -> bool {
        self.application
            && !self.no_display
            && !self.hidden
            && self.wanted_in(desktops)
            && !self.refused_in(desktops)
    }

    /// Whether `OnlyShowIn` leaves it to a session on `desktops`.
    #[must_use]
    pub fn wanted_in(&self, desktops: &[String]) -> bool {
        self.only_show_in.is_empty() || names_one_of(&self.only_show_in, desktops)
    }

    /// Whether `NotShowIn` keeps it from a session on `desktops`.
    #[must_use]
    pub fn refused_in(&self, desktops: &[String]) -> bool {
        names_one_of(&self.not_show_in, desktops)
    }
}

fn names_one_of(list: &[String], desktops: &[String]) -> bool {
    list.iter().any(|desktop| desktops.contains(desktop))
}

/// What a line of a `.desktop` file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopLine<'a> {
    /// The header of the group that describes the application.
    EntryHeader,
    /// A key of that group.
    EntryKey { key: &'a str, value: &'a str },
    /// Anything else: another group and its keys, a comment, an empty line.
    Other,
}

/// The lines of `text`, a `.desktop` file, each whole (its end of line
/// included: joined, they are `text`) with what it is.
pub fn desktop_lines(text: &str) -> impl Iterator<Item = (&str, DesktopLine<'_>)> {
    let mut in_entry = false;
    text.split_inclusive('\n').map(move |whole| {
        let line = whole.trim();
        if line.starts_with('[') {
            in_entry = line == ENTRY_GROUP;
            if in_entry {
                return (whole, DesktopLine::EntryHeader);
            }
        }
        let content = match line.split_once('=') {
            Some((key, value)) if in_entry && !line.starts_with('#') => DesktopLine::EntryKey {
                key: key.trim(),
                value: value.trim(),
            },
            _ => DesktopLine::Other,
        };
        (whole, content)
    })
}

/// The text of `file`, a `.desktop` file opened without waiting.
///
/// # Errors
///
/// The system's error, or [`io::ErrorKind::InvalidData`] when it is not a
/// regular file, not UTF-8 or far too long for one.
pub fn read_desktop_file(file: File) -> io::Result<String> {
    let invalid = |error: Box<dyn std::error::Error + Send + Sync>| {
        io::Error::new(io::ErrorKind::InvalidData, error)
    };
    if !file.metadata()?.is_file() {
        return Err(invalid("not a regular file".into()));
    }
    String::from_utf8(read_up_to(file, DESKTOP_LIMIT)?).map_err(|error| invalid(error.into()))
}

/// What `text`, a `.desktop` file, says of its application, in `language`
/// when it has it.
#[must_use]
pub fn desktop_entry_of(text: &str, language: Language) -> DesktopEntry {
    parse_desktop_entry(text, names_in(language))
}

/// What the `.desktop` file at `path` says of its application, its name in
/// `language` when it has it.
///
/// # Errors
///
/// The system's error, or [`io::ErrorKind::InvalidData`] when the file is
/// not UTF-8 or far too long for one.
pub fn desktop_entry(path: &Path, language: Language) -> io::Result<DesktopEntry> {
    read_capped(path, DESKTOP_LIMIT).map(|text| desktop_entry_of(&text, language))
}

/// [`desktop_entry`], a byte not in UTF-8 read as
/// [`char::REPLACEMENT_CHARACTER`]: for a launcher read for what it says of
/// its application, not for a menu (which would refuse the file).
///
/// # Errors
///
/// Those of [`desktop_entry`], except for UTF-8. A file not in UTF-8 is
/// refused ([`io::ErrorKind::InvalidData`]) when a group's header or a key's
/// name holds such a byte, or when it names `X-Flatpak-RenamedFrom`: one
/// byte damaged in place of a `[`, a `=` or a line's end hides a group or a
/// key, and the former names would be lost unseen. Two bytes damaged may
/// still hide them: a launcher is not checked against every damage.
pub fn desktop_entry_lossy(path: &Path, language: Language) -> io::Result<DesktopEntry> {
    let bytes = read_capped_bytes(path, DESKTOP_LIMIT)?;
    let text = String::from_utf8_lossy(&bytes);
    if let Cow::Owned(text) = &text {
        let refused = |why: &str| Err(io::Error::new(io::ErrorKind::InvalidData, why));
        let damaged_name = text.lines().map(str::trim).any(|line| {
            line.contains(char::REPLACEMENT_CHARACTER)
                && !line.starts_with('#')
                && (line.starts_with('[')
                    || line
                        .split_once('=')
                        .is_some_and(|(key, _)| key.contains(char::REPLACEMENT_CHARACTER)))
        });
        if damaged_name {
            return refused("a group's header or a key's name not in UTF-8");
        }
        if text.contains(KEY_RENAMED_FROM) {
            return refused("not in UTF-8 while it names its former names");
        }
    }
    Ok(parse_desktop_entry(&text, names_in(language)))
}

pub(crate) fn parse_desktop_entry(text: &str, languages: &[&str]) -> DesktopEntry {
    let mut name = Localized::new(languages);
    let mut comment = Localized::new(languages);
    let mut entry = DesktopEntry::default();
    let list = |value: &str| {
        value
            .split(';')
            .filter(|desktop| !desktop.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let filled = |value: &str| Some(value.to_owned()).filter(|value| !value.is_empty());
    for (_, line) in desktop_lines(text) {
        let DesktopLine::EntryKey { key, value } = line else {
            continue;
        };
        match key {
            "StartupWMClass" => entry.wm_class = filled(value),
            KEY_RENAMED_FROM => entry.renamed_from = list(value),
            "Icon" => entry.icon = filled(value),
            "Type" => entry.application = value == "Application",
            "NoDisplay" => entry.no_display = value == "true",
            DesktopEntry::HIDDEN_KEY => entry.hidden = value == "true",
            "OnlyShowIn" => entry.only_show_in = list(value),
            "NotShowIn" => entry.not_show_in = list(value),
            "Exec" => entry.exec = filled(value),
            "TryExec" => entry.try_exec = filled(value),
            DesktopEntry::GNOME_ENABLED_KEY => entry.autostart.gnome_off = !gnome_true(value),
            "X-systemd-skip" | "X-GNOME-HiddenUnderSystemd" => {
                entry.autostart.session_managed |= value == "true";
            }
            "X-GNOME-Autostart-Phase" => entry.autostart.phase = Some(value.to_owned()),
            _ => {
                name.read("Name", key, value);
                comment.read("Comment", key, value);
            }
        }
    }
    entry.name = name.best();
    entry.plain_name = name.plain.and_then(filled);
    entry.comment = comment.best();
    entry
}

/// A text the file gives in several languages.
struct Localized<'a> {
    languages: &'a [&'a str],
    plain: Option<&'a str>,
    /// In each of `languages`.
    translated: Vec<Option<&'a str>>,
}

impl<'a> Localized<'a> {
    fn new(languages: &'a [&'a str]) -> Self {
        Self {
            languages,
            plain: None,
            translated: vec![None; languages.len()],
        }
    }

    /// Takes `value` if `key` is `wanted`, plain or in one of the languages.
    fn read(&mut self, wanted: &str, key: &str, value: &'a str) {
        let Some(rest) = key.strip_prefix(wanted) else {
            return;
        };
        if rest.is_empty() {
            self.plain = Some(value);
        } else if let Some(language) = rest
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
            && let Some(rank) = self.languages.iter().position(|asked| *asked == language)
        {
            self.translated[rank] = Some(value);
        }
    }

    /// The first language asked that has it, else the plain one.
    fn best(&self) -> Option<String> {
        self.translated
            .iter()
            .copied()
            .flatten()
            .chain(self.plain)
            .find(|text| !text.is_empty())
            .map(str::to_owned)
    }
}

/// Whether GNOME takes `value` for true, as `GKeyFile` does.
fn gnome_true(value: &str) -> bool {
    matches!(value, "true" | "1")
}

/// Where `.desktop` files are looked for, most personal first: the
/// `applications` folder of `$XDG_DATA_HOME` (`~/.local/share`), then of each
/// of `$XDG_DATA_DIRS` (`/usr/local/share:/usr/share`). Empty where unknown.
fn data_directories() -> Vec<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        crate::variables::data_directories()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The start of `google-chrome.desktop`: its actions name themselves in
    /// French, the application does not.
    const CHROME: &str = "\
[Desktop Entry]
Version=1.0
Name=Google Chrome
GenericName=Web Browser
GenericName[fr]=Navigateur Web
Exec=/usr/bin/google-chrome-stable %U

[Desktop Action new-window]
Name=New Window
Name[fr]=Nouvelle fenêtre

[Desktop Action new-private-window]
Name=New Incognito Window
Name[fr]=Nouvelle fenêtre de navigation privée
";

    #[test]
    fn the_name_is_the_application_s_never_an_action_s() {
        assert_eq!(
            parse_desktop_name(CHROME, &["fr_FR", "fr"]).as_deref(),
            Some("Google Chrome")
        );
    }

    #[test]
    fn the_first_language_asked_wins_then_the_plain_name() {
        let text =
            "[Desktop Entry]\nName=Files\nName[fr]=Fichiers\nName[fr_FR]=Fichiers (France)\n";
        assert_eq!(
            parse_desktop_name(text, &["fr_FR", "fr"]).as_deref(),
            Some("Fichiers (France)")
        );
        assert_eq!(
            parse_desktop_name(text, &["fr"]).as_deref(),
            Some("Fichiers")
        );
        assert_eq!(parse_desktop_name(text, &["de"]).as_deref(), Some("Files"));
        assert_eq!(
            parse_desktop_name("[Desktop Entry]\nType=Application\n", &[]),
            None
        );
    }

    #[test]
    fn an_entry_says_its_icon_and_whether_the_menu_shows_it() {
        let gnome = ["ubuntu".to_owned(), "GNOME".to_owned()];
        let entry = parse_desktop_entry(
            "[Desktop Entry]\nType=Application\nName=Files\nIcon=org.gnome.Nautilus\n\
             Exec=nautilus\n\n[Desktop Action new]\nIcon=other\nNoDisplay=true\n",
            &[],
        );
        assert_eq!(entry.name.as_deref(), Some("Files"));
        assert_eq!(
            entry.icon.as_deref(),
            Some("org.gnome.Nautilus"),
            "never an action's"
        );
        assert!(
            entry.shown_in(&gnome),
            "an action's NoDisplay is not its own"
        );
        for hiding in [
            "Type=Application\nNoDisplay=true",
            "Type=Application\nHidden=true",
            "Type=Link",
            "Name=No type",
            "Type=Application\nOnlyShowIn=KDE;XFCE;",
            "Type=Application\nNotShowIn=GNOME;",
        ] {
            let entry = parse_desktop_entry(&format!("[Desktop Entry]\n{hiding}\n"), &[]);
            assert!(!entry.shown_in(&gnome), "{hiding}");
        }
        let only_gnome = parse_desktop_entry(
            "[Desktop Entry]\nType=Application\nOnlyShowIn=GNOME;\n",
            &[],
        );
        assert!(only_gnome.shown_in(&gnome));
        assert!(!only_gnome.shown_in(&[]), "a session that names no desktop");
        let empty_icon = parse_desktop_entry("[Desktop Entry]\nIcon=\n", &[]);
        assert_eq!(empty_icon.icon, None);
    }

    #[test]
    fn an_entry_says_its_plain_name_its_window_class_and_its_former_names() {
        // Catches an action's keys taken for the application's, and a
        // translated name taken for the plain one.
        let entry = parse_desktop_entry(
            "[Desktop Entry]\nName=Text Editor\nName[fr]=Éditeur de texte\n\
             StartupWMClass=gnome-text-editor\n\
             X-Flatpak-RenamedFrom=org.gnome.gedit.desktop;gedit.desktop;\n\n\
             [Desktop Action new]\nName=New\nStartupWMClass=other\nX-Flatpak-RenamedFrom=x.desktop;\n",
            &["fr"],
        );
        assert_eq!(entry.name.as_deref(), Some("Éditeur de texte"));
        assert_eq!(entry.plain_name.as_deref(), Some("Text Editor"));
        assert_eq!(entry.wm_class.as_deref(), Some("gnome-text-editor"));
        assert_eq!(
            entry.renamed_from,
            ["org.gnome.gedit.desktop", "gedit.desktop"]
        );
    }

    #[test]
    fn an_entry_says_its_command_its_comment_and_the_keys_of_its_autostart() {
        let entry = parse_desktop_entry(
            "[Desktop Entry]\nComment=Sync files\nComment[fr]=Synchroniser\nExec=/opt/a b --hidden\n\
             TryExec=a\nX-GNOME-Autostart-Phase=Initialization\nX-systemd-skip=true\n\n\
             [Desktop Action new]\nExec=other\nTryExec=other\nX-GNOME-Autostart-enabled=false\n",
            &["fr"],
        );
        assert_eq!(entry.comment.as_deref(), Some("Synchroniser"));
        assert_eq!(entry.exec.as_deref(), Some("/opt/a b --hidden"));
        assert_eq!(entry.try_exec.as_deref(), Some("a"));
        assert_eq!(
            entry.autostart,
            AutostartKeys {
                gnome_off: false,
                session_managed: true,
                phase: Some("Initialization".to_owned()),
            }
        );
        // As `GKeyFile` reads a boolean: absent is on, anything else but true is off.
        for (value, off) in [
            ("true", false),
            ("1", false),
            ("false", true),
            ("True", true),
            ("", true),
        ] {
            let text = format!("[Desktop Entry]\nX-GNOME-Autostart-enabled={value}\n");
            assert_eq!(
                parse_desktop_entry(&text, &[]).autostart.gnome_off,
                off,
                "{value}"
            );
        }
        let hidden = "[Desktop Entry]\nX-GNOME-HiddenUnderSystemd=true\nX-systemd-skip=false\n";
        assert!(parse_desktop_entry(hidden, &[]).autostart.session_managed);
    }

    #[test]
    fn the_lines_of_a_file_are_the_whole_file_each_with_what_it_is() {
        let text = "# a=b\r\n[Desktop Entry]\r\n Name = x=y \r\n#Hidden=true\nbroken\n\n[Other]\nName=z\n[Desktop Entry]\nIcon=i";
        let lines: Vec<_> = desktop_lines(text).collect();
        assert_eq!(
            lines.iter().map(|(whole, _)| *whole).collect::<String>(),
            text
        );
        let known: Vec<_> = lines
            .iter()
            .map(|(_, line)| *line)
            .filter(|line| *line != DesktopLine::Other)
            .collect();
        assert_eq!(
            known,
            [
                DesktopLine::EntryHeader,
                DesktopLine::EntryKey {
                    key: "Name",
                    value: "x=y"
                },
                DesktopLine::EntryHeader,
                DesktopLine::EntryKey {
                    key: "Icon",
                    value: "i"
                },
            ]
        );
    }

    #[test]
    fn a_desktop_file_is_a_regular_one_in_utf8() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("app.desktop");
        std::fs::write(&path, "[Desktop Entry]\n").unwrap();
        assert_eq!(
            read_desktop_file(File::open(&path).unwrap()).unwrap(),
            "[Desktop Entry]\n"
        );
        std::fs::write(&path, b"Name=caf\xe9").unwrap();
        // Never a part of it: it would be written back cut short.
        let long = root.path().join("long.desktop");
        std::fs::write(&long, "#".repeat(DESKTOP_LIMIT + 1)).unwrap();
        for refused in [path.as_path(), long.as_path(), root.path()] {
            assert_eq!(
                read_desktop_file(File::open(refused).unwrap())
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidData
            );
        }
    }

    #[test]
    fn a_byte_not_in_utf8_is_read_unless_it_may_hide_a_group_or_a_former_name() {
        // Catches a launcher refused whole for one byte of a value, and,
        // read anyway, one byte in place of a `[`, a `=`, a line's end, or
        // inside a header or a key's name: a group or a key would be lost
        // unseen, the former names with it.
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("app.desktop");
        let with = |bytes: &[u8]| {
            std::fs::write(&path, bytes).unwrap();
            desktop_entry_lossy(&path, Language::English)
        };
        let entry =
            with(b"[Desktop Entry]\nName=Caf\xe9\n# Fran\xe7ais = oui\nIcon=app\n").unwrap();
        assert_eq!(entry.name.as_deref(), Some("Caf\u{FFFD}"));
        assert_eq!(entry.icon.as_deref(), Some("app"));
        assert_eq!(
            desktop_entry(&path, Language::English).unwrap_err().kind(),
            io::ErrorKind::InvalidData,
            "the menu's reading stays strict"
        );
        // Each the high bit of one byte flipped in a well-formed launcher.
        for damaged in [
            &b"[Desktop Entr\xf9]\nName=x\n"[..],
            b"[Desktop Entry]\nN\xe1me=x\n",
            b"\xdbDesktop Entry]\nX-Flatpak-RenamedFrom=old.desktop;\n",
            b"[Desktop Entry]\nX-Flatpak-RenamedFrom\xbdold.desktop;\n",
            b"[Desktop Entry]\nName=x\x8aX-Flatpak-RenamedFrom=old.desktop;\n",
            b"[Desktop Entry]\nX-Flatpak-RenamedFrom=old\xae.desktop;\n",
            // The former names intact, but who can tell: refused all the same.
            b"[Desktop Entry]\nName=Caf\xe9\nX-Flatpak-RenamedFrom=old.desktop;\n",
        ] {
            assert_eq!(
                with(damaged).unwrap_err().kind(),
                io::ErrorKind::InvalidData,
                "{damaged:?}"
            );
        }
        // A replacement character written as such is no damage.
        assert!(with("[Desktop Entry \u{FFFD}]\nName=x\n".as_bytes()).is_ok());
    }

    #[test]
    fn the_first_folder_whose_file_names_the_application_wins() {
        let root = tempfile::tempdir().unwrap();
        let personal = root.path().join("personal");
        let shared = root.path().join("shared");
        let system = root.path().join("system");
        for folder in [&personal, &shared, &system] {
            std::fs::create_dir(folder).unwrap();
        }
        std::fs::write(
            shared.join("app.desktop"),
            "[Desktop Entry]\nType=Application\n",
        )
        .unwrap();
        std::fs::write(system.join("app.desktop"), "[Desktop Entry]\nName=App\n").unwrap();
        std::fs::write(
            personal.join("other.desktop"),
            "[Desktop Entry]\nName=Mine\n",
        )
        .unwrap();
        let folders = [personal.clone(), shared, system.clone()];
        assert_eq!(
            application_name_in(&folders, "app", &[])
                .unwrap()
                .as_deref(),
            Some("App"),
            "none in the first, no name in the second"
        );
        assert_eq!(
            application_name_in(&folders, "other", &[])
                .unwrap()
                .as_deref(),
            Some("Mine")
        );
        assert_eq!(application_name_in(&folders, "none", &[]).unwrap(), None);
        std::fs::create_dir(personal.join("broken.desktop")).unwrap();
        assert!(application_name_in(&folders, "broken", &[]).is_err());
        std::fs::write(
            system.join("broken.desktop"),
            "[Desktop Entry]\nName=Fixed\n",
        )
        .unwrap();
        assert_eq!(
            application_name_in(&folders, "broken", &[])
                .unwrap()
                .as_deref(),
            Some("Fixed"),
            "an error before a name is no error"
        );
        std::fs::write(
            personal.join("both.desktop"),
            "[Desktop Entry]\nName=Mine\n",
        )
        .unwrap();
        std::fs::write(
            system.join("both.desktop"),
            "[Desktop Entry]\nName=System\n",
        )
        .unwrap();
        assert_eq!(
            application_name_in(&folders, "both", &[])
                .unwrap()
                .as_deref(),
            Some("Mine"),
            "the user's own file overrides the system's"
        );
        std::fs::write(
            root.path().join("outside.desktop"),
            "[Desktop Entry]\nName=Out\n",
        )
        .unwrap();
        assert_eq!(
            application_name_in(&folders, "../outside", &[]).unwrap(),
            None
        );
    }

    #[test]
    fn a_launcher_in_a_subfolder_is_found_by_its_identifier() {
        let root = tempfile::tempdir().unwrap();
        let applications = root.path().join("applications");
        let write = |file: &str, name: &str| {
            let file = applications.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, format!("[Desktop Entry]\nName={name}\n")).unwrap();
        };
        write("wine/Programs/7-Zip/File-Manager.desktop", "7-Zip");
        write("kde/both.desktop", "Below");
        write("kde-both.desktop", "Top");
        std::fs::write(
            root.path().join("outside.desktop"),
            "[Desktop Entry]\nName=Out\n",
        )
        .unwrap();
        let folders = [applications];
        for (identifier, name) in [
            ("wine-Programs-7-Zip-File-Manager", Some("7-Zip")),
            ("kde-both", Some("Top")),
            ("kde-none", None),
            ("..-outside", None),
            ("kde-..-..-outside", None),
            ("-kde-both", None),
        ] {
            assert_eq!(
                application_name_in(&folders, identifier, &[])
                    .unwrap()
                    .as_deref(),
                name,
                "{identifier}"
            );
        }
    }
}
