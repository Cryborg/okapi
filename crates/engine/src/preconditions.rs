use std::io;
use std::path::PathBuf;
use std::time::SystemTime;

use okapi_rules::{Os, TemplateVariables, Variable};

use crate::options::ScanOptions;
use crate::protection::ProtectedRoots;
use crate::walk::IdentityReader;

/// What keeps a scan or a cleaning from looking at anything, or a scan from
/// offering anything: the report or the receipt then holds nothing offered,
/// which does not mean there is nothing to clean.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// This system lacks what the engine needs to tell mount points, bind
    /// mounts and replaced entries apart (file identity, and for cleaning,
    /// removal through directory descriptors).
    UnsupportedSystem,
    /// A variable the rules use has no value: what it would protect cannot be
    /// vouched for (invariant 6).
    MissingVariable { variable: Variable },
    /// A variable's directory, or one of its ancestors, cannot be read: what it
    /// protects cannot be vouched for (invariant 6).
    UnreadableVariable {
        variable: Variable,
        path: PathBuf,
        error: io::ErrorKind,
    },
    /// The minimum age reaches before the clock's origin: nothing can be old
    /// enough.
    MinAgeBeyondClock,
    /// The scan was cancelled ([`crate::Cancel`]): what it found is not
    /// offered, a directory half read must not pass for whole. Never in a
    /// cleaning receipt.
    Cancelled,
}

impl Stop {
    const fn kind(&self) -> StopKind {
        match self {
            Self::UnsupportedSystem => StopKind::UnsupportedSystem,
            Self::MissingVariable { .. } => StopKind::MissingVariable,
            Self::UnreadableVariable { .. } => StopKind::UnreadableVariable,
            Self::MinAgeBeyondClock => StopKind::MinAgeBeyondClock,
            Self::Cancelled => StopKind::Cancelled,
        }
    }

    /// Its stable name, for scripts and the history.
    #[must_use]
    pub const fn key(&self) -> &'static str {
        self.kind().key()
    }
}

/// A [`Stop`] as the history keeps it: by its name alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopKind {
    UnsupportedSystem,
    MissingVariable,
    UnreadableVariable,
    MinAgeBeyondClock,
    Cancelled,
}

impl StopKind {
    pub const ALL: [Self; 5] = [
        Self::UnsupportedSystem,
        Self::MissingVariable,
        Self::UnreadableVariable,
        Self::MinAgeBeyondClock,
        Self::Cancelled,
    ];

    /// Its stable name, for scripts and the history: never renamed.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::UnsupportedSystem => "unsupportedSystem",
            Self::MissingVariable => "missingVariable",
            Self::UnreadableVariable => "unreadableVariable",
            Self::MinAgeBeyondClock => "minAgeBeyondClock",
            Self::Cancelled => "cancelled",
        }
    }

    /// The stop a line of the history names `key`, if this version knows it.
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.key() == key)
    }
}

/// The stops that need no file to be read: an unsupported system, or the
/// variables of `os` that have no value (a rule naming `/tmp` would then walk
/// into a `${HOME}` placed below it).
pub(crate) fn stops_before_reading(
    supported: bool,
    os: Os,
    variables: &TemplateVariables,
) -> Vec<Stop> {
    if !supported {
        return vec![Stop::UnsupportedSystem];
    }
    Variable::ALL
        .into_iter()
        .filter(|variable| variable.is_available_on(os))
        .filter(|variable| !variables.iter().any(|(set, _)| set == *variable))
        .map(|variable| Stop::MissingVariable { variable })
        .collect()
}

/// The cutoff of the minimum age, and the protection of the variables'
/// directories.
///
/// # Errors
///
/// [`Stop::MinAgeBeyondClock`] or [`Stop::UnreadableVariable`].
pub(crate) fn protection(
    variables: &TemplateVariables,
    options: &ScanOptions,
    identity_of: IdentityReader,
) -> Result<(SystemTime, ProtectedRoots), Stop> {
    let cutoff = options.cutoff(None).ok_or(Stop::MinAgeBeyondClock)?;
    let protected = ProtectedRoots::new(variables, identity_of).map_err(|unreadable| {
        Stop::UnreadableVariable {
            variable: unreadable.variable,
            path: unreadable.path,
            error: unreadable.error,
        }
    })?;
    Ok((cutoff, protected))
}
