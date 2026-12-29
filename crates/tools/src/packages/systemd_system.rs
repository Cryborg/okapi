//! The systemd of the system, on the system bus: asked one thing,
//! `ListUnitsByNames`, which only reads (invariant 4), for units named in
//! this code, found under `/system.slice`, where only the system puts them,
//! or the service a socket found there starts. Each call waits [`bus::CALL_WAIT`] at most.

use super::bus;

const DESTINATION: &str = "org.freedesktop.systemd1";
const OBJECT: &str = "/org/freedesktop/systemd1";
const INTERFACE: &str = "org.freedesktop.systemd1.Manager";
const LIST_UNITS: &str = "ListUnitsByNames";
const SYSTEM_SLICE: &str = "/system.slice/";
const SLICE: &str = ".slice";
const SERVICE: &str = ".service";
const SOCKET: &str = ".socket";
const SUFFIXES: [&str; 3] = [SERVICE, SOCKET, okapi_platform::SCOPE_SUFFIX];
/// `UNIT_NAME_MAX`, its final zero left out.
const LONGEST_NAME: usize = 255;
/// The most units asked about at once: a request stays bounded.
pub const MOST_UNITS: usize = 256;

/// A unit as `ListUnitsByNames` lists it: name, description, load state,
/// active state, sub state, following, object, job id, job type, job object.
type Listed = (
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

/// The name of a unit that may be asked about.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UnitName(String);

impl UnitName {
    /// A name written in this code.
    pub(crate) fn fixed(name: &'static str) -> Self {
        Self(name.to_owned())
    }

    /// The unit of the system that the control group at `path` belongs to:
    /// `None` out of `/system.slice`, or for a name systemd would refuse.
    #[must_use]
    pub fn of_cgroup(path: &str) -> Option<Self> {
        let unit = path
            .strip_prefix(SYSTEM_SLICE)?
            .split('/')
            .find(|part| !part.ends_with(SLICE))?;
        is_unit(unit).then(|| Self(unit.to_owned()))
    }

    /// The service a socket starts, of the same name; any other unit itself.
    #[must_use]
    pub fn service(&self) -> Self {
        self.0
            .strip_suffix(SOCKET)
            .map(|stem| format!("{stem}{SERVICE}"))
            .filter(|service| is_unit(service))
            .map_or_else(|| self.clone(), Self)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Without the suffix that says its kind.
    #[must_use]
    pub fn short(&self) -> &str {
        SUFFIXES
            .iter()
            .find_map(|suffix| self.0.strip_suffix(suffix))
            .unwrap_or(&self.0)
    }
}

fn is_unit(name: &str) -> bool {
    let stem = SUFFIXES.iter().find_map(|suffix| name.strip_suffix(suffix));
    name.len() <= LONGEST_NAME
        // A template (`x@`) without its instance runs nothing.
        && stem.is_some_and(|stem| !stem.is_empty() && !stem.starts_with('@') && !stem.ends_with('@'))
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b":-_.\\@".contains(&byte))
}

/// What systemd says of a unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    pub description: String,
    pub load: String,
    pub active: String,
}

impl Unit {
    #[must_use]
    pub fn is_installed(&self) -> bool {
        self.load != "not-found"
    }

    #[must_use]
    pub fn is_active(&self) -> bool {
        ["active", "reloading"].contains(&self.active.as_str())
    }

    /// Whether it runs or may: on its way up or down included.
    #[must_use]
    pub fn may_run(&self) -> bool {
        !["inactive", "failed"].contains(&self.active.as_str())
    }
}

