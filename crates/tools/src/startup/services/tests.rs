use std::io::Write as _;
use std::os::unix::fs::symlink;

use flate2::Compression;
use flate2::write::GzEncoder;

use super::*;

const DESKTOP: &str = "\
Package: ubuntu-desktop-minimal
Status: install ok installed
Architecture: amd64
Section: metapackages
Depends: network-manager, wpasupplicant
";
const ITSELF: &str = "\
Package: dpkg
Status: install ok installed
Architecture: amd64
Essential: yes
";
const RUNNING: &str = "[Unit]\nDescription=A server\n[Service]\nType=notify\n\
                       [Install]\nWantedBy=multi-user.target\n";
const SOCKET: &str = "[Socket]\nListenStream=/x\n[Install]\nWantedBy=sockets.target\n";

/// A system of its own in a temporary folder: `NetworkManager` came with it,
/// MySQL was added and is enabled.
struct Machine {
    root: tempfile::TempDir,
    places: ServicePlaces,
}

impl Machine {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let below = |name: &str| root.path().join(name);
        let machine = Self {
            places: ServicePlaces {
                configured: below("etc"),
                given: below("usr"),
                dpkg: below("dpkg"),
                running: below("cgroup"),
                installer_records: vec![below("installer/gzipped"), below("installer/plain")],
            },
            root,
        };
        fs::create_dir_all(machine.path("dpkg/updates")).unwrap();
        machine.write("dpkg/status", DESKTOP);
        machine.status(ITSELF);
        machine.package(
            "network-manager",
            "/usr/lib/systemd/system/NetworkManager.service",
        );
        machine.package(
            "wpasupplicant",
            "/usr/lib/systemd/system/wpa_supplicant.service",
        );
        machine.package("mysql-server", "/usr/lib/systemd/system/mysql.service");
        for name in ["NetworkManager", "wpa_supplicant", "mysql"] {
            machine.write(&format!("usr/{name}.service"), RUNNING);
        }
        machine.enable("mysql.service");
        machine
    }

    fn path(&self, below: &str) -> PathBuf {
        self.root.path().join(below)
    }

    fn write(&self, below: &str, text: &str) {
        let path = self.path(below);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn status(&self, more: &str) {
        let path = self.path("dpkg/status");
        let status = fs::read_to_string(&path).unwrap();
        fs::write(path, format!("{status}\n{more}")).unwrap();
    }

    /// Installs a package that nothing asks for but the desktop's.
    fn package(&self, name: &str, file: &str) {
        self.status(&format!(
            "Package: {name}\nStatus: install ok installed\nArchitecture: amd64\n"
        ));
        self.write(&format!("dpkg/info/{name}.list"), &format!("/.\n{file}\n"));
    }

    fn enable(&self, unit: &str) {
        let folder = self.path("etc/multi-user.target.wants");
        fs::create_dir_all(&folder).unwrap();
        symlink(format!("/usr/lib/systemd/system/{unit}"), folder.join(unit)).unwrap();
    }

    fn list(&self) -> Vec<Service> {
        list(&self.places).unwrap()
    }

    /// The names listed besides MySQL's.
    fn others(&self) -> Vec<String> {
        self.list()
            .into_iter()
            .map(|service| service.name.short().to_owned())
            .filter(|name| name != "mysql")
            .collect()
    }
}

#[test]
fn a_service_added_is_listed_with_its_package_and_its_memory() {
    let machine = Machine::new();
    machine.write(
        "cgroup/mysql.service/memory.stat",
        "anon 1000\nfile 5000\nanon_thp 7\n",
    );
    machine.write("cgroup/mysql.service/memory.swap.current", "300\n");
    let expected = Service {
        name: ServiceName("mysql.service".to_owned()),
        title: "A server".to_owned(),
        package: Some("mysql-server".to_owned()),
        memory: Some(1300),
        has_socket: false,
        enabled: true,
    };
    assert_eq!(machine.list(), [expected]);
}

#[test]
fn a_service_turned_off_stays_listed_and_one_not_running_has_no_memory() {
    let machine = Machine::new();
    fs::remove_file(machine.path("etc/multi-user.target.wants/mysql.service")).unwrap();
    let services = machine.list();
    assert_eq!(services.len(), 1);
    assert!(!services[0].enabled);
    assert_eq!(services[0].memory, None);
}

