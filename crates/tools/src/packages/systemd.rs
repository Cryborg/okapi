//! How a systemd is addressed on a bus, the session's or the system's, and
//! how it lists a unit.

pub(super) const DESTINATION: &str = "org.freedesktop.systemd1";
pub(super) const OBJECT: &str = "/org/freedesktop/systemd1";
pub(super) const INTERFACE: &str = "org.freedesktop.systemd1.Manager";

/// A unit as systemd's `ListUnits...` calls list it: name, description, load
/// state, active state, sub state, following, object, job id, job type, job
/// object.
pub(super) type ListedUnit = (
    String,
    String,
    String,
    String,
    String,
    String,
    zbus::zvariant::OwnedObjectPath,
    u32,
    String,
    zbus::zvariant::OwnedObjectPath,
);
