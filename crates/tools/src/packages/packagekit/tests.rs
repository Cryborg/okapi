use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use futures_lite::future::block_on;
use zbus::zvariant::Value;

use super::*;
use crate::packages::fake_bus;

/// `PkExitEnum::Failed`.
const EXIT_FAILED: u32 = 2;
/// `PkInfoEnum::Installing`.
const INFO_INSTALLING: u32 = 12;
/// A failure that is no cancellation.
const REMOVAL_FAILED: u32 = error_code::CANNOT_GET_LOCK;
const TRANSACTION_PATH: &str = "/org/freedesktop/PackageKit/1_abc";
/// Ample for a call through a socket pair: reached only when it never comes.
const HEARD_WITHIN: Duration = Duration::from_secs(5);

/// What a status changed says.
fn status(status: u32) -> Signal {
    Signal::Properties {
        status: Some(status),
        percentage: None,
    }
}

fn package(info: u32, name: &str) -> Package {
    Package {
        info,
        id: format!("{name};1.0;amd64;ubuntu-security"),
        summary: format!("{name} summary"),
    }
}

fn folded(signals: Vec<Signal>) -> Option<Result<Vec<Package>, PackageKitError>> {
    folded_whole(signals).map(|ended| ended.map(|said| said.packages))
}

fn folded_whole(signals: Vec<Signal>) -> Option<Result<Said, PackageKitError>> {
    let mut collector = Collector::default();
    signals
        .into_iter()
        .find_map(|signal| collector.take(signal))
}

#[test]
fn packages_one_by_one_or_together_come_out_the_same_in_order() {
    // Catches either signal ignored, or their order lost when they mix.
    let one_by_one = folded(vec![
        Signal::Package(package(8, "openssl")),
        Signal::Package(package(6, "bash")),
        Signal::Package(package(5, "zsh")),
        Signal::Package(package(3, "vim")),
        Signal::Finished { exit: EXIT_SUCCESS },
    ]);
    let mixed = folded(vec![
        Signal::Package(package(8, "openssl")),
        Signal::Packages(vec![package(6, "bash"), package(5, "zsh")]),
        status(status::RUNNING),
        Signal::Package(package(3, "vim")),
        Signal::Finished { exit: EXIT_SUCCESS },
    ]);
    let expected = vec![
        package(8, "openssl"),
        package(6, "bash"),
        package(5, "zsh"),
        package(3, "vim"),
    ];
    assert_eq!(one_by_one.unwrap().unwrap(), expected);
    assert_eq!(mixed.unwrap().unwrap(), expected);
}

#[test]
fn an_error_said_is_the_answer_whatever_the_end_and_the_packages_before() {
    // Catches an error swallowed into the packages said before it, or
    // overwritten by the end or by a later error.
    for exit in [EXIT_SUCCESS, EXIT_FAILED] {
        let ended = folded(vec![
            Signal::Package(package(8, "openssl")),
            Signal::ErrorCode {
                code: error_code::CANNOT_GET_LOCK,
                details: "held by unattended-upgrades".into(),
            },
            Signal::ErrorCode {
                code: 4,
                details: "then this".into(),
            },
            Signal::Finished { exit },
        ]);
        match ended {
            Some(Err(PackageKitError::Failed { code, details })) => {
                assert_eq!(code, error_code::CANNOT_GET_LOCK);
                assert_eq!(details, "held by unattended-upgrades");
            }
            other => panic!("{exit}: {other:?}"),
        }
    }
}

#[test]
fn a_failure_without_its_reason_is_no_empty_list() {
    // Catches a failed or cancelled transaction taken for « nothing to
    // update ».
    for exit in [EXIT_FAILED, EXIT_CANCELLED] {
        assert!(
            matches!(
                folded(vec![Signal::Package(package(5, "a")), Signal::Finished { exit }]),
                Some(Err(PackageKitError::Ended { exit: said })) if said == exit
            ),
            "{exit}"
        );
    }
    assert_eq!(
        folded(vec![Signal::Finished { exit: EXIT_SUCCESS }])
            .unwrap()
            .unwrap(),
        []
    );
    assert!(matches!(
        folded(vec![Signal::Package(package(5, "a")), Signal::Destroy]),
        Some(Err(PackageKitError::Vanished))
    ));
    assert!(
        folded(vec![Signal::Package(package(5, "a"))]).is_none(),
        "not ended"
    );
}

#[test]
fn waiting_follows_the_last_status_only() {
    let mut collector = Collector::default();
    assert!(!collector.waiting());
    for (said, waiting) in [
        (status::WAIT, true),
        (status::RUNNING, false),
        (status::WAITING_FOR_LOCK, true),
        (status::RUNNING, false),
    ] {
        collector.take(status(said));
        assert_eq!(collector.waiting(), waiting, "{said}");
    }
}

#[test]
fn a_transaction_followed_tells_its_waits_and_its_end() {
    let heard = RefCell::new(Vec::new());
    let signals = futures_lite::stream::iter(vec![
        status(status::WAITING_FOR_LOCK),
        status(status::WAITING_FOR_LOCK),
        status(status::RUNNING),
        Signal::Package(package(8, "openssl")),
        Signal::Finished { exit: EXIT_SUCCESS },
    ]);
    let ended = block_on(follow(
        signals,
        Duration::from_secs(10),
        Collector::default(),
        &|waiting| heard.borrow_mut().push(waiting),
        &|_| {},
    ));
    assert_eq!(ended.unwrap().packages, [package(8, "openssl")]);
    assert_eq!(*heard.borrow(), [true, false], "each change told once");
}

