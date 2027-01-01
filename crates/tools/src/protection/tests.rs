use std::sync::Mutex;
use std::time::Duration;

use super::*;
use crate::packages::bus::JoinError;

const SMBD: &str = "/system.slice/smbd.service";
const SSHD: &str = "/system.slice/ssh.service";
const DOCKER: &str = "/system.slice/docker.service";
const TERMINAL: &str =
    "/user.slice/user-1000.slice/user@1000.service/app.slice/app-gnome-org.gnome.Terminal-12.scope";

/// A machine: ufw installed, enabled, running and refusing by default,
/// nothing listening, unless a test says otherwise.
struct Machine {
    sockets: Option<Vec<ListeningSocket>>,
    owners: Option<BTreeMap<u64, String>>,
    /// The units known, by name: description and active state.
    units: Option<BTreeMap<&'static str, (&'static str, &'static str)>>,
    settings: Option<&'static str>,
    defaults: Option<&'static str>,
    ssh_installed: bool,
    logins: fn() -> Result<Logins, SettingsError>,
    automatic: Result<Option<SystemTime>, io::ErrorKind>,
    application: Option<&'static str>,
    /// A name systemd refuses, and all those asked with it.
    refused: Option<&'static str>,
    asked: Mutex<Vec<Vec<String>>>,
}

impl Default for Machine {
    fn default() -> Self {
        Self {
            sockets: Some(Vec::new()),
            owners: Some(BTreeMap::new()),
            units: Some(BTreeMap::from([(
                "ufw.service",
                ("Uncomplicated firewall", "active"),
            )])),
            settings: Some("ENABLED=yes\n"),
            defaults: Some("DEFAULT_INPUT_POLICY=\"DROP\"\n"),
            ssh_installed: false,
            logins: || Ok(Logins::default()),
            automatic: Ok(None),
            application: None,
            refused: None,
            asked: Mutex::default(),
        }
    }
}

impl Machine {
    fn with(mut self, name: &'static str, description: &'static str, active: &'static str) -> Self {
        self.units
            .get_or_insert_default()
            .insert(name, (description, active));
        self
    }

    fn off(sockets: Vec<ListeningSocket>) -> Self {
        Self {
            settings: Some("ENABLED=no\n"),
            sockets: Some(sockets),
            ..Self::default()
        }
    }

    fn read(&self) -> Protection {
        read(self)
    }

    fn accesses(&self) -> Vec<Access> {
        self.read().accesses.unwrap()
    }
}

fn unread() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

impl Sources for Machine {
    fn sockets(&self) -> io::Result<Vec<ListeningSocket>> {
        self.sockets.clone().ok_or_else(unread)
    }

    fn owners(&self, inodes: &BTreeSet<u64>) -> io::Result<BTreeMap<u64, String>> {
        let owners = self.owners.clone().ok_or_else(unread)?;
        Ok(owners
            .into_iter()
            .filter(|(inode, _)| inodes.contains(inode))
            .collect())
    }

    fn units(&self, names: &[UnitName]) -> Result<Vec<Unit>, SystemError> {
        let asked: Vec<String> = names.iter().map(|name| name.as_str().to_owned()).collect();
        self.asked.lock().unwrap().push(asked.clone());
        let units = self
            .units
            .as_ref()
            .ok_or_else(|| SystemError::Joining(JoinError::Transport("unixexec".to_owned())))?;
        if self
            .refused
            .is_some_and(|refused| asked.iter().any(|name| name == refused))
        {
            return Err(SystemError::Mismatched {
                asked: asked.len(),
                answered: 0,
            });
        }
        Ok(asked
            .iter()
            .map(|name| {
                let known = units.get(name.as_str());
                Unit {
                    description: known.map_or(name.as_str(), |unit| unit.0).to_owned(),
                    load: known.map_or("not-found", |_| "loaded").to_owned(),
                    active: known.map_or("inactive", |unit| unit.1).to_owned(),
                }
            })
            .collect())
    }

    fn ufw_settings(&self) -> io::Result<String> {
        self.settings.map(str::to_owned).ok_or_else(unread)
    }

