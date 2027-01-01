//! Folders of reference: compared, never gone (invariant 7).

use std::collections::BTreeMap;
use std::io;
use std::sync::atomic::AtomicBool;

use okapi_platform::Directory;

use super::moving::{DATE, Sandbox, TRASHED, id, moved, results, sandbox};
use super::*;
use crate::duplicates::reference;
use crate::duplicates::trash::trash_dated;
use crate::listing::{self, Counts, Listing, Measure, Owners, list};
use crate::mounts::mounts_below;

/// A temporary folder, where it really is.
fn base(temporary: &tempfile::TempDir) -> PathBuf {
    fs::canonicalize(temporary.path()).unwrap()
}

/// What the folder at `path`, on a sure filesystem, reads as.
fn read_on_ext4(path: &Path) -> Result<Reference, ReferenceRefusal> {
    Reference::read_with(path, |_| Ok(Some("ext4".to_owned())))
}

/// The folder of reference at `path`, on a sure filesystem.
fn reference(path: &Path) -> Reference {
    read_on_ext4(path).unwrap()
}

fn with(references: Vec<Reference>) -> SearchOptions {
    SearchOptions {
        references,
        ..options(1)
    }
}

/// Every copy found, by its path below `base`, with its folder of reference.
fn copies(search: &DuplicateSearch, base: &Path) -> BTreeMap<String, Option<usize>> {
    search
        .report()
        .unwrap()
        .groups()
        .iter()
        .flat_map(Group::copies)
        .map(|copy| {
            let path = copy.path().strip_prefix(base).unwrap();
            (path.to_str().unwrap().to_owned(), copy.reference())
        })
        .collect()
}

fn marked(expected: &[(&str, Option<usize>)]) -> BTreeMap<String, Option<usize>> {
    expected
        .iter()
        .map(|(path, reference)| ((*path).to_owned(), *reference))
        .collect()
}

#[test]
fn a_reference_outside_the_search_brings_its_copy_marked() {
    let temporary = tempfile::tempdir().unwrap();
    let base = base(&temporary);
    write(&base.join("home/a"), &data(60, 3));
    write(&base.join("archive/deep/a"), &data(60, 3));
    let search = searched_with(
        &[base.join("home")],
        with(vec![reference(&base.join("archive"))]),
    );
    assert_eq!(
        copies(&search, &base),
        marked(&[("home/a", None), ("archive/deep/a", Some(0))])
    );
    let report = search.report().unwrap();
    assert_eq!(report.references()[0].path(), base.join("archive"));
    assert_eq!(
        (report.copies_of_reference(), report.groups_with_reference()),
        (1, 1)
    );
}

#[test]
fn a_class_all_of_reference_is_no_group_and_is_never_read() {
    let temporary = tempfile::tempdir().unwrap();
    let base = base(&temporary);
    let in_archive = |names: &[&str], content: &[u8]| -> Vec<PathBuf> {
        names
            .iter()
            .map(|name| write(&base.join("archive").join(name), content))
            .collect()
    };
    // No file of their size elsewhere: not even their ends are read.
    for path in in_archive(&["a", "b"], &data(61, 3)) {
        before_reading(&path, 1, panics);
    }
    // One elsewhere of other ends: their contents are not read.
    for path in in_archive(&["c", "d"], &data(62, 4)) {
        before_reading(&path, 2, panics);
    }
    write(&base.join("home/other"), &data(63, 4));
    // One elsewhere that differs in its middle only: read, but no group.
    let content = data(64, 6);
    in_archive(&["e", "f"], &content);
    let mut middle = content;
    middle[3 * BLOCK] ^= 0xFF;
    write(&base.join("home/middle"), &middle);
    let search = DuplicateSearch::start_with(
        &[base.join("home")],
        with(vec![reference(&base.join("archive"))]),
        no_mounts,
        Some(act),
    )
    .unwrap();
    assert_eq!(search.wait(WAIT), Some(Outcome::Complete));
    let report = search.report().unwrap();
    assert!(report.groups().is_empty(), "{:?}", report.groups());
    assert_eq!(report.stats().dropped, 0, "one was read");
}

