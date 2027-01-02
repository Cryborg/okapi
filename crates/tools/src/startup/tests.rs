use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use super::*;

/// A session of its own in a temporary folder: `run` is a program there,
/// `gone` is none.
struct Session {
    root: tempfile::TempDir,
    places: Places,
}

const GNOME: [&str; 2] = ["ubuntu", "GNOME"];
const CINNAMON: [&str; 1] = ["X-Cinnamon"];
const KDE: [&str; 1] = ["KDE"];

impl Session {
    fn on(desktops: &[&str]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let below = |name: &str| root.path().join(name);
        for folder in ["user", "system", "bin", "snap", "mounted"] {
            fs::create_dir(below(folder)).unwrap();
        }
        fs::write(below("bin/run"), "").unwrap();
        fs::set_permissions(below("bin/run"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(below("bin/plain"), "").unwrap();
        let places = Places {
            user: below("user"),
            system: vec![below("absent"), below("system")],
            snaps: Some(SnapPlaces {
                data: below("snap"),
                mounted: below("mounted"),
            }),
            desktops: desktops.iter().map(|&name| name.to_owned()).collect(),
            programs: vec![below("bin")],
            language: Language::French,
            services: ServicePlaces {
                configured: below("etc"),
                given: below("usr"),
                dpkg: below("dpkg"),
                running: below("cgroup"),
                installer_records: Vec::new(),
            },
        };
        Self { root, places }
    }

    fn path(&self, below: &str) -> PathBuf {
        self.root.path().join(below)
    }

    fn write(&self, below: &str, text: &str) {
        let path = self.path(below);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn read(&self, below: &str) -> String {
        fs::read_to_string(self.path(below)).unwrap()
    }

    fn mode(&self, below: &str) -> u32 {
        fs::metadata(self.path(below)).unwrap().permissions().mode() & 0o7777
    }

    fn list(&self) -> Vec<StartupEntry> {
        list(&self.places).unwrap()
    }

    /// The titles listed, a `-` before those off.
    fn titles(&self) -> Vec<String> {
        self.list()
            .into_iter()
            .map(|entry| format!("{}{}", if entry.enabled { "" } else { "-" }, entry.title))
            .collect()
    }

    fn entry(&self, title: &str) -> StartupEntry {
        self.list()
            .into_iter()
            .find(|entry| entry.title == title)
            .unwrap()
    }

    fn set(&self, title: &str, enabled: bool) -> Result<(), SetError> {
        set(&self.places, &self.entry(title).name, enabled)
    }

    /// The names in the folder `below`.
    fn names(&self, below: &str) -> Vec<String> {
        let mut names: Vec<_> = names_in(&self.path(below))
            .unwrap()
            .into_iter()
            .map(|name| name.into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// A snap of one file, `app.desktop`, which it declares.
    fn snap(&self, name: &str, title: &str) {
        self.write(
            &format!("mounted/{name}/current/meta/snap.yaml"),
            "name: x\napps:\n  x:\n    command: bin/x\n    autostart: app.desktop\n",
        );
        self.write(
            &format!("snap/{name}/7/.config/autostart/app.desktop"),
            &file(title, "Exec=gone --hidden\n"),
        );
        symlink("7", self.path(&format!("snap/{name}/current"))).unwrap();
    }

    fn with_snaps(self) -> Self {
        self.write(
            "system/snap-userd-autostart.desktop",
            &file("Starter", "Exec=run\nNoDisplay=true\n"),
        );
        self
    }
}

fn file(title: &str, rest: &str) -> String {
    format!("[Desktop Entry]\nType=Application\nName={title}\n{rest}")
}

fn app(title: &str) -> String {
    file(title, "Exec=run\n")
}

#[test]
fn an_entry_says_what_its_file_does_and_whose_it_is() {
    let session = Session::on(&GNOME);
    session.write(
        "user/a.desktop",
        &file(
            "A",
            "Comment=Sync\nComment[fr]=Synchroniser\nIcon=a\nExec=run --x\n",
        ),
    );
    session.write(
        "user/b.desktop",
        &file("B", "Exec=run --x\nNoDisplay=true\n"),
    );
    session.write("system/c.desktop", &file("C", "Exec=run\nNoDisplay=true\n"));
    session.write("system/d.desktop", &app("D"));
    let listed: Vec<_> = session
        .list()
        .into_iter()
        .map(|entry| (entry.title, entry.description, entry.icon, entry.kind))
        .collect();
    let text = str::to_owned;
    assert_eq!(
        listed,
        [
            (
                text("A"),
                text("Synchroniser"),
                Some(text("a")),
                EntryKind::Program
            ),
            // Put there by an application: just what is looked for.
            (text("B"), text("run --x"), None, EntryKind::Program),
            (text("C"), text("run"), None, EntryKind::SystemComponent),
            (text("D"), text("run"), None, EntryKind::Program),
        ]
    );
    // Still the system's once the user's copy turns it off.
    session.set("C", false).unwrap();
    let component = session.entry("C");
    assert_eq!(component.kind, EntryKind::SystemComponent);
    assert!(!component.enabled);
}

#[test]
fn what_the_session_would_not_start_or_starts_by_itself_is_left_out() {
    let session = Session::on(&GNOME);
    for (name, text) in [
        ("type", "[Desktop Entry]\nName=X\nExec=run\n".to_owned()),
        (
            "name",
            "[Desktop Entry]\nType=Application\nExec=run\n".to_owned(),
        ),
        ("exec", file("X", "")),
        ("only", file("X", "Exec=run\nOnlyShowIn=KDE;\n")),
        ("not", file("X", "Exec=run\nNotShowIn=GNOME;\n")),
        ("try", file("X", "Exec=run\nTryExec=gone\n")),
        ("absent", file("X", "Exec=gone\n")),
        ("not-executable", file("X", "Exec=plain\n")),
        ("open-quote", file("X", "Exec=run \"a\n")),
        ("skip", file("X", "Exec=run\nX-systemd-skip=true\n")),
        (
            "hidden-under",
            file("X", "Exec=run\nX-GNOME-HiddenUnderSystemd=true\n"),
        ),
    ] {
        session.write(&format!("system/{name}.desktop"), &text);
    }
    session.write("system/not-a-launcher.txt", &app("X"));
    let folder = format!("Exec={}\n", session.path("bin").display());
    session.write("system/folder.desktop", &file("X", &folder));
    session.write("system/z.desktop", &file("Kept", "TryExec=\nExec=run\n"));
    let absolute = session.path("bin/run");
    session.write(
        "system/zz.desktop",
        &file("Absolute", &format!("Exec={} -x\n", absolute.display())),
    );
    assert_eq!(session.titles(), ["Kept", "Absolute"]);
}

#[test]
fn the_user_s_file_wins_over_the_system_s_of_its_name() {
    for desktops in [&GNOME[..], &["KDE"]] {
        let session = Session::on(desktops);
        session.write("system/a.desktop", &app("System"));
        session.write("user/a.desktop", &file("User", "Exec=run\nHidden=true\n"));
        assert_eq!(session.titles(), ["-User"]);
    }
}

#[test]
fn gnome_and_cinnamon_pass_over_a_file_they_cannot_load_other_sessions_stop_there() {
    let both: &[&[&str]] = &[&GNOME, &CINNAMON];
    for (user, passed_over_by) in [
        ("[Desktop Entry]\nHidden=true\n".to_owned(), both),
        (file("User", "Exec=gone\nHidden=true\n"), both),
        (file("User", "Exec=run\nTryExec=gone\nHidden=true\n"), both),
        (file("User", "Exec=run \"a\nHidden=true\n"), both),
        (
            file(
                "User",
                "Exec=run\nHidden=true\nX-GNOME-Autostart-Phase=Panel\n",
            ),
            // Cinnamon loads every phase.
            &[&GNOME],
        ),
        // Loaded by both, though the list has nothing to show of it.
        (
            "[Desktop Entry]\nType=Application\nHidden=true\n".to_owned(),
            &[],
        ),
    ] {
        for desktops in [&GNOME[..], &CINNAMON, &KDE] {
            let session = Session::on(desktops);
            session.write("user/a.desktop", &user);
            session.write("system/a.desktop", &app("System"));
            let expected: &[&str] = if passed_over_by.contains(&desktops) {
                &["System"]
            } else {
                &[]
            };
            assert_eq!(session.titles(), expected, "{desktops:?} {user}");
        }
    }
    // Among the system's folders too.
    let mut session = Session::on(&GNOME);
    session.places.system = vec![session.path("first"), session.path("system")];
    session.write("first/a.desktop", &file("First", "Exec=gone\n"));
    session.write("system/a.desktop", &app("Second"));
    assert_eq!(session.titles(), ["Second"]);
}

#[test]
fn what_is_not_a_file_leaves_the_place_to_the_next_one() {
    for desktops in [&GNOME[..], &CINNAMON, &KDE] {
        let session = Session::on(desktops);
        session.write("system/a.desktop", &app("Behind a link"));
        symlink("nowhere", session.path("user/a.desktop")).unwrap();
        session.write("system/b.desktop", &app("Behind a folder"));
        fs::create_dir(session.path("user/b.desktop")).unwrap();
        assert_eq!(
            session.titles(),
            ["Behind a link", "Behind a folder"],
            "{desktops:?}"
        );
    }
}

#[test]
fn a_file_the_user_may_not_read_is_kept_and_hides_the_next_one_but_from_gnome_and_cinnamon() {
    for (desktops, titles) in [
        (&GNOME[..], &["System"][..]),
        (&CINNAMON, &["System"]),
        (&KDE, &[]),
    ] {
        let session = Session::on(desktops);
        session.write("system/a.desktop", &app("System"));
        session.write("user/a.desktop", &app("User"));
        let set_mode = |mode| {
            let permissions = fs::Permissions::from_mode(mode);
            fs::set_permissions(session.path("user/a.desktop"), permissions).unwrap();
        };
        set_mode(0o000);
        assert_eq!(session.titles(), titles, "{desktops:?}");
        if !titles.is_empty() {
            let kept = session.set("System", false);
            assert!(matches!(kept, Err(SetError::Overridden)));
        }
        set_mode(0o600);
        assert_eq!(session.read("user/a.desktop"), app("User"));
    }
}

#[test]
fn a_phase_of_gnome_s_is_left_out_on_every_desktop() {
    for desktops in [&GNOME[..], &CINNAMON, &KDE] {
        let session = Session::on(desktops);
        let phase = |name| file(name, &format!("Exec=run\nX-GNOME-Autostart-Phase={name}\n"));
        session.write("system/a.desktop", &phase("Panel"));
        session.write("system/b.desktop", &phase("Application"));
        assert_eq!(session.titles(), ["Application"], "{desktops:?}");
    }
}

#[test]
fn a_file_whose_content_cannot_be_read_hides_the_entry_never_shown_on() {
    // GNOME loads it and finds it off: the system's must not be said on.
    let session = Session::on(&GNOME);
    session.write("system/a.desktop", &app("System"));
    let mut latin = file("User", "Exec=run\nHidden=true\nComment[fr]=caf").into_bytes();
    latin.push(0xe9);
    fs::write(session.path("user/a.desktop"), latin).unwrap();
    assert_eq!(session.titles(), Vec::<String>::new());
}

#[test]
fn gnome_s_own_key_turns_off_where_it_is_read() {
    for (desktops, title) in [
        (&GNOME[..], "-A"),
        (&["X-Cinnamon"], "-A"),
        (&["Cinnamon"], "-A"),
        (&["KDE"], "A"),
    ] {
        let session = Session::on(desktops);
        session.write(
            "user/a.desktop",
            &file("A", "Exec=run\nX-GNOME-Autostart-enabled=false\n"),
        );
        assert_eq!(session.titles(), [title], "{desktops:?}");
    }
}

#[test]
fn turned_on_a_file_loses_gnome_s_key_only_where_it_is_read() {
    for (desktops, kept) in [
        (&GNOME[..], ""),
        (&["KDE"], "X-GNOME-Autostart-enabled=false\n"),
    ] {
        let session = Session::on(desktops).with_snaps();
        session.snap("one", "One");
        let off = "Exec=run\nX-GNOME-Autostart-enabled=false\nHidden=true\n";
        let files = ["user/a.desktop", "snap/one/7/.config/autostart/app.desktop"];
        for (path, title) in files.into_iter().zip(["A", "One"]) {
            session.write(path, &file(title, off));
            session.set(title, true).unwrap();
            let on = file(title, &format!("Exec=run\n{kept}"));
            assert_eq!(session.read(path), on, "{desktops:?}");
        }
    }
}

#[test]
fn a_folder_that_cannot_be_listed_is_an_error_an_absent_one_is_empty() {
    let mut session = Session::on(&GNOME);
    session.write("system/a.desktop", &app("A"));
    session.places.user = session.path("nowhere");
    assert_eq!(session.titles(), ["A"]);
    session.places.system.push(session.path("bin/plain"));
    let error = list(&session.places).unwrap_err();
    assert_eq!(error.path, session.path("bin/plain"));
}

#[test]
fn the_user_s_file_is_turned_off_and_on_in_place_with_its_rights() {
    for mode in [0o600, 0o664] {
        let session = Session::on(&GNOME);
        let text = file("A", "Exec=run\nX-GNOME-Autostart-enabled=true\n");
        session.write("user/a.desktop", &text);
        let set_mode = |below: &str, mode| {
            fs::set_permissions(session.path(below), fs::Permissions::from_mode(mode)).unwrap();
        };
        set_mode("user/a.desktop", mode);
        set_mode("user", 0o775);
        session.set("A", false).unwrap();
        assert_eq!(session.titles(), ["-A"]);
        assert_eq!(session.mode("user/a.desktop"), mode);
        session.set("A", true).unwrap();
        assert_eq!(session.read("user/a.desktop"), text);
        assert_eq!(session.mode("user/a.desktop"), mode);
        assert_eq!(session.mode("user"), 0o775);
        assert_eq!(session.names("user"), ["a.desktop"]);
    }
}

#[test]
fn the_system_s_file_is_copied_whole_and_never_written() {
    let mut session = Session::on(&GNOME);
    session.places.user = session.path("new/autostart");
    let text = app("A");
    session.write("system/a.desktop", &text);
    session.set("A", false).unwrap();
    assert_eq!(
        session.read("new/autostart/a.desktop"),
        "[Desktop Entry]\nHidden=true\nType=Application\nName=A\nExec=run\n",
        "GNOME loads no less"
    );
    assert_eq!(session.mode("new/autostart/a.desktop"), 0o644);
    assert_eq!(session.mode("new/autostart"), 0o700);
    assert_eq!(session.titles(), ["-A"]);
    session.set("A", true).unwrap();
    assert_eq!(session.titles(), ["A"]);
    assert_eq!(session.read("new/autostart/a.desktop"), text);
    assert_eq!(session.read("system/a.desktop"), text);
}

#[test]
fn a_program_the_administrator_turned_off_is_turned_on_by_a_copy() {
    for desktops in [&GNOME[..], &CINNAMON] {
        let session = Session::on(desktops);
        session.write(
            "system/a.desktop",
            &file(
                "A",
                "Exec=run\nHidden=true\nX-GNOME-Autostart-enabled=false\n",
            ),
        );
        session.set("A", true).unwrap();
        assert_eq!(session.titles(), ["A"], "{desktops:?}");
        assert_eq!(session.read("user/a.desktop"), app("A"), "{desktops:?}");
    }
}

#[test]
fn an_entry_already_as_asked_is_not_written() {
    let session = Session::on(&GNOME);
    session.write("system/a.desktop", &app("A"));
    session.set("A", true).unwrap();
    assert_eq!(session.names("user"), Vec::<String>::new());
}

#[test]
fn a_file_passed_over_is_replaced_only_when_it_is_off() {
    for desktops in [&GNOME[..], &CINNAMON] {
        let session = Session::on(desktops);
        session.write("system/a.desktop", &app("A"));
        // Turned off once, then its program moved by an update.
        for off in ["Hidden=true", "X-GNOME-Autostart-enabled=false"] {
            session.write(
                "user/a.desktop",
                &file("Old", &format!("Exec=gone\n{off}\n")),
            );
            assert_eq!(session.titles(), ["A"], "{desktops:?} {off}");
            session.set("A", false).unwrap();
            assert_eq!(session.titles(), ["-A"], "{desktops:?} {off}");
            session.set("A", true).unwrap();
            assert_eq!(session.titles(), ["A"], "{desktops:?} {off}");
            assert_eq!(session.read("user/a.desktop"), app("A"));
        }
        // One the user may have written is theirs.
        let theirs = file("Theirs", "Exec=gone\n");
        session.write("user/a.desktop", &theirs);
        assert!(matches!(session.set("A", false), Err(SetError::Overridden)));
        assert_eq!(session.read("user/a.desktop"), theirs);
    }
}

#[test]
fn a_link_is_never_written_through_nor_replaced() {
    let session = Session::on(&GNOME);
    let text = app("Linked");
    session.write("elsewhere/target", &text);
    symlink(
        session.path("elsewhere/target"),
        session.path("user/a.desktop"),
    )
    .unwrap();
    // One that leads nowhere, over a file of the system.
    session.write("system/b.desktop", &app("Dangling"));
    symlink("nowhere", session.path("user/b.desktop")).unwrap();
    for title in ["Linked", "Dangling"] {
        assert!(!session.entry(title).editable, "{title}");
        assert!(
            matches!(session.set(title, false), Err(SetError::Linked)),
            "{title}"
        );
    }
    assert_eq!(session.read("elsewhere/target"), text);
    assert_eq!(
        fs::read_link(session.path("user/b.desktop")).unwrap(),
        Path::new("nowhere")
    );
}

#[test]
fn a_folder_that_is_a_link_is_read_and_never_written_to() {
    let mut session = Session::on(&GNOME);
    session.write("dotfiles/a.desktop", &app("A"));
    session.write("system/b.desktop", &app("B"));
    session.places.user = session.path("linked");
    symlink("dotfiles", session.path("linked")).unwrap();
    for title in ["A", "B"] {
        assert!(!session.entry(title).editable, "{title}");
        assert!(
            matches!(session.set(title, false), Err(SetError::Linked)),
            "{title}"
        );
    }
    assert_eq!(session.names("dotfiles"), ["a.desktop"]);
    assert_eq!(session.read("dotfiles/a.desktop"), app("A"));
}

#[test]
fn an_entry_gone_since_the_list_is_not_written() {
    let session = Session::on(&GNOME);
    session.write("user/a.desktop", &app("A"));
    let name = session.entry("A").name;
    fs::remove_file(session.path("user/a.desktop")).unwrap();
    assert!(matches!(
        set(&session.places, &name, false),
        Err(SetError::Changed)
    ));
    assert_eq!(session.names("user"), Vec::<String>::new());
}

#[test]
fn a_snap_s_file_is_listed_as_snapd_judges_it() {
    let session = Session::on(&GNOME).with_snaps();
    // Its command is the snap's own: `gone` is not looked for.
    session.snap("one", "One");
    // In its folder, but no application of the snap names it.
    session.write(
        "snap/one/7/.config/autostart/other.desktop",
        &app("Undeclared"),
    );
    // A revision no longer in use.
    session.write("snap/one/6/.config/autostart/app.desktop", &app("Old"));
    // One without such a folder, and a file among the snaps' folders.
    fs::create_dir_all(session.path("snap/two/3")).unwrap();
    symlink("3", session.path("snap/two/current")).unwrap();
    session.write("snap/file", "");
    assert_eq!(session.titles(), ["Starter", "One"]);
    // The desktop snapd reads GNOME's key on, and what it does not read.
    let path = "snap/one/7/.config/autostart/app.desktop";
    session.write(
        path,
        &file(
            "One",
            "Exec=x\nX-GNOME-Autostart-enabled=false\nNotShowIn=GNOME;\nX-systemd-skip=true\n",
        ),
    );
    assert_eq!(session.titles(), ["Starter", "-One"]);
    // As it is already: not written.
    let on = file("One", "Exec=x\nHidden=false\n");
    session.write(path, &on);
    session.set("One", true).unwrap();
    assert_eq!(session.read(path), on);
    session.write(path, &file("One", "Exec=x\nOnlyShowIn=KDE;\n"));
    assert_eq!(session.titles(), ["Starter"]);
}

#[test]
fn snapd_reads_gnome_s_key_under_gnome_alone() {
    let session = Session::on(&["X-Cinnamon"]).with_snaps();
    session.snap("one", "One");
    session.write(
        "snap/one/7/.config/autostart/app.desktop",
        &file("One", "Exec=x\nX-GNOME-Autostart-enabled=false\n"),
    );
    assert_eq!(session.titles(), ["Starter", "One"]);
}

#[test]
fn the_snaps_go_with_what_starts_them() {
    let session = Session::on(&GNOME);
    session.snap("one", "One");
    assert_eq!(session.titles(), Vec::<String>::new());
    let session = session.with_snaps();
    assert_eq!(session.titles(), ["Starter", "One"]);
    session.set("Starter", false).unwrap();
    assert_eq!(session.titles(), ["-Starter"]);
}

#[test]
fn two_snaps_with_a_file_of_the_same_name_are_turned_off_apart() {
    let session = Session::on(&GNOME).with_snaps();
    session.snap("one", "One");
    session.snap("two", "Two");
    let text = session.read("snap/two/7/.config/autostart/app.desktop");
    session.set("Two", false).unwrap();
    assert_eq!(session.titles(), ["Starter", "One", "-Two"]);
    assert_eq!(
        session.names("snap/two/7/.config/autostart"),
        ["app.desktop"]
    );
    session.set("Two", true).unwrap();
    assert_eq!(
        session.read("snap/two/7/.config/autostart/app.desktop"),
        text
    );
    assert_eq!(session.names("user"), Vec::<String>::new());
}

#[test]
fn no_link_a_snap_puts_in_its_folder_is_followed() {
    // What the snap may not reach itself, reached by Okapi for it.
    for linked in [
        "snap/one/7/.config",
        "snap/one/7/.config/autostart",
        "snap/one/7/.config/autostart/app.desktop",
        "snap/one/7",
    ] {
        let session = Session::on(&GNOME).with_snaps();
        session.snap("one", "One");
        let name = session.entry("One").name;
        let path = session.path(linked);
        let theirs = session.path("private");
        fs::rename(&path, &theirs).unwrap();
        symlink(&theirs, &path).unwrap();
        let app = path.join(
            session
                .path("snap/one/7/.config/autostart/app.desktop")
                .strip_prefix(&path)
                .unwrap(),
        );
        let app = if linked.ends_with(".desktop") {
            path
        } else {
            app
        };
        let before = fs::read_to_string(&app).unwrap();
        assert_eq!(session.titles(), ["Starter"], "{linked}");
        assert!(
            matches!(set(&session.places, &name, false), Err(SetError::Linked)),
            "{linked}"
        );
        assert_eq!(fs::read_to_string(&app).unwrap(), before, "{linked}");
    }
}

#[test]
fn a_current_that_leaves_the_snap_s_folder_is_refused() {
    for absolute in [false, true] {
        let session = Session::on(&GNOME).with_snaps();
        session.snap("one", "One");
        session.snap("two", "Two");
        let current = session.path("snap/one/current");
        fs::remove_file(&current).unwrap();
        let target = if absolute {
            session.path("snap/two/7")
        } else {
            PathBuf::from("../two/7")
        };
        symlink(&target, &current).unwrap();
        assert_eq!(session.titles(), ["Starter", "Two"], "{target:?}");
    }
}
