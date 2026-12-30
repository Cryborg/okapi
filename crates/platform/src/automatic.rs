//! What runs the automatic cleaning: a systemd timer of the user's, the same
//! for everyone, which only the package installs.

/// The timer the package installs (`packaging/linux/`): without it, nothing
/// cleans by itself.
pub const AUTOMATIC_TIMER_PATH: &str = "/usr/lib/systemd/user/okapi-automatic.timer";
