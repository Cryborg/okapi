//! Maintenance tools beyond the cleaner, one module per tool.

#[cfg(feature = "apps")]
pub mod apps;
// udisks2 is asked on Linux.
#[cfg(all(target_os = "linux", feature = "disk-health"))]
pub mod disk_health;
#[cfg(feature = "disk-usage")]
pub mod disk_usage;
// Its socket is judged by Linux's access check (`okapi-platform`).
#[cfg(all(target_os = "linux", feature = "docker"))]
pub mod docker;
#[cfg(feature = "downloads")]
pub mod downloads;
// Its files are read for Linux's packages alone.
#[cfg(all(target_os = "linux", any(feature = "packages", feature = "startup")))]
pub mod dpkg;
#[cfg(feature = "duplicates")]
pub mod duplicates;
#[cfg(any(
    feature = "large-files",
    all(target_os = "linux", feature = "trash-bin")
))]
mod file_kind;
#[cfg(feature = "large-files")]
pub mod large_files;
#[cfg(any(feature = "duplicates", feature = "large-files"))]
mod listing;
#[cfg(feature = "monitor")]
pub mod monitor;
#[cfg(any(
    feature = "disk-usage",
    feature = "duplicates",
    feature = "large-files"
))]
mod mounts;
#[cfg(feature = "packages")]
pub mod packages;
#[cfg(any(feature = "apps", feature = "downloads"))]
mod print;
// The kernel's sockets and systemd are asked on Linux.
#[cfg(all(target_os = "linux", feature = "protection"))]
pub mod protection;
#[cfg(any(feature = "duplicates", feature = "large-files"))]
mod searching;
#[cfg(any(feature = "apps", all(target_os = "linux", feature = "startup")))]
mod snap_folders;
// Its files are those of freedesktop's sessions.
#[cfg(all(target_os = "linux", feature = "startup"))]
pub mod startup;
// Freedesktop's trashes, read and restored through descriptors.
#[cfg(all(target_os = "linux", feature = "trash-bin"))]
pub mod trash_bin;
#[cfg(any(
    feature = "duplicates",
    feature = "large-files",
    feature = "apps",
    all(target_os = "linux", feature = "trash-bin")
))]
mod trashing;
// Its daemons (snapd, Docker) are asked on Linux.
#[cfg(all(target_os = "linux", any(feature = "packages", feature = "docker")))]
mod unix_http;
// Its sources are Linux's daemons.
#[cfg(all(feature = "updates", target_os = "linux"))]
pub mod updates;

/// What a panic caught says, when it says it in words.
#[cfg(any(
    feature = "disk-usage",
    feature = "duplicates",
    feature = "large-files"
))]
pub(crate) fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|message| (*message).to_owned())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_default()
}

/// `text` on one line, without control characters.
#[cfg(any(
    feature = "monitor",
    all(
        target_os = "linux",
        any(feature = "disk-health", feature = "protection", feature = "startup")
    )
))]
pub(crate) fn one_line(text: &str) -> String {
    text.split(|character: char| character.is_whitespace() || character.is_control())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The locale PackageKit gives its texts in, for `language`.
#[cfg(all(target_os = "linux", any(feature = "apps", feature = "updates")))]
pub(crate) const fn packagekit_locale(language: okapi_rules::Language) -> &'static str {
    match language {
        okapi_rules::Language::French => "fr_FR.UTF-8",
        okapi_rules::Language::English => "en_US.UTF-8",
    }
}