#[test]
fn a_folder_searched_that_is_also_a_reference_is_one_in_any_order() {
    let temporary = tempfile::tempdir().unwrap();
    let base = base(&temporary);
    write(&base.join("photos/a"), &data(65, 3));
    write(&base.join("home/a"), &data(65, 3));
    symlink(base.join("photos"), base.join("link")).unwrap();
    let (photos, home) = (base.join("photos"), base.join("home"));
    for roots in [
        [photos.clone(), home.clone()],
        [home.clone(), photos.clone()],
        [base.join("link"), home],
    ] {
        for chosen in [&photos, &base.join("link")] {
            let search = searched_with(&roots, with(vec![reference(chosen)]));
            assert_eq!(
                copies(&search, &base),
                marked(&[("photos/a", Some(0)), ("home/a", None)])
            );
        }
    }
}

#[test]
fn a_reference_inside_a_folder_searched_around_one_or_inside_another_holds() {
    let temporary = tempfile::tempdir().unwrap();
    let base = base(&temporary);
    for name in ["home/a", "home/albums/a", "home/albums/old/a", "else/a"] {
        write(&base.join(name), &data(66, 3));
    }
    let (home, albums) = (base.join("home"), base.join("home/albums"));
    let inside = searched_with(std::slice::from_ref(&home), with(vec![reference(&albums)]));
    assert_eq!(
        copies(&inside, &base),
        marked(&[
            ("home/a", None),
            ("home/albums/a", Some(0)),
            ("home/albums/old/a", Some(0)),
        ])
    );
    let around = searched_with(
        &[albums.clone(), base.join("else")],
        with(vec![reference(&home)]),
    );
    assert_eq!(
        copies(&around, &base),
        marked(&[
            ("home/a", Some(0)),
            ("home/albums/a", Some(0)),
            ("home/albums/old/a", Some(0)),
            ("else/a", None),
        ])
    );
    // One in another: the deepest names each copy, even one of a folder
    // searched below both.
    let nested = searched_with(
        &[base.join("else"), albums.join("old")],
        with(vec![reference(&home), reference(&albums)]),
    );
    assert_eq!(
        copies(&nested, &base),
        marked(&[
            ("home/a", Some(0)),
            ("home/albums/a", Some(1)),
            ("home/albums/old/a", Some(1)),
            ("else/a", None),
        ])
    );
    let reversed = searched_with(
        &[base.join("else"), albums.join("old")],
        with(vec![reference(&albums), reference(&home)]),
    );
    assert_eq!(copies(&reversed, &base)["home/albums/old/a"], Some(0));
}

#[test]
fn a_folder_searched_below_the_reference_moved_elsewhere_is_known_by_identity() {
    let temporary = tempfile::tempdir().unwrap();
    let base = base(&temporary);
    write(&base.join("archive/sub/a"), &data(67, 3));
    write(&base.join("home/a"), &data(67, 3));
    let archive = reference(&base.join("archive"));
    // Shown at another path, as through a bind mount of it.
    fs::rename(base.join("archive"), base.join("view")).unwrap();
    fs::create_dir(base.join("archive")).unwrap();
    let search = searched_with(
        &[base.join("view/sub"), base.join("home")],
        with(vec![archive]),
    );
    assert_eq!(
        copies(&search, &base),
        marked(&[("view/sub/a", Some(0)), ("home/a", None)])
    );
}

/// The files listed when the last folder opened, an ordinary one, is
/// `shown` shown at that folder's path, as by a bind mount.
fn listed_with_a_view(
    roots: &[PathBuf],
    references: &[Reference],
    shown: &Path,
) -> Vec<(PathBuf, Option<usize>)> {
    let mut opened = reference::open(roots, references).unwrap();
    let directory = Directory::open(shown).unwrap();
    let view = opened.roots.last_mut().unwrap();
    assert_eq!(view.reference, None);
    view.identity = directory.status().unwrap().identity;
    *opened.directories.last_mut().unwrap() = directory;
    let exclusions = Exclusions::none();
    let found = list(
        &Listing {
            min_size: MIN,
            measure: Measure::Apparent,
            owners: Owners::All,
            exclusions: &exclusions,
            cancelled: &AtomicBool::new(false),
            counts: &Counts::default(),
        },
        &mut opened.roots,
        opened.directories,
        no_mounts,
        &mut listing::SearchStats::default(),
    )
    .unwrap();
    found
        .into_iter()
        .map(|found| (found.path, opened.roots[found.root].reference))
        .collect()
}

