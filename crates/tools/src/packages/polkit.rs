//! polkit, on the system bus: whether the user may be given the rights of
//! Okapi's helper. One request, fixed here (invariant 4), which only reads:
//! never the user's interaction, so no window is ever opened.

use std::collections::HashMap;
use std::time::Duration;

use zbus::zvariant::Value;

use super::bus;

const DESTINATION: &str = "org.freedesktop.PolicyKit1";
const OBJECT: &str = "/org/freedesktop/PolicyKit1/Authority";
const INTERFACE: &str = "org.freedesktop.PolicyKit1.Authority";
const CHECK_AUTHORIZATION: &str = "CheckAuthorization";
/// The action of the helper, declared by its policy (`packaging/linux/`).
const HELPER_ACTION: &str = "io.github.cryborg.okapi.clean";
/// The subject asked about: a connection to the bus, ours. polkit finds its
/// process and session, and lets anyone ask about their own.
const BUS_NAME_SUBJECT: &str = "system-bus-name";
const BUS_NAME_KEY: &str = "name";
/// `CheckAuthorizationFlags`: none, not even `AllowUserInteraction`.
const NO_FLAGS: u32 = 0;
/// No check to cancel later.
const NO_CANCELLATION: &str = "";
/// The longest joining the bus waits, then the answer as much: an analysis
/// waits for both.
const WAIT: Duration = Duration::from_secs(1);

/// What polkit answers of an action, asked without the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Authorization {
    /// Given at once.
    Granted,
    /// Given to who authenticates.
    Challenge,
    /// Refused, and no authentication would change it.
    Refused,
}

/// Why polkit gave no answer.
#[derive(Debug, thiserror::Error)]
pub enum PolkitError {
    #[error(transparent)]
    Joining(#[from] bus::JoinError),
    /// The bus gave the connection no name to ask about.
    #[error("the connection to the bus has no name")]
    Unnamed,
    /// polkit absent, silent, or its refusal to answer (an action not
    /// declared: the helper is not installed).
    #[error(transparent)]
    Bus(#[from] zbus::Error),
}

/// Whether the user may be given the rights of the helper, as polkit says
/// now. It waits for the bus and polkit, twice [`WAIT`] at most: call it
/// from a task's thread, not the window's.
///
/// # Errors
/// A bus that is not a socket or that cannot be joined, or no answer of
/// polkit in time.
pub fn helper_authorization() -> Result<Authorization, PolkitError> {
    let connection = futures_lite::future::block_on(bus::system(WAIT, Some(WAIT)))?;
    let name = connection
        .unique_name()
        .ok_or(PolkitError::Unnamed)?
        .to_string();
    authorization(&connection, &name)
}

/// What polkit answers of the helper's action for the connection `name`.
fn authorization(connection: &zbus::Connection, name: &str) -> Result<Authorization, PolkitError> {
    let subject = (
        BUS_NAME_SUBJECT,
        HashMap::from([(BUS_NAME_KEY, Value::from(name))]),
    );
    let details = HashMap::<&str, &str>::new();
    let request = (subject, HELPER_ACTION, details, NO_FLAGS, NO_CANCELLATION);
    let reply = futures_lite::future::block_on(connection.call_method(
        Some(DESTINATION),
        OBJECT,
        Some(INTERFACE),
        CHECK_AUTHORIZATION,
        &request,
    ))?;
    let (authorized, challenge, _details): (bool, bool, HashMap<String, String>) =
        reply.body().deserialize()?;
    Ok(if authorized {
        Authorization::Granted
    } else if challenge {
        Authorization::Challenge
    } else {
        Authorization::Refused
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packages::fake_bus;

    const OUR_NAME: &str = ":1.42";
    /// The body of a check: its subject, action, details, flags and
    /// cancellation identifier.
    type Asked<'a> = (
        (String, HashMap<String, Value<'a>>),
        String,
        HashMap<String, String>,
        u32,
        String,
    );

    /// What is read of a polkit that answers `authorized`, `challenge`.
    fn read(authorized: bool, challenge: bool) -> Authorization {
        let (connection, _heard) = fake_bus::serving(move |call| {
            let details = HashMap::from([("polkit.result", "said")]);
            fake_bus::reply(call, &((authorized, challenge, details),))
        });
        authorization(&connection, OUR_NAME).unwrap()
    }

    #[test]
    fn only_a_no_that_no_authentication_changes_is_a_refusal() {
        assert_eq!(read(true, false), Authorization::Granted);
        assert_eq!(read(false, true), Authorization::Challenge);
        assert_eq!(read(false, false), Authorization::Refused);
    }

    #[test]
    fn the_helper_s_action_is_asked_for_our_connection_without_interaction() {
        let (connection, heard) = fake_bus::serving(|call| {
            fake_bus::reply(call, &((false, true, HashMap::<&str, &str>::new()),))
        });
        authorization(&connection, OUR_NAME).unwrap();
        let call = heard.recv().unwrap();
        assert_eq!(
            fake_bus::addressed(&call),
            [
                DESTINATION,
                OBJECT,
                INTERFACE,
                CHECK_AUTHORIZATION,
                "((sa{sv})sa{ss}us)"
            ]
            .map(str::to_owned)
        );
        let body = call.body();
        let ((kind, subject), action, details, flags, cancellation): Asked<'_> =
            body.deserialize().unwrap();
        assert_eq!(kind, "system-bus-name");
        assert_eq!(
            subject,
            HashMap::from([("name".to_owned(), Value::from(OUR_NAME))])
        );
        assert_eq!(action, HELPER_ACTION);
        assert!(details.is_empty(), "polkit refuses them of a plain user");
        assert_eq!(flags, 0, "the user is never asked");
        assert_eq!(cancellation, "");
    }

    #[test]
    fn a_polkit_that_fails_or_never_answers_says_nothing_of_the_rights() {
        let (connection, _heard) = fake_bus::serving(|call| {
            fake_bus::error(call, "org.freedesktop.PolicyKit1.Error.Failed")
        });
        assert!(matches!(
            authorization(&connection, OUR_NAME),
            Err(PolkitError::Bus(_))
        ));
        let (connection, _heard) =
            fake_bus::serving_within(Some(Duration::from_millis(100)), |_| None);
        assert!(matches!(
            authorization(&connection, OUR_NAME),
            Err(PolkitError::Bus(zbus::Error::InputOutput(error)))
                if error.kind() == std::io::ErrorKind::TimedOut
        ));
    }

    #[test]
    fn the_action_asked_is_the_one_the_policy_declares() {
        let policy = include_str!("../../../../packaging/linux/io.github.cryborg.okapi.policy");
        assert!(policy.contains(&format!("<action id=\"{HELPER_ACTION}\">")));
    }
}
