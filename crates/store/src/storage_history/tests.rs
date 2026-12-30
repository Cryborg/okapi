use tempfile::TempDir;

use super::*;

const TOTAL: u64 = 500_000_000_000;
/// The least a folder of a volume of [`TOTAL`] bytes weighs to be kept.
const LEAST: u64 = TOTAL / KEPT_SHARE;

/// A reading of `day` with these `folders`, its sizes telling its day.
fn reading(day: i32, folders: &[(&str, u64)]) -> Reading {
    let bytes = u64::from(day.unsigned_abs());
    let space = Space {
        total: TOTAL,
        available: 2_000 + bytes,
        used: 1_000 + bytes,
    };
    let folders = folders
        .iter()
        .map(|(path, size)| (path.into(), *size))
        .collect();
    Reading::new(day, space, bytes, true, folders)
}

/// A directory where the user is followed, with a reading recorded on each
/// of `days`.
fn followed(days: &[i32]) -> TempDir {
    let directory = tempfile::tempdir().unwrap();
    StorageHistory::start(directory.path()).unwrap();
    for day in days {
        record(&directory, reading(*day, &[]));
    }
    directory
}

fn record(directory: &TempDir, reading: Reading) -> Recorded {
    let recorded = StorageHistory::record(directory.path(), reading).unwrap();
    if recorded.end != RecordEnd::Stopped {
        assert_eq!(load(directory), recorded.history, "as its file is");
    }
    recorded
}

fn load(directory: &TempDir) -> StorageHistory {
    StorageHistory::load(directory.path()).unwrap().unwrap()
}

fn days(history: &StorageHistory) -> Vec<i32> {
    history.readings().map(|(day, _)| day).collect()
}

/// `text` as the file of a directory.
fn written(text: &str) -> TempDir {
    let directory = tempfile::tempdir().unwrap();
    fs::write(StorageHistory::path(directory.path()), text).unwrap();
    directory
}

#[test]
fn a_history_comes_back_as_it_was_kept_in_the_documented_form() {
    let directory = tempfile::tempdir().unwrap();
    assert_eq!(StorageHistory::load(directory.path()).unwrap(), None);
    let empty = StorageHistory::start(directory.path()).unwrap();
    assert!(empty.is_empty());
    assert_eq!(empty.last(), None);
    assert_eq!(load(&directory), empty);
    let space = Space {
        total: 489_000_000_000,
        available: 39_300_000_000,
        used: 424_800_000_000,
    };
    let folders = vec![(".cache/uv".into(), 25_000_000_000)];
    record(
        &directory,
        Reading::new(20_816, space, 421_000_000_000, true, folders),
    );
    let text = fs::read_to_string(StorageHistory::path(directory.path())).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&text).unwrap(),
        serde_json::json!({
            "version": 1,
            "readings": [{
                "day": 20_816,
                "total": 489_000_000_000_u64,
                "used": 424_800_000_000_u64,
                "available": 39_300_000_000_u64,
                "home": 421_000_000_000_u64,
                "addsUp": true,
            }],
            "folders": { ".cache/uv": [25_000_000_000_u64] },
        })
    );
    assert_eq!(
        load(&directory).last(),
        Some(LastReading {
            day: 20_816,
            space,
            home: 421_000_000_000,
        })
    );
    assert_eq!(
        load(&directory).readings().collect::<Vec<_>>(),
        [(20_816, 424_800_000_000)]
    );
}

#[test]
fn sizes_too_large_for_the_file_are_kept_as_the_largest() {
    let directory = followed(&[]);
    let space = Space {
        total: u64::MAX,
        available: u64::MAX,
        used: u64::MAX,
    };
    let folders = vec![("a".into(), u64::MAX)];
    let history = record(&directory, Reading::new(1, space, u64::MAX, true, folders)).history;
    assert_eq!(
        history.last(),
        Some(LastReading {
            day: 1,
            space: Space {
                total: MOST_BYTES,
                available: MOST_BYTES,
                used: MOST_BYTES,
            },
            home: MOST_BYTES,
        })
    );
    assert_eq!(history.largest_folders(), [("a", MOST_BYTES)]);
}

