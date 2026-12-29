//! The TCP ports listened to, for every account: who may reach each, and the
//! control group of the program behind it, which names its systemd unit. The
//! kernel tells them to anyone (`NETLINK_SOCK_DIAG`, `NETLINK_ROUTE`); only
//! the name of a process is limited to the user's own.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use rustix::net::{AddressFamily, ipproto, netlink};

use super::capped::{read_capped, read_capped_bytes};
use super::netlink::{attribute, dump, malformed, u32_at};

const CGROUPS: &str = "/sys/fs/cgroup";
const INTERFACES: &str = "/sys/class/net";
const PROC: &str = "/proc";
const COMM_LIMIT: usize = 64;
const ATTRIBUTE_FILE_LIMIT: usize = 4096;

/// `SOCK_DIAG_BY_FAMILY`.
const SOCKETS: u16 = 20;
/// `RTM_GETADDR`.
const ADDRESSES: u16 = 22;
/// `1 << TCP_LISTEN`.
const LISTENING: u32 = 1 << 10;
/// Bytes of the identity of a socket (`inet_diag_sockid`).
const SOCKET_IDENTITY: usize = 48;
/// Offsets in what the kernel says of a socket (`inet_diag_msg`).
const PORT: usize = 4;
const ADDRESS: usize = 8;
const BOUND_TO: usize = 40;
const INODE: usize = 68;
const SOCKET_ATTRIBUTES: usize = 72;
/// `INET_DIAG_CGROUP_ID`, since Linux 5.8.
const CGROUP_ID: u16 = 21;
/// Offsets in what it says of an address (`ifaddrmsg`).
const INTERFACE: usize = 4;
const ADDRESS_ATTRIBUTES: usize = 8;
/// `IFA_ADDRESS`: on a point-to-point link, the other end's.
const PEER_ADDRESS: u16 = 1;
/// `IFA_LOCAL`.
const LOCAL_ADDRESS: u16 = 2;

/// The interfaces that carry a bridge to other machines, with no card below
/// them that the system names (`DEVTYPE` of their `uevent`). GRE's have no
/// such name: a bridge over one is taken for a virtual one.
const TUNNELS: [&str; 3] = ["vxlan", "geneve", "l2tpeth"];

/// Who may reach a listening socket, before any firewall.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Reach {
    /// The other machines of the network; also whatever is not known.
    Network,
    /// The virtual machines and containers of this computer. The kernel
    /// answers for this address on every interface: a neighbour who adds a
    /// route to it on purpose gets there too.
    VirtualBridge,
    /// This computer alone.
    Loopback,
}

/// A TCP port listened to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListeningSocket {
    pub address: IpAddr,
    pub port: u16,
    pub inode: u64,
    /// The path of its control group, when known.
    pub cgroup: Option<String>,
    pub reach: Reach,
}

/// The TCP ports listened to, all of them or none.
///
/// # Errors
///
/// The kernel's refusal, or an answer that is not understood: never a part
/// of the list for the whole.
pub fn listening_sockets() -> io::Result<Vec<ListeningSocket>> {
    let mut sockets = Vec::new();
    for family in [AddressFamily::INET, AddressFamily::INET6] {
        for message in dump(Some(netlink::SOCK_DIAG), SOCKETS, &sockets_of(family)?)? {
            sockets.push(RawSocket::read(&message).ok_or_else(|| malformed("a socket cut short"))?);
        }
    }
    let interfaces = Interfaces::read(Path::new(INTERFACES));
    let cgroups = cgroup_paths(Path::new(CGROUPS));
    Ok(sockets
        .into_iter()
        .map(|socket| ListeningSocket {
            address: socket.address,
            port: socket.port,
            inode: socket.inode,
            cgroup: socket
                .cgroup
                .and_then(|identifier| cgroups.get(&identifier).cloned()),
            reach: interfaces.reach(&socket),
        })
        .collect())
}

/// `inet_diag_req_v2`: every TCP socket of `family` that listens.
fn sockets_of(family: AddressFamily) -> io::Result<Vec<u8>> {
    let family = u8::try_from(family.as_raw())
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let protocol = u8::try_from(ipproto::TCP.as_raw().get())
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let mut request = vec![family, protocol, 0, 0];
    request.extend(LISTENING.to_ne_bytes());
    request.resize(request.len() + SOCKET_IDENTITY, 0);
    Ok(request)
}

