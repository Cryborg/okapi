use okapi_platform::Space;

use super::*;
use crate::storage_history::Reading;

/// Sizes are told in tenths of a gigabyte.
const TENTH: u64 = 100_000_000;
/// In tenths: a change counts from 10, a folder is kept from 5.
const TOTAL: u64 = 5_000;

/// One reading, in tenths.
#[derive(Clone, Copy)]
struct Taken<'a> {
    day: i32,
    total: u64,
    used: u64,
    home: u64,
    adds_up: bool,
    folders: &'a [(&'a str, u64)],
}

const TAKEN: Taken<'static> = Taken {
    day: 0,
    total: TOTAL,
    used: 4_000,
    home: 3_000,
    adds_up: true,
    folders: &[],
};

fn history(taken: &[Taken<'_>]) -> StorageHistory {
    let mut history = StorageHistory::default();
    for reading in taken {
        let space = Space {
            total: reading.total * TENTH,
            available: 0,
            used: reading.used * TENTH,
        };
        let folders = reading
            .folders
            .iter()
            .map(|(path, size)| (path.into(), size * TENTH))
            .collect();
        history.add(Reading::new(
            reading.day,
            space,
            reading.home * TENTH,
            reading.adds_up,
            folders,
        ));
    }
    history
}

fn folder(path: &str) -> ChangedPart {
    ChangedPart::Folder(path.to_owned())
}

fn rest(path: &str) -> ChangedPart {
    ChangedPart::RestOfFolder(path.to_owned())
}

/// What each line is about, and its change in tenths.
fn told(changes: &Changes) -> Vec<(ChangedPart, i64)> {
    let tenth = TENTH.cast_signed();
    changes
        .lines
        .iter()
        .map(|line| {
            assert_eq!(line.change % tenth, 0);
            (line.what.clone(), line.change / tenth)
        })
        .collect()
}

/// A series in tenths.
fn tenths(series: &[Option<u64>]) -> Vec<Option<u64>> {
    series
        .iter()
        .map(|size| size.map(|size| size / TENTH))
        .collect()
}

/// A case: its name, the folders before and after, what the home folder and
/// the disk grew by, and the lines expected.
type Example<'a> = (
    &'a str,
    &'a [(&'a str, u64)],
    &'a [(&'a str, u64)],
    u64,
    u64,
    Vec<(ChangedPart, i64)>,
);