#[test]
fn a_silent_transaction_times_out_saying_whether_it_still_waits() {
    // Catches a deadline never kept, or a wait once seen taken for a wait
    // still going on.
    for (statuses, still, told) in [
        // Still waiting when the time runs out: its end ends the wait too.
        (vec![status::WAITING_FOR_LOCK], true, vec![true, false]),
        (
            vec![status::WAITING_FOR_LOCK, status::RUNNING],
            false,
            vec![true, false],
        ),
        (vec![], false, vec![]),
    ] {
        let heard = RefCell::new(Vec::new());
        let signals = futures_lite::stream::iter(statuses.into_iter().map(status))
            .chain(futures_lite::stream::pending());
        let ended = block_on(follow(
            signals,
            Duration::from_millis(50),
            Collector::default(),
            &|waiting| heard.borrow_mut().push(waiting),
            &|_| {},
        ));
        assert!(
            matches!(
                ended,
                Err(PackageKitError::TimedOut { waiting, waited })
                    if waiting == still && waited == Duration::from_millis(50)
            ),
            "{ended:?}"
        );
        assert_eq!(*heard.borrow(), told);
    }
    // Waiting when it fails: the wait is over all the same.
    let heard = RefCell::new(Vec::new());
    let ended = block_on(follow(
        futures_lite::stream::iter(vec![
            status(status::WAIT),
            Signal::Finished { exit: EXIT_FAILED },
        ]),
        Duration::from_secs(10),
        Collector::default(),
        &|waiting| heard.borrow_mut().push(waiting),
        &|_| {},
    ));
    assert!(matches!(ended, Err(PackageKitError::Ended { .. })));
    assert_eq!(*heard.borrow(), [true, false]);
    // A stream that ends without a word: the transaction is gone.
    let ended = block_on(follow(
        futures_lite::stream::empty(),
        Duration::from_secs(10),
        Collector::default(),
        &|_| {},
        &|_| {},
    ));
    assert!(matches!(ended, Err(PackageKitError::Vanished)));
}

#[test]
fn the_time_the_user_takes_to_give_the_rights_is_not_counted() {
    // Catches a transaction given up, so cancelled, while polkit asks, or
    // right after the password was typed.
    const WAIT: Duration = Duration::from_millis(50);
    const TYPING: Duration = Duration::from_millis(150);
    let started = Instant::now();
    let signals = futures_lite::stream::iter([status(status::WAITING_FOR_AUTH)])
        .chain(futures_lite::stream::once_future(async {
            async_io::Timer::after(TYPING).await;
            status(status::RUNNING)
        }))
        .chain(futures_lite::stream::pending());
    let ended = block_on(follow(
        signals,
        WAIT,
        Collector::default(),
        &|_| {},
        &|_| {},
    ));
    assert!(matches!(ended, Err(PackageKitError::TimedOut { .. })));
    assert!(started.elapsed() >= TYPING + WAIT);
}

/// PackageKit's own name on the bus: a proxy hears no signal of another.
const OWNER: &str = ":1.7";

fn signal<B>(member: &str, interface: &str, body: &B) -> zbus::Message
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    zbus::Message::signal(TRANSACTION_PATH, interface, member)
        .unwrap()
        .sender(OWNER)
        .unwrap()
        .build(body)
        .unwrap()
}

#[test]
fn the_messages_of_the_bus_become_signals() {
    // Catches a body read with the wrong signature: the signal would be
    // skipped and the transaction wait for nothing.
    assert_eq!(
        signal_of(&signal(
            "Package",
            TRANSACTION,
            &(8_u32, "openssl;3.5.1;amd64;security", "TLS")
        )),
        Some(Signal::Package(Package {
            info: 8,
            id: "openssl;3.5.1;amd64;security".into(),
            summary: "TLS".into(),
        }))
    );
    assert_eq!(
        signal_of(&signal(
            "Packages",
            TRANSACTION,
            &(vec![
                (6_u32, "bash;5;amd64;x", "shell"),
                (5, "zsh;5;amd64;x", "")
            ],)
        )),
        Some(Signal::Packages(vec![
            Package {
                info: 6,
                id: "bash;5;amd64;x".into(),
                summary: "shell".into()
            },
            Package {
                info: 5,
                id: "zsh;5;amd64;x".into(),
                summary: String::new()
            },
        ]))
    );
    assert_eq!(
        signal_of(&signal("ErrorCode", TRANSACTION, &(26_u32, "locked"))),
        Some(Signal::ErrorCode {
            code: 26,
            details: "locked".into()
        })
    );
    assert_eq!(
        signal_of(&signal("Finished", TRANSACTION, &(1_u32, 301_u32))),
        Some(Signal::Finished { exit: 1 })
    );
    assert_eq!(
        signal_of(&signal("Destroy", TRANSACTION, &())),
        Some(Signal::Destroy)
    );
    let changed = |name: &str, value: Value<'static>| {
        signal(
            PROPERTIES_CHANGED,
            PROPERTIES,
            &(
                TRANSACTION,
                HashMap::from([(name, value)]),
                Vec::<String>::new(),
            ),
        )
    };
    assert_eq!(
        signal_of(&changed(STATUS, Value::from(30_u32))),
        Some(status(30))
    );
    // The percentage comes apart from the status: a status left untold.
    assert_eq!(
        signal_of(&changed(PERCENTAGE, Value::from(50_u32))),
        Some(Signal::Properties {
            status: None,
            percentage: Some(50)
        })
    );
    // Another property, a status of the wrong type, another signal: skipped.
    assert_eq!(signal_of(&changed("Speed", Value::from(50_u32))), None);
    assert_eq!(signal_of(&changed(STATUS, Value::from("running"))), None);
    assert_eq!(
        signal_of(&signal("ItemProgress", TRANSACTION, &("x", 1_u32, 2_u32))),
        None
    );
    // What tells packages, an error or the end, unreadable: said so, never
    // dropped.
    for member in ["Package", "Packages", ERROR_CODE, FINISHED] {
        assert_eq!(
            signal_of(&signal(member, TRANSACTION, &("wrong",))),
            Some(Signal::Unreadable {
                member: member.into()
            }),
            "{member}"
        );
    }
}

