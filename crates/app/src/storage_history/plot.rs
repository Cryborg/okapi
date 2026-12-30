//! Where the curve of a size over the readings goes, in the pixels of the
//! area it is drawn in: its frame of round sizes, the dates under it, its
//! lines and its dots. Pure: neither Slint nor a clock.

/// The smallest step between two sizes marked, one of each of these in
/// turn: 10 MB, 1 GB, 100 GB.
const STEP_BASES: [u64; 3] = [10_000_000, 1_000_000_000, 100_000_000_000];
const STEP_FACTORS: [u64; 6] = [1, 2, 5, 10, 25, 50];
/// The most steps between the bottom of the frame and its top.
const MOST_STEPS: u64 = 3;
const TERABYTE: u64 = 1_000_000_000_000;
const GIGABYTE: u64 = 1_000_000_000;
/// The frame spans at least one part in this many of the volume: a small
/// change never fills its height.
const LEAST_SHARE: u64 = 50;
/// Two readings further apart than this leave a gap: four weeks.
const GAP_DAYS: i32 = 28;
const DAYS_PER_WEEK: i32 = 7;
/// How many weeks may part two dates.
const DATE_WEEKS: [i32; 6] = [1, 2, 3, 4, 8, 13];
const MOST_DATES: i32 = 5;

/// What a curve is drawn from.
#[derive(Debug, Clone, Copy)]
pub(super) struct Series<'a> {
    /// The day of each reading, oldest first, and the size then: `None`
    /// where it is not known.
    pub readings: &'a [(i32, Option<u64>)],
    /// The size of the volume.
    pub volume: u64,
    /// Where the disk is full, on its own curve.
    pub full: Option<u64>,
}

/// A size known at a reading.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Point {
    pub x: f64,
    pub y: f64,
    pub day: i32,
    pub size: u64,
}

/// A curve, `y` going down.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Plot {
    /// The sizes marked and where, from the bottom.
    pub marks: Vec<(u64, f64)>,
    /// The days marked and where.
    pub dates: Vec<(i32, f64)>,
    pub full: Option<f64>,
    /// The commands of the curve, broken at each gap.
    pub line: String,
    /// Those of the strokes over the gaps.
    pub gaps: String,
    /// The two ends of each gap.
    pub gap_ends: Vec<(f64, f64)>,
    pub points: Vec<Point>,
}

/// The sizes a curve is drawn between, and the step of its marks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Frame {
    low: u64,
    high: u64,
    step: u64,
}

impl Frame {
    /// Round sizes around `least` and `most`, the finest that take
    /// [`MOST_STEPS`] and whose marks are all said exactly; widened on the
    /// side the curve is the closest to.
    fn around(least: u64, most: u64, volume: u64) -> Self {
        let span = volume / LEAST_SHARE;
        let steps = STEP_BASES
            .iter()
            .flat_map(|base| STEP_FACTORS.map(|factor| base * factor));
        for step in steps {
            if step * MOST_STEPS < span {
                continue;
            }
            let mut low = least / step * step;
            let mut high = most.div_ceil(step).max(1) * step;
            while high - low < span {
                if low == 0 || least - low > high - most {
                    high += step;
                } else {
                    low -= step;
                }
            }
            let frame = Self { low, high, step };
            if (high - low) / step <= MOST_STEPS
                && frame
                    .sizes()
                    .all(|size| size.is_multiple_of(finest_said(size)))
            {
                return frame;
            }
        }
        // Larger than any step reaches.
        let high = most.max(volume).max(1);
        Self {
            low: 0,
            high,
            step: high,
        }
    }

    /// The sizes marked, from the bottom.
    fn sizes(self) -> impl Iterator<Item = u64> {
        (0..=(self.high - self.low) / self.step).map(move |index| self.low + index * self.step)
    }

    /// How far from the bottom of the frame `size` is, from 0 to 1.
    fn part(self, size: u64) -> f64 {
        ratio(size - self.low, self.high - self.low)
    }
}

/// The tenth of the unit `size` is said in: a mark any finer would be said
/// as its neighbour.
fn finest_said(size: u64) -> u64 {
    [TERABYTE, GIGABYTE]
        .into_iter()
        .find(|unit| size >= *unit)
        .map_or(1, |unit| unit / 10)
}

#[expect(
    clippy::cast_precision_loss,
    reason = "a place in pixels: precision beyond f64 is never shown"
)]
fn ratio(part: u64, whole: u64) -> f64 {
    part as f64 / whole as f64
}

