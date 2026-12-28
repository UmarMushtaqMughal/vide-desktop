//! Reduces a signal to what a row of pixels can show.

use crate::format::{Radix, format_value};
use rayon::prelude::*;
use std::sync::Arc;
use wellen::{Signal, SignalValueRef, States};

/// The visible part of the time axis, in file units. `end` is exclusive.
///
/// The limits are fractions so that panning stays smooth when one time unit is many pixels wide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub start: f64,
    pub end: f64,
    pub width: u32,
}

impl View {
    pub fn new(start: u64, end: u64, width: u32) -> Self {
        Self { start: start as f64, end: end as f64, width }
    }

    pub fn span(&self) -> f64 {
        self.end - self.start
    }

    /// First time that belongs to pixel column `x`.
    ///
    /// Rounding up makes a time land in column `floor((time - start) * width / span)`. Rounding
    /// down would move edges to the right by up to a whole time unit when zoomed in further than
    /// one unit per pixel.
    pub fn column_start(&self, x: u32) -> u64 {
        self.time_at(f64::from(x)).ceil() as u64
    }

    /// Inverse of [`View::time_at`]. Neither is limited to the visible part.
    pub fn x_of(&self, time: f64) -> f64 {
        (time - self.start) * f64::from(self.width) / self.span()
    }

    pub fn time_at(&self, x: f64) -> f64 {
        self.start + x * self.span() / f64::from(self.width.max(1))
    }
}

/// For each pixel column the first entry of the time table that is not before it, plus one final
/// entry for the end of the view. Shared by all signals of a frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Columns(Vec<u32>);

impl Columns {
    pub fn new(times: &[u64], view: &View) -> Self {
        let mut search = Search::default();
        let indices = (0..=view.width).map(|x| {
            let start = view.column_start(x);
            search.advance(times, |time| *time < start) as u32
        });
        Self(indices.collect())
    }

    pub fn width(&self) -> u32 {
        self.0.len() as u32 - 1
    }
}

/// Finds successive partition points in a sorted slice.
///
/// Neighbouring columns of a regular signal are about equally many entries apart, so each search
/// begins where the previous step predicts. A clock with 20 million edges then costs one or two
/// cache misses per column instead of the twenty of a plain binary search.
#[derive(Default)]
struct Search {
    position: usize,
    step: usize,
}

impl Search {
    /// Targets must not decrease from call to call.
    fn advance<T>(&mut self, sorted: &[T], before: impl Fn(&T) -> bool) -> usize {
        let floor = self.position;
        let guess = floor.saturating_add(self.step).min(sorted.len());
        // Invariant for both directions: everything below `low` satisfies `before`, nothing from
        // `high` on does.
        let (mut low, mut high);
        let mut stride = 1;
        if guess == floor || before(&sorted[guess - 1]) {
            low = guess;
            loop {
                let probe = low.saturating_add(stride - 1);
                if probe >= sorted.len() {
                    high = sorted.len();
                    break;
                }
                if !before(&sorted[probe]) {
                    high = probe;
                    break;
                }
                low = probe + 1;
                stride *= 2;
            }
        } else {
            high = guess - 1;
            loop {
                let probe = high.saturating_sub(stride);
                if probe < floor || high == floor {
                    low = floor;
                    break;
                }
                if before(&sorted[probe]) {
                    low = probe + 1;
                    break;
                }
                high = probe;
                stride *= 2;
            }
        }
        let found = low + sorted[low..high].partition_point(before);
        self.step = found - floor;
        self.position = found;
        found
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// Before the first recorded value.
    Absent,
    Low,
    High,
    /// Any bit is X.
    Unknown,
    /// Every bit is Z.
    HighZ,
    /// A vector, number or string with a readable value.
    Bus,
    Event,
    /// More than two transitions in every column of the run. Drawn as one filled rectangle.
    Dense,
}

/// From `x` to the start of the next run, or to the right edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub x: u32,
    pub shape: Shape,
    /// Transitions inside column `x`, 0 to 2. Two may cancel out, which leaves a pulse narrower
    /// than a pixel; the edge still has to be drawn.
    pub edges: u8,
    /// Index of the change that set the value.
    change: u32,
}

/// One signal, sampled.
#[derive(Clone, Debug)]
pub struct Lane {
    pub runs: Vec<Run>,
    pub width: u32,
    /// Drawn as a line at two levels rather than as a bus.
    pub one_bit: bool,
    values: Values,
}

#[derive(Clone, Debug)]
enum Values {
    Signal(Arc<Signal>),
    /// Labels made elsewhere, addressed by [`Run::change`].
    Labels(Vec<String>),
}

impl Lane {
    /// Right edge of the run at `index`.
    pub fn end_of(&self, index: usize) -> u32 {
        self.runs.get(index + 1).map_or(self.width, |next| next.x)
    }

    /// The text for a run. `None` where there is no value to print.
    pub fn label(&self, run: &Run, radix: Radix) -> Option<String> {
        if matches!(run.shape, Shape::Absent | Shape::Dense) {
            return None;
        }
        match &self.values {
            Values::Signal(signal) => {
                Some(format_value(signal.data().get_value_at(run.change as usize), radix))
            }
            Values::Labels(labels) => labels.get(run.change as usize).cloned(),
        }
    }

