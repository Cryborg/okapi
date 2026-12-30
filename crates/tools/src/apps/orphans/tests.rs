use regex::bytes::RegexSet;

use super::*;
use crate::dpkg::database::{Status, parse_automatic, parse_status, status_text};

/// What stays besides what the packages say of themselves.
#[derive(Default)]
struct Others {
    /// Asked for by the user, not brought.
    manual: Vec<&'static str>,
    patterns: Vec<&'static str>,
    kernels: Vec<&'static str>,
    launchers: Vec<&'static str>,
    boot_files: Vec<&'static str>,
}

const NONE: [&str; 0] = [];

/// The packages `status_text` takes, an alternative written ` / `.
fn status(packages: &[&str]) -> Status {
    parse_status(&status_text(packages).replace(" / ", " | "))
}

/// The packages of `status` no longer needed, `name:architecture`, all of
/// them brought as dependencies but the `manual` ones.
fn unneeded(status: &Status, others: &Others) -> Vec<String> {
    let brought: Vec<String> = status
        .installed
        .iter()
        .filter(|package| !others.manual.contains(&package.name.as_str()))
        .map(|package| {
            format!(
                "Package: {}\nArchitecture: {}\nAuto-Installed: 1\n",
                package.name, package.architecture
            )
        })
        .collect();
    let roots = Roots {
        automatic: &parse_automatic(&brought.join("\n")),
        patterns: &RegexSet::new(&others.patterns).unwrap(),
        kernels: &others.kernels.iter().map(|&name| name.to_owned()).collect(),
        launchers: others.launchers.iter().copied().collect(),
        boot_files: others.boot_files.iter().copied().collect(),
        asked: status
            .unsettled
            .iter()
            .flat_map(asked_by)
            .map(String::as_str)
            .collect(),
    };
    orphans(&status.installed, &roots)
        .into_iter()
        .map(|package| format!("{}:{}", package.name, package.architecture))
        .collect()
}

#[test]
fn each_root_alone_keeps_its_package_and_what_it_asks_for() {
    let said_by_itself = [
        "root|Essential: yes",
        "root|Protected: yes",
        "root|Important: yes",
        "root|Priority: required",
        "root|Priority: important",
        "root|Priority: standard",
        "root|Status: hold ok installed",
        "root|Section: metapackages",
        "linux-generic-hwe-26.04|Section: kernel",
    ];
    let others = [
        Others {
            manual: vec!["root"],
            ..Others::default()
        },
        Others {
            patterns: vec!["^ro+t$"],
            ..Others::default()
        },
        Others {
            kernels: vec!["root"],
            ..Others::default()
        },
        Others {
            launchers: vec!["root"],
            ..Others::default()
        },
        Others {
            boot_files: vec!["root:amd64"],
            ..Others::default()
        },
    ];
    let cases = said_by_itself
        .into_iter()
        .map(|root| (root, Others::default()))
        .chain(others.into_iter().map(|others| ("root", others)));
    for (root, others) in cases {
        let root = format!("{root}|Pre-Depends: a|Depends: b|Recommends: c|Suggests: d");
        let status = status(&[&root, "a", "b", "c", "d", "alone"]);
        assert_eq!(unneeded(&status, &others), ["alone:amd64"], "{root}");
    }
}

#[test]
fn a_package_no_root_reaches_is_no_longer_needed() {
    let status = status(&[
        "asked|Depends: chosen / other, virtual",
        "chosen",
        "other",
        "provider|Provides: virtual (= 1)",
        "loop|Depends: back",
        "back|Depends: loop, chosen",
    ]);
    let others = Others {
        manual: vec!["asked"],
        ..Others::default()
    };
    assert_eq!(unneeded(&status, &others), ["loop:amd64", "back:amd64"]);
}

#[test]
fn a_name_asked_for_keeps_it_in_every_architecture() {
    let status = status(&[
        "asked|Depends: libfoo",
        "libfoo",
        "libfoo|Architecture: i386",
        "data|Architecture: all",
        "libbar|Architecture: i386",
    ]);
    let others = Others {
        manual: vec!["asked"],
        // The list of another architecture is not its own.
        launchers: vec!["libbar:amd64"],
        ..Others::default()
    };
    assert_eq!(unneeded(&status, &others), ["data:all", "libbar:i386"]);
}

#[test]
fn what_a_package_half_installed_asks_for_stays() {
    let status = status(&[
        "half|Status: install ok half-configured|Depends: a|Recommends: virtual|Suggests: c",
        "a|Depends: deep",
        "b|Provides: virtual",
        "c",
        "deep",
        "alone",
    ]);
    assert_eq!(unneeded(&status, &Others::default()), ["alone:amd64"]);
}

#[test]
fn the_headers_of_a_kernel_gone_are_no_longer_needed() {
    let status = status(&[
        "linux-headers-7.0.0-44-generic|Section: devel|Depends: linux-headers-7.0.0-44",
        "linux-headers-7.0.0-44|Section: devel",
        "linux-headers-7.0.0-48|Section: devel",
    ]);
    let others = Others {
        kernels: vec!["linux-headers-7.0.0-48"],
        ..Others::default()
    };
    assert_eq!(
        unneeded(&status, &others),
        [
            "linux-headers-7.0.0-44-generic:amd64",
            "linux-headers-7.0.0-44:amd64"
        ]
    );
}

#[test]
fn the_kernels_metapackages_stay_whatever_their_section() {
    // As on Ubuntu 26.04, then 24.04 once upgraded: proposing them would
    // leave the computer without the kernels to come.
    let status = status(&[
        "linux-generic-hwe-26.04|Section: kernel",
        "linux-image-generic-hwe-26.04|Section: kernel",
        "linux-headers-generic-hwe-26.04|Section: kernel",
        "linux-generic-hwe-24.04|Section: oldlibs",
    ]);
    assert_eq!(unneeded(&status, &Others::default()), NONE);
}
