use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::fake::{Fake, INSTALLED, debs_of, package, without};
use super::*;
use crate::apps::leftovers::InstalledPlaces;
use crate::apps::old_versions::find;
use crate::packages::packagekit::{error_code, info};
use crate::packages::snapd::SnapdError;

/// What the last script of `linux-image-7.0.0-42-generic` failing leaves.
const HALF_REMOVED_IMAGE: &str =
    "linux-image-7.0.0-42-generic|Version: 42|Status: deinstall ok half-installed";
/// The packages a new kernel leaves when `/boot` is too full to unpack it.
const UNPACKED: &str = "linux-virtual|Version: 56|Status: install ok unpacked";

const UNCLEAR: DebRefusal = DebRefusal::Failed(Why::Unclear);

fn report_from(service: &Fake) -> OldVersionReport {
    find(
        Err(SnapdError::Malformed("no snapd here")),
        InstalledPlaces {
            snap_files: PathBuf::from("/nonexistent"),
            installations: Vec::new(),
            runtime: None,
            confined: None,
        },
        Path::new("/nonexistent"),
        service,
        &AtomicBool::new(false),
    )
    .report
}

fn shown() -> OldVersionReport {
    report_from(&Fake::new(&INSTALLED))
}

/// The identifiers in `report` of the kernels and packages `names`.
fn ids(report: &OldVersionReport, names: &[&str]) -> Vec<OldVersionId> {
    names
        .iter()
        .map(|&name| {
            report
                .versions()
                .iter()
                .find(|version| match version.kind() {
                    OldKind::Kernel(kernel) => kernel.shown == name,
                    OldKind::Package(package) => package.id.name == name,
                    OldKind::Revision(_) | OldKind::Runtime(_) => false,
                })
                .unwrap()
                .id()
        })
        .collect()
}

/// What `service` finds would go with `names`, all of [`INSTALLED`] shown.
fn checked(names: &[&str], service: &Fake) -> Result<DebCheck, DebRefusal> {
    let report = shown();
    check_debs(&report, &ids(&report, names), service)
}

/// What removing `names`, checked on [`INSTALLED`], comes to by `service`.
fn retired(names: &[&str], service: &Fake) -> DebsEnded {
    let check = checked(names, &Fake::new(&INSTALLED)).unwrap();
    retire_debs(&check, service, &|_| {})
}

fn over_of(ended: DebsEnded) -> DebsOver {
    match ended {
        DebsEnded::Over(over) => over,
        DebsEnded::Changed(now) => panic!("nothing asked: {now:?}"),
    }
}

fn ends(over: &DebsOver) -> Vec<&Retired> {
    over.ends.iter().map(|(_, retired)| retired).collect()
}

fn removing(names: &[(&str, &str)]) -> Vec<Package> {
    names
        .iter()
        .map(|(name, version)| package(info::REMOVING, name, version))
        .collect()
}

fn failed(code: u32) -> PackageKitError {
    PackageKitError::Failed {
        code,
        details: "why".to_owned(),
    }
}

fn not_only_removing() -> PackageKitError {
    PackageKitError::NotOnlyRemoving {
        packages: vec!["linux-image-7.0.0-56-generic;56;amd64; (12)".to_owned()],
    }
}

fn with(mut packages: Vec<&'static str>, more: &[&'static str]) -> Vec<&'static str> {
    packages.extend(more);
    packages
}

/// Checks that `old-tool`, asked of each service, is refused as said.
fn asks_nothing(cases: Vec<(&str, Fake, DebRefusal)>) {
    for (case, service, refusal) in cases {
        assert_eq!(checked(&["old-tool"], &service), Err(refusal), "{case}");
        assert_eq!(service.times_removed(), 0, "{case}");
    }
}

