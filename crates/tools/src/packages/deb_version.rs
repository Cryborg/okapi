//! The order of Debian versions, as dpkg tells it (deb-version(7)).

use std::cmp::Ordering;

/// Puts any other character after every letter.
const ABOVE_LETTERS: i32 = 256;

/// Which of two versions (`[epoch:]upstream[-revision]`) is the newer.
#[must_use]
pub fn compare(first: &str, second: &str) -> Ordering {
    parts(first)
        .into_iter()
        .zip(parts(second))
        .map(|(first, second)| compare_part(first.as_bytes(), second.as_bytes()))
        .find(|ordered| ordered.is_ne())
        .unwrap_or(Ordering::Equal)
}

/// The epoch, the upstream version and the revision; one left out is
/// empty, which compares as zero.
fn parts(version: &str) -> [&str; 3] {
    let (epoch, rest) = version.split_once(':').unwrap_or(("", version));
    let (upstream, revision) = rest.rsplit_once('-').unwrap_or((rest, ""));
    [epoch, upstream, revision]
}

/// Compares, in turn, a run of other characters then a number, until one
/// differs.
fn compare_part(mut first: &[u8], mut second: &[u8]) -> Ordering {
    while !first.is_empty() || !second.is_empty() {
        let (first_text, first_number) = take_run(&mut first);
        let (second_text, second_number) = take_run(&mut second);
        let ordered = compare_text(first_text, second_text)
            .then_with(|| first_number.len().cmp(&second_number.len()))
            .then_with(|| first_number.cmp(second_number));
        if ordered.is_ne() {
            return ordered;
        }
    }
    Ordering::Equal
}

/// Takes from `part` its first characters up to a number, then that number
/// without its leading zeros.
fn take_run<'a>(part: &mut &'a [u8]) -> (&'a [u8], &'a [u8]) {
    let run = |bytes: &[u8], digits: bool| {
        bytes
            .iter()
            .position(|byte| byte.is_ascii_digit() != digits)
            .unwrap_or(bytes.len())
    };
    let (text, rest) = part.split_at(run(part, false));
    let (number, rest) = rest.split_at(run(rest, true));
    *part = rest;
    let zeros = number.iter().take_while(|digit| **digit == b'0').count();
    (text, &number[zeros..])
}

fn compare_text(first: &[u8], second: &[u8]) -> Ordering {
    (0..first.len().max(second.len()))
        .map(|index| weight(first.get(index)).cmp(&weight(second.get(index))))
        .find(|ordered| ordered.is_ne())
        .unwrap_or(Ordering::Equal)
}

/// A tilde sorts before the end, the end before letters, letters before
/// anything else.
fn weight(character: Option<&u8>) -> i32 {
    match character {
        None => 0,
        Some(b'~') => -1,
        Some(letter) if letter.is_ascii_alphabetic() => i32::from(*letter),
        Some(other) => i32::from(*other) + ABOVE_LETTERS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_ordered_as_dpkg_does() {
        // Each checked against `apt_pkg.version_compare`.
        for (older, newer) in [
            ("1.0~rc1", "1.0"),
            ("1.0~~", "1.0~"),
            ("2", "1:0"),
            ("1.9", "1.10"),
            ("1.0a", "1.0+"),
            ("1", "a"),
            ("1.0-1", "1.0-1ubuntu1"),
            ("1.0-1~", "1.0-1"),
            ("1-1", "1-1-1"),
            ("1.0-9", "1.0.1-1"),
            ("1.3.4-3ubuntu1", "1.3.4-3ubuntu1.2"),
            ("259.5-0ubuntu3.4", "259.9-0ubuntu0.1"),
            ("7.7.0+7.0.0-48.48", "7.7.0+7.0.0-56.56"),
        ] {
            assert_eq!(compare(older, newer), Ordering::Less, "{older} {newer}");
            assert_eq!(compare(newer, older), Ordering::Greater, "{newer} {older}");
        }
        for (first, second) in [("1.0", "1.0-0"), ("0:1", "1"), ("1.0-01", "1.0-1")] {
            assert_eq!(compare(first, second), Ordering::Equal, "{first} {second}");
        }
    }
}
