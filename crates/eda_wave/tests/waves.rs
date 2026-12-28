use eda_wave::{Columns, Lane, Radix, Shape, SignalRef, View, WaveError, WaveSource, sample};
use std::fmt::Write;

fn open(vcd: &str, budget: usize) -> (tempfile::TempDir, WaveSource) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("w.vcd");
    std::fs::write(&path, vcd).unwrap();
    let source = WaveSource::open(&path, budget).unwrap();
    (dir, source)
}

fn header(vars: &[(&str, u32, &str)]) -> String {
    let mut text = String::from("$timescale 1ns $end\n$scope module top $end\n");
    for (name, width, code) in vars {
        writeln!(text, "$var wire {width} {code} {name} $end").unwrap();
    }
    text + "$upscope $end\n$enddefinitions $end\n"
}

fn find(source: &WaveSource, name: &str) -> SignalRef {
    let hierarchy = source.hierarchy();
    let var = hierarchy.all_vars().find(|&var| hierarchy[var].name(hierarchy) == name).unwrap();
    hierarchy[var].signal_ref()
}

fn lane(source: &WaveSource, name: &str, view: View) -> Lane {
    let id = find(source, name);
    source.load(&[id]);
    let columns = Columns::new(source.times(), &view);
    sample(&[source.signal(id).unwrap()], &columns).remove(0)
}

fn shapes(lane: &Lane) -> Vec<(u32, Shape, u8)> {
    lane.runs.iter().map(|run| (run.x, run.shape, run.edges)).collect()
}

#[test]
fn one_bit_values_and_edges() {
    let vcd = header(&[("a", 1, "!")]) + "#10\n0!\n#20\n1!\n#30\nx!\n#40\nz!\n#50\n0!\n#60\n";
    let (_dir, source) = open(&vcd, usize::MAX);
    let lane = lane(&source, "a", View::new(0, 60, 60));
    use Shape::{Absent, High, HighZ, Low, Unknown};
    assert_eq!(
        shapes(&lane),
        [
            (0, Absent, 0),
            (10, Low, 1),
            (20, High, 1),
            (30, Unknown, 1),
            (40, HighZ, 1),
            (50, Low, 1)
        ]
    );
    assert!(lane.one_bit);
    assert_eq!((lane.end_of(1), lane.end_of(5)), (20, 60));
}

#[test]
fn zooming_in_past_one_unit_per_pixel_keeps_edges_in_place() {
    let vcd = header(&[("a", 1, "!")]) + "#0\n0!\n#3\n1!\n#5\n0!\n#10\n";
    let (_dir, source) = open(&vcd, usize::MAX);
    let lane = lane(&source, "a", View::new(0, 10, 1000));
    assert_eq!(shapes(&lane), [(0, Shape::Low, 1), (300, Shape::High, 1), (500, Shape::Low, 1)]);
}

#[test]
fn a_view_in_the_middle_starts_with_the_current_value() {
    let vcd = header(&[("a", 1, "!")]) + "#0\n0!\n#10\n1!\n#90\n0!\n#100\n";
    let (_dir, source) = open(&vcd, usize::MAX);
    let lane = lane(&source, "a", View::new(50, 80, 30));
    assert_eq!(shapes(&lane), [(0, Shape::High, 0)]);
}

#[test]
fn a_pulse_narrower_than_a_pixel_stays_visible() {
    let vcd = header(&[("a", 1, "!")]) + "#0\n0!\n#501\n1!\n#502\n0!\n#1000\n";
    let (_dir, source) = open(&vcd, usize::MAX);
    let lane = lane(&source, "a", View::new(0, 1000, 10));
    assert_eq!(shapes(&lane), [(0, Shape::Low, 1), (5, Shape::Low, 2)]);
}

#[test]
fn more_than_two_transitions_per_column_become_one_dense_run() {
    let mut vcd = header(&[("clk", 1, "!")]) + "#0\n0!\n";
    for time in 1000..2000 {
        writeln!(vcd, "#{time}\n{}!", time % 2).unwrap();
    }
    vcd += "#3000\n";
    let (_dir, source) = open(&vcd, usize::MAX);
    let lane = lane(&source, "clk", View::new(0, 3000, 300));
    assert_eq!(
        shapes(&lane),
        [(0, Shape::Low, 1), (100, Shape::Dense, 2), (200, Shape::High, 0)],
        "the value after the burst must be shown again"
    );
    assert!(lane.label(&lane.runs[1], Radix::Hex).is_none());
}