#[test]
fn a_service_no_package_gave_is_listed_under_its_own_name() {
    let machine = Machine::new();
    machine.write(
        "etc/ollama.service",
        "[Service]\nExecStart=/x\n[Install]\nWantedBy=default.target\n",
    );
    fs::create_dir_all(machine.path("etc/default.target.requires")).unwrap();
    symlink(
        "../ollama.service",
        machine.path("etc/default.target.requires/ollama.service"),
    )
    .unwrap();
    let services = machine.list();
    let ollama = &services[1];
    assert_eq!(
        (ollama.title.as_str(), &ollama.package, ollama.enabled),
        ("ollama", &None, true)
    );
}

#[test]
fn each_reason_leaves_a_service_out() {
    let machine = Machine::new();
    // Alone, so that nothing else leaves it out.
    machine.write("etc/listed.service", RUNNING);
    // A link: an alias, a service kept elsewhere.
    machine.write("opt/linked.service", RUNNING);
    symlink(
        machine.path("opt/linked.service"),
        machine.path("etc/linked.service"),
    )
    .unwrap();
    machine.write("etc/static.service", "[Service]\nType=simple\n");
    // Its socket starts it, at the first call only.
    machine.write("etc/static.socket", SOCKET);
    machine.enable("static.socket");
    machine.write(
        "etc/once.service",
        "[Service]\nType=oneshot\n[Install]\nWantedBy=a.target\n",
    );
    machine.write("etc/syncthing@.service", RUNNING);
    machine.write("etc/syncthing@franck.service", RUNNING);
    machine.write("etc/snap.cups.cupsd.service", RUNNING);
    // In a package of its own on Debian: without it, no name is resolved.
    machine.write("etc/systemd-resolved.service", RUNNING);
    machine.write("etc/timer.timer", RUNNING);
    assert_eq!(machine.others(), ["listed"]);
}

#[test]
fn a_service_is_off_only_once_its_socket_is_too() {
    for (enabled, on) in [
        (&["docker.service", "docker.socket"][..], true),
        (&["docker.service"], true),
        (&["docker.socket"], true),
        (&[], false),
    ] {
        let machine = Machine::new();
        machine.write("usr/docker.service", RUNNING);
        machine.write("usr/docker.socket", SOCKET);
        for unit in enabled {
            machine.enable(unit);
        }
        let services = machine.list();
        let docker = &services[0];
        assert_eq!(
            (docker.name.as_str(), docker.has_socket, docker.enabled),
            ("docker.service", true, on),
            "{enabled:?}"
        );
    }
}

#[test]
fn a_socket_that_cannot_be_turned_is_not_the_service_s() {
    let machine = Machine::new();
    machine.write("usr/mysql.socket", "[Socket]\nListenStream=/x\n");
    assert!(!machine.list()[0].has_socket, "nothing to enable it with");
    machine.write("usr/mysql.socket", SOCKET);
    assert!(machine.list()[0].has_socket);
    symlink("/dev/null", machine.path("etc/mysql.socket")).unwrap();
    assert!(!machine.list()[0].has_socket, "masked");
}

#[test]
fn a_service_of_the_distribution_stays_left_out_with_its_socket() {
    let machine = Machine::new();
    machine.write("usr/NetworkManager.socket", SOCKET);
    machine.enable("NetworkManager.socket");
    assert_eq!(machine.others(), Vec::<String>::new());
}

#[test]
fn a_file_of_the_administrator_over_one_of_the_distribution_is_not_listed() {
    let machine = Machine::new();
    machine.write("etc/NetworkManager.service", RUNNING);
    assert_eq!(machine.others(), Vec::<String>::new());
}

#[test]
fn the_administrator_s_file_decides_of_a_name_both_have() {
    let machine = Machine::new();
    machine.write("etc/mysql.service", &RUNNING.replace("A server", "Mine"));
    assert_eq!(machine.list()[0].title, "Mine");
    fs::remove_file(machine.path("etc/mysql.service")).unwrap();
    symlink("/dev/null", machine.path("etc/mysql.service")).unwrap();
    assert_eq!(machine.list(), [], "masked");
}

#[test]
fn a_package_that_names_the_former_folder_still_gives_its_service() {
    let machine = Machine::new();
    machine.write(
        "dpkg/info/wpasupplicant.list",
        "/lib/systemd/system/wpa_supplicant.service\n",
    );
    machine.write(
        "dpkg/info/mysql-server.list",
        "/lib/systemd/system/mysql.service\n",
    );
    assert_eq!(machine.others(), Vec::<String>::new());
    assert_eq!(machine.list()[0].package.as_deref(), Some("mysql-server"));
}

#[test]
fn a_package_listed_by_its_architecture_still_gives_its_service() {
    let machine = Machine::new();
    fs::rename(
        machine.path("dpkg/info/wpasupplicant.list"),
        machine.path("dpkg/info/wpasupplicant:amd64.list"),
    )
    .unwrap();
    assert_eq!(machine.others(), Vec::<String>::new());
}

