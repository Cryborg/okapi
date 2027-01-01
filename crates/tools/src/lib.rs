//! Maintenance tools beyond the cleaner, one module per tool.

pub mod apps;
// udisks2 is asked on Linux.
#[cfg(target_os = "linux")]
pub mod disk_health;
pub mod disk_usage;
// Its socket is judged by Linux's access check (`okapi-platform`).
#[cfg(target_os = "linux")]
pub mod docker;
pub mod downloads;
// Its files are read for Linux's packages alone.
#[cfg(target_os = "linux")]
pub mod dpkg;
pub mod duplicates;
mod file_kind;
pub mod large_files;
mod listing;
pub mod monitor;
mod mounts;
pub mod packages;
mod print;
// The kernel's sockets and systemd are asked on Linux.
#[cfg(target_os = "linux")]
pub mod protection;
mod searching;
mod snap_folders;
// Its files are those of freedesktop's sessions.
#[cfg(target_os = "linux")]
pub mod startup;
// Freedesktop's trashes, read and restored through descriptors.
#[cfg(target_os = "linux")]
pub mod trash_bin;
mod trashing;
// Its daemons (snapd, Docker) are asked on Linux.
#[cfg(target_os = "linux")]
mod unix_http;
// Its sources are Linux's daemons.
#[cfg(target_os = "linux")]
pub mod updates;

/// What a panic caught says, when it says it in words.
pub(crate) fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|message| (*message).to_owned())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_default()
}

/// `text` on one line, without control characters.
pub(crate) fn one_line(text: &str) -> String {
    text.split(|character: char| character.is_whitespace() || character.is_control())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The locale PackageKit gives its texts in, for `language`.
#[cfg(target_os = "linux")]
pub(crate) const fn packagekit_locale(language: okapi_rules::Language) -> &'static str {
    match language {
        okapi_rules::Language::French => "fr_FR.UTF-8",
        okapi_rules::Language::English => "en_US.UTF-8",
    }
}