#[test]
fn the_files_of_a_folder_of_the_reference_shown_elsewhere_are_the_reference_s() {
    let temporary = tempfile::tempdir().unwrap();
    let base = base(&temporary);
    let file = write(&base.join("archive/sub/a"), &data(68, 3));
    fs::create_dir(base.join("view")).unwrap();
    let found = listed_with_a_view(
        &[base.join("view")],
        &[reference(&base.join("archive"))],
        &base.join("archive/sub"),
    );
    assert_eq!(found, [(file, Some(0))]);
}

#[test]
fn a_folder_searched_known_as_a_reference_is_read_before_the_ordinary_ones() {
    let temporary = tempfile::tempdir().unwrap();
    let base = base(&temporary);
    // The reference's own walk leaves its hidden folders: only the folder
    // searched, given last, reads this one.
    let file = write(&base.join("archive/.hidden/deep/sub/a"), &data(69, 3));
    fs::create_dir(base.join("view")).unwrap();
    let found = listed_with_a_view(
        &[base.join("view"), base.join("archive/.hidden/deep")],
        &[reference(&base.join("archive"))],
        &base.join("archive/.hidden/deep/sub"),
    );
    assert_eq!(found, [(file, Some(0))]);
}

#[test]
fn a_file_with_a_name_in_the_reference_is_listed_by_that_name() {
    let temporary = tempfile::tempdir().unwrap();
    let base = base(&temporary);
    let kept = write(&base.join("archive/a"), &data(70, 3));
    fs::create_dir(base.join("home")).unwrap();
    fs::hard_link(&kept, base.join("home/name")).unwrap();
    write(&base.join("else/a"), &data(70, 3));
    let (home, other) = (base.join("home"), base.join("else"));
    for roots in [[home.clone(), other.clone()], [other, home]] {
        let search = searched_with(&roots, with(vec![reference(&base.join("archive"))]));
        assert_eq!(
            copies(&search, &base),
            marked(&[("archive/a", Some(0)), ("else/a", None)])
        );
    }
}

#[test]
fn an_absent_reference_is_told_and_the_search_goes_on() {
    let temporary = tempfile::tempdir().unwrap();
    let base = base(&temporary);
    write(&base.join("home/a"), &data(71, 3));
    write(&base.join("home/renamed/a"), &data(71, 3));
    write(&base.join("there/a"), &data(71, 3));
    symlink(base.join("nowhere"), base.join("link")).unwrap();
    // `was` is the former name of `renamed`.
    let names = ["unplugged", "link", "home/was", "there"];
    let references = names.map(|name| reference(&base.join(name))).to_vec();
    let search = searched_with(&[base.join("home")], with(references));
    let real: Vec<Option<PathBuf>> = search
        .report()
        .unwrap()
        .references()
        .iter()
        .map(|reference| reference.real().map(Path::to_path_buf))
        .collect();
    assert_eq!(real, [None, None, None, Some(base.join("there"))]);
    assert_eq!(
        copies(&search, &base),
        marked(&[
            ("home/a", None),
            ("home/renamed/a", None),
            ("there/a", Some(3)),
        ])
    );
}

#[test]
fn a_reference_must_be_a_readable_folder_on_a_sure_filesystem() {
    let temporary = tempfile::tempdir().unwrap();
    let base = base(&temporary);
    let file = write(&base.join("file"), b"x");
    let read = |path: &Path| read_on_ext4(path).map(|_| ());
    for path in ["", "relative", "*.log", "/a/../b"] {
        assert_eq!(
            read(Path::new(path)),
            Err(ReferenceRefusal::Invalid),
            "{path}"
        );
    }
    assert_eq!(read(&file), Err(ReferenceRefusal::NotADirectory));
    assert_eq!(
        read(&file.join("below")),
        Err(ReferenceRefusal::NotADirectory)
    );
    let unsure: [reference::FilesystemReader; 6] = [
        |_| Ok(Some("vfat".to_owned())),
        |_| Ok(Some("exfat".to_owned())),
        |_| Ok(Some("fuseblk".to_owned())),
        |_| Ok(Some("nfs4".to_owned())),
        |_| Ok(None),
        |_| Err(io::Error::other("no table of mounts")),
    ];
    for filesystem in unsure {
        assert_eq!(
            Reference::read_with(&base, filesystem),
            Err(ReferenceRefusal::UnsureFilesystem)
        );
    }
    // Judged where a link leads.
    let link = base.join("link");
    symlink(base.join("mount"), &link).unwrap();
    fs::create_dir(base.join("mount")).unwrap();
    assert_eq!(
        Reference::read_with(&link, |path| Ok(Some(
            if path.ends_with("mount") {
                "nfs4"
            } else {
                "ext4"
            }
            .to_owned()
        ))),
        Err(ReferenceRefusal::UnsureFilesystem)
    );
    // The root of a second disk is often root's: only its files count.
    assert_eq!(read(Path::new("/usr")), Ok(()));
    let closed = base.join("closed");
    fs::create_dir(&closed).unwrap();
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&closed).is_ok() {
        eprintln!("skipped: root reads every folder");
        return;
    }
    assert_eq!(
        read(&closed),
        Err(ReferenceRefusal::Unreadable(
            io::ErrorKind::PermissionDenied
        ))
    );
}