/// A socket as the kernel says it.
#[derive(Debug, PartialEq, Eq)]
struct RawSocket {
    address: IpAddr,
    port: u16,
    inode: u64,
    /// The interface it is bound to, if it is to one.
    bound_to: Option<u32>,
    cgroup: Option<u64>,
}

impl RawSocket {
    fn read(message: &[u8]) -> Option<Self> {
        let family = u16::from(*message.first()?);
        Some(Self {
            address: address(family, message.get(ADDRESS..)?)?,
            port: u16::from_be_bytes(*message.get(PORT..)?.first_chunk()?),
            inode: u32_at(message, INODE)?.into(),
            bound_to: u32_at(message, BOUND_TO).filter(|index| *index != 0),
            cgroup: attribute(message.get(SOCKET_ATTRIBUTES..)?, CGROUP_ID)
                .and_then(<[u8]>::first_chunk)
                .map(|bytes| u64::from_ne_bytes(*bytes)),
        })
    }
}

fn address(family: u16, bytes: &[u8]) -> Option<IpAddr> {
    if family == AddressFamily::INET.as_raw() {
        bytes
            .first_chunk::<4>()
            .map(|bytes| Ipv4Addr::from(*bytes).into())
    } else if family == AddressFamily::INET6.as_raw() {
        bytes
            .first_chunk::<16>()
            .map(|bytes| Ipv6Addr::from(*bytes).into())
    } else {
        None
    }
}

/// The network's interfaces: which carry an address, and which are bridges
/// with nothing but this computer behind them.
#[derive(Debug, Default)]
struct Interfaces {
    carrying: Vec<(IpAddr, u32)>,
    virtual_bridges: BTreeSet<u32>,
}

impl Interfaces {
    /// Those not read are left out: an address on none of them is reached
    /// from the network.
    fn read(root: &Path) -> Self {
        let carrying = dump(None, ADDRESSES, &[0; ADDRESS_ATTRIBUTES])
            .inspect_err(|error| tracing::warn!(%error, "addresses of the interfaces not read"))
            .unwrap_or_default()
            .iter()
            .filter_map(|message| carried(message))
            .collect();
        let virtual_bridges = virtual_bridges(root)
            .inspect_err(|error| {
                tracing::warn!(path = %root.display(), %error, "interfaces not listed");
            })
            .unwrap_or_default();
        Self {
            carrying,
            virtual_bridges,
        }
    }

    fn reach(&self, socket: &RawSocket) -> Reach {
        if socket.address.to_canonical().is_loopback() {
            return Reach::Loopback;
        }
        let address = socket.address.to_canonical();
        let interfaces: Vec<u32> = socket.bound_to.map_or_else(
            || {
                self.carrying
                    .iter()
                    .filter(|(carried, _)| *carried == address)
                    .map(|(_, interface)| *interface)
                    .collect()
            },
            |interface| vec![interface],
        );
        if !interfaces.is_empty()
            && interfaces
                .iter()
                .all(|interface| self.virtual_bridges.contains(interface))
        {
            Reach::VirtualBridge
        } else {
            Reach::Network
        }
    }
}

/// An address and its interface, as the kernel says them (`ifaddrmsg`).
fn carried(message: &[u8]) -> Option<(IpAddr, u32)> {
    let family = u16::from(*message.first()?);
    let attributes = message.get(ADDRESS_ATTRIBUTES..)?;
    let value =
        attribute(attributes, LOCAL_ADDRESS).or_else(|| attribute(attributes, PEER_ADDRESS))?;
    Some((address(family, value)?, u32_at(message, INTERFACE)?))
}

/// The indices of the bridges of `root` that no other machine is behind.
fn virtual_bridges(root: &Path) -> io::Result<BTreeSet<u32>> {
    let mut bridges = BTreeSet::new();
    for entry in fs::read_dir(root)? {
        let interface = entry?.path();
        if !interface.join("bridge").is_dir() {
            continue;
        }
        match is_virtual(root, &interface) {
            Ok(true) => {
                bridges.insert(index_of(&interface)?);
            }
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(path = %interface.display(), %error, "members of a bridge not read: taken for the network");
            }
        }
    }
    Ok(bridges)
}

