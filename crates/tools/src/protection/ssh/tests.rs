use std::os::unix::fs::PermissionsExt as _;

use tempfile::TempDir;

use super::super::SETTINGS_LIMIT;
use super::*;

/// Each file by its path in the folder of settings, and its text.
type Files<'a> = &'a [(&'a str, &'a str)];

/// A folder that holds `files`.
fn folder(files: Files<'_>) -> TempDir {
    let directory = tempfile::tempdir().unwrap();
    for (name, text) in files {
        let path = directory.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    directory
}

fn ssh(files: Files<'_>) -> Result<Ssh, SettingsError> {
    logins(folder(files).path()).map(verdict)
}

/// What a single file of settings comes to.
fn alone(text: &str) -> Result<Ssh, SettingsError> {
    ssh(&[(SETTINGS, text)])
}

const CLOSED: &str = "PasswordAuthentication no\nKbdInteractiveAuthentication no\n";
const OPEN: &str = "PasswordAuthentication yes\n";
const SHUT: &str = "PasswordAuthentication no\n";
const INCLUDE: &str = "Include sshd_config.d/*.conf\n";

#[test]
fn the_first_value_written_is_kept() {
    let cases: [(Files<'_>, Ssh); 7] = [
        (&[(SETTINGS, &format!("{SHUT}{OPEN}"))], Ssh::KeyOnly),
        (&[(SETTINGS, &format!("{OPEN}{SHUT}"))], Ssh::Password),
        (
            &[
                (SETTINGS, &format!("{INCLUDE}{OPEN}")),
                ("sshd_config.d/a.conf", SHUT),
            ],
            Ssh::KeyOnly,
        ),
        (
            &[
                (SETTINGS, &format!("{OPEN}{INCLUDE}")),
                ("sshd_config.d/a.conf", SHUT),
            ],
            Ssh::Password,
        ),
        // The order of the bytes: capitals first.
        (
            &[
                (SETTINGS, INCLUDE),
                ("sshd_config.d/a.conf", OPEN),
                ("sshd_config.d/B.conf", SHUT),
            ],
            Ssh::KeyOnly,
        ),
        (
            &[
                (SETTINGS, INCLUDE),
                ("sshd_config.d/.a.conf", OPEN),
                ("sshd_config.d/a.conf.old", OPEN),
                ("sshd_config.d/b.conf", SHUT),
            ],
            Ssh::KeyOnly,
        ),
        (
            &[
                (SETTINGS, "Include none.conf first.conf second.conf"),
                ("first.conf", SHUT),
                ("second.conf", OPEN),
            ],
            Ssh::KeyOnly,
        ),
    ];
    for (files, expected) in cases {
        assert_eq!(ssh(files).unwrap(), expected, "{files:?}");
    }
    let elsewhere = folder(&[("a.conf", SHUT)]);
    let absolute = format!("Include {}/*.conf", elsewhere.path().display());
    assert_eq!(alone(&absolute).unwrap(), Ssh::KeyOnly);
}

#[test]
fn a_line_is_read_as_sshd_does() {
    for line in [
        "PasswordAuthentication no",
        "passwordAUTHENTICATION NO",
        "  \tPasswordAuthentication\t no  \r\x0c",
        "PasswordAuthentication=no",
        "PasswordAuthentication = no",
        "PasswordAuthentication \"no\"",
        "PasswordAuthentication 'no' # since",
        "PasswordAuthentication n\"o\"",
        "\"PasswordAuthentication\" no",
        "# PasswordAuthentication yes\n\nPasswordAuthentication no",
        "Banner \"open\nPasswordAuthentication no",
        "Banner a\\b\nCiphers\nPasswordAuthentication no",
    ] {
        assert_eq!(alone(line).unwrap(), Ssh::KeyOnly, "{line:?}");
    }
    for name in [
        "KbdInteractiveAuthentication",
        "ChallengeResponseAuthentication",
        "SKeyAuthentication",
    ] {
        let text = format!("{SHUT}UsePAM yes\n{name} no");
        assert_eq!(alone(&text).unwrap(), Ssh::KeyOnly, "{name}");
    }
    for (line, number) in [
        ("PasswordAuthentication \"no", 1),
        ("PasswordAuthentication", 1),
        ("PasswordAuthentication # no", 1),
        ("PasswordAuthentication \"\"", 1),
        ("PasswordAuthentication maybe", 1),
        ("PasswordAuthentication prohibit-password", 1),
        ("PasswordAuthentication == no", 1),
        ("PasswordAuthentication no yes", 1),
        ("PasswordAuthentication n\\o", 1),
        ("\nPasswordAuthentication yes\nUsePAM", 3),
        ("Include", 1),
        ("Include \"a", 1),
        ("Match", 1),
        ("Match User \"a", 1),
        ("Match User a\nPermitRootLogin maybe", 2),
        ("AuthenticationMethods", 1),
    ] {
        let error = alone(line).unwrap_err();
        assert!(
            matches!(
                error,
                SettingsError::Unreadable { line: Some(at), reason: Reason::Syntax, .. } if at == number
            ),
            "{line:?}: {error:?}"
        );
    }
}

#[test]
fn a_block_that_changes_a_login_makes_it_vary() {
    let cases: [(Files<'_>, &str, &str, usize); 5] = [
        (
            &[(
                SETTINGS,
                "Match  User a\tb\nX11Forwarding no\nmatch Address 10.0.0.0/8\nPermitRootLogin no",
            )],
            "match Address 10.0.0.0/8",
            SETTINGS,
            3,
        ),
        // The first of them.
        (
            &[(
                SETTINGS,
                "Match  User\ta\nPasswordAuthentication no\nMatch all\nPasswordAuthentication no",
            )],
            "Match User a",
            SETTINGS,
            1,
        ),
        (
            &[
                (SETTINGS, "Match User a\nInclude in.conf"),
                ("in.conf", SHUT),
            ],
            "Match User a",
            SETTINGS,
            1,
        ),
        (
            &[
                (SETTINGS, "Include in.conf"),
                ("in.conf", "\nMatch User a\nAuthenticationMethods any"),
            ],
            "Match User a",
            "in.conf",
            2,
        ),
        // Back in its own block after a file that opens another.
        (
            &[
                (
                    SETTINGS,
                    "Match User a\nInclude in.conf\nPasswordAuthentication no",
                ),
                ("in.conf", "Match User b"),
            ],
            "Match User a",
            SETTINGS,
            1,
        ),
    ];
    for (files, text, file, line) in cases {
        let directory = folder(files);
        let expected = Ssh::Varies(Setting {
            text: text.to_owned(),
            file: directory.path().join(file),
            line,
        });
        let read = verdict(logins(directory.path()).unwrap());
        assert_eq!(read, expected, "{files:?}");
    }
    for files in [
        &[(
            SETTINGS,
            &*format!("{CLOSED}Match User a\nX11Forwarding no"),
        )][..],
        // The block of a file included ends with it.
        &[
            (SETTINGS, &*format!("Include in.conf\n{CLOSED}")),
            ("in.conf", "Match User a"),
        ],
    ] {
        assert_eq!(ssh(files).unwrap(), Ssh::KeyOnly, "{files:?}");
    }
}

#[test]
fn settings_not_read_whole_are_never_judged() {
    for include in [
        "Include sshd_config.d/?.conf",
        "Include sshd_config.d/[ab].conf",
        "Include ~/a.conf",
        "Include *.d/a.conf",
        "Include *.d/*.conf",
        "Include \"\"",
    ] {
        let error = alone(&format!("{CLOSED}{include}")).unwrap_err();
        assert!(
            matches!(
                error,
                SettingsError::Unreadable {
                    line: Some(3),
                    reason: Reason::Pattern,
                    ..
                }
            ),
            "{include}: {error:?}"
        );
    }
    for include in ["Include sshd_config", "Include sshd_*"] {
        let error = alone(&format!("{CLOSED}{include}")).unwrap_err();
        assert!(
            matches!(
                error,
                SettingsError::Unreadable {
                    reason: Reason::TooDeep,
                    ..
                }
            ),
            "{include}: {error:?}"
        );
    }
    let longer = "#".repeat(usize::try_from(SETTINGS_LIMIT).unwrap() + 1);
    let unread: [Files<'_>; 3] = [
        &[],
        &[(SETTINGS, INCLUDE), ("sshd_config.d/a.conf", &longer)],
        &[
            (SETTINGS, INCLUDE),
            ("sshd_config.d/a.conf/file", "a folder"),
        ],
    ];
    for files in unread {
        let error = ssh(files).unwrap_err();
        assert!(
            matches!(
                error,
                SettingsError::Unreadable {
                    line: None,
                    reason: Reason::Io(_),
                    ..
                }
            ),
            "{error:?}"
        );
    }
    // A pattern without a file is no error.
    for include in [
        "Include none/*.conf none.conf",
        "Include sshd_config/*.conf sshd_config/a.conf",
        "Include *.none",
    ] {
        let read = alone(&format!("{CLOSED}{include}")).unwrap();
        assert_eq!(read, Ssh::KeyOnly, "{include}");
    }
}

#[test]
fn as_many_files_as_sshd_allows_follow_one_another() {
    let chain = |levels: usize| {
        let directory = folder(&[(SETTINGS, "Include 1")]);
        for level in 1..levels {
            let next = format!("Include {}", level + 1);
            fs::write(directory.path().join(level.to_string()), next).unwrap();
        }
        fs::write(directory.path().join(levels.to_string()), CLOSED).unwrap();
        logins(directory.path()).map(verdict)
    };
    assert_eq!(chain(MOST_LEVELS).unwrap(), Ssh::KeyOnly);
    assert!(chain(MOST_LEVELS + 1).is_err());
}

#[test]
fn what_the_administrator_alone_reads_is_told_apart() {
    let directory = folder(&[
        (SETTINGS, &format!("{CLOSED}{INCLUDE}")),
        ("sshd_config.d/a.conf", ""),
    ]);
    let file = directory.path().join("sshd_config.d/a.conf");
    let parent = directory.path().join("sshd_config.d");
    for (path, usual) in [(file, 0o644), (parent, 0o755)] {
        let allow = |mode| fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        allow(0);
        if fs::File::open(&path).is_ok() {
            // root reads all.
            return;
        }
        let read = logins(directory.path());
        allow(usual);
        assert!(
            matches!(&read, Err(SettingsError::Refused { path: refused }) if *refused == path),
            "{read:?}"
        );
    }
}

#[test]
fn the_verdict_follows_both_ways_a_password_is_asked() {
    type Found = fn(Setting) -> Ssh;
    let (empty, root) = ("PermitEmptyPasswords yes", "PermitRootLogin yes");
    for (text, expected) in [
        ("", Ssh::Password),
        (SHUT, Ssh::KeyOnly),
        (CLOSED, Ssh::KeyOnly),
        ("KbdInteractiveAuthentication no", Ssh::Password),
        (&format!("{SHUT}UsePAM yes"), Ssh::Password),
        (&format!("{CLOSED}UsePAM yes"), Ssh::KeyOnly),
        (
            &format!("{SHUT}KbdInteractiveAuthentication yes\nUsePAM no"),
            Ssh::KeyOnly,
        ),
        (&format!("{CLOSED}{empty}\n{root}"), Ssh::KeyOnly),
        ("PermitEmptyPasswords no\nPermitRootLogin no", Ssh::Password),
        ("PermitRootLogin without-password", Ssh::Password),
        ("PermitRootLogin Prohibit-Password", Ssh::Password),
        ("PermitRootLogin forced-commands-only", Ssh::Password),
        (&format!("{CLOSED}AuthenticationMethods any"), Ssh::KeyOnly),
    ] {
        assert_eq!(alone(text).unwrap(), expected, "{text}");
    }
    let cases: [(&str, Found, &str, usize); 5] = [
        (root, Ssh::RootPassword, root, 1),
        (
            &format!("{SHUT}UsePAM yes\npermitrootlogin=YES"),
            Ssh::RootPassword,
            "PermitRootLogin YES",
            3,
        ),
        (&format!("{root}\n{empty}"), Ssh::EmptyPassword, empty, 2),
        (
            &format!("{CLOSED}AuthenticationMethods publickey,password  publickey"),
            Ssh::Combined,
            "AuthenticationMethods publickey,password publickey",
            3,
        ),
        (
            &format!("{root}\nAuthenticationMethods publickey"),
            Ssh::Combined,
            "AuthenticationMethods publickey",
            2,
        ),
    ];
    for (text, found, setting, line) in cases {
        let directory = folder(&[(SETTINGS, text)]);
        let expected = found(Setting {
            text: setting.to_owned(),
            file: directory.path().join(SETTINGS),
            line,
        });
        assert_eq!(verdict(logins(directory.path()).unwrap()), expected);
    }
}

#[test]
fn a_star_stands_for_anything() {
    for (pattern, name) in [
        ("*.conf", "a.conf"),
        ("*.conf", ".conf"),
        ("*", "a"),
        ("a*", "a"),
        ("a*c*e", "abcde"),
        ("a**b", "ab"),
    ] {
        assert!(fits(pattern, name), "{pattern} {name}");
    }
    for (pattern, name) in [
        ("*.conf", "a.conf.old"),
        ("a*a", "a"),
        ("a*c*e", "aecd"),
        ("*b*b*", "ab"),
    ] {
        assert!(!fits(pattern, name), "{pattern} {name}");
    }
}