#[test]
fn an_update_s_severity_is_no_part_of_its_kind() {
    // Catches a kind read whole: apt sends a security update as `0x80008`
    // (its severity in the upper half), which no kind equals.
    let security = info::SECURITY | info::SECURITY << 16;
    assert_eq!(
        signal_of(&signal(
            "Package",
            TRANSACTION,
            &(security, "openssl;3.5.1;amd64;security", "TLS")
        )),
        Some(Signal::Package(Package {
            info: info::SECURITY,
            id: "openssl;3.5.1;amd64;security".into(),
            summary: "TLS".into(),
        }))
    );
    assert_eq!(
        signal_of(&signal(
            "Packages",
            TRANSACTION,
            &(vec![(security, "curl;8;amd64;x", "")],)
        )),
        Some(Signal::Packages(vec![Package {
            info: info::SECURITY,
            id: "curl;8;amd64;x".into(),
            summary: String::new()
        }]))
    );
}

#[test]
fn a_package_that_could_not_be_read_makes_the_list_unknown() {
    // Catches a list short of a package, taken for the whole list: one
    // security update lost would say « Système à jour ».
    let ended = folded(vec![
        Signal::Package(package(5, "bash")),
        Signal::Unreadable {
            member: "Package".into(),
        },
        Signal::Package(package(6, "zsh")),
        Signal::Finished { exit: EXIT_SUCCESS },
    ]);
    assert!(
        matches!(&ended, Some(Err(PackageKitError::Unreadable { member })) if member == "Package"),
        "{ended:?}"
    );
    // An error said wins over it: it is the cause.
    let ended = folded(vec![
        Signal::Unreadable {
            member: "Packages".into(),
        },
        Signal::ErrorCode {
            code: error_code::NO_NETWORK,
            details: "offline".into(),
        },
        Signal::Finished { exit: EXIT_FAILED },
    ]);
    assert!(matches!(
        ended,
        Some(Err(PackageKitError::Failed { code: 2, .. }))
    ));
}

#[test]
fn an_end_or_an_error_that_could_not_be_read_ends_at_once() {
    // Catches a transaction waiting for its deadline after its end went by.
    for member in [FINISHED, ERROR_CODE] {
        let mut collector = Collector::default();
        assert!(
            collector
                .take(Signal::Package(package(5, "bash")))
                .is_none()
        );
        let ended = collector.take(Signal::Unreadable {
            member: member.into(),
        });
        assert!(
            matches!(&ended, Some(Err(PackageKitError::Unreadable { member: said })) if said == member),
            "{member}: {ended:?}"
        );
    }
    // An error read before is the cause: the unreadable end does not hide it.
    let ended = folded(vec![
        Signal::ErrorCode {
            code: error_code::CANNOT_GET_LOCK,
            details: "held".into(),
        },
        Signal::Unreadable {
            member: FINISHED.into(),
        },
    ]);
    assert!(matches!(
        ended,
        Some(Err(PackageKitError::Failed {
            code: error_code::CANNOT_GET_LOCK,
            ..
        }))
    ));
}

#[test]
fn an_identifier_has_its_four_parts_and_a_name() {
    assert_eq!(
        PackageId::parse("openssl;3.5.1-1ubuntu1;amd64;ubuntu-security"),
        Some(PackageId {
            name: "openssl",
            version: "3.5.1-1ubuntu1",
            arch: "amd64",
            data: "ubuntu-security",
        })
    );
    // The data may be empty; the name may not.
    assert!(PackageId::parse("bash;5.2;amd64;").is_some());
    for wrong in ["", "bash;5.2;amd64", ";5.2;amd64;installed", "a;b;c;d;e"] {
        assert_eq!(PackageId::parse(wrong), None, "{wrong}");
    }
}

#[test]
fn only_a_missing_service_is_no_packagekit() {
    // Catches a PackageKit whose interface changed (`packagekit1`) taken for
    // one not installed.
    let name = |text: &str| zbus::names::OwnedErrorName::try_from(text.to_owned()).unwrap();
    let message = zbus::Message::method_call("/", "Ping")
        .unwrap()
        .build(&())
        .unwrap();
    for missing in super::bus::UNKNOWN_SERVICE {
        let error = zbus::Error::MethodError(name(missing), None, message.clone());
        assert!(
            matches!(absent_or_bus(error), PackageKitError::Absent),
            "{missing}"
        );
    }
    for changed in [
        "org.freedesktop.DBus.Error.AccessDenied",
        "org.freedesktop.DBus.Error.UnknownInterface",
        "org.freedesktop.DBus.Error.UnknownMethod",
    ] {
        let error = zbus::Error::MethodError(name(changed), None, message.clone());
        assert!(
            matches!(absent_or_bus(error), PackageKitError::Bus(_)),
            "{changed}"
        );
    }
}

