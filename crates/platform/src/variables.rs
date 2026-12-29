use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use okapi_rules::{TemplateError, TemplateVariables, Variable};
use thiserror::Error;

/// Where temporary files go when `TMPDIR` is not set (POSIX).
const DEFAULT_TEMP_DIRECTORY: &str = "/tmp";

/// The XDG base directories the rules' variables stand for (XDG Base
/// Directory Specification).
const XDG_DIRECTORIES: [(Variable, XdgBase); 3] = [
    (Variable::Config, CONFIG),
    (Variable::Cache, CACHE),
    (Variable::LocalShare, DATA),
];

/// The values of the rules' variables cannot be read from this session.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum VariablesError {
    #[error("the home directory cannot be found: `HOME` is not set or not absolute")]
    NoHome,

    #[error(transparent)]
    Invalid(#[from] TemplateError),
}

/// The values of the rules' variables for the current user, from the
/// environment and the XDG base directories.
///
/// # Errors
///
/// [`VariablesError`] when the home directory is unknown or a value cannot be
/// used (a relative `TMPDIR`, or one that would contain another variable).
pub fn template_variables() -> Result<TemplateVariables, VariablesError> {
    variables_from(|name| env::var_os(name), env::home_dir())
}

/// Where Okapi keeps its state (the journal, the history):
/// `$XDG_STATE_HOME/okapi`, or `~/.local/state/okapi` when it is not set or
/// not absolute.
#[must_use]
pub fn state_directory() -> Option<PathBuf> {
    xdg_directory_from(STATE, |name| env::var_os(name), env::home_dir())
}

/// Where Okapi keeps its settings: `$XDG_CONFIG_HOME/okapi`, or
/// `~/.config/okapi`.
#[must_use]
pub fn config_directory() -> Option<PathBuf> {
    xdg_directory_from(CONFIG, |name| env::var_os(name), env::home_dir())
}

/// Where the user's data lives: `$XDG_DATA_HOME`, or `~/.local/share`.
#[must_use]
pub fn data_home() -> Option<PathBuf> {
    DATA.resolve(|name| env::var_os(name), home_directory().as_deref())
}

/// The `applications` folders `.desktop` files are looked for in, most
/// personal first: that of `$XDG_DATA_HOME`, then of each `$XDG_DATA_DIRS`.
pub(crate) fn data_directories() -> Vec<PathBuf> {
    data_directories_from(|name| env::var_os(name), env::home_dir())
}

/// The default of `$XDG_DATA_DIRS`.
const DATA_DIRECTORIES: &str = "/usr/local/share:/usr/share";

/// [`data_directories`], reading the environment through `read`.
fn data_directories_from(
    read: impl Fn(&str) -> Option<OsString>,
    home: Option<PathBuf>,
) -> Vec<PathBuf> {
    let personal = DATA.resolve(&read, usable_home(home).as_deref());
    personal
        .into_iter()
        .chain(shared_directories(read("XDG_DATA_DIRS"), DATA_DIRECTORIES))
        .map(|directory| directory.join("applications"))
        .collect()
}

/// The folders of an XDG list of shared ones, `default` when it is not set
/// or empty; a relative one is ignored, as the specification asks.
fn shared_directories(list: Option<OsString>, default: &str) -> Vec<PathBuf> {
    let list = list
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| OsString::from(default));
    env::split_paths(&list)
        .filter(|path| path.is_absolute())
        .collect()
}

/// The default of `$XDG_CONFIG_DIRS`.
const CONFIG_DIRECTORIES: &str = "/etc/xdg";

/// Where the files of the programs started with the session are (Desktop
/// Application Autostart Specification), present or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutostartDirectories {
    /// The user's: a file there wins over the system's of the same name.
    pub user: PathBuf,
    /// The system's, the most important first.
    pub system: Vec<PathBuf>,
}

/// The `autostart` folders of this session: that of `$XDG_CONFIG_HOME`, and
/// of each of `$XDG_CONFIG_DIRS`; `None` when the user's is unknown.
#[must_use]
pub fn autostart_directories() -> Option<AutostartDirectories> {
    autostart_directories_from(|name| env::var_os(name), env::home_dir())
}

