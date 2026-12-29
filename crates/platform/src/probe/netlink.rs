//! What the kernel answers to a request for a whole table (a dump) on a
//! netlink socket. A failure is never an empty table: the kernel may say it
//! in the message that ends the dump, whose status is always read.

use std::io;
use std::time::Duration;

use rustix::net::{
    AddressFamily, Protocol, RecvFlags, SendFlags, SocketFlags, SocketType, recv, send,
    socket_with, sockopt,
};

const HEADER: usize = 16;
const ATTRIBUTE_HEADER: usize = 4;
const ALIGNMENT: usize = 4;
const REQUEST: u16 = 0x1;
/// `NLM_F_ROOT | NLM_F_MATCH`: the whole table.
const DUMP: u16 = 0x300;
/// The table changed while it was read.
const DUMP_INTERRUPTED: u16 = 0x10;
const NOTHING: u16 = 1;
const ERROR: u16 = 2;
const DONE: u16 = 3;
/// The two bits of an attribute's type that are flags.
const ATTRIBUTE_TYPE: u16 = 0x3fff;

/// The kernel answers at once: past it, something is wrong.
const ANSWER_WAIT: Duration = Duration::from_secs(2);
/// The largest datagram of a dump, by the kernel, is 32 KiB.
const DATAGRAM: usize = 64 * 1024;
/// How often a table that changes while it is read is asked again.
const ATTEMPTS: usize = 3;

/// Every message of the table `kind` of `protocol` (`None`: the network's
/// interfaces and routes), without its header.
pub(super) fn dump(protocol: Option<Protocol>, kind: u16, body: &[u8]) -> io::Result<Vec<Vec<u8>>> {
    for _ in 0..ATTEMPTS {
        if let Some(messages) = dump_once(protocol, kind, body)? {
            return Ok(messages);
        }
        tracing::debug!(kind, "a table of the kernel changed while read");
    }
    Err(io::Error::new(
        io::ErrorKind::Interrupted,
        "a table of the kernel changed each time it was read",
    ))
}

/// `None` when the table changed meanwhile.
fn dump_once(
    protocol: Option<Protocol>,
    kind: u16,
    body: &[u8],
) -> io::Result<Option<Vec<Vec<u8>>>> {
    let socket = socket_with(
        AddressFamily::NETLINK,
        SocketType::RAW,
        SocketFlags::CLOEXEC,
        protocol,
    )?;
    sockopt::set_socket_timeout(&socket, sockopt::Timeout::Recv, Some(ANSWER_WAIT))?;
    send(&socket, &request(kind, body)?, SendFlags::empty())?;
    let mut table = Table::default();
    let mut buffer = vec![0; DATAGRAM];
    while !table.done {
        let (read, length) = recv(&socket, &mut buffer[..], RecvFlags::TRUNC)?;
        if length > read {
            return Err(malformed("a datagram longer than its buffer"));
        }
        if read == 0 {
            return Err(malformed("a dump without its end"));
        }
        table.read(&buffer[..read])?;
    }
    Ok((!table.interrupted).then_some(table.messages))
}

fn request(kind: u16, body: &[u8]) -> io::Result<Vec<u8>> {
    let length = u32::try_from(HEADER + body.len())
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let mut request = Vec::with_capacity(HEADER + body.len());
    request.extend(length.to_ne_bytes());
    request.extend(kind.to_ne_bytes());
    request.extend((REQUEST | DUMP).to_ne_bytes());
    // Its sequence number and its sender: one request a socket.
    request.extend([0; 8]);
    request.extend(body);
    Ok(request)
}

#[derive(Debug, Default)]
struct Table {
    messages: Vec<Vec<u8>>,
    done: bool,
    interrupted: bool,
}

impl Table {
    /// Reads the messages of `datagram`.
    fn read(&mut self, mut datagram: &[u8]) -> io::Result<()> {
        while !datagram.is_empty() && !self.done {
            let cut = || malformed("a message cut short");
            let length = u32_at(datagram, 0)
                .and_then(|length| usize::try_from(length).ok())
                .ok_or_else(cut)?;
            let kind = u16_at(datagram, 4).ok_or_else(cut)?;
            let flags = u16_at(datagram, 6).ok_or_else(cut)?;
            let body = datagram.get(HEADER..length).ok_or_else(cut)?;
            self.interrupted |= flags & DUMP_INTERRUPTED != 0;
            match kind {
                NOTHING => {}
                ERROR => {
                    failure(body)?;
                    return Err(malformed("an acknowledgment never asked"));
                }
                DONE => {
                    failure(body)?;
                    self.done = true;
                }
                _ => self.messages.push(body.to_vec()),
            }
            datagram = datagram.get(aligned(length)..).unwrap_or_default();
        }
        Ok(())
    }
}