#[test]
fn only_a_transaction_left_running_is_cancelled() {
    // Catches a late transaction left to hold the next one, or a finished
    // one cancelled for nothing.
    let unreadable = |member: &str| {
        Err(PackageKitError::Unreadable {
            member: member.into(),
        })
    };
    assert!(given_up(&Err(PackageKitError::TimedOut {
        waited: Duration::from_secs(1),
        waiting: false,
    })));
    assert!(given_up(&unreadable(FINISHED)));
    assert!(given_up(&unreadable(ERROR_CODE)));
    // Its end seen: over.
    assert!(!given_up(&unreadable("Package")));
    assert!(!given_up(&Ok(Said::default())));
    assert!(!given_up(&Err(PackageKitError::Ended {
        exit: EXIT_FAILED
    })));
}

/// The properties of a transaction, as a look reads them.
fn looked(may_cancel: bool, status: u32) -> HashMap<&'static str, Value<'static>> {
    HashMap::from([
        (ALLOW_CANCEL, Value::from(may_cancel)),
        (STATUS, Value::from(status)),
    ])
}

fn by_user_alone(asked: &AtomicBool) -> Cancelling<'_> {
    Cancelling {
        asked,
        changed: None,
        cancellable: &|_| {},
    }
}

/// How PackageKit and the computer behave while a removal is watched.
#[derive(Clone, Copy)]
struct Scene {
    /// What its looks answer in turn, the last again and again.
    looks: &'static [(bool, u32)],
    /// After how many looks the packages are no longer those checked.
    changed_after: usize,
    user_cancels: bool,
    cancel_refused: bool,
    /// How it exits once cancelled, whatever error comes with it.
    exit_cancelled: u32,
    /// The signals it ends with, before `Finished`, once it is cancelled or
    /// its looks are over.
    ending: &'static [Ending],
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ending {
    /// A package and what becomes of it, in the signal of one.
    One(u32, &'static str),
    /// Packages removed, in the signal of several.
    Several(&'static [&'static str]),
    Error(u32),
}

const NEVER: usize = usize::MAX;

impl Scene {
    const fn of(looks: &'static [(bool, u32)], changed_after: usize) -> Self {
        Self {
            looks,
            changed_after,
            user_cancels: false,
            cancel_refused: false,
            exit_cancelled: EXIT_CANCELLED,
            ending: &[],
        }
    }

    /// How it exits when nothing cancels it: a failure once `ending` says an
    /// error.
    fn exit(self) -> u32 {
        let failed = self
            .ending
            .iter()
            .any(|ending| matches!(ending, Ending::Error(_)));
        if failed { EXIT_FAILED } else { EXIT_SUCCESS }
    }

    /// Whether polkit asks at its look `look`.
    fn asks_for_rights(self, look: usize) -> bool {
        let (_, status) = self.looks[look.min(self.looks.len() - 1)];
        status == status::WAITING_FOR_AUTH
    }

    /// The signals of its end.
    fn ended(self, exit: u32) -> Vec<zbus::Message> {
        self.ending
            .iter()
            .map(|ending| match ending {
                Ending::One(info, id) => signal(PACKAGE, TRANSACTION, &(*info, *id, "")),
                Ending::Several(ids) => {
                    let packages: Vec<(u32, &str, &str)> =
                        ids.iter().map(|id| (info::REMOVING, *id, "")).collect();
                    signal(PACKAGES, TRANSACTION, &(packages,))
                }
                Ending::Error(code) => signal(ERROR_CODE, TRANSACTION, &(*code, "why")),
            })
            .chain([signal(FINISHED, TRANSACTION, &(exit, 1_u32))])
            .collect()
    }