#[test]
fn each_check_that_fails_asks_nothing_to_go() {
    let busy = |activity| {
        let service = Fake::new(&INSTALLED);
        service.activities.lock().unwrap().push_back(activity);
        service
    };
    let read = |unread| {
        let service = Fake::new(&INSTALLED);
        *service.reads.lock().unwrap() = [Err(unread)].into();
        service
    };
    let resolves = |answer| {
        let service = Fake::new(&INSTALLED);
        service.resolved.lock().unwrap().push_back(answer);
        service
    };
    asks_nothing(vec![
        ("at work", busy(Ok(Activity::AtWork)), DebRefusal::Busy),
        (
            "cut short",
            busy(Ok(Activity::CutShort)),
            DebRefusal::Interrupted,
        ),
        (
            "locks unread",
            busy(Err(io::ErrorKind::Other.into())),
            UNCLEAR,
        ),
        ("dpkg writing", read(DebUnread::Busy), DebRefusal::Busy),
        (
            "cut short since",
            read(DebUnread::Interrupted),
            DebRefusal::Interrupted,
        ),
        ("unread", read(DebUnread::Failed(String::new())), UNCLEAR),
        (
            "gone",
            Fake::new(&without(&["old-tool"])),
            DebRefusal::Nothing,
        ),
        (
            "not known to PackageKit",
            resolves(Ok(Vec::new())),
            DebRefusal::Nothing,
        ),
        (
            "another version for PackageKit",
            resolves(Ok(vec![package(info::INSTALLED, "old-tool", "2")])),
            DebRefusal::Nothing,
        ),
        (
            "two versions for PackageKit",
            resolves(Ok(vec![
                package(info::INSTALLED, "old-tool", "1"),
                package(info::INSTALLED, "old-tool", "2"),
            ])),
            UNCLEAR,
        ),
        (
            "PackageKit locked out",
            resolves(Err(failed(error_code::CANNOT_GET_LOCK))),
            DebRefusal::Busy,
        ),
    ]);
}

#[test]
fn what_the_simulation_says_beside_the_expected_asks_nothing_to_go() {
    let simulates = |answer| Fake::new(&INSTALLED).simulates(answer);
    asks_nothing(vec![
        (
            "it would install",
            simulates(Err(not_only_removing())),
            UNCLEAR,
        ),
        (
            "it would remove an application",
            simulates(Ok(removing(&[("old-tool", "1"), ("app", "1")]))),
            DebRefusal::Useful(vec!["app".to_owned()]),
        ),
        (
            "it would remove the same package of another architecture",
            simulates(Ok(vec![
                package(info::REMOVING, "old-tool", "1"),
                Package {
                    info: info::REMOVING,
                    id: "old-lib;1;i386;installed:ubuntu".to_owned(),
                    summary: String::new(),
                },
            ])),
            DebRefusal::Useful(vec!["old-lib".to_owned()]),
        ),
        (
            "it would leave what was asked",
            simulates(Ok(removing(&[("old-lib", "1")]))),
            UNCLEAR,
        ),
        (
            "an unreadable name",
            simulates(Ok(vec![Package {
                info: info::REMOVING,
                id: "old-tool".to_owned(),
                summary: String::new(),
            }])),
            UNCLEAR,
        ),
    ]);
}

#[test]
fn an_identifier_of_another_report_asks_nothing() {
    let service = Fake::new(&INSTALLED);
    let mut asked = ids(&shown(), &["old-tool"]);
    let report = shown();
    asked.extend(ids(&report, &["old-lib"]));
    assert_eq!(check_debs(&report, &asked, &service), Err(UNCLEAR));
    assert_eq!(
        *service.names_asked.lock().unwrap(),
        Vec::<Vec<String>>::new()
    );
}