fn index_of(interface: &Path) -> io::Result<u32> {
    read_capped(&interface.join("ifindex"), ATTRIBUTE_FILE_LIMIT)?
        .trim()
        .parse()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn is_virtual(root: &Path, bridge: &Path) -> io::Result<bool> {
    for member in fs::read_dir(bridge.join("brif"))? {
        if leads_outside(&root.join(member?.file_name()))? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether other machines may be behind the interface `member`: a card, what
/// is built on another interface (a VLAN, a bond), or a tunnel.
fn leads_outside(member: &Path) -> io::Result<bool> {
    for entry in fs::read_dir(member)? {
        let name = entry?.file_name();
        if name == "device" || name.as_encoded_bytes().starts_with(b"lower_") {
            return Ok(true);
        }
    }
    let described = read_capped(&member.join("uevent"), ATTRIBUTE_FILE_LIMIT)?;
    Ok(described
        .lines()
        .filter_map(|line| line.strip_prefix("DEVTYPE="))
        .any(|kind| TUNNELS.contains(&kind)))
}

/// The path of each control group below `root`, by the identifier the kernel
/// gives a socket: the inode of its folder.
fn cgroup_paths(root: &Path) -> HashMap<u64, String> {
    let mut paths = HashMap::new();
    let mut unread = 0_usize;
    let mut pending = vec![PathBuf::from("/")];
    while let Some(path) = pending.pop() {
        let directory = root.join(path.strip_prefix("/").unwrap_or(&path));
        let entries = fs::symlink_metadata(&directory).and_then(|metadata| {
            paths.insert(metadata.ino(), path.to_string_lossy().into_owned());
            fs::read_dir(&directory)
        });
        let entries = match entries {
            Ok(entries) => entries,
            // Ended since it was listed.
            Err(error) if error.kind() == io::ErrorKind::NotFound && path != Path::new("/") => {
                continue;
            }
            Err(error) => {
                tracing::debug!(path = %directory.display(), %error, "control group not listed");
                unread += 1;
                continue;
            }
        };
        for entry in entries {
            match entry.and_then(|entry| Ok((entry.file_type()?, entry.file_name()))) {
                Ok((kind, name)) if kind.is_dir() => pending.push(path.join(name)),
                Ok(_) => {}
                Err(error) => {
                    tracing::debug!(path = %directory.display(), %error, "control group not read");
                    unread += 1;
                }
            }
        }
    }
    if unread > 0 {
        tracing::warn!(root = %root.display(), unread, "control groups not listed: their programs stay without a unit");
    }
    paths
}

/// The name of the process behind each socket of `inodes`, for the user's own
/// processes: the first of them when several hold it.
///
/// # Errors
///
/// The system's error when `/proc` cannot be listed.
pub fn socket_owners(inodes: &BTreeSet<u64>) -> io::Result<BTreeMap<u64, String>> {
    socket_owners_in(Path::new(PROC), inodes)
}

fn socket_owners_in(root: &Path, inodes: &BTreeSet<u64>) -> io::Result<BTreeMap<u64, String>> {
    let mut owners = BTreeMap::new();
    let mut unreadable = 0_usize;
    let mut processes: Vec<u32> = Vec::new();
    for entry in fs::read_dir(root)? {
        processes.extend(
            entry?
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok()),
        );
    }
    processes.sort_unstable();
    for process in processes {
        let directory = root.join(process.to_string());
        // Another account's, or ended meanwhile.
        let Ok(files) = fs::read_dir(directory.join("fd")) else {
            unreadable += 1;
            continue;
        };
        // One that is not read was closed meanwhile: it no longer listens.
        let held: Vec<u64> = files
            .flatten()
            .filter_map(|file| fs::read_link(file.path()).ok())
            .filter_map(|target| socket_inode(&target))
            .filter(|inode| inodes.contains(inode) && !owners.contains_key(inode))
            .collect();
        if held.is_empty() {
            continue;
        }
        match read_capped_bytes(&directory.join("comm"), COMM_LIMIT) {
            Ok(name) => {
                let name = String::from_utf8_lossy(&name).trim_end().to_owned();
                owners.extend(held.into_iter().map(|inode| (inode, name.clone())));
            }
            Err(error) => {
                tracing::debug!(process, %error, "name of a process that listens not read");
            }
        }
    }
    tracing::debug!(
        asked = inodes.len(),
        found = owners.len(),
        unreadable,
        "processes that listen looked for"
    );
    Ok(owners)
}

/// `socket:[1234]` → 1234.
fn socket_inode(target: &Path) -> Option<u64> {
    target
        .to_str()?
        .strip_prefix("socket:[")?
        .strip_suffix(']')?
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::super::netlink::tests::encoded;
    use super::*;

    /// What the kernel says of a socket.
    fn said(address: IpAddr, port: u16, bound_to: u32, attributes: &[u8]) -> Vec<u8> {
        let (family, bytes) = match address {
            IpAddr::V4(address) => (AddressFamily::INET, address.octets().to_vec()),
            IpAddr::V6(address) => (AddressFamily::INET6, address.octets().to_vec()),
        };
        let mut message = vec![0; SOCKET_ATTRIBUTES];
        message[0] = u8::try_from(family.as_raw()).unwrap();
        message[PORT..PORT + 2].copy_from_slice(&port.to_be_bytes());
        message[ADDRESS..ADDRESS + bytes.len()].copy_from_slice(&bytes);
        message[BOUND_TO..BOUND_TO + 4].copy_from_slice(&bound_to.to_ne_bytes());
        message[INODE..INODE + 4].copy_from_slice(&607_u32.to_ne_bytes());
        message.extend(attributes);
        message
    }

    fn socket(address: &str, bound_to: Option<u32>) -> RawSocket {
        RawSocket {
            address: address.parse().unwrap(),
            port: 80,
            inode: 1,
            bound_to,
            cgroup: None,
        }
    }

    #[test]
    fn a_socket_is_read_as_the_kernel_says_it() {
        let group = encoded(CGROUP_ID, &5_123_u64.to_ne_bytes());
        let attributes = [encoded(8, &[0]), encoded(700, &[1; 6]), group].concat();
        for (address, bound_to) in [("192.168.1.7", 0), ("fe80::12", 3)] {
            let address: IpAddr = address.parse().unwrap();
            let message = said(address, 5357, bound_to, &attributes);
            assert_eq!(
                RawSocket::read(&message),
                Some(RawSocket {
                    address,
                    port: 5357,
                    inode: 607,
                    bound_to: (bound_to != 0).then_some(bound_to),
                    cgroup: Some(5_123),
                })
            );
            // An older kernel gives no control group.
            let bare = &message[..SOCKET_ATTRIBUTES];
            assert_eq!(RawSocket::read(bare).unwrap().cgroup, None);
            for length in 0..SOCKET_ATTRIBUTES {
                assert_eq!(RawSocket::read(&message[..length]), None, "cut at {length}");
            }
        }
    }

    #[test]
    fn a_real_socket_is_found_with_its_process_and_its_control_group() {
        let listeners = ["127.0.0.1:0", "[::1]:0"].map(|at| TcpListener::bind(at).unwrap());
        let sockets = listening_sockets().unwrap();
        let [found, sixth] = listeners.each_ref().map(|listener| {
            let address = listener.local_addr().unwrap();
            sockets
                .iter()
                .find(|socket| socket.port == address.port() && socket.address == address.ip())
                .unwrap()
        });
        assert_eq!(found.reach, Reach::Loopback);
        assert_eq!(sixth.reach, Reach::Loopback);
        let own = fs::read_to_string("/proc/self/cgroup").unwrap();
        let own = own.lines().find_map(|line| line.strip_prefix("0::"));
        assert_eq!(found.cgroup.as_deref(), own);
        let owners = socket_owners(&BTreeSet::from([found.inode])).unwrap();
        let name = fs::read_to_string("/proc/self/comm").unwrap();
        assert_eq!(
            owners.get(&found.inode).map(String::as_str),
            Some(name.trim_end())
        );
    }

    #[test]
    fn a_loopback_address_is_this_computer_s_alone() {
        let interfaces = Interfaces::default();
        for address in ["127.0.0.1", "127.0.0.53", "::1", "::ffff:127.0.0.1"] {
            assert_eq!(
                interfaces.reach(&socket(address, Some(1))),
                Reach::Loopback,
                "{address}"
            );
        }
        for address in ["0.0.0.0", "::", "192.168.1.7", "::ffff:192.168.1.7"] {
            assert_eq!(
                interfaces.reach(&socket(address, None)),
                Reach::Network,
                "{address}"
            );
        }
    }

    #[test]
    fn only_what_every_interface_says_virtual_is_kept_from_the_network() {
        let interfaces = Interfaces {
            carrying: vec![
                ("192.168.122.1".parse().unwrap(), 5),
                ("192.168.1.7".parse().unwrap(), 2),
                ("10.0.0.1".parse().unwrap(), 5),
                ("10.0.0.1".parse().unwrap(), 2),
            ],
            virtual_bridges: BTreeSet::from([5]),
        };
        let reach = |address, bound_to| interfaces.reach(&socket(address, bound_to));
        assert_eq!(reach("192.168.122.1", None), Reach::VirtualBridge);
        assert_eq!(reach("::ffff:192.168.122.1", None), Reach::VirtualBridge);
        assert_eq!(reach("192.168.1.7", None), Reach::Network);
        assert_eq!(reach("10.0.0.1", None), Reach::Network, "on a card too");
        assert_eq!(reach("0.0.0.0", None), Reach::Network);
        assert_eq!(reach("0.0.0.0", Some(5)), Reach::VirtualBridge);
        assert_eq!(reach("192.168.122.1", Some(9)), Reach::Network, "unknown");
    }

    #[test]
    fn an_address_is_the_interface_s_own_not_its_peer_s() {
        let family = u8::try_from(AddressFamily::INET.as_raw()).unwrap();
        let mut message = vec![family, 24, 0, 0];
        message.extend(5_u32.to_ne_bytes());
        let peer = encoded(PEER_ADDRESS, &[10, 0, 0, 2]);
        let own = encoded(LOCAL_ADDRESS, &[10, 0, 0, 1]);
        let both = [message.clone(), peer.clone(), own].concat();
        assert_eq!(carried(&both), Some(("10.0.0.1".parse().unwrap(), 5)));
        // IPv6 gives this one alone.
        let one = [message, peer].concat();
        assert_eq!(carried(&one), Some(("10.0.0.2".parse().unwrap(), 5)));
    }

    #[test]
    fn a_bridge_is_virtual_when_no_member_leads_to_another_machine() {
        let root = tempfile::tempdir().unwrap();
        let interface = |name: &str, index: u32, inside: &[&str], kind: &str| {
            let directory = root.path().join(name);
            fs::create_dir(&directory).unwrap();
            fs::write(directory.join("ifindex"), format!("{index}\n")).unwrap();
            fs::write(
                directory.join("uevent"),
                format!("{kind}INTERFACE={name}\nIFINDEX={index}\n"),
            )
            .unwrap();
            for name in inside {
                fs::create_dir_all(directory.join(name)).unwrap();
            }
        };
        interface("eth0", 2, &["device"], "DEVTYPE=wlan\n");
        interface("eth0.7", 3, &["lower_eth0"], "DEVTYPE=vlan\n");
        interface("veth1", 4, &[], "");
        interface("vxlan0", 5, &[], "DEVTYPE=vxlan\n");
        interface("virbr0", 10, &["bridge", "brif"], "DEVTYPE=bridge\n");
        interface("docker0", 11, &["bridge", "brif/veth1"], "DEVTYPE=bridge\n");
        interface(
            "br0",
            12,
            &["bridge", "brif/veth1", "brif/eth0"],
            "DEVTYPE=bridge\n",
        );
        interface("br1", 13, &["bridge", "brif/eth0.7"], "DEVTYPE=bridge\n");
        interface("br2", 14, &["bridge", "brif/vxlan0"], "DEVTYPE=bridge\n");
        interface("br3", 15, &["bridge", "brif/gone"], "DEVTYPE=bridge\n");
        interface("tun0", 16, &[], "");
        assert_eq!(
            virtual_bridges(root.path()).unwrap(),
            BTreeSet::from([10, 11])
        );
    }

    #[test]
    fn a_socket_shared_is_the_first_process_s() {
        let root = tempfile::tempdir().unwrap();
        let process = |pid: &str, name: &str, sockets: &[u64]| {
            let files = root.path().join(pid).join("fd");
            fs::create_dir_all(&files).unwrap();
            fs::write(root.path().join(pid).join("comm"), format!("{name}\n")).unwrap();
            for (index, inode) in sockets.iter().enumerate() {
                std::os::unix::fs::symlink(
                    format!("socket:[{inode}]"),
                    files.join(index.to_string()),
                )
                .unwrap();
            }
        };
        process("1000", "worker", &[7]);
        process("999", "server", &[7, 8]);
        process("12", "other", &[9]);
        fs::create_dir(root.path().join("13")).unwrap();
        assert_eq!(
            socket_owners_in(root.path(), &BTreeSet::from([7, 8, 10])).unwrap(),
            BTreeMap::from([(7, "server".to_owned()), (8, "server".to_owned())])
        );
    }
}