/// The curve of `series` in an area of `width` by `height`; none without a
/// size known.
pub(super) fn plot(series: Series<'_>, width: f64, height: f64) -> Plot {
    let known = || series.readings.iter().filter_map(|(_, size)| *size);
    let (Some(least), Some(most)) = (known().min(), known().max()) else {
        return Plot::default();
    };
    let frame = Frame::around(least, most, series.volume);
    let down = |size: u64| height * (1.0 - frame.part(size));
    let full = series
        .full
        .filter(|full| (frame.low + 1..frame.high).contains(full));
    let marks = frame
        .sizes()
        .filter(|size| full.is_none_or(|full| *size < full))
        .map(|size| (size, down(size)))
        .collect();

    let across = Across::of(series.readings, width);
    let points: Vec<(usize, Point)> = series
        .readings
        .iter()
        .enumerate()
        .filter_map(|(index, (day, size))| {
            let size = (*size)?;
            let point = Point {
                x: across.of_reading(index, *day),
                y: down(size),
                day: *day,
                size,
            };
            Some((index, point))
        })
        .collect();
    let mut plot = Plot {
        marks,
        dates: across.dates(),
        full: full.map(down),
        ..Plot::default()
    };
    plot.draw(&points);
    plot.points = points.into_iter().map(|(_, point)| point).collect();
    plot
}

impl Plot {
    /// The lines through `points`, each with the rank of its reading.
    fn draw(&mut self, points: &[(usize, Point)]) {
        let to = |command: char, point: &Point| format!("{command}{:.1} {:.1}", point.x, point.y);
        let mut drawing = false;
        for pair in points.windows(2) {
            let [(before, from), (index, point)] = pair else {
                continue;
            };
            let gap = index - before > 1 || point.day.saturating_sub(from.day) > GAP_DAYS;
            if gap {
                self.gaps.push_str(&to('M', from));
                self.gaps.push_str(&to('L', point));
                self.gap_ends.extend([(from.x, from.y), (point.x, point.y)]);
            } else {
                if !drawing {
                    self.line.push_str(&to('M', from));
                }
                self.line.push_str(&to('L', point));
            }
            drawing = !gap;
        }
    }
}

/// Where the days go in the width of the area.
struct Across {
    first: i32,
    days: i32,
    last_index: usize,
    width: f64,
}

impl Across {
    fn of(readings: &[(i32, Option<u64>)], width: f64) -> Self {
        let day = |reading: Option<&(i32, Option<u64>)>| reading.map_or(0, |(day, _)| *day);
        let first = day(readings.first());
        Self {
            first,
            days: day(readings.last()).saturating_sub(first),
            last_index: readings.len().saturating_sub(1),
            width,
        }
    }

    fn of_day(&self, day: i32) -> f64 {
        if self.last_index == 0 {
            return self.width / 2.0;
        }
        self.width * f64::from(day - self.first) / f64::from(self.days.max(1))
    }

    /// Readings all of one day are spread over the width, one after another.
    fn of_reading(&self, index: usize, day: i32) -> f64 {
        if self.days > 0 || self.last_index == 0 {
            return self.of_day(day);
        }
        let place = |index: usize| u32::try_from(index).map_or(0.0, f64::from);
        self.width * place(index) / place(self.last_index)
    }