#[test]
fn the_removal_asks_exactly_what_was_shown_once() {
    // Catches the packages of the kernels asked left out, one that only
    // goes with another unseen or not sent, or one sent twice.
    let dependent = || {
        Ok(removing(&[
            ("linux-image-7.0.0-42-generic", "42"),
            ("linux-modules-7.0.0-42-generic", "42"),
            ("old-lib", "1"),
            ("old-lib", "1"),
            ("old-tool", "1"),
        ]))
    };
    let service = Fake::new(&INSTALLED)
        .then(Ok(debs_of(&INSTALLED)))
        .then(Ok(debs_of(&without(&["7.0.0-42", "old-"]))))
        .simulates(dependent())
        .simulates(dependent());
    let check = checked(&["7.0.0-42", "old-lib"], &service).unwrap();
    let kernels: Vec<&str> = check
        .kernels()
        .iter()
        .map(|(_, kernel)| &*kernel.shown)
        .collect();
    assert_eq!(kernels, ["7.0.0-42"]);
    let packages: Vec<(&str, bool)> = check
        .packages()
        .iter()
        .map(|package| (&*package.id.name, package.asked.is_some()))
        .collect();
    assert_eq!(packages, [("old-lib", true), ("old-tool", false)]);

    let waits = Mutex::new(Vec::new());
    let ended = retire_debs(&check, &service, &|waiting| {
        waits.lock().unwrap().push(waiting);
    });
    let over = over_of(ended);
    assert_eq!(ends(&over), [&Retired::Removed, &Retired::Removed]);
    assert_eq!(over.gone, check.packages());
    let ended: Vec<OldVersionId> = over.ends.iter().map(|(id, _)| *id).collect();
    let shown = [check.kernels()[0].0, check.packages()[0].asked.unwrap()];
    assert_eq!(ended, shown);
    assert_eq!((over.also.len(), over.halfway), (0, false));
    assert_eq!(*waits.lock().unwrap(), [true, false]);
    assert_eq!(
        *service.removed.lock().unwrap(),
        [[
            "linux-image-7.0.0-42-generic;42;amd64;installed:ubuntu",
            "linux-modules-7.0.0-42-generic;42;amd64;installed:ubuntu",
            "old-lib;1;amd64;installed:ubuntu",
            "old-tool;1;amd64;installed:ubuntu",
        ]]
    );
}

#[test]
fn what_changed_since_it_was_shown_comes_back_to_be_confirmed() {
    let asked = ["old-lib", "old-tool"];
    let one_more =
        Fake::new(&INSTALLED).simulates(Ok(removing(&[("old-lib", "1"), ("old-tool", "1")])));
    let updated = {
        let packages = with(without(&["old-lib"]), &["old-lib|Version: 2"]);
        Fake::new(&packages)
    };
    let cases = [
        ("a dependent more", &["old-lib"][..], one_more, &asked[..]),
        ("one updated", &asked, updated, &["old-tool"]),
        (
            "one gone",
            &asked,
            Fake::new(&without(&["old-tool"])),
            &["old-lib"],
        ),
    ];
    for (case, asked, service, now) in cases {
        let DebsEnded::Changed(Ok(check)) = retired(asked, &service) else {
            panic!("{case}: not asked again");
        };
        let names: Vec<&str> = check
            .packages()
            .iter()
            .map(|package| &*package.id.name)
            .collect();
        assert_eq!(names, now, "{case}");
        assert_eq!(service.times_removed(), 0, "{case}");
    }
}

#[test]
fn a_kernel_kept_or_changed_since_it_was_shown_does_not_go() {
    // Catches one that came to be the newest, or a spare, removed.
    let kept = || {
        let mut debs = debs_of(&INSTALLED);
        debs.kernels.offered.remove(0);
        debs
    };
    let one_more = || {
        debs_of(&with(
            INSTALLED.to_vec(),
            &["linux-headers-7.0.0-42-generic|Version: 42"],
        ))
    };
    for now in [kept(), one_more()] {
        let service = Fake::new(&INSTALLED);
        *service.reads.lock().unwrap() = [Ok(now)].into();
        let DebsEnded::Changed(Ok(check)) = retired(&["7.0.0-42", "old-lib"], &service) else {
            panic!("not asked again");
        };
        assert_eq!(check.kernels(), []);
        assert_eq!(check.packages().len(), 1);
        assert_eq!(service.times_removed(), 0);
    }
}