#[test]
fn a_search_of_references_only_is_refused_and_one_of_nothing_too() {
    let temporary = tempfile::tempdir().unwrap();
    let base = base(&temporary);
    fs::create_dir_all(base.join("archive/sub")).unwrap();
    let references = || with(vec![reference(&base.join("archive"))]);
    let start = |roots: &[PathBuf]| DuplicateSearch::start(roots, references());
    assert!(matches!(
        start(&[base.join("archive"), base.join("archive/sub")]),
        Err(StartError::OnlyReferences)
    ));
    assert!(matches!(
        start(&[]),
        Err(StartError::Search(SearchError::NoRoot))
    ));
}

#[test]
fn an_excluded_reference_is_not_read_and_nothing_of_it_is_offered() {
    let temporary = tempfile::tempdir().unwrap();
    let base = base(&temporary);
    for name in ["home/a", "home/b", "home/archive/a"] {
        write(&base.join(name), &data(72, 3));
    }
    let archive = base.join("home/archive");
    let search = searched_with(
        &[base.join("home")],
        SearchOptions {
            exclusions: Exclusions::new([archive.clone()]).unwrap(),
            ..with(vec![reference(&archive)])
        },
    );
    assert_eq!(
        copies(&search, &base),
        marked(&[("home/a", None), ("home/b", None)])
    );
}

#[test]
fn a_sparse_copy_of_a_reference_s_file_frees_nothing_and_is_not_listed() {
    let temporary = tempfile::tempdir().unwrap();
    let base = base(&temporary);
    let length = 16 * BLOCK as u64;
    zero_ended(&base.join("archive/a"), 76, 1, length, false);
    zero_ended(&base.join("home/a"), 76, 1, length, true);
    let search = searched_with(
        &[base.join("home")],
        with(vec![reference(&base.join("archive"))]),
    );
    assert_eq!(search.report().unwrap().groups(), []);
}

#[test]
fn the_gain_counts_every_copy_that_may_go() {
    let temporary = tempfile::tempdir().unwrap();
    let base = base(&temporary);
    let copies_of = |seed: u32, names: &[&str]| {
        for name in names {
            write(&base.join(name), &data(seed, 3));
        }
    };
    let gain = |home: &str, archive: &str| {
        let search = searched_with(
            &[base.join(home)],
            with(vec![reference(&base.join(archive))]),
        );
        search.report().unwrap().groups()[0].gain() / (3 * BLOCK as u64)
    };
    copies_of(73, &["h1/a", "h1/b", "r1/a"]);
    assert_eq!(gain("h1", "r1"), 2, "the reference stays, both others go");
    copies_of(74, &["h2/a", "r2/a", "r2/b"]);
    assert_eq!(gain("h2", "r2"), 1);
    copies_of(75, &["h3/a", "h3/b", "r3/a"]);
    fs::hard_link(base.join("h3/a"), base.join("other name")).unwrap();
    assert_eq!(gain("h3", "r3"), 1, "a copy of several names frees nothing");
}

/// The sandbox's `home` searched, its `archive` beside it a reference.
fn searched_against_archive(sandbox: &Sandbox) -> DuplicateSearch {
    let archive = Reference::read(&archive(sandbox)).unwrap();
    searched_with(std::slice::from_ref(&sandbox.root), with(vec![archive]))
}

fn archive(sandbox: &Sandbox) -> PathBuf {
    sandbox.root.with_file_name("archive")
}

const OF_REFERENCE: TrashResult = TrashResult::Kept(KeepReason::Reference);

