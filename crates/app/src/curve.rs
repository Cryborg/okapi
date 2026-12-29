//! The curves of the last two minutes, drawn as the commands of a Slint
//! `Path`: the processor's on the Home page, the monitor's.

use std::collections::VecDeque;

/// The readings a curve holds: two minutes of them.
pub(crate) const CURVE_READINGS: usize = 60;
/// The scale of a curve that shows its whole, a value of 1 at its top.
pub(crate) const CURVE_FULL_SCALE: i32 = 100;

pub(crate) const PERCENT_PER_UNIT: f64 = 100.0;
/// A dash of a dashed curve and the gap after it, in pixels
/// (`--ok-mon-dash`, `--ok-mon-dash-gap`).
const DASH: f64 = 6.0;
const DASH_GAP: f64 = 4.0;
/// Pixels too few to draw: what rounding leaves of a length gone through.
const NEGLIGIBLE: f64 = 1e-6;

/// The commands of the line through `uses` (oldest first, between 0 and 1)
/// and of the area under it, at the right of a box `CURVE_READINGS - 1` wide
/// and `scale` high (y going down); empty below two readings.
pub(crate) fn curve(uses: &VecDeque<f64>, scale: i32) -> (String, String) {
    if uses.len() < 2 {
        return (String::new(), String::new());
    }
    let first = CURVE_READINGS.saturating_sub(uses.len());
    let line = uses
        .iter()
        .enumerate()
        .map(|(index, usage)| {
            let command = if index == 0 { 'M' } else { 'L' };
            format!("{command}{} {:.1}", first + index, height(*usage, scale))
        })
        .collect::<Vec<_>>()
        .join(" ");
    let last = CURVE_READINGS - 1;
    let area = format!("{line} L{last} {scale} L{first} {scale} Z");
    (line, area)
}

fn height(usage: f64, scale: i32) -> f64 {
    f64::from(scale) - usage.clamp(0.0, 1.0) * PERCENT_PER_UNIT
}

/// The line of [`curve`] at its full scale, in dashes: a run of short
/// strokes, as Slint strokes a path whole. `width` and `height` are the
/// pixels its box is drawn at, for dashes of the same length whichever way
/// the line goes.
pub(crate) fn dashed(uses: &VecDeque<f64>, width: f64, height: f64) -> String {
    if uses.len() < 2 || width <= 0.0 || height <= 0.0 {
        return String::new();
    }
    let spans = u32::try_from(CURVE_READINGS - 1).map_or(1.0, f64::from);
    let across = width / spans;
    let down = height / f64::from(CURVE_FULL_SCALE);
    let first = u32::try_from(CURVE_READINGS.saturating_sub(uses.len())).unwrap_or_default();
    let points: Vec<(f64, f64)> = uses
        .iter()
        .zip(first..)
        .map(|(usage, index)| {
            (
                f64::from(index) * across,
                self::height(*usage, CURVE_FULL_SCALE) * down,
            )
        })
        .collect();
    let at =
        |command: char, (x, y): (f64, f64)| format!("{command}{:.2} {:.1}", x / across, y / down);

    let mut commands = vec![at('M', points[0])];
    let mut drawing = true;
    let mut left = DASH;
    for pair in points.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        let length = (to.0 - from.0).hypot(to.1 - from.1);
        let mut gone = 0.0;
        while length - gone > NEGLIGIBLE {
            let step = left.min(length - gone);
            gone += step;
            left -= step;
            let part = gone / length;
            let reached = (
                from.0 + (to.0 - from.0) * part,
                from.1 + (to.1 - from.1) * part,
            );
            commands.push(at(if drawing { 'L' } else { 'M' }, reached));
            if left <= NEGLIGIBLE {
                drawing = !drawing;
                left = if drawing { DASH } else { DASH_GAP };
            }
        }
    }
    commands.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uses(percents: &[u32]) -> VecDeque<f64> {
        percents
            .iter()
            .map(|percent| f64::from(*percent) / PERCENT_PER_UNIT)
            .collect()
    }

    #[test]
    fn the_curve_ends_at_the_right_of_its_box_and_closes_its_area_below() {
        let (line, area) = curve(&uses(&[10, 30, 20]), 50);
        assert_eq!(line, "M57 40.0 L58 20.0 L59 30.0");
        assert_eq!(area, "M57 40.0 L58 20.0 L59 30.0 L59 50 L57 50 Z");
        assert_eq!(
            curve(&uses(&[10]), 50),
            (String::new(), String::new()),
            "one point draws nothing"
        );
    }

    #[test]
    fn a_dashed_curve_draws_six_pixels_then_leaves_four() {
        // 5 pixels a reading: each flat dash passes a point on its way.
        let line = dashed(&uses(&[0, 0, 0]), 295.0, 50.0);
        assert_eq!(line, "M57.00 100.0 L58.00 100.0 L58.20 100.0 M59.00 100.0");
        // Straight up 50 pixels: as long on the screen, over fewer readings.
        let steep = dashed(&uses(&[0, 100]), 0.59, 50.0);
        assert_eq!(steep.matches('L').count(), 5, "{steep}");
        assert!(
            steep.contains("88.0 M") && steep.contains(" 80.0 L"),
            "{steep}"
        );
        assert_eq!(dashed(&uses(&[10]), 295.0, 50.0), "");
    }
}