#[test]
fn a_kernel_known_in_part_to_packagekit_does_not_go() {
    let service = Fake::new(&INSTALLED);
    let answer = vec![
        package(info::INSTALLED, "linux-image-7.0.0-42-generic", "42"),
        package(info::INSTALLED, "old-lib", "1"),
    ];
    service.resolved.lock().unwrap().push_back(Ok(answer));
    let check = checked(&["7.0.0-42", "old-lib"], &service).unwrap();
    assert_eq!(check.kernels(), []);
    assert_eq!(check.removal_ids, ["old-lib;1;amd64;installed:ubuntu"]);
}

#[test]
fn a_package_of_a_kernel_offered_but_not_asked_is_useful() {
    // It would leave that kernel half there.
    let service = Fake::new(&INSTALLED).simulates(Ok(removing(&[
        ("old-lib", "1"),
        ("linux-modules-7.0.0-44-generic", "44"),
    ])));
    assert_eq!(
        checked(&["old-lib"], &service),
        Err(DebRefusal::Useful(vec![
            "linux-modules-7.0.0-44-generic".to_owned()
        ]))
    );
}

#[test]
fn an_installation_left_unfinished_is_told_apart_from_a_useful_package() {
    let unfinished = || Fake::new(&with(INSTALLED.to_vec(), &[UNPACKED]));
    let kernel = DebRefusal::Unfinished {
        kernels: vec![
            PackageName("linux-image-7.0.0-42-generic".to_owned()),
            PackageName("linux-modules-7.0.0-42-generic".to_owned()),
        ],
    };
    assert_eq!(
        checked(
            &["7.0.0-42", "old-lib"],
            &unfinished().simulates(Err(not_only_removing()))
        ),
        Err(kernel.clone())
    );
    let taken = Ok(removing(&[
        ("linux-image-7.0.0-42-generic", "42"),
        ("linux-modules-7.0.0-42-generic", "42"),
        ("linux-virtual", "56"),
    ]));
    assert_eq!(
        checked(&["7.0.0-42"], &unfinished().simulates(taken)),
        Err(kernel)
    );
    assert_eq!(
        checked(
            &["old-lib"],
            &unfinished().simulates(Err(not_only_removing()))
        ),
        Err(DebRefusal::Unfinished {
            kernels: Vec::new()
        })
    );
    let useful = Ok(removing(&[("old-lib", "1"), ("app", "1")]));
    assert_eq!(
        checked(&["old-lib"], &unfinished().simulates(useful)),
        Err(DebRefusal::Useful(vec!["app".to_owned()]))
    );
    assert!(
        checked(&["7.0.0-42"], &unfinished()).is_ok(),
        "one waiting keeps nothing that only removes from going"
    );
}

#[test]
fn only_a_debian_package_s_name_enters_a_command() {
    for name in ["linux-image-7.0.0-42-generic", "libstdc++6", "0ad"] {
        assert_eq!(
            PackageName::checked(name).as_ref().map(PackageName::as_str),
            Some(name)
        );
    }
    for name in [
        "", "-f", ".a", "a b", "a;reboot", "a$b", "A", "é", "a\nb", "a:amd64",
    ] {
        assert_eq!(PackageName::checked(name), None, "{name}");
    }
}

#[test]
fn an_apt_downloading_refuses_at_the_opening_and_at_the_click() {
    let service = Fake::new(&INSTALLED);
    *service.activities.lock().unwrap() = [
        Ok(Activity::Idle),
        Ok(Activity::AtWork),
        Ok(Activity::AtWork),
    ]
    .into();
    let check = checked(&["old-tool"], &service).unwrap();
    assert_eq!(
        retire_debs(&check, &service, &|_| {}),
        DebsEnded::Changed(Err(DebRefusal::Busy))
    );
    assert_eq!(checked(&["old-tool"], &service), Err(DebRefusal::Busy));
    assert_eq!(service.times_removed(), 0);
}