#[test]
fn a_name_unsafe_in_a_command_is_never_listed() {
    let machine = Machine::new();
    for name in [
        "a;b", "a$b", "a b", "a\nb", "a\\x2db", "-a", "é", "a'b", "a`b",
    ] {
        machine.write(&format!("etc/{name}.service"), RUNNING);
        assert_eq!(
            ServiceName::checked(&format!("{name}.service")),
            Err(Left::UnsafeName),
            "{name:?}"
        );
    }
    assert_eq!(ServiceName::checked("a/b.service"), Err(Left::UnsafeName));
    machine.write("etc/a_b-c.1.service", RUNNING);
    assert_eq!(machine.others(), ["a_b-c.1"]);
}

#[test]
fn nothing_is_listed_when_the_distribution_s_own_cannot_be_told() {
    let hidden = |change: fn(&mut Machine)| {
        let mut machine = Machine::new();
        change(&mut machine);
        list(&machine.places).unwrap_err()
    };
    // The desktop's own package gone.
    assert!(matches!(
        hidden(|machine| {
            let path = machine.path("dpkg/status");
            let status = fs::read_to_string(&path).unwrap();
            fs::write(path, status.strip_prefix(DESKTOP).unwrap()).unwrap();
        }),
        Untold::WrongBase("network-manager")
    ));
    assert!(matches!(
        hidden(|machine| machine.status(
            "Package: half\nStatus: install ok half-configured\nArchitecture: amd64\n"
        )),
        Untold::Unsettled(packages) if packages == ["half"]
    ));
    assert!(matches!(
        hidden(|machine| machine.status("Status: install ok installed\n")),
        Untold::UnreadableParagraphs(1)
    ));
    assert!(matches!(
        hidden(|machine| machine.write("dpkg/updates/0001", "")),
        Untold::Busy(1)
    ));
    assert!(matches!(
        hidden(|machine| fs::create_dir(machine.path("dpkg/info/x.list")).unwrap()),
        Untold::UnreadableLists(1)
    ));
    assert!(matches!(
        hidden(|machine| fs::remove_dir_all(machine.path("dpkg")).unwrap()),
        Untold::Unreadable { .. }
    ));
    // A Fedora with dpkg as a tool.
    assert!(matches!(
        hidden(|machine| machine.write(
            "dpkg/status",
            "Package: hello\nStatus: install ok installed\nArchitecture: amd64\n"
        )),
        Untold::NotDpkgs
    ));
}

/// The installer's record of the packages it put.
const RECORD: &str = "\
Package: network-manager
Status: install ok installed
Architecture: amd64

Package: wpasupplicant
Status: install ok installed
Architecture: amd64
";

/// The checksum and the size that end a gzipped file.
const GZIP_TRAILER: usize = 8;

fn gzipped(text: &str) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(text.as_bytes()).unwrap();
    encoder.finish().unwrap()
}

/// A machine whose desktop's own package gathers nothing, as Linux Mint's.
fn machine_without_gathering() -> Machine {
    let machine = Machine::new();
    let path = machine.path("dpkg/status");
    let status = fs::read_to_string(&path).unwrap();
    fs::write(path, status.replace("Section: metapackages\n", "")).unwrap();
    fs::create_dir(machine.path("installer")).unwrap();
    machine
}

#[test]
fn the_installer_s_record_tells_the_distribution_s_gzipped_or_not() {
    for (name, bytes) in [
        ("gzipped", gzipped(RECORD)),
        ("plain", RECORD.as_bytes().to_vec()),
    ] {
        let machine = machine_without_gathering();
        fs::write(machine.path("installer").join(name), bytes).unwrap();
        let names: Vec<_> = machine
            .list()
            .into_iter()
            .map(|service| service.name.short().to_owned())
            .collect();
        assert_eq!(names, ["mysql"], "{name}");
    }
}

#[test]
fn a_record_cut_short_lists_nothing_where_the_base_needed_it() {
    let machine = machine_without_gathering();
    // Its whole text, without the checksum that ends it.
    let whole = gzipped(RECORD);
    fs::write(
        machine.path("installer/gzipped"),
        &whole[..whole.len() - GZIP_TRAILER],
    )
    .unwrap();
    assert!(matches!(
        list(&machine.places),
        Err(Untold::WrongBase("network-manager"))
    ));
}

#[test]
fn a_record_that_cannot_be_read_changes_nothing_where_the_base_is_whole() {
    let machine = Machine::new();
    fs::create_dir_all(machine.path("installer/gzipped")).unwrap();
    assert_eq!(machine.list().len(), 1);
}