/// [`autostart_directories`], reading the environment through `read`.
fn autostart_directories_from(
    read: impl Fn(&str) -> Option<OsString>,
    home: Option<PathBuf>,
) -> Option<AutostartDirectories> {
    let autostart = |directory: PathBuf| directory.join("autostart");
    Some(AutostartDirectories {
        user: autostart(CONFIG.resolve(&read, usable_home(home).as_deref())?),
        system: shared_directories(read("XDG_CONFIG_DIRS"), CONFIG_DIRECTORIES)
            .into_iter()
            .map(autostart)
            .collect(),
    })
}

/// An XDG base directory: its environment variable, and its default below
/// the home directory.
#[derive(Clone, Copy)]
pub(crate) struct XdgBase {
    variable: &'static str,
    default: &'static str,
}

impl XdgBase {
    /// This directory: the variable when it holds an absolute path (the
    /// specification ignores an empty or relative value), else the default
    /// below `home`; `None` when neither is known.
    pub(crate) fn resolve(
        self,
        read: impl Fn(&str) -> Option<OsString>,
        home: Option<&Path>,
    ) -> Option<PathBuf> {
        read(self.variable)
            .map(PathBuf::from)
            .filter(|value| {
                let absolute = value.is_absolute();
                if !absolute && !value.as_os_str().is_empty() {
                    tracing::warn!(
                        variable = self.variable,
                        value = ?value,
                        "not an absolute path, ignored"
                    );
                }
                absolute
            })
            .or_else(|| home.map(|home| home.join(self.default)))
    }
}

const STATE: XdgBase = XdgBase {
    variable: "XDG_STATE_HOME",
    default: ".local/state",
};

pub(crate) const CONFIG: XdgBase = XdgBase {
    variable: "XDG_CONFIG_HOME",
    default: ".config",
};

const CACHE: XdgBase = XdgBase {
    variable: "XDG_CACHE_HOME",
    default: ".cache",
};

const DATA: XdgBase = XdgBase {
    variable: "XDG_DATA_HOME",
    default: ".local/share",
};

/// The application's own directory name below the XDG ones.
const APPLICATION: &str = "okapi";

fn xdg_directory_from(
    base: XdgBase,
    read: impl Fn(&str) -> Option<OsString>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    let directory = base.resolve(read, usable_home(home).as_deref())?;
    Some(directory.join(APPLICATION))
}

/// The user's home directory; `None` when it is unknown.
#[must_use]
pub fn home_directory() -> Option<PathBuf> {
    usable_home(env::home_dir())
}

/// The home directory, when it is an absolute path: an empty or relative one
/// says nothing of where the user's files are.
pub(crate) fn usable_home(home: Option<PathBuf>) -> Option<PathBuf> {
    home.filter(|home| home.is_absolute())
}