#[test]
fn starting_again_keeps_the_readings() {
    let directory = followed(&[1, 10]);
    let there = StorageHistory::start(directory.path()).unwrap();
    assert_eq!(days(&there), [1, 10]);
    assert_eq!(load(&directory), there);
}

#[test]
fn a_folder_is_kept_from_a_thousandth_of_the_volume() {
    let directory = followed(&[]);
    let history = record(
        &directory,
        reading(1, &[("at", LEAST), ("below", LEAST - 1), ("nothing", 0)]),
    )
    .history;
    assert_eq!(history.largest_folders(), [("at", LEAST)]);
    assert_eq!(history.folders.len(), 1);
}

#[cfg(unix)]
#[test]
fn a_name_that_is_no_unicode_is_left_to_its_parent() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;

    let odd = Path::new("music").join(OsStr::from_bytes(b"\xff"));
    let space = Space {
        total: TOTAL,
        ..Space::default()
    };
    let reading = Reading::new(
        1,
        space,
        0,
        true,
        vec![
            ("music".into(), 3 * LEAST),
            (odd.join("live"), LEAST),
            (odd.join("small"), LEAST - 1),
            (odd, 2 * LEAST),
        ],
    );
    assert_eq!(reading.omitted(), 2, "those large enough to be kept");
    let kept: Vec<_> = reading.folders.into_iter().collect();
    assert_eq!(kept, [("music".to_owned(), 3 * LEAST)]);
}

#[test]
fn the_first_reading_stays_and_one_too_close_is_replaced() {
    for (recorded, kept, end) in [
        (&[0][..], &[0][..], RecordEnd::Added),
        (&[0, 0], &[0, 0], RecordEnd::Added),
        (&[0, 6, 7], &[0, 7], RecordEnd::Replaced),
        (&[0, 7, 8], &[0, 7, 8], RecordEnd::Added),
        (&[0, 3, 5, 8, 9], &[0, 8, 9], RecordEnd::Added),
    ] {
        let (last, before) = recorded.split_last().unwrap();
        let directory = followed(before);
        let recorded_last = record(&directory, reading(*last, &[]));
        assert_eq!(days(&recorded_last.history), kept, "{recorded:?}");
        assert_eq!(recorded_last.end, end, "{recorded:?}");
    }
}

#[test]
fn readings_older_than_thirteen_months_go() {
    let directory = followed(&[]);
    record(&directory, reading(0, &[("gone", LEAST)]));
    record(&directory, reading(10, &[("stays", LEAST)]));
    let history = record(&directory, reading(KEPT_DAYS, &[])).history;
    assert_eq!(days(&history), [0, 10, KEPT_DAYS]);
    let history = record(&directory, reading(KEPT_DAYS + 7, &[])).history;
    assert_eq!(days(&history), [10, KEPT_DAYS, KEPT_DAYS + 7]);
    assert_eq!(
        history.folders,
        BTreeMap::from([("stays".to_owned(), vec![LEAST, 0, 0])]),
        "a folder without a size left goes with them"
    );
}

#[test]
fn a_reading_a_day_never_makes_more_than_fifty_eight() {
    let mut history = StorageHistory::default();
    let mut most = 0;
    for day in 0..1_000 {
        history.add(reading(day, &[("a", LEAST)]));
        most = most.max(history.len());
    }
    assert_eq!(most, 58);
    assert_eq!(history.folders["a"].len(), history.len());
}