    /// The first day, then as many as fit, whole weeks apart.
    fn dates(&self) -> Vec<(i32, f64)> {
        let [.., widest] = DATE_WEEKS;
        let step = DAYS_PER_WEEK
            * DATE_WEEKS
                .into_iter()
                .find(|weeks| self.days / (weeks * DAYS_PER_WEEK) < MOST_DATES)
                .unwrap_or(widest);
        (0..=(self.days / step).min(MOST_DATES - 1))
            .map(|index| self.first + index * step)
            .map(|day| (day, self.of_day(day)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1_000_000_000;
    const VOLUME: u64 = 489 * GB;

    fn frame(least: u64, most: u64, volume: u64) -> (u64, u64, u64) {
        let frame = Frame::around(least, most, volume);
        (frame.low, frame.high, frame.step)
    }

    fn weekly(sizes: &[Option<u64>]) -> Vec<(i32, Option<u64>)> {
        (0..).step_by(7).zip(sizes.iter().copied()).collect()
    }

    fn drawn(readings: &[(i32, Option<u64>)], full: Option<u64>) -> Plot {
        let series = Series {
            readings,
            volume: VOLUME,
            full,
        };
        plot(series, 700.0, 200.0)
    }

    #[test]
    fn the_frame_is_the_one_of_the_mockups() {
        assert_eq!(
            frame(396 * GB, 4_141 * GB / 10, VOLUME),
            (390 * GB, 420 * GB, 10 * GB)
        );
        assert_eq!(
            frame(403 * GB, 452 * GB, VOLUME),
            (400 * GB, 475 * GB, 25 * GB)
        );
        // Steam, from 22.8 to 34 GB.
        assert_eq!(
            frame(228 * GB / 10, 34 * GB, VOLUME),
            (20 * GB, 35 * GB, 5 * GB)
        );
    }

    #[test]
    fn the_frame_holds_the_curve_in_a_few_round_steps_whatever_the_disk() {
        let sizes = [0, 1, 40_000_000, 3 * GB, 20 * GB, 414 * GB, 15_900 * GB];
        for volume in [32 * GB, VOLUME, 16_000 * GB] {
            for (at, least) in sizes.into_iter().enumerate() {
                for most in sizes[at..].iter().copied().filter(|most| *most <= volume) {
                    let (low, high, step) = frame(least, most, volume);
                    let of = format!("{least} to {most} on {volume}: {low} {high} {step}");
                    assert!(low <= least && most <= high && low < high, "{of}");
                    assert!(high - low >= volume / LEAST_SHARE, "{of}");
                    assert!((high - low).div_ceil(step) <= MOST_STEPS, "{of}");
                    assert!(low.is_multiple_of(step), "{of}");
                }
            }
        }
    }

    #[test]
    fn a_flat_curve_stays_off_the_edges_and_never_goes_below_zero() {
        let (low, high, _) = frame(414 * GB, 414 * GB, VOLUME);
        assert!(low < 414 * GB && 414 * GB < high, "{low} {high}");
        assert_eq!(frame(0, 0, VOLUME), (0, 10 * GB, 5 * GB));
    }

    #[test]
    fn full_shows_within_the_frame_only_and_nothing_is_marked_above_it() {
        let year = weekly(&[Some(403 * GB), Some(452 * GB)]);
        let near = drawn(&year, Some(464 * GB));
        assert!(near.full.is_some());
        assert_eq!(
            near.marks.iter().map(|(size, _)| *size).collect::<Vec<_>>(),
            [400 * GB, 425 * GB, 450 * GB]
        );
        let far = drawn(&weekly(&[Some(396 * GB), Some(414 * GB)]), Some(464 * GB));
        assert_eq!(far.full, None);
        assert_eq!(far.marks.len(), 4);
        assert_eq!(far.marks[0].1.round(), 200.0, "the lowest at the bottom");
        assert_eq!(far.marks[3].1.round(), 0.0);
    }

    #[test]
    fn dates_are_whole_weeks_apart_and_five_at_most() {
        let dates = |days: i32| -> Vec<i32> {
            drawn(&[(100, Some(GB)), (100 + days, Some(GB))], None)
                .dates
                .iter()
                .map(|(day, _)| day - 100)
                .collect()
        };
        assert_eq!(dates(92), [0, 21, 42, 63, 84]);
        assert_eq!(dates(358), [0, 91, 182, 273]);
        assert_eq!(dates(3), [0]);
        for days in 0..=500 {
            assert!(dates(days).len() <= 5, "{days}");
        }
    }

    #[test]
    fn a_reading_missed_for_more_than_four_weeks_leaves_a_gap() {
        let apart = |days| drawn(&[(0, Some(GB)), (days, Some(GB))], None);
        assert!(apart(28).gaps.is_empty() && !apart(28).line.is_empty());
        assert!(!apart(29).gaps.is_empty() && apart(29).line.is_empty());
        assert_eq!(apart(29).gap_ends.len(), 2);
    }

    #[test]
    fn a_size_not_known_starts_ends_or_breaks_the_curve() {
        let size = Some(10 * GB);
        let around = drawn(&weekly(&[None, size, size, None]), None);
        assert_eq!(around.points.len(), 2);
        assert!(around.gaps.is_empty(), "neither before nor after it");
        assert_eq!(around.line.matches('M').count(), 1);
        let middle = drawn(&weekly(&[size, size, None, size, size]), None);
        assert_eq!(middle.line.matches('M').count(), 2);
        assert_eq!(middle.gaps.matches('L').count(), 1);
        assert_eq!(drawn(&weekly(&[None, None]), None), Plot::default());
    }

    #[test]
    fn one_reading_is_in_the_middle_and_two_of_a_day_at_both_ends() {
        let alone = drawn(&[(5, Some(GB))], None);
        assert_eq!(alone.points[0].x.round(), 350.0);
        assert!(alone.line.is_empty() && alone.gaps.is_empty());
        assert_eq!(alone.dates, [(5, 350.0)]);
        let twice = drawn(&[(5, Some(GB)), (5, Some(2 * GB))], None);
        let places: Vec<f64> = twice.points.iter().map(|point| point.x.round()).collect();
        assert_eq!(places, [0.0, 700.0]);
        assert_eq!(twice.dates.len(), 1);
    }
}