/// Checks the lines of each example, a month apart.
fn assert_lines(examples: &[Example<'_>]) {
    for (name, before, after, home, disk, expected) in examples {
        let history = history(&[
            Taken {
                folders: before,
                ..TAKEN
            },
            Taken {
                day: 30,
                used: TAKEN.used + disk,
                home: TAKEN.home + home,
                folders: after,
                ..TAKEN
            },
        ]);
        let changes = history.changes(Period::Month).unwrap();
        assert_eq!(told(&changes), *expected, "{name}");
        assert_eq!(changes.disk, (disk * TENTH).cast_signed(), "{name}");
    }
}

#[test]
fn each_example_of_the_spec_gives_its_lines() {
    let ten: Vec<String> = (0..10).map(|index| format!(".cache/{index}")).collect();
    let caches = |total: u64, each: u64| -> Vec<(&str, u64)> {
        std::iter::once((".cache", total))
            .chain(ten.iter().map(|path| (path.as_str(), each)))
            .collect()
    };
    let (caches_before, caches_after) = (caches(100, 10), caches(150, 15));
    assert_lines(&[
        (
            "the deepest folder that explains it",
            &[
                (".local", 100),
                (".local/share", 90),
                (".local/share/Steam", 50),
            ],
            &[
                (".local", 330),
                (".local/share", 320),
                (".local/share/Steam", 271),
            ],
            230,
            230,
            vec![(folder(".local/share/Steam"), 221)],
        ),
        (
            "two folders",
            &[("projets", 100), ("projets/A", 20), ("projets/B", 20)],
            &[("projets", 300), ("projets/A", 130), ("projets/B", 105)],
            200,
            200,
            vec![(folder("projets/A"), 110), (folder("projets/B"), 85)],
        ),
        (
            "one grew, another was cleaned",
            &[(".cache", 200), (".cache/uv", 20), (".cache/other", 100)],
            &[(".cache", 370), (".cache/uv", 250), (".cache/other", 40)],
            170,
            170,
            vec![(folder(".cache/uv"), 230), (folder(".cache/other"), -60)],
        ),
        (
            "many small ones",
            &caches_before,
            &caches_after,
            50,
            50,
            vec![(folder(".cache"), 50)],
        ),
        (
            "one, and the rest scattered",
            &[("projets", 100), ("projets/A", 20)],
            &[("projets", 250), ("projets/A", 130)],
            150,
            150,
            vec![(folder("projets/A"), 110), (rest("projets"), 40)],
        ),
        (
            "a file in the home folder itself",
            &[("projets", 100)],
            &[("projets", 100)],
            200,
            200,
            vec![(ChangedPart::RestOfHome, 200)],
        ),
        (
            "outside the home folder",
            &[("projets", 100)],
            &[("projets", 100)],
            0,
            70,
            vec![(ChangedPart::RestOfDisk, 70)],
        ),
    ]);
}

#[test]
fn what_grew_comes_first_then_what_shrank_the_most_first() {
    assert_lines(&[
        (
            "a new folder, and one gone",
            &[("old", 60)],
            &[("new", 40)],
            0,
            0,
            vec![
                (folder("new"), 40),
                (ChangedPart::RestOfHome, 20),
                (folder("old"), -60),
            ],
        ),
        (
            "two that grew as much",
            &[("a", 10), ("b", 10)],
            &[("a", 30), ("b", 30)],
            40,
            40,
            vec![(folder("a"), 20), (folder("b"), 20)],
        ),
        (
            "two that shrank",
            &[("a", 30), ("b", 60)],
            &[],
            0,
            0,
            vec![
                (ChangedPart::RestOfHome, 90),
                (folder("b"), -60),
                (folder("a"), -30),
            ],
        ),
        ("nothing", &[("a", 30)], &[("a", 39)], 9, 9, vec![]),
    ]);
}

/// The next number of a fixed sequence, below `limit`.
fn next(state: &mut u64, limit: u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state % limit
}

fn borrowed(folders: &[(String, u64)]) -> Vec<(&str, u64)> {
    folders
        .iter()
        .map(|(path, size)| (path.as_str(), *size))
        .collect()
}

/// Folders of three levels, three in each, their files of sizes below
/// `limit`, and what they take together.
fn grown(state: &mut u64, limit: u64) -> (Vec<(String, u64)>, u64) {
    let mut folders = Vec::new();
    let mut home = 0;
    for one in 0..3 {
        // One in three is not there, or hardly.
        let limit = if next(state, 3) == 0 { 2 } else { limit };
        let mut first = next(state, limit);
        for two in 0..3 {
            let mut second = next(state, limit);
            for three in 0..3 {
                let third = next(state, limit);
                second += third;
                folders.push((format!("{one}/{two}/{three}"), third));
            }
            first += second;
            folders.push((format!("{one}/{two}"), second));
        }
        home += first;
        folders.push((one.to_string(), first));
    }
    (folders, home + next(state, limit))
}

/// The changes of many random homes: `check` gets them with the folders and
/// the home folder as they really were, before and after.
fn for_random_homes(check: impl Fn(&Changes, [&(Vec<(String, u64)>, u64); 2])) {
    let mut state = 0x9E37_79B9_7F4A_7C15;
    let mut lines = 0;
    for round in 0..300 {
        // Around what is kept, then mostly above.
        let limit = if round % 2 == 0 { 16 } else { 60 };
        let before = grown(&mut state, limit);
        let after = grown(&mut state, limit);
        let history = history(&[
            Taken {
                used: before.1 + next(&mut state, limit),
                home: before.1,
                folders: &borrowed(&before.0),
                ..TAKEN
            },
            Taken {
                day: 30,
                used: after.1 + next(&mut state, limit),
                home: after.1,
                folders: &borrowed(&after.0),
                ..TAKEN
            },
        ]);
        let changes = history.changes(Period::Month).unwrap();
        lines += changes.lines.len();
        check(&changes, [&before, &after]);
    }
    assert!(lines > 1_000, "{lines} lines");
}

#[test]
fn the_lines_add_up_to_the_change_of_the_disk() {
    for_random_homes(|changes, _| {
        let sum: i64 = changes.lines.iter().map(|line| line.change).sum();
        // The rest of the disk may be too small to be told, and that of the
        // home folder too, or too unsure.
        let least = (TOTAL * TENTH / SHOWN_SHARE).cast_signed();
        let unsure = changes
            .lines
            .iter()
            .filter(|line| line.series.contains(&None))
            .count();
        let untold = 1 + i64::try_from(unsure.max(1)).unwrap();
        assert!(
            (changes.disk - sum).abs() < least * untold,
            "{} against {sum}",
            changes.disk
        );
    });
}

#[test]
fn a_change_told_is_wrong_by_half_of_it_at_most() {
    /// Whether `folder` is in `holder`, the home folder when empty.
    fn within(folder: &str, holder: &str) -> bool {
        folder != holder && (holder.is_empty() || folder.starts_with(&format!("{holder}/")))
    }
    for_random_homes(|changes, [before, after]| {
        let real_size = |folder: &str, (folders, home): &(Vec<(String, u64)>, u64)| {
            let found = folders.iter().find(|(path, _)| path == folder);
            found.map_or(*home, |(_, size)| *size).cast_signed()
        };
        let real = |folder: &str| real_size(folder, after) - real_size(folder, before);
        let told: Vec<&str> = changes
            .lines
            .iter()
            .filter_map(|line| line.what.folder())
            .collect();
        for line in &changes.lines {
            if line.what == ChangedPart::RestOfDisk {
                continue;
            }
            let folder = line.what.folder().unwrap_or(HOME);
            let below: i64 = told
                .iter()
                .filter(|one| within(one, folder))
                .filter(|one| {
                    !told
                        .iter()
                        .any(|other| within(one, other) && within(other, folder))
                })
                .map(|one| real(one))
                .sum();
            let real = (real(folder) - below) * TENTH.cast_signed();
            assert!(
                (line.change - real).abs() * 2 <= line.change.abs(),
                "{:?}: {} told, {real} really",
                line.what,
                line.change
            );
        }
    });
}

#[test]
fn folders_cleaned_until_too_small_make_nothing_else_grow() {
    let names: Vec<String> = (0..5).map(|index| format!(".cache/{index}")).collect();
    let caches = |total: u64, each: u64| -> Vec<(&str, u64)> {
        std::iter::once((".cache", total))
            .chain(names.iter().map(|name| (name.as_str(), each)))
            .collect()
    };
    // 5 GB of `.cache` never moved.
    let history = history(&[
        Taken {
            folders: &caches(125, 15),
            ..TAKEN
        },
        Taken {
            day: 30,
            used: TAKEN.used - 60,
            home: TAKEN.home - 60,
            folders: &caches(65, 3),
            ..TAKEN
        },
    ]);
    let changes = history.changes(Period::Month).unwrap();
    let expected: Vec<_> = names.iter().map(|name| (folder(name), -15)).collect();
    assert_eq!(told(&changes), expected);
}

#[test]
fn a_large_folder_new_or_gone_is_told_whole() {
    let there = Taken {
        used: TAKEN.used + 130,
        home: TAKEN.home + 130,
        folders: &[
            ("Android", 130),
            ("Android/Sdk", 130),
            ("Android/Sdk/a", 50),
            ("Android/Sdk/b", 25),
            ("Android/Sdk/c", 12),
            ("Android/Sdk/d", 11),
        ],
        ..TAKEN
    };
    for (before, after, sign) in [(TAKEN, there, 1), (there, TAKEN, -1)] {
        let history = history(&[before, Taken { day: 30, ..after }]);
        let expected = vec![
            (folder("Android/Sdk/a"), 50 * sign),
            (rest("Android/Sdk"), 32 * sign),
            (folder("Android/Sdk/b"), 25 * sign),
            (folder("Android/Sdk/c"), 12 * sign),
            (folder("Android/Sdk/d"), 11 * sign),
        ];
        assert_eq!(told(&history.changes(Period::Month).unwrap()), expected);
    }
}

#[test]
fn a_large_folder_new_without_a_rest_hides_nothing_beside_it() {
    assert_lines(&[(
        "a file beside it",
        &[],
        &[
            ("new", 100),
            ("new/a", 50),
            ("new/b", 25),
            ("new/c", 12),
            ("new/d", 11),
        ],
        125,
        125,
        vec![
            (folder("new/a"), 50),
            (ChangedPart::RestOfHome, 27),
            (folder("new/b"), 25),
            (folder("new/c"), 12),
            (folder("new/d"), 11),
        ],
    )]);
}

#[test]
fn what_changed_before_the_period_is_left_out() {
    let history = history(&[
        Taken {
            folders: &[("a", 100)],
            ..TAKEN
        },
        Taken {
            day: 10,
            used: 4_200,
            home: 3_100,
            folders: &[("a", 200)],
            ..TAKEN
        },
        Taken {
            day: 40,
            used: 4_250,
            home: 3_170,
            folders: &[("a", 230)],
            ..TAKEN
        },
    ]);
    let changes = history.changes(Period::Month).unwrap();
    assert_eq!(changes.since, 10);
    assert_eq!(changes.disk, (50 * TENTH).cast_signed());
    assert_eq!(
        told(&changes),
        [
            (ChangedPart::RestOfHome, 40),
            (folder("a"), 30),
            (ChangedPart::RestOfDisk, -20),
        ]
    );
    let series: Vec<_> = changes
        .lines
        .iter()
        .map(|line| tenths(&line.series))
        .collect();
    assert_eq!(
        series,
        [
            [Some(2_900), Some(2_940)],
            [Some(200), Some(230)],
            [Some(1_100), Some(1_080)],
        ]
    );
}

#[test]
fn what_counts_is_told_from_the_volume_as_it_is_today() {
    let history = history(&[
        Taken {
            folders: &[("a", 100)],
            ..TAKEN
        },
        Taken {
            day: 30,
            total: 2 * TOTAL,
            folders: &[("a", 115)],
            ..TAKEN
        },
    ]);
    let changes = history.changes(Period::Month).unwrap();
    assert_eq!(told(&changes), []);
}

#[test]
fn a_change_counts_from_two_thousandths_both_ways() {
    for (before, after, expected) in [
        (100, 110, vec![(folder("a"), 10)]),
        (100, 109, vec![]),
        (100, 90, vec![(folder("a"), -10)]),
        (100, 91, vec![]),
    ] {
        let history = history(&[
            Taken {
                folders: &[("a", before)],
                ..TAKEN
            },
            Taken {
                day: 30,
                used: TAKEN.used + after - before.min(after),
                home: TAKEN.home + after - before.min(after),
                folders: &[("a", after)],
                ..TAKEN
            },
        ]);
        let mut lines = told(&history.changes(Period::Month).unwrap());
        // The home folder of these does not shrink with `a`.
        lines.retain(|(what, _)| *what != ChangedPart::RestOfHome);
        assert_eq!(lines, expected, "{before} to {after}");
    }
}

#[test]
fn a_period_longer_than_the_history_starts_at_the_first_reading() {
    let taken = |day: i32| Taken { day, ..TAKEN };
    let since = |days: &[i32], period: Period| {
        let readings: Vec<_> = days.iter().map(|day| taken(*day)).collect();
        history(&readings)
            .changes(period)
            .map(|changes| changes.since)
    };
    assert_eq!(since(&[], Period::Month), None);
    assert_eq!(since(&[0], Period::Month), None);
    assert_eq!(since(&[0, 0], Period::Month), Some(0), "the same day twice");
    assert_eq!(since(&[0, 7, 14], Period::Year), Some(0));
    assert_eq!(since(&[0, 10, 20, 40], Period::Month), Some(10));
    assert_eq!(since(&[0, 11, 20, 40], Period::Month), Some(0));
    assert_eq!(since(&[0, 9, 109, 200], Period::Quarter), Some(109));
    assert_eq!(since(&[0, 9, 110, 200], Period::Quarter), Some(9));
    assert_eq!(since(&[0, 9, 374], Period::Year), Some(9));
    assert_eq!(
        since(&[0, 60, 95], Period::Month),
        Some(60),
        "five weeks without a reading"
    );
}

#[test]
fn the_rest_of_the_disk_is_not_told_where_data_is_shared() {
    let rest_of_disk = |adds_up: [bool; 3]| {
        let readings: Vec<_> = (0..)
            .zip(adds_up)
            .map(|(index, adds_up)| Taken {
                day: index * 10,
                used: TAKEN.used + 50 * u64::from(index.unsigned_abs()),
                adds_up,
                ..TAKEN
            })
            .collect();
        let changes = history(&readings).changes(Period::Year).unwrap();
        assert_eq!(changes.disk, (100 * TENTH).cast_signed());
        changes
            .lines
            .into_iter()
            .find(|line| line.what == ChangedPart::RestOfDisk)
            .map(|line| tenths(&line.series))
    };
    assert_eq!(rest_of_disk([false, true, true]), None);
    assert_eq!(rest_of_disk([true, true, false]), None);
    assert_eq!(rest_of_disk([false, false, false]), None);
    assert_eq!(
        rest_of_disk([true, true, true]),
        Some(vec![Some(1_000), Some(1_050), Some(1_100)])
    );
    assert_eq!(
        rest_of_disk([true, false, true]),
        Some(vec![Some(1_000), None, Some(1_100)]),
        "not known in between"
    );
}

#[test]
fn a_home_larger_than_the_used_space_never_panics() {
    let history = history(&[
        TAKEN,
        Taken {
            day: 30,
            used: 2_900,
            ..TAKEN
        },
    ]);
    let changes = history.changes(Period::Month).unwrap();
    assert_eq!(told(&changes), [(ChangedPart::RestOfDisk, -1_100)]);
    assert_eq!(changes.lines[0].today, Some(0));
    assert_eq!(
        tenths(&changes.lines[0].series),
        [Some(1_000), Some(0)],
        "never below nothing"
    );
}

#[test]
fn the_rest_of_a_folder_is_followed_without_the_lines_below_it() {
    let folders: [&[(&str, u64)]; 4] = [
        &[("a", 100), ("a/b", 20), ("a/c", 30)],
        &[("a", 130), ("a/b", 40), ("a/c", 30)],
        &[],
        &[("a", 250), ("a/b", 130), ("a/c", 35)],
    ];
    let readings: Vec<_> = (0..)
        .zip(folders)
        .map(|(index, folders)| Taken {
            day: index * 10,
            folders,
            ..TAKEN
        })
        .collect();
    let changes = history(&readings).changes(Period::Year).unwrap();
    let of = |what: &ChangedPart| {
        changes
            .lines
            .iter()
            .find(|line| line.what == *what)
            .unwrap()
    };
    let below = of(&folder("a/b"));
    assert_eq!(tenths(&below.series), [Some(20), Some(40), None, Some(130)]);
    let rest = of(&rest("a"));
    assert_eq!(
        tenths(&rest.series),
        [Some(80), Some(90), None, Some(120)],
        "`a/c`, without a line, stays in it"
    );
    assert_eq!(rest.today, Some(120 * TENTH));
    let home = of(&ChangedPart::RestOfHome);
    assert_eq!(
        tenths(&home.series),
        [Some(2_900), Some(2_870), Some(3_000), Some(2_750)],
        "`a` whole is shown below it"
    );
}

#[test]
fn a_folder_too_small_today_has_no_size_today() {
    let history = history(&[
        Taken {
            folders: &[("a", 30)],
            ..TAKEN
        },
        Taken {
            day: 30,
            folders: &[("a", 4)],
            ..TAKEN
        },
    ]);
    let changes = history.changes(Period::Month).unwrap();
    let line = changes
        .lines
        .iter()
        .find(|line| line.what == folder("a"))
        .unwrap();
    assert_eq!((line.change, line.today), (-30 * TENTH.cast_signed(), None));
    assert_eq!(tenths(&line.series), [Some(30), None]);
}
