//! `cargo bench -p eda_wave -- file.fst`: time to load signals and to sample one frame.

use eda_wave::{Columns, Radix, SignalRef, View, WaveSource, sample};
use std::hint::black_box;
use std::path::Path;
use std::time::Instant;

const WIDTH: u32 = 2_000;
const LANES: usize = 50;

fn main() {
    let Some(path) = std::env::args().skip(1).find(|argument| !argument.starts_with("--")) else {
        println!("no waveform given, nothing measured");
        return;
    };
    let started = Instant::now();
    let source = WaveSource::open(Path::new(&path), usize::MAX).unwrap();
    println!(
        "opened in {:.2} s: {:.1} million time steps",
        started.elapsed().as_secs_f64(),
        source.times().len() as f64 / 1e6
    );

    let hierarchy = source.hierarchy();
    let mut ids: Vec<SignalRef> =
        hierarchy.all_vars().map(|var| hierarchy[var].signal_ref()).collect();
    ids.sort_unstable();
    ids.dedup();
    ids.truncate(LANES);
    let started = Instant::now();
    source.load(&ids);
    let signals: Vec<_> = ids.iter().filter_map(|&id| source.signal(id)).collect();
    let transitions: usize = signals.iter().map(|signal| signal.time_indices().len()).sum();
    println!(
        "loaded {} signals in {:.2} s: {:.0} million transitions, {:.0} MB",
        signals.len(),
        started.elapsed().as_secs_f64(),
        transitions as f64 / 1e6,
        source.signal_bytes() as f64 / 1e6
    );

    let end = source.end();
    for share in [1, 100, 10_000, 1_000_000] {
        let start = if share == 1 { 0 } else { end / 3 };
        let mut samples = Vec::new();
        let mut runs = 0;
        for frame in 0..60 {
            // Move a little each time, as panning does.
            let start = start + frame * (end / share / 100);
            let view = View::new(start, start + end / share, WIDTH);
            let started = Instant::now();
            let columns = Columns::new(source.times(), &view);
            let lanes = sample(&signals, &columns);
            for lane in &lanes {
                for (at, run) in lane.runs.iter().enumerate() {
                    // Labels are only made where one fits.
                    if !lane.one_bit && lane.end_of(at) - run.x > 80 {
                        black_box(lane.label(run, Radix::Hex));
                    }
                }
            }
            samples.push(started.elapsed().as_secs_f64() * 1e3);
            runs = lanes.iter().map(|lane| lane.runs.len()).sum();
        }
        samples.sort_by(f64::total_cmp);
        let (median, slowest) = (samples[30], samples[57]);
        println!(
            "1/{share:<9} of the run: median {median:.2} ms, 95% {slowest:.2} ms, {runs} runs"
        );
    }
}