/// The failure that the status of a message says, if it says one.
fn failure(body: &[u8]) -> io::Result<()> {
    let status = body
        .first_chunk()
        .map(|bytes| i32::from_ne_bytes(*bytes))
        .ok_or_else(|| malformed("an end without its status"))?;
    if status < 0 {
        return Err(io::Error::from_raw_os_error(status.saturating_neg()));
    }
    Ok(())
}

/// The value of the attribute `kind` among `attributes`.
pub(super) fn attribute(mut attributes: &[u8], kind: u16) -> Option<&[u8]> {
    loop {
        let length = usize::from(u16_at(attributes, 0)?);
        let value = attributes.get(ATTRIBUTE_HEADER..length)?;
        if u16_at(attributes, 2)? & ATTRIBUTE_TYPE == kind {
            return Some(value);
        }
        attributes = attributes.get(aligned(length)..)?;
    }
}

pub(super) fn u16_at(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_ne_bytes(*bytes.get(offset..)?.first_chunk()?))
}

pub(super) fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_ne_bytes(*bytes.get(offset..)?.first_chunk()?))
}

pub(super) fn malformed(what: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

const fn aligned(length: usize) -> usize {
    length.next_multiple_of(ALIGNMENT)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// An attribute, padded.
    pub(in crate::probe) fn encoded(kind: u16, value: &[u8]) -> Vec<u8> {
        let length = u16::try_from(ATTRIBUTE_HEADER + value.len()).unwrap();
        let mut bytes = [length.to_ne_bytes(), kind.to_ne_bytes()].concat();
        bytes.extend(value);
        bytes.resize(aligned(bytes.len()), 0);
        bytes
    }

    fn message(kind: u16, flags: u16, body: &[u8]) -> Vec<u8> {
        let mut bytes = u32::try_from(HEADER + body.len())
            .unwrap()
            .to_ne_bytes()
            .to_vec();
        bytes.extend(kind.to_ne_bytes());
        bytes.extend(flags.to_ne_bytes());
        bytes.extend([0; 8]);
        bytes.extend(body);
        bytes.resize(aligned(bytes.len()), 0);
        bytes
    }

    fn read(datagram: &[u8]) -> io::Result<Table> {
        let mut table = Table::default();
        table.read(datagram).map(|()| table)
    }

    #[test]
    fn a_failure_said_by_the_end_of_the_dump_is_no_empty_table() {
        // As a protocol without its handler (`tcp_diag` kept out) answers.
        let refused = message(DONE, 0, &(-2_i32).to_ne_bytes());
        assert_eq!(read(&refused).unwrap_err().raw_os_error(), Some(2));
        let refused = message(ERROR, 0, &(-1_i32).to_ne_bytes());
        assert_eq!(read(&refused).unwrap_err().raw_os_error(), Some(1));
        assert!(read(&message(DONE, 0, &[])).is_err(), "no status");
        assert!(read(&message(ERROR, 0, &[0; 4])).is_err());
    }

    #[test]
    fn a_table_is_done_only_once_its_end_is_read() {
        let first = [message(20, 2, b"abcde"), message(20, 2, b"fg")].concat();
        let mut table = read(&first).unwrap();
        assert!(!table.done, "its end comes in another datagram");
        table.read(&message(DONE, 2, &[0; 4])).unwrap();
        assert!(table.done && !table.interrupted);
        assert_eq!(table.messages, [b"abcde".to_vec(), b"fg".to_vec()]);
    }

    #[test]
    fn a_table_changed_while_read_says_so() {
        let mut table = read(&message(20, DUMP_INTERRUPTED, b"abcd")).unwrap();
        table.read(&message(DONE, 0, &0_i32.to_ne_bytes())).unwrap();
        assert!(table.done);
        assert!(table.interrupted, "whatever the messages after say");
    }

    #[test]
    fn a_message_cut_short_is_an_error() {
        let whole = message(20, 0, b"abcd");
        for length in 1..whole.len() {
            assert!(read(&whole[..length]).is_err(), "cut at {length}");
        }
        // One that says it is shorter than its own header never loops.
        let mut lying = whole;
        lying[..4].copy_from_slice(&0_u32.to_ne_bytes());
        assert!(read(&lying).is_err());
    }

    #[test]
    fn an_attribute_is_found_past_those_unknown_or_not_at_all() {
        let attributes = [
            encoded(8, b"x"),
            encoded(900, b""),
            encoded(21, b"12345678"),
        ]
        .concat();
        assert_eq!(attribute(&attributes, 21), Some(&b"12345678"[..]));
        assert_eq!(attribute(&attributes, 11), None);
        for length in 0..attributes.len() {
            assert_eq!(
                attribute(&attributes[..length], 21),
                None,
                "cut at {length}"
            );
        }
        assert_eq!(attribute(&[0; 8], 21), None, "a length of 0 never loops");
    }
}