    /// What the removal came to, and how many times it was cancelled.
    fn watched(self) -> (Removed, usize) {
        let seen = Arc::new(AtomicUsize::new(0));
        let looked_at = Arc::clone(&seen);
        let (connection, heard) = fake_bus::serving_then(move |call| {
            let member = call.header().member().map(ToString::to_string);
            match member.as_deref() {
                Some("CreateTransaction") => {
                    let path = zbus::zvariant::ObjectPath::try_from(TRANSACTION_PATH).unwrap();
                    (fake_bus::reply(call, &path), Vec::new())
                }
                Some("GetNameOwner") => (fake_bus::reply(call, &OWNER), Vec::new()),
                Some("GetAll") => {
                    let look = looked_at.fetch_add(1, Ordering::SeqCst);
                    let (may_cancel, status) = self.looks[look.min(self.looks.len() - 1)];
                    let over = look >= self.looks.len();
                    (
                        fake_bus::reply(call, &looked(may_cancel, status)),
                        if over {
                            self.ended(self.exit())
                        } else {
                            Vec::new()
                        },
                    )
                }
                Some("Cancel") if self.cancel_refused => {
                    (fake_bus::error(call, "org.example.Refused"), Vec::new())
                }
                // PackageKit does not survive it.
                Some("Cancel")
                    if self.asks_for_rights(looked_at.load(Ordering::SeqCst).saturating_sub(1)) =>
                {
                    (
                        fake_bus::error(call, super::bus::UNKNOWN_SERVICE[0]),
                        Vec::new(),
                    )
                }
                Some("Cancel") => (fake_bus::reply(call, &()), self.ended(self.exit_cancelled)),
                _ => (fake_bus::reply(call, &()), Vec::new()),
            }
        });
        let packagekit = PackageKit {
            connection,
            locale: "C".to_owned(),
        };
        let removed = packagekit.remove_packages(
            &["orphan;1;all;auto:local".to_owned()],
            &|| seen.load(Ordering::SeqCst) >= self.changed_after,
            &|_| {},
            &AtomicBool::new(self.user_cancels),
        );
        let cancels = heard
            .try_iter()
            .filter(|call| fake_bus::addressed(call)[3] == "Cancel")
            .count();
        (removed, cancels)
    }
}

#[test]
fn packages_changed_once_the_rights_are_given_cancel_the_removal() {
    // Catches a package installed while the password was typed, and taken
    // with the one it needs. Cancelled while it waits for the lock, apt's
    // backend ends saying it found no package, never that it was cancelled.
    const AUTHORIZED: &[(bool, u32)] = &[
        (true, status::WAITING_FOR_AUTH),
        (true, status::WAIT),
        (true, status::WAIT),
    ];
    const LOCKED_OUT: &[(bool, u32)] = &[(true, status::WAITING_FOR_LOCK); 2];
    for (looks, ending) in [
        (
            AUTHORIZED,
            &[Ending::Error(error_code::TRANSACTION_CANCELLED)],
        ),
        (LOCKED_OUT, &[Ending::Error(error_code::PACKAGE_NOT_FOUND)]),
    ] {
        let (removed, cancels) = Scene {
            ending,
            ..Scene::of(looks, 0)
        }
        .watched();
        assert!(
            matches!(removed.ended, Err(PackageKitError::Changed)),
            "{:?}",
            removed.ended
        );
        assert_eq!((cancels, removed.taken.len()), (1, 0));
    }
    let (removed, cancels) = Scene {
        exit_cancelled: EXIT_SUCCESS,
        ..Scene::of(LOCKED_OUT, 0)
    }
    .watched();
    assert!(removed.ended.is_ok(), "cancelled too late: it was done");
    assert_eq!(cancels, 1);
}

#[test]
fn a_removal_is_not_cancelled_for_a_change_when_it_must_not_be() {
    // Catches a cancel while polkit asks (PackageKit then dies), once dpkg
    // runs (apt is killed), or for what this very removal wrote: PackageKit
    // says again that it may be cancelled once dpkg is done.
    for (looks, changed_after) in [
        (&[(true, status::WAITING_FOR_AUTH); 4][..], 0),
        (&[(false, status::COMMIT); 3], 0),
        (&[(false, status::RUNNING); 3], 0),
        (
            &[
                (true, status::COMMIT),
                (true, status::FINISHED),
                (true, status::FINISHED),
                (true, status::FINISHED),
            ],
            0,
        ),
        (
            &[
                (true, status::WAITING_FOR_AUTH),
                (false, status::RUNNING),
                (true, status::RUNNING),
                (true, status::RUNNING),
                (true, status::RUNNING),
            ],
            0,
        ),
        // Changed between two looks, dpkg begun by the second.
        (
            &[
                (true, status::RUNNING),
                (true, status::RUNNING),
                (false, status::COMMIT),
                (false, status::COMMIT),
            ],
            2,
        ),
        (
            &[
                (true, status::RUNNING),
                (true, status::RUNNING),
                (true, status::COMMIT),
                (true, status::COMMIT),
            ],
            2,
        ),
        (&[(true, status::RUNNING); 3], NEVER),
    ] {
        let (removed, cancels) = Scene::of(looks, changed_after).watched();
        assert!(removed.ended.is_ok(), "{looks:?}: {:?}", removed.ended);
        assert_eq!(cancels, 0, "{looks:?}");
    }
}

#[test]
fn the_rights_given_are_seen_before_dpkg_may_run() {
    // Catches looks as far apart while the password is typed as they are once
    // dpkg runs: given just after one, dpkg would run before the next.
    const LOOKS: usize = 10;
    let started = Instant::now();
    let (removed, _) = Scene::of(&[(true, status::WAITING_FOR_AUTH); LOOKS], NEVER).watched();
    assert!(removed.ended.is_ok());
    let apart = started.elapsed() / u32::try_from(LOOKS).unwrap();
    assert!(apart < CANCEL_LOOK_EVERY / 2, "{apart:?}");
}

#[test]
fn a_cancel_refused_leaves_the_removal_its_own_error() {
    // Catches « the packages changed » said of a removal dpkg failed.
    let (removed, cancels) = Scene {
        cancel_refused: true,
        ending: &[Ending::Error(REMOVAL_FAILED)],
        ..Scene::of(&[(true, status::RUNNING); 2], 0)
    }
    .watched();
    assert!(
        matches!(removed.ended, Err(PackageKitError::Failed { .. })),
        "{:?}",
        removed.ended
    );
    assert_eq!(cancels, 1);
}

#[test]
fn a_removal_the_user_cancels_is_said_cancelled_whatever_error_ends_it() {
    // Catches one said changed, and one cancelled while it waits for the
    // lock, which apt's backend ends saying it found no package.
    for (looks, ending) in [
        (
            &[(true, status::RUNNING)],
            &[Ending::Error(error_code::TRANSACTION_CANCELLED)],
        ),
        (
            &[(true, status::WAITING_FOR_LOCK)],
            &[Ending::Error(error_code::PACKAGE_NOT_FOUND)],
        ),
    ] {
        let (removed, cancels) = Scene {
            user_cancels: true,
            ending,
            ..Scene::of(looks, 0)
        }
        .watched();
        assert!(
            matches!(&removed.ended, Err(error) if error.cancelled()),
            "{:?}",
            removed.ended
        );
        assert_eq!(cancels, 1);
    }
}

#[test]
fn a_cancel_asked_while_polkit_asks_waits_for_its_answer() {
    // Catches a cancel sent at once: PackageKit then dies when the window
    // closes. The rights refused, there is nothing left to cancel.
    const GIVEN: &[(bool, u32)] = &[
        (true, status::WAITING_FOR_AUTH),
        (true, status::WAITING_FOR_AUTH),
        (true, status::WAIT),
        (true, status::WAIT),
    ];
    const REFUSED: &[(bool, u32)] = &[
        (true, status::WAITING_FOR_AUTH),
        (true, status::WAITING_FOR_AUTH),
        (true, status::FINISHED),
    ];
    for (looks, ending, sent) in [
        (GIVEN, &[][..], 1),
        (REFUSED, &[Ending::Error(error_code::NOT_AUTHORIZED)], 0),
    ] {
        let (removed, cancels) = Scene {
            user_cancels: true,
            ending,
            ..Scene::of(looks, NEVER)
        }
        .watched();
        assert!(
            matches!(&removed.ended, Err(error) if error.cancelled()),
            "{:?}",
            removed.ended
        );
        assert_eq!(cancels, sent);
    }
    let (removed, _) = Scene {
        ending: &[Ending::Error(error_code::NOT_AUTHORIZED)],
        ..Scene::of(REFUSED, NEVER)
    }
    .watched();
    assert!(
        matches!(&removed.ended, Err(error) if error.rights_refused()),
        "no cancel asked: the refusal is said"
    );
}

#[test]
fn a_cancel_taken_is_never_said_too_late() {
    // Catches « too late » shown while the cancel goes: PackageKit takes no
    // second one, and may wait for the lock a while longer.
    let looks = AtomicUsize::new(0);
    let (connection, _heard) = fake_bus::serving(move |call| {
        if call
            .header()
            .member()
            .is_some_and(|member| member == "Cancel")
        {
            return fake_bus::reply(call, &());
        }
        match looks.fetch_add(1, Ordering::Relaxed) {
            0 => fake_bus::reply(call, &looked(true, status::WAITING_FOR_LOCK)),
            1 => fake_bus::reply(call, &looked(false, status::CANCEL)),
            _ => fake_bus::error(call, TRANSACTION_GONE[1]),
        }
    });
    let bus = PackageKit {
        connection,
        locale: "C".to_owned(),
    };
    let path = zbus::zvariant::OwnedObjectPath::try_from(TRANSACTION_PATH).unwrap();
    let transaction = block_on(bus.proxy(&path, TRANSACTION)).unwrap();
    let properties = block_on(bus.proxy(&path, PROPERTIES)).unwrap();
    let told = RefCell::new(Vec::new());
    let cancelling = Cancelling {
        asked: &AtomicBool::new(true),
        changed: None,
        cancellable: &|can| told.borrow_mut().push(can),
    };
    let ended = block_on(watch_cancel(
        &transaction,
        &properties,
        &cancelling,
        &Cell::new(false),
    ));
    assert!(matches!(ended, Err(PackageKitError::Vanished)));
    assert_eq!(*told.borrow(), [true]);
}

#[test]
fn what_a_removal_took_is_told_even_when_it_failed() {
    // Catches a package never asked for and gone, known of PackageKit alone.
    const LATE: &str = "late;1;all;manual:local";
    const LATER: &str = "later;1;all;manual:local";
    for (ending, taken, well) in [
        (
            &[
                Ending::One(info::REMOVING, LATE),
                Ending::One(info::REMOVING, LATE),
                Ending::One(info::FINISHED, LATER),
            ][..],
            &[LATE][..],
            true,
        ),
        (&[Ending::Several(&[LATE, LATER])], &[LATE, LATER], true),
        (
            &[
                Ending::One(info::REMOVING, LATE),
                Ending::Error(REMOVAL_FAILED),
            ],
            &[LATE],
            false,
        ),
    ] {
        let (removed, _) = Scene {
            ending,
            ..Scene::of(&[(false, status::COMMIT)], NEVER)
        }
        .watched();
        assert_eq!(removed.taken, taken);
        assert_eq!(removed.ended.is_ok(), well);
    }
}

#[test]
fn whether_it_may_be_cancelled_is_asked_before_any_wait() {
    // Catches a first look that comes after the wait: a small removal may be
    // cancelled for less than that, and the screen never told of it.
    let (connection, heard) =
        fake_bus::serving(|call| fake_bus::reply(call, &looked(true, status::WAIT)));
    let bus = PackageKit {
        connection,
        locale: "C".to_owned(),
    };
    let path = zbus::zvariant::OwnedObjectPath::try_from(TRANSACTION_PATH).unwrap();
    let transaction = block_on(bus.proxy(&path, TRANSACTION)).unwrap();
    let properties = block_on(bus.proxy(&path, PROPERTIES)).unwrap();
    let cancel = AtomicBool::new(false);
    let changed = Cell::new(false);
    let cancelling = by_user_alone(&cancel);
    let watched = watch_cancel(&transaction, &properties, &cancelling, &changed);
    assert!(block_on(futures_lite::future::poll_once(watched)).is_none());
    let asked = heard.recv_timeout(HEARD_WITHIN).unwrap();
    assert_eq!(asked.body().deserialize::<String>().unwrap(), TRANSACTION);
}

#[test]
fn only_an_object_or_a_service_unknown_says_a_transaction_gone() {
    // Catches any failed look taken for a death: two answers late and a
    // removal still running would be given up.
    let name = |text: &str| zbus::names::OwnedErrorName::try_from(text.to_owned()).unwrap();
    let message = zbus::Message::method_call("/", "Get")
        .unwrap()
        .build(&())
        .unwrap();
    let look = |error: &str| -> Result<(), zbus::Error> {
        Err(zbus::Error::MethodError(name(error), None, message.clone()))
    };
    for gone in TRANSACTION_GONE
        .into_iter()
        .chain(super::bus::UNKNOWN_SERVICE)
    {
        assert!(is_gone(&look(gone)), "{gone}");
    }
    for there in [
        "org.freedesktop.DBus.Error.NoReply",
        "org.freedesktop.DBus.Error.AccessDenied",
    ] {
        assert!(!is_gone(&look(there)), "{there}");
    }
    assert!(!is_gone(&Ok(())));
}

#[test]
fn a_transaction_gone_at_two_looks_in_a_row_ends_the_wait() {
    // Catches a PackageKit that died waited for until the deadline (its
    // signals' stream never ends), and one look alone taken for its death.
    const GONE: &str = "org.freedesktop.DBus.Error.UnknownMethod";
    let looks = AtomicUsize::new(0);
    let (connection, heard) =
        fake_bus::serving(move |call| match looks.fetch_add(1, Ordering::Relaxed) {
            1 => fake_bus::reply(call, &looked(true, status::WAIT)),
            _ => fake_bus::error(call, GONE),
        });
    let bus = PackageKit {
        connection,
        locale: "C".to_owned(),
    };
    let path = zbus::zvariant::OwnedObjectPath::try_from(TRANSACTION_PATH).unwrap();
    let transaction = block_on(bus.proxy(&path, TRANSACTION)).unwrap();
    let properties = block_on(bus.proxy(&path, PROPERTIES)).unwrap();
    let cancel = AtomicBool::new(false);
    let (cancelling, changed) = (by_user_alone(&cancel), Cell::new(false));
    let watched = block_on(futures_lite::future::or(
        async { Some(watch_cancel(&transaction, &properties, &cancelling, &changed).await) },
        async {
            async_io::Timer::after(HEARD_WITHIN).await;
            None
        },
    ));
    assert!(matches!(watched, Some(Err(PackageKitError::Vanished))));
    assert_eq!(
        heard.try_iter().count(),
        4,
        "gone, there, gone twice: only the last two end it"
    );
}

#[test]
fn a_simulated_removal_that_would_install_anything_is_refused_never_filtered() {
    // Catches a filter that drops what is not a removal: an install unseen,
    // or every removal said by PackageKit 1.3 (`Remove`) thrown away.
    let removing = vec![
        package(info::REMOVING, "gimp"),
        package(info::REMOVE, "gimp-data"),
    ];
    assert_eq!(only_removing(removing.clone()).unwrap(), removing);
    let mut installing = removing;
    installing.push(package(INFO_INSTALLING, "gimp-alternative"));
    assert!(matches!(
        only_removing(installing),
        Err(PackageKitError::NotOnlyRemoving { packages }) if packages.len() == 1
    ));
}

#[test]
fn a_percentage_said_alone_leaves_the_status_as_it_was() {
    // Catches a percentage taken for a status of 0: the wait for another
    // program would flicker at every tick of the progress.
    let mut collector = Collector::default();
    collector.take(status(status::WAITING_FOR_LOCK));
    collector.take(Signal::Properties {
        status: None,
        percentage: Some(40),
    });
    assert!(collector.waiting());
}

#[test]
fn details_and_a_restart_are_read_and_their_loss_is_no_failure() {
    let details = |entries: Vec<(&str, Value<'static>)>| {
        signal(
            DETAILS,
            TRANSACTION,
            &(HashMap::<&str, Value<'static>>::from_iter(entries),),
        )
    };
    assert_eq!(
        signal_of(&details(vec![
            (DETAILS_ID, Value::from("curl;8;amd64;x")),
            ("size", Value::from(900_u64)),
            (DETAILS_DOWNLOAD_SIZE, Value::from(300_u64)),
        ])),
        Some(Signal::Details(Details {
            id: "curl;8;amd64;x".into(),
            download_size: Some(300),
        }))
    );
    // An older PackageKit gives no download size: unknown, never `size`.
    assert_eq!(
        signal_of(&details(vec![
            (DETAILS_ID, Value::from("curl;8;amd64;x")),
            ("size", Value::from(900_u64)),
        ])),
        Some(Signal::Details(Details {
            id: "curl;8;amd64;x".into(),
            download_size: None,
        }))
    );
    assert_eq!(
        signal_of(&details(vec![("size", Value::from(900_u64))])),
        None
    );
    assert_eq!(
        signal_of(&signal(
            REQUIRE_RESTART,
            TRANSACTION,
            &(4_u32, "linux;7;amd64;x")
        )),
        Some(Signal::RequireRestart { kind: 4 })
    );
    for member in [DETAILS, REQUIRE_RESTART] {
        assert_eq!(
            signal_of(&signal(member, TRANSACTION, &("wrong",))),
            None,
            "{member}"
        );
    }
}

#[test]
fn only_a_restart_of_the_system_is_one_and_the_details_are_kept() {
    // Catches a session's restart said as the system's, or the reverse.
    for (kind, system) in [
        (RESTART_SYSTEM, true),
        (RESTART_SECURITY_SYSTEM, true),
        (3, false),
        (5, false),
    ] {
        let said = folded_whole(vec![
            Signal::RequireRestart { kind },
            Signal::Details(Details {
                id: "a;1;amd64;x".into(),
                download_size: Some(7),
            }),
            Signal::Finished { exit: EXIT_SUCCESS },
        ])
        .unwrap()
        .unwrap();
        assert_eq!(said.system_restart, system, "{kind}");
        assert_eq!(said.details.len(), 1);
    }
}

#[test]
fn a_package_of_the_progress_lost_never_fails_the_update() {
    // Catches two hours of installation said failed for one signal of its
    // progress that could not be read.
    let mut collector = Collector::of_progress();
    collector.take(Signal::Unreadable {
        member: "Package".into(),
    });
    assert!(matches!(
        collector.take(Signal::Finished { exit: EXIT_SUCCESS }),
        Some(Ok(_))
    ));
    // Its end unreadable still ends it, unknown.
    let mut collector = Collector::of_progress();
    assert!(matches!(
        collector.take(Signal::Unreadable {
            member: FINISHED.into()
        }),
        Some(Err(PackageKitError::Unreadable { .. }))
    ));
}

#[test]
fn every_signal_followed_is_heard_in_order() {
    let heard = RefCell::new(Vec::new());
    let said = vec![
        status(status::DOWNLOAD),
        Signal::Package(package(info::FINISHED, "a")),
        Signal::Finished { exit: EXIT_SUCCESS },
    ];
    let ended = block_on(follow(
        futures_lite::stream::iter(said.clone()),
        Duration::from_secs(10),
        Collector::of_progress(),
        &|_| {},
        &|signal| heard.borrow_mut().push(signal.clone()),
    ));
    assert!(ended.is_ok());
    assert_eq!(*heard.borrow(), said);
}

#[test]
fn what_an_update_says_becomes_its_progress() {
    // Catches several packages at once (asked for) left unheard, and a lost
    // package never told.
    assert_eq!(
        updating_of(&Signal::Packages(vec![
            package(10, "a"),
            package(info::FINISHED, "a")
        ])),
        [
            Updating::Package {
                info: 10,
                id: package(10, "a").id
            },
            Updating::Package {
                info: info::FINISHED,
                id: package(10, "a").id
            },
        ]
    );
    assert_eq!(
        updating_of(&Signal::Properties {
            status: Some(8),
            percentage: Some(40)
        }),
        [Updating::Status(8), Updating::Percentage(40)]
    );
    for member in ["Package", "Packages"] {
        assert_eq!(
            updating_of(&Signal::Unreadable {
                member: member.into()
            }),
            [Updating::Unreadable],
            "{member}"
        );
    }
    assert_eq!(
        updating_of(&Signal::Finished { exit: EXIT_SUCCESS }),
        Vec::new()
    );
}

/// The body of the one `method` that `ask` sends, refused then, and whether
/// polkit may ask the user for the rights.
fn asked_of<B>(method: &'static str, ask: impl FnOnce(&PackageKit)) -> (B, bool)
where
    B: serde::de::DeserializeOwned + zbus::zvariant::Type,
{
    let (connection, heard) = fake_bus::serving(move |call| {
        match call.header().member().map(zbus::names::MemberName::as_str) {
            Some("CreateTransaction") => {
                let path = zbus::zvariant::ObjectPath::try_from(TRANSACTION_PATH).unwrap();
                fake_bus::reply(call, &path)
            }
            Some("GetNameOwner") => fake_bus::reply(call, &OWNER),
            Some(member) if member == method => fake_bus::error(call, "org.example.Refused"),
            _ => fake_bus::reply(call, &()),
        }
    });
    ask(&PackageKit {
        connection,
        locale: "C".to_owned(),
    });
    let heard: Vec<_> = heard.try_iter().collect();
    let only = |member: &str| {
        let mut calls = heard
            .iter()
            .filter(|call| fake_bus::addressed(call)[3] == member);
        let call = calls.next().unwrap();
        assert!(calls.next().is_none(), "{member} asked once");
        call
    };
    let hints: Vec<String> = only("SetHints").body().deserialize().unwrap();
    let interactive = hints.iter().any(|hint| hint == HINT_INTERACTIVE);
    (only(method).body().deserialize().unwrap(), interactive)
}

#[test]
fn an_update_installs_only_signed_packages_and_a_simulation_changes_nothing() {
    // Catches an update that would install a package no trusted key signs,
    // or a simulation that would install or ask for the rights: the bits of
    // `pk-bitfield.h`.
    let ids = vec!["lib;2;amd64;updates".to_owned()];
    let simulated: ((u64, Vec<String>), bool) = asked_of("UpdatePackages", |packagekit| {
        assert!(packagekit.simulate_update(&ids, &|_| {}).is_err());
    });
    assert_eq!(simulated, ((2 | 4, ids.clone()), false));
    let updated: ((u64, Vec<String>), bool) = asked_of("UpdatePackages", |packagekit| {
        let never = AtomicBool::new(false);
        assert!(packagekit.update_packages(&ids, &|_| {}, &never).is_err());
    });
    assert_eq!(updated, ((2, ids), true));
}

/// The flags, the packages, and whether dependents and what is no longer
/// needed may go too.
type RemovalBody = (u64, Vec<String>, bool, bool);

#[test]
fn a_removal_takes_nothing_beside_what_it_names_and_its_simulation_says_all() {
    // Catches a simulation that removes, a removal that takes unseen what
    // came to depend on it, or what is no longer needed with it.
    let ids = vec!["old-lib;1;amd64;installed:ubuntu".to_owned()];
    let simulated: (RemovalBody, bool) = asked_of("RemovePackages", |packagekit| {
        let refused = packagekit.simulate_remove(&ids).unwrap_err();
        assert!(refused.to_string().contains("Refused"), "{refused:?}");
    });
    assert_eq!(simulated, ((4, ids.clone(), true, false), false));
    let removed: (RemovalBody, bool) = asked_of("RemovePackages", |packagekit| {
        let never = AtomicBool::new(false);
        let removed = packagekit.remove_packages(&ids, &|| false, &|_| {}, &never);
        assert!(removed.ended.is_err());
    });
    assert_eq!(removed, ((0, ids, false, false), true));
}