    fn ufw_defaults(&self) -> io::Result<String> {
        self.defaults.map(str::to_owned).ok_or_else(unread)
    }

    fn ssh_installed(&self) -> bool {
        self.ssh_installed
    }

    fn ssh_logins(&self) -> Result<Logins, SettingsError> {
        (self.logins)()
    }

    fn automatic(&self) -> io::Result<Option<SystemTime>> {
        self.automatic.map_err(Into::into)
    }

    fn application(&self, _: &str) -> io::Result<Option<String>> {
        Ok(self.application.map(str::to_owned))
    }
}

/// A socket whose inode is its port.
fn socket(port: u16, cgroup: Option<&str>, reach: Reach) -> ListeningSocket {
    ListeningSocket {
        address: std::net::Ipv4Addr::UNSPECIFIED.into(),
        port,
        inode: port.into(),
        cgroup: cgroup.map(str::to_owned),
        reach,
    }
}

fn network(port: u16, cgroup: &str) -> ListeningSocket {
    socket(port, Some(cgroup), Reach::Network)
}

fn service(title: &str, unit: Option<&str>) -> Name {
    Name::Service {
        title: title.to_owned(),
        unit: unit.map(str::to_owned),
    }
}

#[test]
fn a_program_is_one_line_with_its_ports_once_and_one_for_each_reach() {
    let machine = Machine {
        sockets: Some(vec![
            socket(631, Some("/system.slice/cups.service"), Reach::Loopback),
            network(445, SMBD),
            network(139, SMBD),
            network(445, SMBD),
            socket(9000, Some(SMBD), Reach::VirtualBridge),
        ]),
        ..Machine::default()
    }
    .with("smbd.service", "Samba SMB\nDaemon", "active")
    .with("cups.service", "cups", "active");
    let samba = || service("Samba SMB Daemon", Some("smbd"));
    assert_eq!(
        machine.accesses(),
        [
            Access {
                name: samba(),
                ports: vec![139, 445],
                from_network: true
            },
            Access {
                name: service("cups", None),
                ports: vec![631],
                from_network: false
            },
            Access {
                name: samba(),
                ports: vec![9000],
                from_network: false
            },
        ]
    );
}

#[test]
fn a_service_is_named_without_systemd_and_a_socket_by_its_service() {
    let sockets = vec![network(22, "/system.slice/ssh.socket")];
    let machine = Machine {
        sockets: Some(sockets.clone()),
        ..Machine::default()
    }
    .with("ssh.service", "OpenBSD Secure Shell server", "inactive")
    .with("ssh.socket", "SSH socket", "active");
    assert_eq!(
        machine.accesses()[0].name,
        service("OpenBSD Secure Shell server", Some("ssh"))
    );
    let printer = Machine {
        sockets: Some(vec![network(631, "/system.slice/cups.socket")]),
        ..Machine::default()
    }
    .with("cups.service", "CUPS Scheduler", "active");
    assert_eq!(
        printer.accesses()[0].name,
        service("CUPS Scheduler", Some("cups"))
    );
    // Its service missing, the socket says what it is.
    let alone = Machine {
        sockets: Some(vec![network(7, "/system.slice/echo.socket")]),
        ..Machine::default()
    }
    .with("echo.socket", "Echo", "active");
    assert_eq!(alone.accesses()[0].name, service("Echo", Some("echo")));
    let mute = Machine {
        sockets: Some(sockets),
        units: None,
        ..Machine::default()
    };
    assert_eq!(mute.accesses()[0].name, service("ssh", None));
}

#[test]
fn a_program_of_the_user_is_named_with_the_application_it_runs_in() {
    let machine = |application| Machine {
        sockets: Some(vec![
            network(8000, TERMINAL),
            socket(5000, None, Reach::Network),
            network(6000, "/user.slice/other"),
        ]),
        owners: Some(BTreeMap::from([(8000, "python3".to_owned())])),
        application,
        ..Machine::default()
    };
    let named = machine(Some("Terminal")).accesses();
    assert_eq!(
        named[0].name,
        Name::Program {
            name: "python3".to_owned(),
            application: Some("Terminal".to_owned())
        }
    );
    assert_eq!(named[1].name, Name::Unknown, "the unknown come last");
    assert_eq!(named.len(), 3, "two unknown programs are not one");
    // An application of the same name says nothing more.
    assert_eq!(
        machine(Some("Python3")).accesses()[0].name,
        Name::Program {
            name: "python3".to_owned(),
            application: None
        }
    );
}