#[test]
fn nothing_left_asks_nothing_and_says_it() {
    let service = Fake::new(&without(&["old-"]));
    assert_eq!(
        retired(&["old-lib"], &service),
        DebsEnded::Changed(Err(DebRefusal::Nothing))
    );
    assert_eq!(service.times_removed(), 0);
    assert_eq!(
        checked(&[], &Fake::new(&INSTALLED)),
        Err(DebRefusal::Nothing)
    );
}

#[test]
fn all_gone_with_a_failed_transaction_is_removed() {
    // Another kernel, waiting, could not be set up after.
    let service = Fake::new(&INSTALLED)
        .then(Ok(debs_of(&with(
            without(&["7.0.0-42"]),
            &["linux-image-7.0.0-42-generic|Version: 42|Status: deinstall ok config-files"],
        ))))
        .fails(failed(58));
    let over = over_of(retired(&["7.0.0-42"], &service));
    assert_eq!(ends(&over), [&Retired::Removed]);
    assert!(!over.halfway);
}

#[test]
fn half_gone_is_not_removed() {
    let ends_as = |transaction: Option<PackageKitError>| {
        let service =
            Fake::new(&INSTALLED).then(Ok(debs_of(&without(&["linux-image-7.0.0-42", "old-lib"]))));
        *service.transaction.lock().unwrap() = transaction;
        over_of(retired(&["7.0.0-42", "old-lib", "old-tool"], &service))
    };
    let failing = ends_as(Some(failed(58)));
    let why = Retired::Failed(Why::Service("why".to_owned()));
    assert_eq!(ends(&failing), [&why, &Retired::Removed, &why]);
    let gone: Vec<&str> = failing
        .gone
        .iter()
        .map(|package| &*package.id.name)
        .collect();
    assert_eq!(gone, ["old-lib"]);
    assert!(failing.halfway);
    let ended_well = ends_as(None);
    assert_eq!(ends(&ended_well)[0], &Retired::Failed(Why::Unclear));
}

#[test]
fn a_package_whose_last_script_failed_is_not_removed() {
    let after = with(
        without(&["7.0.0-42", "app"]),
        &[
            HALF_REMOVED_IMAGE,
            "app|Version: 1|Status: deinstall ok half-installed",
        ],
    );
    let service = Fake::new(&INSTALLED)
        .then(Ok(debs_of(&after)))
        .fails(failed(58));
    let over = over_of(retired(&["7.0.0-42"], &service));
    assert!(matches!(ends(&over)[..], [Retired::Failed(_)]));
    assert!(over.halfway);
    assert_eq!(over.also, [], "half there is not gone");

    // Alone, with nothing else gone: it was touched all the same.
    let after = with(
        without(&["old-lib"]),
        &["old-lib|Version: 1|Status: deinstall ok half-installed"],
    );
    let service = Fake::new(&INSTALLED)
        .then(Ok(debs_of(&after)))
        .fails(failed(58));
    assert!(over_of(retired(&["old-lib"], &service)).halfway);
}

#[test]
fn nothing_gone_is_not_said_cut_halfway() {
    let service = Fake::new(&INSTALLED).fails(failed(error_code::CANNOT_GET_LOCK));
    let over = over_of(retired(&["old-lib"], &service));
    assert_eq!(ends(&over), [&Retired::Failed(Why::Busy)]);
    assert!(!over.halfway);
}

#[test]
fn the_rights_refused_keep_all() {
    let service = Fake::new(&INSTALLED)
        .then(Err(DebUnread::Failed("unreadable since".to_owned())))
        .fails(failed(error_code::NOT_AUTHORIZED));
    let over = over_of(retired(&["7.0.0-42", "old-lib"], &service));
    let refused = Retired::Failed(Why::NotAuthorized);
    assert_eq!(ends(&over), [&refused, &refused]);
    assert!(!over.halfway);
}

