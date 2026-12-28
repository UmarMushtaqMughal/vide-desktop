//! Times in units people read.

/// Femtoseconds per unit, largest first.
const UNITS: [(u128, &str); 6] = [
    (1_000_000_000_000_000, "s"),
    (1_000_000_000_000, "ms"),
    (1_000_000_000, "us"),
    (1_000_000, "ns"),
    (1_000, "ps"),
    (1, "fs"),
];

fn unit_for(femtoseconds: u128) -> (u128, &'static str) {
    UNITS.into_iter().find(|(scale, _)| femtoseconds >= *scale).unwrap_or((1_000_000, "ns"))
}

/// Exact, in the largest unit of which there is at least one: `1.25 us`.
pub(crate) fn format_time(femtoseconds: u128) -> String {
    format_in(femtoseconds, unit_for(femtoseconds))
}

fn format_in(femtoseconds: u128, (scale, name): (u128, &str)) -> String {
    let (whole, rest) = (femtoseconds / scale, femtoseconds % scale);
    if rest == 0 {
        return format!("{whole} {name}");
    }
    let digits = scale.ilog10() as usize;
    let fraction = format!("{rest:0digits$}");
    format!("{whole}.{} {name}", fraction.trim_end_matches('0'))
}

/// The frequency of something that takes this long: `62.5 MHz`.
pub(crate) fn format_frequency(femtoseconds: u128) -> String {
    let hertz = 1e15 / femtoseconds.max(1) as f64;
    let scales = [(1e12, "THz"), (1e9, "GHz"), (1e6, "MHz"), (1e3, "kHz")];
    let (scale, name) = scales.into_iter().find(|(s, _)| hertz >= *s).unwrap_or((1., "Hz"));
    let value = hertz / scale;
    let decimals = 3 - (value.max(1.).log10() as usize).min(3);
    let text = format!("{value:.decimals$}");
    let text =
        if decimals > 0 { text.trim_end_matches('0').trim_end_matches('.') } else { text.as_str() };
    format!("{text} {name}")
}

/// Round times inside a view, as file units and their labels. All labels use the same unit.
pub(crate) fn ticks(start: f64, end: f64, unit_fs: u64, most: usize) -> Vec<(u64, String)> {
    let least = (end - start) / most.max(1) as f64;
    let mut step = 1u64;
    // 1, 2, 5, 10, 20, 50, ...
    for factor in [2, 5, 10].iter().cycle() {
        if step as f64 >= least {
            break;
        }
        let decade = 10u64.pow(step.ilog10());
        let Some(next) = decade.checked_mul(*factor) else {
            break;
        };
        step = next;
    }
    let first = (start / step as f64).ceil() as u64;
    let times: Vec<u64> = (first..)
        .map(|index| index.saturating_mul(step))
        .take_while(|time| (*time as f64) < end)
        .take(most + 1)
        .collect();
    let femtoseconds = |time: u64| u128::from(time) * u128::from(unit_fs);
    let unit = unit_for(times.last().map_or(0, |last| femtoseconds(*last)));
    times.into_iter().map(|time| (time, format_in(femtoseconds(time), unit))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_exact_and_short() {
        assert_eq!(format_time(0), "0 ns");
        assert_eq!(format_time(125_000_000), "125 ns");
        assert_eq!(format_time(1_250_000_000), "1.25 us");
        assert_eq!(format_time(1_000_000_001), "1.000000001 us");
        assert_eq!(format_time(999), "999 fs");
        assert_eq!(format_time(3_000_000_000_000_000), "3 s");
    }

    #[test]
    fn frequencies_have_four_digits_at_most() {
        assert_eq!(format_frequency(10_000_000), "100 MHz");
        assert_eq!(format_frequency(16_000_000), "62.5 MHz");
        assert_eq!(format_frequency(1_000_000), "1 GHz");
        assert_eq!(format_frequency(3_000_000), "333.3 MHz");
        assert_eq!(format_frequency(2_000_000_000_000_000), "0.5 Hz");
    }

    #[test]
    fn ticks_are_round_and_never_crowded() {
        let labels = |start, end, unit, most| -> Vec<String> {
            ticks(start, end, unit, most).into_iter().map(|(_, label)| label).collect()
        };
        assert_eq!(
            labels(0., 1000., 1_000_000, 5),
            ["0 ns", "200 ns", "400 ns", "600 ns", "800 ns"]
        );
        assert_eq!(
            labels(700., 1600., 1_000_000, 5),
            ["0.8 us", "1 us", "1.2 us", "1.4 us"],
            "one unit for all labels"
        );
        for span in [3., 10., 77., 4_999., 1e9, 1e15] {
            for most in [1, 2, 7, 20] {
                let count = ticks(12_345., 12_345. + span, 1_000, most).len();
                assert!(count <= most + 1, "{span} {most}: {count}");
            }
        }
        assert_eq!(ticks(0., 0.5, 1_000, 8).len(), 1, "zoomed in below one unit");
    }
}