#[test]
fn one_reading_in_the_future_is_replaced_two_stop_everything() {
    let directory = followed(&[10, 20, 40]);
    let recorded = record(&directory, reading(30, &[]));
    assert_eq!(days(&recorded.history), [10, 20, 30]);
    assert_eq!(recorded.end, RecordEnd::Replaced);

    let path = StorageHistory::path(directory.path());
    let before = fs::read(&path).unwrap();
    let recorded = record(&directory, reading(19, &[("a", LEAST)]));
    assert_eq!(recorded.end, RecordEnd::ClockWrong);
    assert_eq!(days(&recorded.history), [10, 20, 30]);
    assert_eq!(fs::read(&path).unwrap(), before);

    // Without it, the last one is too close to the one before.
    let directory = tempfile::tempdir().unwrap();
    let history = StorageHistory {
        readings: [10, 12, 40].map(|day| reading(day, &[]).totals).to_vec(),
        ..StorageHistory::default()
    };
    history.save(directory.path()).unwrap();
    let recorded = record(&directory, reading(30, &[]));
    assert_eq!(days(&recorded.history), [10, 30]);
}

#[test]
fn a_folder_that_comes_and_goes_keeps_its_sizes_at_the_right_dates() {
    let directory = followed(&[]);
    for (day, folders) in [
        (0, &[("a", 2 * LEAST)][..]),
        (10, &[("a", 3 * LEAST), ("b", 4 * LEAST)]),
        (20, &[("b", 5 * LEAST)]),
        (22, &[("a", 6 * LEAST), ("c", 7 * LEAST)]),
        // In the place of nothing: the 22 follows the 20 by two days.
        (30, &[("a", 8 * LEAST)]),
    ] {
        record(&directory, reading(day, folders));
    }
    let history = load(&directory);
    assert_eq!(days(&history), [0, 10, 20, 30]);
    assert_eq!(
        history.folders,
        BTreeMap::from([
            ("a".to_owned(), vec![2 * LEAST, 3 * LEAST, 0, 8 * LEAST]),
            ("b".to_owned(), vec![0, 4 * LEAST, 5 * LEAST, 0]),
        ])
    );
}