    /// A lane that was sampled by a farm. Each run is its position, shape, transitions and label.
    pub fn from_labels(
        runs: impl IntoIterator<Item = (u32, Shape, u8, Option<String>)>,
        width: u32,
        one_bit: bool,
    ) -> Self {
        let mut labels = Vec::new();
        let runs = runs.into_iter().map(|(x, shape, edges, label)| {
            let change = label.map_or(u32::MAX, |label| {
                labels.push(label);
                labels.len() as u32 - 1
            });
            Run { x, shape, edges, change }
        });
        let runs = runs.collect();
        Self { runs, width, one_bit, values: Values::Labels(labels) }
    }
}

/// Samples signals for one frame, in parallel. There is at most one run per column.
pub fn sample(signals: &[Arc<Signal>], columns: &Columns) -> Vec<Lane> {
    signals.par_iter().map(|signal| sample_one(signal, columns)).collect()
}

fn sample_one(signal: &Arc<Signal>, columns: &Columns) -> Lane {
    let changes = signal.time_indices();
    let shape_of = |change: usize| shape(signal.data().get_value_at(change));
    let mut search = Search::default();
    let mut at = search.advance(changes, |index| *index < columns.0[0]);
    // The distance to the first column says nothing about the distance between columns.
    search.step = 0;

    let mut runs = vec![match at.checked_sub(1) {
        Some(change) => Run { x: 0, shape: shape_of(change), edges: 0, change: change as u32 },
        None => Run { x: 0, shape: Shape::Absent, edges: 0, change: 0 },
    }];
    for (x, end) in columns.0[1..].iter().enumerate() {
        let next = search.advance(changes, |index| index < end);
        let previous_shape = runs.last().map(|run| run.shape);
        let run = match next - at {
            0 if previous_shape != Some(Shape::Dense) => None,
            edges @ 0..=2 => {
                let change = next - 1;
                let edges = edges as u8;
                Some(Run { x: x as u32, shape: shape_of(change), edges, change: change as u32 })
            }
            _ if previous_shape == Some(Shape::Dense) => None,
            _ => Some(Run { x: x as u32, shape: Shape::Dense, edges: 2, change: 0 }),
        };
        if let Some(run) = run {
            if run.x == 0 {
                runs.clear();
            }
            runs.push(run);
        }
        at = next;
    }
    let one_bit = !changes.is_empty() && signal.data().get_value_at(0).width() == Some(1);
    Lane { runs, width: columns.width(), one_bit, values: Values::Signal(signal.clone()) }
}

fn shape(value: SignalValueRef<'_>) -> Shape {
    let bits = match value {
        SignalValueRef::BitVec(bits) => bits,
        SignalValueRef::Event => return Shape::Event,
        SignalValueRef::Real(_) | SignalValueRef::String(_) => return Shape::Bus,
    };
    if bits.width() == 1 {
        return match bits.get_bit(0).as_ascii() {
            '0' | 'l' => Shape::Low,
            '1' | 'h' => Shape::High,
            'z' => Shape::HighZ,
            _ => Shape::Unknown,
        };
    }
    if bits.states() == States::Two {
        return Shape::Bus;
    }
    let (mut any_unknown, mut all_high_z) = (false, true);
    for bit in bits.iter_lsb_to_msb() {
        match bit.as_ascii() {
            'z' => {}
            '0' | '1' | 'l' | 'h' => all_high_z = false,
            _ => (any_unknown, all_high_z) = (true, false),
        }
    }
    match (any_unknown, all_high_z) {
        (true, _) => Shape::Unknown,
        (_, true) => Shape::HighZ,
        _ => Shape::Bus,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_agrees_with_partition_point() {
        // A small deterministic generator, so a failure can be repeated.
        let mut state = 7u64;
        let mut random = move |limit: u64| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 33) % limit
        };
        for round in 0..300 {
            let gap = 1 + random(50);
            let mut time = 0;
            let sorted: Vec<u64> = (0..random(400))
                .map(|_| {
                    time += random(gap + 1);
                    time
                })
                .collect();
            let mut search = Search::default();
            let mut target = 0;
            for _ in 0..200 {
                target += random(3 * gap);
                let expected = sorted.partition_point(|value| *value < target);
                let found = search.advance(&sorted, |value| *value < target);
                assert_eq!(found, expected, "round {round}, target {target}");
            }
        }
    }

    #[test]
    fn a_view_can_start_between_two_times() {
        // Four pixels per unit, moved by one pixel.
        let view = View { start: 10.25, end: 20.25, width: 40 };
        assert_eq!(view.column_start(0), 11);
        assert_eq!((view.x_of(11.0), view.x_of(20.0)), (3.0, 39.0));
        assert_eq!((view.column_start(3), view.column_start(4)), (11, 12));
        assert_eq!(view.time_at(view.x_of(17.0)), 17.0);
    }

    #[test]
    fn columns_partition_time_exactly() {
        const LATE: u64 = 1 << 52;
        for (start, span, width) in [(0, 10, 1000), (5, 1_000_000, 777), (LATE, 5000, 640)] {
            let view = View::new(start, start + span, width);
            assert_eq!(view.column_start(0), start);
            assert_eq!(view.column_start(width), start + span);
            for offset in (0..span).step_by((span / 200).max(1) as usize) {
                let time = start + offset;
                let x = (offset * u64::from(width) / span) as u32;
                let inside = view.column_start(x) <= time && time < view.column_start(x + 1);
                assert!(inside, "{view:?} {time}");
            }
        }
    }
}