#[test]
fn a_copy_of_reference_asked_for_stays_and_keeps_no_other() {
    let sandbox = sandbox();
    sandbox.copies(&["a", "b", "../archive/r"], 80);
    let search = searched_against_archive(&sandbox);
    fs::remove_file(sandbox.root.join("b")).unwrap();
    let ids = ids_of(&search, &["r", "a"]);
    let receipt = trash_dated(
        search.report().unwrap(),
        &ids,
        &sandbox.bin(),
        &Exclusions::none(),
        DATE,
    );
    assert_eq!(
        results(&receipt),
        [OF_REFERENCE, TrashResult::Kept(KeepReason::KeeperChanged)]
    );
    assert!(sandbox.trashed().is_empty());
}

/// The identifiers of the copies of these file names.
fn ids_of(search: &DuplicateSearch, names: &[&str]) -> Vec<CopyId> {
    let report = search.report().unwrap();
    names
        .iter()
        .map(|name| {
            report
                .groups()
                .iter()
                .flat_map(Group::copies)
                .find(|copy| copy.path().ends_with(name))
                .unwrap()
                .id()
        })
        .collect()
}

#[test]
fn every_ordinary_copy_goes_while_the_reference_s_stays_unchanged() {
    type Change = (fn(&Path), TrashResult);
    let changes: [Change; 3] = [
        (|_| (), TRASHED),
        (written_again, TrashResult::Kept(KeepReason::KeeperChanged)),
        (
            |path| fs::remove_file(path).unwrap(),
            TrashResult::Kept(KeepReason::KeeperChanged),
        ),
    ];
    for (change, result) in changes {
        let sandbox = sandbox();
        sandbox.copies(&["a", "b", "../archive/r"], 81);
        let search = searched_against_archive(&sandbox);
        change(&archive(&sandbox).join("r"));
        assert_eq!(moved(&search, &sandbox, &["a", "b"]), [result, result]);
    }
}

/// Puts the folder beside a reference named `albums` in its place, once it
/// is opened and before it is listed.
fn replaced_when_listed(root: &Path) -> (BTreeSet<PathBuf>, Option<String>) {
    if root.ends_with("albums") {
        fs::rename(root, root.with_file_name("../before")).unwrap();
        fs::rename(root.with_file_name("../after"), root).unwrap();
    }
    mounts_below(root)
}

#[test]
fn a_copy_of_a_folder_put_in_the_reference_s_place_stays_by_its_path() {
    let sandbox = sandbox();
    sandbox.copies(&["a", "albums/old", "../after/new"], 82);
    let albums = Reference::read(&sandbox.root.join("albums")).unwrap();
    let search = DuplicateSearch::start_with(
        std::slice::from_ref(&sandbox.root),
        with(vec![albums]),
        replaced_when_listed,
        None,
    )
    .unwrap();
    assert_eq!(search.wait(WAIT), Some(Outcome::Complete));
    let new = id(&search, &sandbox, "albums/new");
    let (_, copy) = search.report().unwrap().find(new).unwrap();
    assert_eq!(copy.reference(), None, "searched as an ordinary folder");
    assert_eq!(moved(&search, &sandbox, &["albums/new"]), [OF_REFERENCE]);
    assert!(sandbox.root.join("albums/new").exists());
}

#[test]
fn an_absent_reference_that_comes_back_still_keeps_its_copies() {
    let sandbox = sandbox();
    let albums = Reference::read(&sandbox.root.join("albums")).unwrap();
    assert_eq!(albums.real(), None);
    sandbox.copies(&["a", "albums/b"], 84);
    let search =
        DuplicateSearch::start(std::slice::from_ref(&sandbox.root), with(vec![albums])).unwrap();
    assert_eq!(search.wait(WAIT), Some(Outcome::Complete));
    assert_eq!(moved(&search, &sandbox, &["albums/b"]), [OF_REFERENCE]);
}

#[test]
fn a_copy_below_the_reference_moved_on_its_way_stays_by_identity() {
    let sandbox = sandbox();
    sandbox.copies(&["x/sub/a", "b", "../archive/other"], 83);
    let search = searched_against_archive(&sandbox);
    let (archive, x) = (archive(&sandbox), sandbox.root.join("x"));
    fs::rename(x.join("sub"), archive.join("sub")).unwrap();
    fs::remove_dir(&x).unwrap();
    fs::rename(&archive, &x).unwrap();
    assert_eq!(moved(&search, &sandbox, &["x/sub/a"]), [OF_REFERENCE]);
    assert!(x.join("sub/a").exists());
}