#[test]
fn a_run_starts_in_every_column_at_most_once() {
    let mut vcd = header(&[("n", 8, "!")]);
    for time in 0..5000u32 {
        writeln!(vcd, "#{}\nb{:08b} !", time * 7, time % 256).unwrap();
    }
    let (_dir, source) = open(&vcd, usize::MAX);
    for width in [1, 13, 640, 4999, 40_000] {
        let lane = lane(&source, "n", View::new(0, 35_000, width));
        assert!(lane.runs.len() <= width as usize, "{width}: {}", lane.runs.len());
        assert!(lane.runs.windows(2).all(|pair| pair[0].x < pair[1].x), "{width}");
    }
}

#[test]
fn values_in_every_radix() {
    let vcd = header(&[("v", 16, "!"), ("w", 6, "\"")])
        + "#0\nb0100100001101001 !\nb0x10zz \"\n#1\nb1111111111111110 !\n#2\nbx !\n#3\nbz !\n#4\n";
    let (_dir, source) = open(&vcd, usize::MAX);
    let (v, w) = (find(&source, "v"), find(&source, "w"));
    source.load(&[v, w]);
    let value = |time, radix| source.value_at(v, time, radix).unwrap();
    assert_eq!(value(0, Radix::Hex), "0x4869");
    assert_eq!(value(0, Radix::Ascii), "Hi");
    assert_eq!(value(0, Radix::Unsigned), "18537");
    assert_eq!(value(1, Radix::Signed), "-2");
    assert_eq!(value(1, Radix::Unsigned), "65534");
    assert_eq!(value(2, Radix::Hex), "0xxxxx");
    assert_eq!(value(2, Radix::Signed), "0xxxxx", "an unknown value has no decimal form");
    assert_eq!(value(3, Radix::Hex), "0xzzzz");
    assert_eq!(source.value_at(w, 0, Radix::Hex).unwrap(), "0xXZ");
    assert_eq!(source.value_at(w, 0, Radix::Binary).unwrap(), "0b0x10zz");
}

#[test]
fn stepping_between_transitions() {
    let vcd =
        header(&[("a", 1, "!"), ("b", 1, "\"")]) + "#0\n0!\n0\"\n#10\n1!\n#15\n1\"\n#20\n0!\n#30\n";
    let (_dir, source) = open(&vcd, usize::MAX);
    let a = find(&source, "a");
    source.load(&[a]);
    assert_eq!(source.next_change(a, 0), Some(10));
    assert_eq!(source.next_change(a, 10), Some(20));
    assert_eq!(source.next_change(a, 20), None);
    assert_eq!(source.previous_change(a, 30), Some(20));
    assert_eq!(source.previous_change(a, 20), Some(10));
    assert_eq!(source.previous_change(a, 0), None);
    assert_eq!(source.to_picoseconds(15), 15_000);
    assert_eq!(source.from_picoseconds(15_999), 15);
}

#[test]
fn only_requested_signals_are_loaded_and_the_budget_is_kept() {
    let names: Vec<_> =
        (0..8).map(|n| (format!("s{n}"), char::from(b'!' + n).to_string())).collect();
    let vars: Vec<_> =
        names.iter().map(|(name, code)| (name.as_str(), 32, code.as_str())).collect();
    let mut vcd = header(&vars);
    for time in 0..1000u32 {
        writeln!(vcd, "#{time}").unwrap();
        for (_, code) in &names {
            writeln!(vcd, "b{time:b} {code}").unwrap();
        }
    }
    // Each signal takes about 8 kB: four fit, eight do not.
    let (_dir, source) = open(&vcd, 34_000);
    let ids: Vec<_> = names.iter().map(|(name, _)| find(&source, name)).collect();
    assert_eq!(source.signal_bytes(), 0);
    assert_eq!(source.load(&ids[..3]), 3);
    assert_eq!(source.load(&ids[..3]), 0, "already present");
    assert!(source.signal(ids[5]).is_none());
    source.load(&ids[1..2]);
    source.load(&ids[3..6]);
    assert!(source.signal_bytes() <= 34_000, "{}", source.signal_bytes());
    assert!(source.signal(ids[1]).is_some(), "shown more recently than 0 and 2");
    assert!(source.signal(ids[0]).is_none() && source.signal(ids[2]).is_none());
    source.load(&ids);
    assert!(ids.iter().all(|&id| source.signal(id).is_some()), "visible signals always stay");

    let (_dir, source) = open(&vcd, 34_000);
    let steps: Vec<_> = (0..4).map(|_| source.load_some(&ids, 3)).collect();
    assert_eq!(steps, [3, 3, 2, 0], "each step keeps what the previous ones loaded");
}

#[test]
fn a_missing_or_broken_file_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("none.fst");
    assert!(matches!(WaveSource::open(&path, 0), Err(WaveError::Open(..))));
    std::fs::write(&path, "not a waveform").unwrap();
    assert!(matches!(WaveSource::open(&path, 0), Err(WaveError::Read(..))));
}