#[test]
fn docker_is_told_apart_from_a_container_on_the_computer_s_network() {
    for daemon in [DOCKER, "/system.slice/snap.docker.dockerd.service"] {
        let machine = Machine::off(vec![
            network(8080, daemon),
            network(9090, "/system.slice/docker-0a1b.scope"),
        ]);
        let protection = machine.read();
        assert!(protection.ufw_installed);
        let names: Vec<Name> = protection
            .accesses
            .unwrap()
            .into_iter()
            .map(|access| access.name)
            .collect();
        assert_eq!(
            names,
            [
                Name::Docker { published: true },
                Name::Docker { published: false }
            ]
        );
    }
}

#[test]
fn a_firewall_is_what_its_units_and_settings_say() {
    let of = |machine: Machine| machine.read().firewall;
    let without_ufw = || Machine {
        units: Some(BTreeMap::new()),
        ..Machine::default()
    };
    assert_eq!(of(Machine::default()), Firewall::UfwOn);
    let open = Machine {
        defaults: Some("DEFAULT_INPUT_POLICY=\"ACCEPT\""),
        ..Machine::default()
    };
    assert_eq!(of(open), Firewall::UfwOpen);
    // Enabled by its settings, but stopped, then on its way up.
    for active in ["inactive", "failed", "activating"] {
        let stopped = Machine::default().with("ufw.service", "", active);
        assert_eq!(of(stopped), Firewall::UfwUnread, "{active}");
    }
    let settings = Machine {
        settings: Some("ENABLED=maybe"),
        ..Machine::default()
    };
    assert_eq!(of(settings), Firewall::UfwUnread);
    let active = |name| without_ufw().with(name, "", "active");
    assert_eq!(of(active("firewalld.service")), Firewall::Firewalld);
    for name in [
        "nftables.service",
        "netfilter-persistent.service",
        "iptables.service",
    ] {
        assert_eq!(of(active(name)), Firewall::RulesUnread, "{name}");
        // ufw off does not hide them.
        let both = Machine::off(vec![network(445, SMBD)]).with(name, "", "active");
        assert_eq!(of(both), Firewall::RulesUnread, "{name}");
    }
    let stopped = without_ufw().with("firewalld.service", "", "inactive");
    assert_eq!(of(stopped), Firewall::FirewalldOff);
    assert_eq!(of(without_ufw()), Firewall::NoneFound);
    assert!(!without_ufw().read().ufw_installed);
    // ufw installed and off beside it is no reason to turn ufw on.
    for active in ["active", "reloading"] {
        let both = Machine::off(vec![network(445, SMBD)]).with("firewalld.service", "", active);
        assert_eq!(of(both), Firewall::Firewalld, "{active}");
    }
    let refusing = Machine {
        defaults: Some("DEFAULT_INPUT_POLICY=\"REJECT\""),
        ..Machine::default()
    };
    assert_eq!(of(refusing), Firewall::UfwOn);
}

#[test]
fn only_a_firewall_that_runs_may_filter() {
    let runs = [Firewall::Firewalld, Firewall::UfwOn, Firewall::RulesUnread];
    let does_not = [
        Firewall::UfwOpen,
        Firewall::Unread,
        Firewall::UfwUnread,
        Firewall::NoneFound,
        Firewall::FirewalldOff,
        Firewall::UfwOffUnknown,
        Firewall::UfwOffExposed(SshAdvice::None),
        Firewall::UfwOff,
    ];
    assert!(runs.into_iter().all(Firewall::may_filter));
    assert!(!does_not.into_iter().any(Firewall::may_filter));
}