#[test]
fn a_damaged_file_is_never_replaced() {
    const DAY_1: &str =
        r#"{"day": 1, "total": 9, "used": 5, "available": 3, "home": 4, "addsUp": true}"#;
    const DAY_2: &str =
        r#"{"day": 2, "total": 9, "used": 5, "available": 3, "home": 4, "addsUp": true}"#;
    let file = |readings: &[&str], folders: &str| {
        let readings = readings.join(", ");
        format!(r#"{{"version": 1, "readings": [{readings}], "folders": {{{folders}}}}}"#)
    };
    let whole = file(&[DAY_1, DAY_2], r#""a/b": [1, 9223372036854775807]"#);
    StorageHistory::load(written(&whole).path()).unwrap();

    let too_large = [
        r#""total": 9"#,
        r#""used": 5"#,
        r#""available": 3"#,
        r#""home": 4"#,
    ]
    .map(|field| {
        let reading = DAY_1.replace(
            field,
            &format!("{}: {}", &field[..field.len() - 3], MOST_BYTES + 1),
        );
        assert_ne!(reading, DAY_1);
        file(&[&reading], "")
    });
    let unknown_field = DAY_1.replace(r#""home""#, r#""house": 1, "home""#);
    let mistakes = [
        whole[..whole.len() - 9].to_owned(),
        file(&[DAY_1, DAY_2], r#""a": [1]"#),
        file(&[DAY_1], r#""a": [1, 2]"#),
        file(&[DAY_2, DAY_1], ""),
        file(&[DAY_1], r#""": [1]"#),
        file(&[DAY_1], r#""/a": [1]"#),
        file(&[DAY_1], r#""a/../b": [1]"#),
        file(&[DAY_1], r#""a//b": [1]"#),
        file(&[DAY_1], r#""a": [9223372036854775808]"#),
        file(&[DAY_1], r#""a": [-1]"#),
        file(&[&unknown_field], ""),
        String::new(),
    ];
    for text in mistakes.into_iter().chain(too_large) {
        let directory = written(&text);
        for result in [
            StorageHistory::load(directory.path()).map(drop),
            StorageHistory::record(directory.path(), reading(9, &[])).map(drop),
            StorageHistory::start(directory.path()).map(drop),
        ] {
            assert!(
                matches!(result, Err(StoreError::Invalid { .. })),
                "{text}: {result:?}"
            );
        }
        let path = StorageHistory::path(directory.path());
        assert_eq!(fs::read_to_string(path).unwrap(), text);
    }

    let later = whole.replace(r#""version": 1"#, r#""version": 2"#);
    let directory = written(&later);
    assert!(matches!(
        StorageHistory::record(directory.path(), reading(9, &[])),
        Err(StoreError::UnsupportedVersion { version: 2, .. })
    ));
    let path = StorageHistory::path(directory.path());
    assert_eq!(fs::read_to_string(path).unwrap(), later);
}

#[test]
fn a_reading_is_due_from_seven_days_on() {
    for (taken, today, due) in [
        (&[][..], 100, true),
        (&[100], 100, false),
        (&[100], 106, false),
        (&[100], 107, true),
        (&[100], 99, true),
        (&[90, 100], 99, true),
        (&[90, 100], 89, false),
    ] {
        let history = load(&followed(taken));
        assert_eq!(history.is_due(today), due, "{taken:?} on {today}");
    }
}

#[test]
fn following_stopped_during_a_reading_stays_stopped() {
    let directory = followed(&[1]);
    StorageHistory::erase(directory.path()).unwrap();
    let recorded = record(&directory, reading(9, &[]));
    assert_eq!(recorded.end, RecordEnd::Stopped);
    assert!(recorded.history.is_empty());
    assert_eq!(StorageHistory::load(directory.path()).unwrap(), None);
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
}

#[test]
fn an_unreadable_file_is_erased_on_demand() {
    let directory = written("not json");
    StorageHistory::erase(directory.path()).unwrap();
    assert_eq!(StorageHistory::load(directory.path()).unwrap(), None);
    StorageHistory::erase(directory.path()).unwrap();
    StorageHistory::erase(&directory.path().join("absent")).unwrap();
}

#[test]
fn a_file_that_cannot_be_erased_is_an_error() {
    let directory = tempfile::tempdir().unwrap();
    let path = StorageHistory::path(directory.path());
    fs::create_dir(&path).unwrap();
    let Err(StoreError::Unwritable { path: told, .. }) = StorageHistory::erase(directory.path())
    else {
        panic!("unwritable");
    };
    assert_eq!(told, path);
}

#[cfg(unix)]
#[test]
fn erasing_a_link_leaves_its_target() {
    let kept = followed(&[1]);
    let target = StorageHistory::path(kept.path());
    let directory = tempfile::tempdir().unwrap();
    let link = StorageHistory::path(directory.path());
    for target in [&target, &kept.path().join("nowhere")] {
        std::os::unix::fs::symlink(target, &link).unwrap();
        StorageHistory::erase(directory.path()).unwrap();
        assert!(fs::symlink_metadata(&link).is_err());
    }
    assert_eq!(days(&load(&kept)), [1]);
}

#[cfg(unix)]
#[test]
fn readings_out_of_reach_are_never_said_erased() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("okapi");
    std::os::unix::fs::symlink(root.path().join("unmounted"), &directory).unwrap();
    assert!(matches!(
        StorageHistory::erase(&directory),
        Err(StoreError::BrokenLink { .. })
    ));
}

#[test]
fn the_largest_folders_are_those_of_the_home_folder_at_the_last_reading() {
    let directory = followed(&[]);
    record(&directory, reading(0, &[("gone", 9 * LEAST)]));
    let folders = [
        ("b", 2 * LEAST),
        ("a", 2 * LEAST),
        ("c", 8 * LEAST),
        ("c/d", 7 * LEAST),
    ];
    let history = record(&directory, reading(10, &folders)).history;
    assert_eq!(
        history.largest_folders(),
        [("c", 8 * LEAST), ("a", 2 * LEAST), ("b", 2 * LEAST)]
    );
}