#[test]
fn an_unread_status_says_nothing_removed() {
    let service = Fake::new(&INSTALLED).then(Err(DebUnread::Busy));
    let over = over_of(retired(&["old-lib"], &service));
    assert_eq!(ends(&over), [&Retired::Failed(Why::Unclear)]);
    assert_eq!(over.gone, []);
    assert!(over.halfway, "something may have gone");
}

#[test]
fn a_package_taken_unseen_is_told() {
    // PackageKit names it too: told once, with the size dpkg said.
    let service = Fake::new(&INSTALLED)
        .then(Ok(debs_of(&without(&["old-lib", "app"]))))
        .takes(&[("old-lib", "1"), ("app", "1")]);
    let over = over_of(retired(&["old-lib"], &service));
    assert_eq!(ends(&over), [&Retired::Removed]);
    let also: Vec<(&str, Option<u64>)> = over
        .also
        .iter()
        .map(|package| (&*package.id.name, package.bytes))
        .collect();
    assert_eq!(also, [("app", Some(2 * 1024))]);
}

#[test]
fn a_package_come_since_the_check_and_gone_is_told() {
    // Catches what dpkg's state of before cannot name: only PackageKit does.
    let service = Fake::new(&INSTALLED)
        .then(Ok(debs_of(&with(
            without(&["old-lib"]),
            &["stayed|Version: 1"],
        ))))
        .takes(&[("old-lib", "1"), ("came", "3"), ("stayed", "1")]);
    let over = over_of(retired(&["old-lib"], &service));
    assert_eq!(ends(&over), [&Retired::Removed]);
    let also: Vec<(&str, &str)> = over
        .also
        .iter()
        .map(|package| (&*package.id.name, &*package.id.version))
        .collect();
    assert_eq!(
        also,
        [("came", "3")],
        "neither what was shown nor what stays"
    );
}

#[test]
fn a_removal_cancelled_for_a_change_says_what_dpkg_says() {
    let cancelled = || Fake::new(&INSTALLED).fails(PackageKitError::Changed);
    let unclear = Retired::Failed(Why::Unclear);
    let over = over_of(retired(&["old-lib"], &cancelled()));
    assert_eq!(ends(&over), [&unclear]);
    assert!(!over.halfway, "nothing went");

    // The installation that changed the packages still runs.
    let over = over_of(retired(
        &["old-lib"],
        &cancelled().then(Err(DebUnread::Busy)),
    ));
    assert_eq!(ends(&over), [&unclear]);
    assert!(!over.halfway, "cancelled before anything went");

    // Another program took one meanwhile: that is the change.
    let over = over_of(retired(
        &["old-lib"],
        &cancelled().then(Ok(debs_of(&without(&["app"])))),
    ));
    assert_eq!(over.also, [], "not taken by this removal");
    assert!(!over.halfway);

    // Too late, dpkg had begun.
    let begun = cancelled()
        .then(Err(DebUnread::Busy))
        .takes(&[("old-lib", "1"), ("came", "3")]);
    let over = over_of(retired(&["old-lib"], &begun));
    assert!(over.halfway);
    let also: Vec<&str> = over.also.iter().map(|package| &*package.id.name).collect();
    assert_eq!(also, ["came"], "told though dpkg is not read");
    let done = cancelled().then(Ok(debs_of(&without(&["old-lib"]))));
    assert_eq!(
        ends(&over_of(retired(&["old-lib"], &done))),
        [&Retired::Removed]
    );
}

#[test]
fn a_package_gone_unseen_while_the_one_asked_stays_is_not_nothing_removed() {
    let service = Fake::new(&INSTALLED)
        .fails(failed(error_code::CANNOT_GET_LOCK))
        .then(Ok(debs_of(&without(&["app"]))));
    let over = over_of(retired(&["old-lib"], &service));
    assert_eq!(over.also.len(), 1);
    assert!(over.halfway);
}