#[test]
fn ufw_off_is_to_look_at_only_before_a_program_it_would_filter() {
    let of = |sockets| Machine::off(sockets).read().firewall;
    assert_eq!(of(vec![]), Firewall::UfwOff);
    assert_eq!(
        of(vec![
            network(8080, DOCKER),
            socket(53, None, Reach::VirtualBridge),
            socket(631, None, Reach::Loopback),
        ]),
        Firewall::UfwOff
    );
    assert_eq!(
        of(vec![network(8080, DOCKER), network(445, SMBD)]),
        Firewall::UfwOffExposed(SshAdvice::None)
    );
}

#[test]
fn whoever_is_connected_by_ssh_is_warned_before_ufw_is_turned_on() {
    let advice = |machine: Machine| match machine.read().firewall {
        Firewall::UfwOffExposed(advice) => advice,
        other => panic!("{other:?}"),
    };
    let container = |port| network(port, "/system.slice/docker-0a1b.scope");
    let samba = || network(445, SMBD);
    assert_eq!(
        advice(Machine::off(vec![network(22, SSHD)])),
        SshAdvice::Allow
    );
    for ports in [vec![2222], vec![22, 2222]] {
        let sockets = ports.into_iter().map(|port| network(port, SSHD)).collect();
        assert_eq!(advice(Machine::off(sockets)), SshAdvice::OwnPort);
    }
    // Port 22 is a container's, the server is on another.
    let moved = Machine::off(vec![container(22), network(2222, SSHD)]);
    assert_eq!(advice(moved), SshAdvice::OwnPort);
    // The server runs, none of its ports recognised.
    for active in ["active", "reloading", "activating", "deactivating"] {
        let unseen = Machine::off(vec![container(22)]).with("ssh.service", "", active);
        assert_eq!(advice(unseen), SshAdvice::OwnPort, "{active}");
    }
    for unit in ["sshd.service", "ssh.socket", "sshd.socket"] {
        let unseen = Machine::off(vec![samba()]).with(unit, "", "active");
        assert_eq!(advice(unseen), SshAdvice::OwnPort, "{unit}");
    }
    // As Ubuntu starts it: by its socket.
    let by_socket = Machine::off(vec![network(22, "/system.slice/ssh.socket")]);
    assert_eq!(advice(by_socket), SshAdvice::Allow);
    for active in ["inactive", "failed"] {
        let stopped = |port| Machine::off(vec![container(port)]).with("ssh.service", "", active);
        assert_eq!(advice(stopped(22)), SshAdvice::Allow);
        assert_eq!(advice(stopped(80)), SshAdvice::None);
    }
}

#[test]
fn what_was_not_read_is_never_good() {
    let exposed = || vec![network(445, SMBD)];
    let firewall = |machine: Machine| machine.read().firewall;
    assert_eq!(
        firewall(Machine {
            units: None,
            ..Machine::default()
        }),
        Firewall::Unread
    );
    for machine in [
        Machine {
            settings: None,
            ..Machine::default()
        },
        Machine {
            defaults: None,
            ..Machine::default()
        },
        Machine {
            defaults: Some("DEFAULT_INPUT_POLICY=\"maybe\""),
            ..Machine::default()
        },
        Machine {
            defaults: Some("IPV6=yes"),
            ..Machine::default()
        },
    ] {
        assert_eq!(firewall(machine), Firewall::UfwUnread);
    }
    let unlisted = Machine {
        sockets: None,
        ..Machine::off(Vec::new())
    }
    .read();
    assert_eq!(unlisted.firewall, Firewall::UfwOffUnknown);
    assert_eq!(unlisted.accesses, None, "not an empty list");
    // What names a line, or dates the updates, keeps the rest.
    let partly = Machine {
        owners: None,
        automatic: Err(io::ErrorKind::PermissionDenied),
        ..Machine::off(exposed())
    }
    .read();
    assert_eq!(partly.accesses.unwrap().len(), 1);
    assert_eq!(partly.automatic, None);
    assert_eq!(partly.firewall, Firewall::UfwOffExposed(SshAdvice::None));
}