/// Why the system's systemd did not answer as asked.
#[derive(Debug, thiserror::Error)]
pub enum SystemError {
    #[error("the system bus is not reached by a socket: {0}")]
    Transport(String),
    #[error(transparent)]
    Joining(#[from] bus::JoinError),
    #[error(transparent)]
    Bus(#[from] zbus::Error),
    #[error("{answered} units answered for {asked} asked")]
    Mismatched { asked: usize, answered: usize },
}

/// The systemd of the system, joined on the system bus.
#[derive(Debug, Clone)]
pub struct System {
    connection: zbus::Connection,
}

impl System {
    /// Joins the system bus, waiting [`bus::CALL_WAIT`] at most, and as much
    /// for each call.
    ///
    /// # Errors
    /// A bus that is not a socket, that cannot be joined, or that does not
    /// answer in time.
    pub fn connect() -> Result<Self, SystemError> {
        let address = bus::socket_only(zbus::Address::system()?).map_err(SystemError::Transport)?;
        Ok(Self {
            connection: bus::joined(address, bus::CALL_WAIT, Some(bus::CALL_WAIT))?,
        })
    }

    /// What systemd says of each of `names`, in their order: an alias is
    /// answered under the name of the unit it leads to.
    ///
    /// # Errors
    /// The bus's or systemd's refusal, or an answer for other names.
    pub fn units(&self, names: &[UnitName]) -> Result<Vec<Unit>, SystemError> {
        let asked: Vec<&str> = names.iter().map(UnitName::as_str).collect();
        let reply = futures_lite::future::block_on(self.connection.call_method(
            Some(DESTINATION),
            OBJECT,
            Some(INTERFACE),
            LIST_UNITS,
            &(asked),
        ))?;
        let listed: Vec<Listed> = reply.body().deserialize()?;
        if listed.len() != names.len() {
            return Err(SystemError::Mismatched {
                asked: names.len(),
                answered: listed.len(),
            });
        }
        Ok(listed
            .into_iter()
            .map(|(_, description, load, active, ..)| Unit {
                description,
                load,
                active,
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packages::fake_bus;

    fn listed(name: &str, active: &str) -> Listed {
        let path = zbus::zvariant::OwnedObjectPath::try_from("/").unwrap();
        (
            name.to_owned(),
            format!("What {name} is"),
            "loaded".to_owned(),
            active.to_owned(),
            "running".to_owned(),
            String::new(),
            path.clone(),
            0,
            String::new(),
            path,
        )
    }

    #[test]
    fn the_units_are_asked_by_name_alone_and_read_in_their_order() {
        let (connection, heard) = fake_bus::serving(|call| {
            // The first is an alias of the second.
            let units = vec![listed("ssh.service", "active"), listed("ssh.service", "x")];
            fake_bus::reply(call, &(units,))
        });
        let system = System { connection };
        let names = [
            UnitName::fixed("sshd.service"),
            UnitName::fixed("ssh.service"),
        ];
        let units = system.units(&names).unwrap();
        assert_eq!(units[0].active, "active");
        assert_eq!(units[1].active, "x");
        assert_eq!(units[0].description, "What ssh.service is");
        let call = heard.recv().unwrap();
        assert_eq!(
            fake_bus::addressed(&call),
            [DESTINATION, OBJECT, INTERFACE, LIST_UNITS, "as"].map(str::to_owned)
        );
        let asked: Vec<String> = call.body().deserialize().unwrap();
        assert_eq!(asked, ["sshd.service", "ssh.service"]);
        assert!(heard.try_recv().is_err(), "nothing else asked");
    }

    #[test]
    fn an_answer_for_other_units_is_refused() {
        let (connection, _heard) =
            fake_bus::serving(|call| fake_bus::reply(call, &(vec![listed("a.service", "x")],)));
        let names = [UnitName::fixed("a.service"), UnitName::fixed("b.service")];
        assert!(matches!(
            System { connection }.units(&names),
            Err(SystemError::Mismatched {
                asked: 2,
                answered: 1
            })
        ));
    }

    #[test]
    fn only_a_unit_of_the_system_s_slice_is_named() {
        let named = |path: &str| UnitName::of_cgroup(path).map(|unit| unit.0);
        for (path, unit) in [
            ("/system.slice/smbd.service", "smbd.service"),
            (
                "/system.slice/system-cups.slice/cups.service",
                "cups.service",
            ),
            ("/system.slice/docker-0a1b.scope", "docker-0a1b.scope"),
            ("/system.slice/x.service/payload", "x.service"),
            (
                "/system.slice/system-pg.slice/pg@16-main.service",
                "pg@16-main.service",
            ),
            (r"/system.slice/a\x2db.socket", r"a\x2db.socket"),
        ] {
            assert_eq!(named(path).as_deref(), Some(unit));
        }
        let long = format!("/system.slice/{}.service", "a".repeat(LONGEST_NAME));
        for path in [
            "/user.slice/user-1000.slice/user@1000.service/app.slice/x.service",
            "/system.slice",
            "/system.slice/",
            "/system.slice/system-x.slice",
            "/system.slicex/x.service",
            "/init.scope",
            "/system.slice/home.mount",
            "/system.slice/.service",
            "/system.slice/x@.service",
            "/system.slice/@.service",
            "/system.slice/../x",
            "/system.slice/a b.service",
            "/system.slice/é.service",
            long.as_str(),
        ] {
            assert_eq!(named(path), None, "{path}");
        }
    }

    #[test]
    fn a_socket_leads_to_the_service_it_starts() {
        let of = |path| UnitName::of_cgroup(path).unwrap();
        let socket = of("/system.slice/ssh.socket");
        assert_eq!(socket.service().as_str(), "ssh.service");
        assert_eq!(socket.short(), "ssh");
        // One character longer, the service's name would be refused.
        let longest = format!("/system.slice/{}.socket", "a".repeat(LONGEST_NAME - 7));
        assert_eq!(of(&longest).service(), of(&longest));
    }
}
