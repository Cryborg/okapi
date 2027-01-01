//! A bus, the system's or the session's, joined by a socket only: an
//! address that is not one (`unixexec:`) would run a program to reach it.

use std::time::Duration;

use zbus::address::Transport;

/// The longest a call that answers at once waits, the daemon's start by the
/// bus included, and the longest joining the bus does.
pub const CALL_WAIT: Duration = Duration::from_secs(10);
/// What the bus answers for a service nobody provides.
pub const UNKNOWN_SERVICE: [&str; 2] = [
    "org.freedesktop.DBus.Error.ServiceUnknown",
    "org.freedesktop.DBus.Error.NameHasNoOwner",
];

/// Why a bus was not joined.
#[derive(Debug, thiserror::Error)]
pub enum JoinError {
    /// Its address, never joined.
    #[error("the bus is not reached by a socket: {0}")]
    Transport(String),
    #[error(transparent)]
    Bus(#[from] zbus::Error),
    #[error("the bus not joined in {0:?}")]
    Unanswered(Duration),
}

/// The system bus, joined within `wait`. Each call then waits `calls_wait`
/// for its reply at most; `None` leaves the bound to the caller.
///
/// # Errors
/// A bus that is not a socket, its refusal, or no answer within `wait`.
pub async fn system(
    wait: Duration,
    calls_wait: Option<Duration>,
) -> Result<zbus::Connection, JoinError> {
    joined(zbus::Address::system()?, wait, calls_wait).await
}

/// The session bus, joined as [`system`] joins the system's.
///
/// # Errors
/// As [`system`].
pub async fn session(
    wait: Duration,
    calls_wait: Option<Duration>,
) -> Result<zbus::Connection, JoinError> {
    joined(zbus::Address::session()?, wait, calls_wait).await
}

/// The bus at `address`, joined within `wait`: a socket that never answers
/// would be waited for forever.
async fn joined(
    address: zbus::Address,
    wait: Duration,
    calls_wait: Option<Duration>,
) -> Result<zbus::Connection, JoinError> {
    let address = socket_only(address).map_err(JoinError::Transport)?;
    let builder = bounded(zbus::connection::Builder::address(address)?, calls_wait);
    let built = async { builder.build().await.map_err(JoinError::from) };
    let deadline = async {
        async_io::Timer::after(wait).await;
        Err(JoinError::Unanswered(wait))
    };
    futures_lite::future::or(built, deadline).await
}

/// `builder`, each call of its connection waiting `calls_wait` for its reply
/// at most, if said.
pub(super) fn bounded(
    builder: zbus::connection::Builder<'_>,
    calls_wait: Option<Duration>,
) -> zbus::connection::Builder<'_> {
    match calls_wait {
        Some(calls_wait) => builder.method_timeout(calls_wait),
        None => builder,
    }
}

/// The bus at `address`, if it is reached by a socket only; otherwise the
/// address refused.
fn socket_only(address: zbus::Address) -> Result<zbus::Address, String> {
    if matches!(address.transport(), Transport::Unix(_)) {
        Ok(address)
    } else {
        Err(address.to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr as _;

    use futures_lite::future::block_on;

    use super::*;

    #[test]
    fn a_bus_that_never_answers_is_joined_no_longer_than_its_wait() {
        // Catches a connection without a bound: a socket that accepts and
        // never speaks.
        let directory = tempfile::tempdir().unwrap();
        let socket = directory.path().join("bus");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let held = std::thread::spawn(move || listener.accept().map(|(stream, _)| stream));
        let address = zbus::Address::from_str(&format!("unix:path={}", socket.display())).unwrap();
        assert!(matches!(
            block_on(joined(address, Duration::from_millis(200), None)),
            Err(JoinError::Unanswered(_))
        ));
        drop(held);
    }

    #[test]
    fn the_bus_is_joined_by_a_socket_only() {
        let address = |text| zbus::Address::from_str(text).unwrap();
        assert!(socket_only(address("unix:path=/run/dbus/system_bus_socket")).is_ok());
        assert!(socket_only(address("unix:abstract=/tmp/dbus-x")).is_ok());
        for runs_something in ["unixexec:path=/bin/true", "tcp:host=localhost,port=4000"] {
            assert!(
                matches!(
                    block_on(joined(address(runs_something), CALL_WAIT, None)),
                    Err(JoinError::Transport(refused)) if !refused.is_empty()
                ),
                "{runs_something}"
            );
        }
        // Not understood, or refused: never joined.
        for elsewhere in [
            "autolaunch:",
            "launchd:env=DBUS_LAUNCHD_SESSION_BUS_SOCKET",
            "nonce-tcp:host=localhost,port=4000,noncefile=/tmp/n",
            "vsock:cid=2,port=4000",
            "systemd:",
            "unixexec:path=/bin/true;unix:path=/run/dbus/system_bus_socket",
        ] {
            assert!(
                !matches!(
                    zbus::Address::from_str(elsewhere).map(socket_only),
                    Ok(Ok(_))
                ),
                "{elsewhere}"
            );
        }
        // Several addresses: zbus reads the whole as one socket's path, never
        // as a fallback to the second: a socket all the same, nothing run.
        let several =
            zbus::Address::from_str("unix:path=/run/user/1000/bus;unixexec:path=/bin/true")
                .unwrap();
        let joined = socket_only(several).unwrap();
        assert!(matches!(joined.transport(), Transport::Unix(_)), "{joined}");
    }
}