#[test]
fn settings_of_an_ssh_server_not_read_are_never_good() {
    let ssh = |logins| {
        Machine {
            ssh_installed: true,
            logins,
            ..Machine::default()
        }
        .with("ssh.service", "ssh", "active")
        .read()
        .ssh
    };
    let refused = || {
        Err(SettingsError::Refused {
            path: "/etc/ssh/sshd_config".into(),
        })
    };
    assert_eq!(ssh(refused), Ssh::Refused);
    let unreadable = || {
        Err(SettingsError::Unreadable {
            path: "/etc/ssh/sshd_config".into(),
            line: Some(1),
            reason: Reason::Syntax,
        })
    };
    assert_eq!(ssh(unreadable), Ssh::Unreadable);
}

#[test]
fn the_settings_of_an_ssh_server_are_read_only_when_it_runs() {
    let machine = |installed| Machine {
        ssh_installed: installed,
        logins: || panic!("settings read"),
        ..Machine::default()
    };
    let silent = |installed| Machine {
        units: None,
        ..machine(installed)
    };
    for (machine, expected) in [
        (machine(false), Ssh::Absent),
        (silent(false), Ssh::Absent),
        (silent(true), Ssh::Unread),
        (machine(true), Ssh::Stopped),
        (
            machine(true).with("ssh.service", "ssh", "inactive"),
            Ssh::Stopped,
        ),
    ] {
        assert_eq!(machine.read().ssh, expected);
    }
    for unit in ["ssh.service", "sshd.service", "ssh.socket", "sshd.socket"] {
        let running = Machine {
            ssh_installed: true,
            ..Machine::default()
        }
        .with(unit, "ssh", "active");
        assert_eq!(running.read().ssh, Ssh::Password, "{unit}");
    }
}

#[test]
fn a_unit_systemd_refuses_does_not_hide_the_firewall() {
    let machine = Machine {
        sockets: Some(vec![network(1, "/system.slice/odd.service")]),
        refused: Some("odd.service"),
        ..Machine::default()
    };
    let protection = machine.read();
    assert_eq!(protection.firewall, Firewall::UfwOn);
    assert_eq!(protection.accesses.unwrap()[0].name, service("odd", None));
    let asked = machine.asked.lock().unwrap();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1], firewall::UNITS, "the firewall's own alone");
    drop(asked);
    // Without an answer, nothing is waited for twice.
    let mute = Machine {
        units: None,
        sockets: Some(vec![network(1, "/system.slice/odd.service")]),
        ..Machine::default()
    };
    mute.read();
    assert_eq!(mute.asked.lock().unwrap().len(), 1);
}

#[test]
fn no_more_units_are_asked_about_than_a_request_holds() {
    let sockets = (1..=300)
        .map(|port| network(port, &format!("/system.slice/unit-{port}.service")))
        .collect();
    let machine = Machine {
        sockets: Some(sockets),
        ..Machine::default()
    };
    assert_eq!(machine.accesses().len(), 300);
    let asked = machine.asked.lock().unwrap();
    assert_eq!(asked[0].len(), MOST_UNITS);
    assert!(asked[0].starts_with(&firewall::UNITS.map(str::to_owned)));
}

#[test]
fn settings_are_read_whole_or_not_at_all() {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("ufw.conf");
    fs::write(&file, "ENABLED=no\n").unwrap();
    let link = directory.path().join("link");
    std::os::unix::fs::symlink(&file, &link).unwrap();
    assert_eq!(settings(&link).unwrap(), "ENABLED=no\n");
    assert!(settings(directory.path()).is_err());
    let longest = usize::try_from(SETTINGS_LIMIT).unwrap();
    fs::write(&file, "#".repeat(longest)).unwrap();
    assert!(settings(&file).is_ok());
    fs::write(&file, "#".repeat(longest + 1)).unwrap();
    assert!(settings(&file).is_err());
}

#[test]
fn the_last_automatic_update_is_dated_by_its_stamp_if_any() {
    let directory = tempfile::tempdir().unwrap();
    assert_eq!(automatic_in(directory.path()).unwrap(), None);
    let at = SystemTime::UNIX_EPOCH + Duration::from_hours(500_000);
    fs::File::create(directory.path().join(AUTOMATIC_STAMP))
        .unwrap()
        .set_modified(at)
        .unwrap();
    assert_eq!(automatic_in(directory.path()).unwrap(), Some(at));
}
