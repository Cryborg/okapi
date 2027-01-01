//! The package managers' daemons, asked and never run (invariant 4):
//! PackageKit on the system bus ([`packagekit`]), flatpak's system helper
//! there too ([`flatpak`]), snapd on its socket ([`snapd`]), the session's
//! systemd on the session bus ([`systemd_session`]), the system's on the
//! system bus ([`systemd_system`]), polkit there too ([`polkit`]); when apt
//! last downloaded its lists ([`apt`]), the security fixes they offer
//! ([`apt_lists`]) and whether a restart is awaited ([`reboot`]), from the
//! files they leave; the packages apt is told to keep (`apt_patterns`); and
//! the order of Debian versions ([`deb_version`]).
//! Linux only: elsewhere the module is empty, and a tool built on it has no
//! source.

#[cfg(target_os = "linux")]
pub mod apt;
#[cfg(target_os = "linux")]
pub mod apt_lists;
#[cfg(all(target_os = "linux", feature = "apps"))]
pub mod apt_patterns;
#[cfg(target_os = "linux")]
pub mod bus;
#[cfg(target_os = "linux")]
pub mod deb_version;
#[cfg(target_os = "linux")]
pub mod flatpak;
#[cfg(target_os = "linux")]
pub mod packagekit;
#[cfg(target_os = "linux")]
pub mod polkit;
#[cfg(target_os = "linux")]
pub mod reboot;
#[cfg(target_os = "linux")]
pub mod snapd;
#[cfg(target_os = "linux")]
mod systemd;
#[cfg(target_os = "linux")]
pub mod systemd_session;
#[cfg(all(target_os = "linux", feature = "protection"))]
pub mod systemd_system;

#[cfg(test)]
#[cfg(target_os = "linux")]
pub(crate) mod fake_bus;