/// [`template_variables`], reading the environment through `read`.
fn variables_from(
    read: impl Fn(&str) -> Option<OsString>,
    home: Option<PathBuf>,
) -> Result<TemplateVariables, VariablesError> {
    let home = usable_home(home).ok_or(VariablesError::NoHome)?;
    let mut variables = TemplateVariables::new();
    for (variable, base) in XDG_DIRECTORIES {
        // Never `None`: the home directory is known.
        let value = base
            .resolve(&read, Some(&home))
            .ok_or(VariablesError::NoHome)?;
        variables.insert(variable, value)?;
    }
    let temp = read("TMPDIR")
        .filter(|value| !value.is_empty())
        .map_or_else(|| PathBuf::from(DEFAULT_TEMP_DIRECTORY), PathBuf::from);
    variables.insert(Variable::TempDirectory, temp)?;
    variables.insert(Variable::Home, home)?;
    // Only protected, never in a rule: a value that cannot be used protects
    // nothing, and stops nothing either. Absent where no session manager sets
    // it (the privileged helper, a cron job).
    if let Some(runtime) = read("XDG_RUNTIME_DIR").filter(|value| !value.is_empty())
        && let Err(error) = variables.insert(Variable::RuntimeDirectory, PathBuf::from(runtime))
    {
        tracing::warn!(?error, "XDG_RUNTIME_DIR unusable, ignored");
    }
    Ok(variables)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::Path;

    use super::*;

    fn variables(
        environment: &[(&str, &str)],
        home: Option<&str>,
    ) -> Result<TemplateVariables, VariablesError> {
        let environment: HashMap<&str, &str> = environment.iter().copied().collect();
        variables_from(
            |name| environment.get(name).map(OsString::from),
            home.map(PathBuf::from),
        )
    }

    fn values(variables: &TemplateVariables) -> Vec<(Variable, &Path)> {
        let mut values: Vec<_> = variables.iter().collect();
        values.sort_by_key(|(variable, _)| variable.name());
        values
    }

    #[test]
    fn defaults_follow_the_xdg_specification() {
        let variables = variables(&[], Some("/home/ana")).unwrap();
        assert_eq!(
            values(&variables),
            [
                (Variable::Cache, Path::new("/home/ana/.cache")),
                (Variable::Config, Path::new("/home/ana/.config")),
                (Variable::Home, Path::new("/home/ana")),
                (Variable::LocalShare, Path::new("/home/ana/.local/share")),
                (Variable::TempDirectory, Path::new("/tmp")),
            ]
        );
    }

    #[test]
    fn the_environment_wins_over_the_defaults() {
        let variables = variables(
            &[
                ("XDG_CONFIG_HOME", "/data/config"),
                ("XDG_CACHE_HOME", "/data/cache"),
                ("XDG_DATA_HOME", "/data/share"),
                ("TMPDIR", "/run/user/1000/tmp"),
            ],
            Some("/home/ana"),
        )
        .unwrap();
        assert_eq!(
            values(&variables),
            [
                (Variable::Cache, Path::new("/data/cache")),
                (Variable::Config, Path::new("/data/config")),
                (Variable::Home, Path::new("/home/ana")),
                (Variable::LocalShare, Path::new("/data/share")),
                (Variable::TempDirectory, Path::new("/run/user/1000/tmp")),
            ]
        );
    }

    #[test]
    fn empty_or_relative_xdg_values_are_ignored() {
        let variables = variables(
            &[
                ("XDG_CACHE_HOME", ""),
                ("XDG_CONFIG_HOME", "relative/config"),
            ],
            Some("/home/ana"),
        )
        .unwrap();
        let values = values(&variables);
        assert_eq!(values[0], (Variable::Cache, Path::new("/home/ana/.cache")));
        assert_eq!(
            values[1],
            (Variable::Config, Path::new("/home/ana/.config"))
        );
    }

    #[test]
    fn an_empty_temp_directory_falls_back_and_a_relative_one_is_refused() {
        let variables = variables(&[("TMPDIR", "")], Some("/home/ana")).unwrap();
        assert_eq!(values(&variables)[4].1, Path::new("/tmp"));
        assert!(matches!(
            self::variables(&[("TMPDIR", "tmp")], Some("/home/ana")),
            Err(VariablesError::Invalid(TemplateError::RelativeValue {
                variable: Variable::TempDirectory,
                ..
            }))
        ));
    }

    #[test]
    fn the_runtime_directory_is_read_when_usable_and_ignored_otherwise() {
        let runtime = |value| {
            variables(&[("XDG_RUNTIME_DIR", value)], Some("/home/ana"))
                .unwrap()
                .value_of(Variable::RuntimeDirectory)
                .map(Path::to_path_buf)
        };
        assert_eq!(
            runtime("/run/user/1000"),
            Some(PathBuf::from("/run/user/1000"))
        );
        for unusable in ["", "run/user/1000", "/", "/run/user/../1000"] {
            assert_eq!(runtime(unusable), None, "{unusable:?}");
        }
        assert_eq!(
            variables(&[], Some("/home/ana"))
                .unwrap()
                .value_of(Variable::RuntimeDirectory),
            None
        );
    }

    #[test]
    fn a_temp_directory_that_is_the_runtime_directory_stops_nothing() {
        // Nix: the engine then refuses the rules of `${TMPDIR}` alone.
        let variables = variables(
            &[
                ("TMPDIR", "/run/user/1000"),
                ("XDG_RUNTIME_DIR", "/run/user/1000"),
            ],
            Some("/home/ana"),
        )
        .unwrap();
        assert_eq!(
            variables.value_of(Variable::RuntimeDirectory),
            variables.value_of(Variable::TempDirectory)
        );
    }

    #[test]
    fn a_temp_directory_holding_the_home_is_refused() {
        assert!(matches!(
            variables(&[("TMPDIR", "/home")], Some("/home/ana")),
            Err(VariablesError::Invalid(
                TemplateError::TempDirectoryContainsVariable { .. }
            ))
        ));
    }

    #[test]
    fn without_a_home_nothing_is_guessed() {
        assert_eq!(variables(&[], None).unwrap_err(), VariablesError::NoHome);
        assert_eq!(
            variables(&[], Some("")).unwrap_err(),
            VariablesError::NoHome
        );
        assert_eq!(
            variables(&[], Some("relative/home")).unwrap_err(),
            VariablesError::NoHome,
            "the same rule as the settings and state directories"
        );
    }

    #[test]
    fn the_state_directory_follows_the_xdg_specification() {
        let read = |value: Option<&'static str>| {
            move |name: &str| {
                (name == "XDG_STATE_HOME")
                    .then_some(value)
                    .flatten()
                    .map(OsString::from)
            }
        };
        assert_eq!(
            xdg_directory_from(STATE, read(None), Some(PathBuf::from("/home/ana"))),
            Some(PathBuf::from("/home/ana/.local/state/okapi"))
        );
        assert_eq!(
            xdg_directory_from(
                STATE,
                read(Some("/data/state")),
                Some(PathBuf::from("/home/ana"))
            ),
            Some(PathBuf::from("/data/state/okapi"))
        );
        assert_eq!(
            xdg_directory_from(
                STATE,
                read(Some("relative")),
                Some(PathBuf::from("/home/ana"))
            ),
            Some(PathBuf::from("/home/ana/.local/state/okapi"))
        );
        assert_eq!(xdg_directory_from(STATE, read(None), None), None);
        let config =
            |name: &str| (name == "XDG_CONFIG_HOME").then(|| OsString::from("/data/config"));
        assert_eq!(
            xdg_directory_from(CONFIG, config, Some(PathBuf::from("/home/ana"))),
            Some(PathBuf::from("/data/config/okapi"))
        );
        assert_eq!(
            xdg_directory_from(CONFIG, |_| None, Some(PathBuf::from("/home/ana"))),
            Some(PathBuf::from("/home/ana/.config/okapi"))
        );
        for home in ["relative/home", ""] {
            for base in [STATE, CONFIG] {
                assert_eq!(
                    xdg_directory_from(base, |_| None, Some(PathBuf::from(home))),
                    None,
                    "{home:?} says nothing of where the user's files are"
                );
            }
        }
        assert_eq!(
            xdg_directory_from(
                STATE,
                read(Some("/data/state")),
                Some(PathBuf::from("relative/home"))
            ),
            Some(PathBuf::from("/data/state/okapi")),
            "an absolute variable is enough"
        );
    }

    #[test]
    fn the_session_has_its_variables() {
        assert!(template_variables().is_ok());
    }

    #[test]
    fn autostart_files_are_the_user_s_then_each_shared_configuration_s() {
        let home = || Some(PathBuf::from("/home/ana"));
        assert_eq!(
            autostart_directories_from(|_| None, home()),
            Some(AutostartDirectories {
                user: PathBuf::from("/home/ana/.config/autostart"),
                system: vec![PathBuf::from("/etc/xdg/autostart")],
            })
        );
        let read = |name: &str| match name {
            "XDG_CONFIG_HOME" => Some(OsString::from("/data")),
            "XDG_CONFIG_DIRS" => Some(OsString::from("/etc/xdg/xdg-ubuntu:relative:/etc/xdg")),
            _ => None,
        };
        assert_eq!(
            autostart_directories_from(read, home()),
            Some(AutostartDirectories {
                user: PathBuf::from("/data/autostart"),
                system: vec![
                    PathBuf::from("/etc/xdg/xdg-ubuntu/autostart"),
                    PathBuf::from("/etc/xdg/autostart"),
                ],
            })
        );
        assert_eq!(autostart_directories_from(|_| None, None), None);
    }

    #[test]
    fn applications_are_looked_for_in_the_personal_data_then_each_shared_one() {
        let read = |values: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                values
                    .iter()
                    .find(|(variable, _)| *variable == name)
                    .map(|(_, value)| OsString::from(value))
            }
        };
        assert_eq!(
            data_directories_from(read(&[]), Some(PathBuf::from("/home/ana"))),
            [
                PathBuf::from("/home/ana/.local/share/applications"),
                PathBuf::from("/usr/local/share/applications"),
                PathBuf::from("/usr/share/applications"),
            ]
        );
        assert_eq!(
            data_directories_from(
                read(&[
                    ("XDG_DATA_HOME", "/data"),
                    (
                        "XDG_DATA_DIRS",
                        "/usr/share/ubuntu:relative:/var/lib/snapd/desktop"
                    ),
                ]),
                None,
            ),
            [
                PathBuf::from("/data/applications"),
                PathBuf::from("/usr/share/ubuntu/applications"),
                PathBuf::from("/var/lib/snapd/desktop/applications"),
            ]
        );
    }
}
