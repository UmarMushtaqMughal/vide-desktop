//! The panels, used as a person would: with mouse and keyboard, and a backend that plays a script.

use crate::actions::ShowSchematic;
use crate::waveform::WaveformPanel;
use crate::*;
use eda_core::{
    BuildKey, CacheOutcome, Diagnostic, EngineEvent, EventSink, FailReason, Location, LogStream,
    RunState, RunSummary, SeedResult, Severity, SimEngine, ToolKind, UvmEvent, UvmSeverity,
    Verdict,
};
use eda_manifest::BuildGraph;
use eda_sim::{Backend, LintReport, SimError, SimRequest};
use futures::FutureExt;
use futures::future::BoxFuture;
use gpui::{
    AppContext, Entity, Focusable, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels,
    Point, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, px, size,
};
use std::cell::RefCell;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const MANIFEST: &str = r#"
[project]
name = "counter"
top = "tb"

[sources]
rtl = ["counter.sv"]
tb = ["tb.sv"]

[regression]
seeds = "1..3"
"#;

const COUNTER: &str = "\
module counter (
  input  logic clk,
  output logic [3:0] count
);
  always_ff @(posedge clk) count <= count + 1;
endmodule
";

const TESTBENCH: &str = "\
module tb;
  logic clk;
  logic [3:0] count;
  counter dut (.clk, .count);
endmodule
";

/// 100 cycles of 10 ns.
fn waveform() -> String {
    let mut vcd = String::from(
        "$timescale 1ns $end\n$scope module tb $end\n$var wire 1 ! clk $end\n\
         $scope module dut $end\n$var wire 4 \" count [3:0] $end\n$upscope $end\n$upscope $end\n\
         $enddefinitions $end\n",
    );
    for cycle in 0..100u32 {
        let (rise, fall) = (cycle * 10, cycle * 10 + 5);
        writeln!(vcd, "#{rise}\n1!\nb{:b} \"\n#{fall}\n0!", cycle % 16).unwrap();
    }
    vcd + "#1000\n"
}

struct Project {
    dir: tempfile::TempDir,
    state: Entity<EdaWorkspaceState>,
    events: Rc<RefCell<Vec<EdaEvent>>>,
}

impl Project {
    /// Files on disk, but not opened.
    fn new(cx: &mut TestAppContext) -> Self {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in [("ide.toml", MANIFEST), ("counter.sv", COUNTER), ("tb.sv", TESTBENCH)]
        {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        std::fs::write(dir.path().join("w.vcd"), waveform()).unwrap();
        // The backends run on threads of their own.
        cx.executor().allow_parking();
        let events = Rc::new(RefCell::new(Vec::new()));
        let state = cx.update(|cx| {
            init(cx);
            cx.bind_keys(actions::panel_key_bindings());
            let state = EdaWorkspaceState::global(cx);
            let events = events.clone();
            cx.subscribe(&state, move |_, event: &EdaEvent, _| {
                events.borrow_mut().push(event.clone());
            })
            .detach();
            state
        });
        Self { dir, state, events }
    }

    fn open(cx: &mut TestAppContext, backend: Script) -> Self {
        let project = Self::new(cx);
        let manifest = project.path("ide.toml");
        project.state.update(cx, |state, cx| {
            state.set_remote(Some(Arc::new(backend)), cx);
            state.open(manifest, cx);
        });
        project.wait(cx, |state| state.graph().is_some());
        project
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn wait(&self, cx: &mut TestAppContext, done: impl Fn(&EdaWorkspaceState) -> bool) {
        for _ in 0..2_000 {
            // Batches of events are a frame apart.
            cx.executor().advance_clock(Duration::from_millis(20));
            cx.run_until_parked();
            if self.state.read_with(cx, |state, _| done(state)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out");
    }

    fn show_wave<'a>(
        &self,
        cx: &'a mut TestAppContext,
    ) -> (Entity<WaveformPanel>, &'a mut VisualTestContext) {
        let wave = self.path("w.vcd");
        self.state.update(cx, |state, cx| state.load_wave(wave, cx));
        self.wait(cx, |state| state.wave().is_some());
        let state = self.state.clone();
        let (panel, cx) = cx.add_window_view(|_, cx| WaveformPanel::new(state, cx));
        cx.simulate_resize(size(px(1_343.), px(400.)));
        cx.run_until_parked();
        (panel, cx)
    }

    fn drain_events(&self) -> Vec<EdaEvent> {
        self.events.take()
    }
}

/// Reports the same events every time. Seed 2 fails.
#[derive(Clone, Default)]
struct Script {
    refuse_verilator: bool,
    wave: Option<PathBuf>,
}

fn mismatch(seed: u32) -> UvmEvent {
    UvmEvent {
        severity: UvmSeverity::Error,
        file: Some("C:/p/scoreboard.sv".into()),
        line: Some(41),
        time_ps: 700_000,
        component: "uvm_test_top.env.scoreboard".into(),
        context: None,
        id: "MISMATCH".into(),
        message: format!("seed {seed}: got 3, expected 4"),
    }
}

impl Script {
    fn result(&self, graph: &BuildGraph, seed: u32) -> SeedResult {
        let run_dir = graph.cache_dir().join(format!("runs/00001/seed_{seed}"));
        std::fs::create_dir_all(&run_dir).unwrap();
        let log = run_dir.join("sim.log");
        let mut text = String::from("UVM_INFO @ 0: reporter [RNTST] Running test t...\n");
        let mut verdict = Verdict::Pass;
        if seed == 2 {
            verdict = Verdict::Fail(vec![FailReason::UvmError(1)]);
            writeln!(
                text,
                "UVM_ERROR C:/p/scoreboard.sv(41) @ 700000: uvm_test_top.env.scoreboard \
                 [MISMATCH] seed 2: got 3, expected 4"
            )
            .unwrap();
        }
        std::fs::write(&log, text).unwrap();
        SeedResult {
            seed,
            uvm_errors: u32::from(!verdict.passed()),
            verdict,
            uvm_warnings: 0,
            uvm_fatals: 0,
            duration: Duration::from_millis(100),
            run_dir,
            log,
            wave: self.wave.clone(),
        }
    }
}

impl Backend for Script {
    fn name(&self) -> String {
        "script".into()
    }

    fn lint(
        &self,
        graph: Arc<BuildGraph>,
        _: EventSink,
        _: CancellationToken,
    ) -> BoxFuture<'_, Result<LintReport, SimError>> {
        let file = graph.sources[0].path.to_tool();
        let warning = Diagnostic::new(Severity::Warning, ToolKind::Verilator, "truncated")
            .with_code("WIDTHTRUNC")
            .at(Location::new(file, 5, None));
        let report = LintReport { diagnostics: vec![warning], seconds: 0.1 };
        async move { Ok(report) }.boxed()
    }

    fn simulate(
        &self,
        graph: Arc<BuildGraph>,
        request: SimRequest,
        sink: EventSink,
        cancel: CancellationToken,
    ) -> BoxFuture<'_, Result<Arc<RunSummary>, SimError>> {
        async move {
            let engine = request.engine.unwrap_or(SimEngine::Verilator);
            let key = BuildKey::from_bytes([7; 32]);
            sink(EngineEvent::BuildStarted { key, engine });
            sink(EngineEvent::Cache { key, outcome: CacheOutcome::Miss });
            if self.refuse_verilator && engine == SimEngine::Verilator {
                let reason = "Unsupported: tranif1".to_owned();
                sink(EngineEvent::FallbackAvailable { engine: SimEngine::Icarus, reason });
                return Err(SimError::Build { engine, errors: 1, log: "build.log".into() });
            }
            let mut seeds = Vec::new();
            for seed in &request.seeds {
                if cancel.is_cancelled() {
                    return Err(SimError::Cancelled);
                }
                sink(EngineEvent::SeedStarted { seed: *seed });
                let result = self.result(&graph, *seed);
                if !result.verdict.passed() {
                    let line = "UVM_ERROR C:/p/scoreboard.sv(41) @ 700000: ...".to_owned();
                    let stream = LogStream::Stdout;
                    sink(EngineEvent::Log { seed: Some(*seed), stream, line });
                    sink(EngineEvent::Uvm { seed: *seed, event: mismatch(*seed) });
                }
                seeds.push(result.clone());
                let (finished, total) = (seeds.len() as u32, request.seeds.len() as u32);
                sink(EngineEvent::SeedFinished { result, finished, total });
            }
            let summary = RunSummary {
                run_id: "00001".into(),
                engine,
                key,
                cache: CacheOutcome::Miss,
                test: None,
                seeds,
                build_time: Duration::from_secs(1),
                total_time: Duration::from_secs(2),
            };
            Ok(Arc::new(summary))
        }
        .boxed()
    }
}

#[gpui::test]
fn a_sweep_ends_at_the_first_error_of_the_first_failing_seed(cx: &mut TestAppContext) {
    let project = Project::open(cx, Script::default());
    assert_eq!(project.drain_events(), [EdaEvent::ManifestReloaded]);

    project.state.update(cx, |state, cx| {
        state.run_sweep(cx);
        assert!(state.is_busy());
        state.run_sim(cx);
    });
    project.wait(cx, |state| !state.is_busy() && state.log_seed().is_some());

    project.state.read_with(cx, |state, _| {
        let RunState::Done(summary) = state.run_state() else {
            panic!("{:?}", state.run_state());
        };
        assert_eq!((summary.passed(), summary.failed()), (2, 1), "the second job was ignored");
        let verdicts: Vec<_> =
            state.seeds().values().map(|seed| seed.verdict().unwrap().passed()).collect();
        assert_eq!(verdicts, [true, false, true]);
        assert_eq!((state.selected_seed(), state.log_seed()), (Some(2), Some(2)));
        assert_eq!(state.current_line(), Some(1), "the error, after one other message");
        assert_eq!(StatusItem::verdict(state), "FAIL 1/3");
        assert_eq!(state.backend_name(), "verilator @ script");
    });
    let events = project.drain_events();
    assert!(events.contains(&EdaEvent::UvmLogAppended(mismatch(2))), "{events:?}");
    assert!(events.iter().any(|event| matches!(event, EdaEvent::SimCompleted(_))), "{events:?}");
    assert!(events.contains(&EdaEvent::JumpToTime(700_000)), "{events:?}");
}

#[gpui::test]
fn the_fallback_engine_runs_the_same_seeds(cx: &mut TestAppContext) {
    let project = Project::open(cx, Script { refuse_verilator: true, ..Script::default() });
    project.state.update(cx, |state, cx| state.run_seeds(vec![1, 3], cx));
    project.wait(cx, |state| !state.is_busy());
    project.state.update(cx, |state, cx| {
        assert!(matches!(state.run_state(), RunState::Failed(_)), "{:?}", state.run_state());
        assert_eq!(state.fallback().unwrap().engine, SimEngine::Icarus);
        state.accept_fallback(cx);
        assert!(state.fallback().is_none());
    });
    project.wait(cx, |state| !state.is_busy());
    project.state.read_with(cx, |state, _| {
        let RunState::Done(summary) = state.run_state() else {
            panic!("{:?}", state.run_state());
        };
        assert_eq!(summary.engine, SimEngine::Icarus);
        let seeds: Vec<_> = summary.seeds.iter().map(|seed| seed.seed).collect();
        assert_eq!(seeds, [1, 3]);
    });
}

#[gpui::test]
fn results_are_remembered_by_testbench_until_a_source_changes(cx: &mut TestAppContext) {
    let project = Project::open(cx, Script::default());
    let outcome = |cx: &mut TestAppContext, name: &str| {
        project.state.read_with(cx, |state, _| state.outcome(name))
    };
    assert_eq!(outcome(cx, "tb"), None);
    project.state.update(cx, |state, cx| state.run_sweep(cx));
    project.wait(cx, |state| !state.is_busy());
    let failed = Outcome { passed: 2, failed: 1, is_current: true };
    assert_eq!(outcome(cx, "tb"), Some(failed));

    // Another testbench runs next to the one of the manifest, which stays the usual one.
    std::fs::write(project.path("tb_2.sv"), TESTBENCH.replace("tb;", "tb_2;")).unwrap();
    let manifest = MANIFEST.replace("[\"tb.sv\"]", "[\"tb.sv\", \"tb_2.sv\"]");
    std::fs::write(project.path("ide.toml"), manifest).unwrap();
    project.wait(cx, |state| state.index().defines("tb_2"));
    assert_eq!(outcome(cx, "tb"), Some(failed), "the new file changes nothing for tb");
    project.state.update(cx, |state, cx| {
        assert_eq!(state.index().tops(), ["tb", "tb_2"]);
        state.set_seed(3, cx);
        state.run_testbench("tb_2".into(), cx);
        assert_eq!((state.run_name(), state.default_run()), (Some("tb_2"), Some("tb")));
    });
    project.wait(cx, |state| !state.is_busy());
    let passed = Outcome { passed: 1, failed: 0, is_current: true };
    assert_eq!(outcome(cx, "tb_2"), Some(passed));
    std::fs::write(project.path("tb.sv"), format!("{TESTBENCH}// changed\n")).unwrap();
    project.state.update(cx, |state, cx| state.reload(cx));
    project.wait(cx, |state| state.outcome("tb").is_some_and(|outcome| !outcome.is_current));
    project.state.read_with(cx, |state, _| {
        assert_eq!(state.graph().unwrap().manifest.project.top, "tb");
        assert_eq!(state.selected_seed(), Some(3));
    });
}

#[gpui::test]
fn problems_of_the_linter_and_the_manifest_are_kept_apart(cx: &mut TestAppContext) {
    let project = Project::open(cx, Script::default());
    project.state.update(cx, |state, cx| state.lint(None, cx));
    project.wait(cx, |state| !state.is_linting());
    let codes = |cx: &mut TestAppContext| {
        project.state.read_with(cx, |state, _| {
            state.diagnostics().iter().map(|problem| problem.tool).collect::<Vec<_>>()
        })
    };
    assert_eq!(codes(cx), [ToolKind::Verilator]);
    let linted = project.state.read_with(cx, |state, _| state.lint_outcome());
    assert_eq!(linted, Some(LintOutcome { errors: 0, warnings: 1, is_current: true }));

    // The project is read again by itself, and a broken manifest does not remove the warning.
    std::fs::write(project.path("ide.toml"), "[project]\nname = 3\n").unwrap();
    project.wait(cx, |state| state.diagnostics().len() == 2);
    assert_eq!(codes(cx), [ToolKind::Manifest, ToolKind::Verilator]);
    assert!(project.state.read_with(cx, |state, _| state.graph().is_some()), "still usable");

    let changed = MANIFEST.replace("1..3", "1..5");
    std::fs::write(project.path("ide.toml"), changed).unwrap();
    project.drain_events();
    project.wait(cx, |state| state.diagnostics().len() == 1);
    assert!(project.drain_events().contains(&EdaEvent::ManifestReloaded));
}

fn scroll(cx: &mut VisualTestContext, position: Point<Pixels>, lines: f32) {
    let delta = ScrollDelta::Lines(point(0., lines));
    cx.simulate_event(ScrollEvent { position, delta, ..ScrollEvent::default() });
}

#[gpui::test]
fn the_wheel_zooms_around_the_mouse(cx: &mut TestAppContext) {
    let project = Project::new(cx);
    let (panel, cx) = project.show_wave(cx);
    assert!(!panel.read_with(cx, |panel, _| panel.is_reading()), "everything is on display");
    let area = panel.read_with(cx, |panel, _| panel.lanes());
    assert_eq!(area.size.width, px(1_000.), "one pixel per nanosecond");
    assert_eq!(panel.read_with(cx, |panel, _| panel.visible_time()), (0., 1_000.));

    let position = area.origin + point(px(300.), px(40.));
    let time_there = |cx: &mut VisualTestContext| {
        let (start, end) = panel.read_with(cx, |panel, _| panel.visible_time());
        start + 0.3 * (end - start)
    };
    for lines in [3., 3., -1., 6.] {
        scroll(cx, position, lines);
        assert!((time_there(cx) - 300.).abs() < 1e-6, "{}", time_there(cx));
    }
    let (start, end) = panel.read_with(cx, |panel, _| panel.visible_time());
    assert!(end - start < 200., "{start} {end}");

    scroll(cx, position, -100.);
    assert_eq!(panel.read_with(cx, |panel, _| panel.visible_time()), (0., 1_000.));
}

#[gpui::test]
fn a_narrow_panel_keeps_room_for_the_waves(cx: &mut TestAppContext) {
    let project = Project::new(cx);
    let (panel, cx) = project.show_wave(cx);
    cx.simulate_resize(size(px(400.), px(400.)));
    cx.run_until_parked();
    let lanes = panel.read_with(cx, |panel, _| panel.lanes());
    assert_eq!(lanes.size.width, px(177.), "45 % without the divider");

    // The columns are smaller than their usual width, but the divider still follows the mouse.
    let none = Modifiers::none();
    let divider = lanes.origin + point(px(-2.), px(40.));
    let target = divider - point(px(12.), px(0.));
    cx.simulate_mouse_down(divider, MouseButton::Left, none);
    cx.simulate_mouse_move(target, MouseButton::Left, none);
    cx.simulate_mouse_up(target, MouseButton::Left, none);
    assert_eq!(panel.read_with(cx, |panel, _| panel.lanes()).left(), target.x);
}

#[gpui::test]
fn dragging_with_the_middle_button_moves_the_view(cx: &mut TestAppContext) {
    let project = Project::new(cx);
    let (panel, cx) = project.show_wave(cx);
    panel.update(cx, |panel, cx| panel.show_time(200., 300., cx));
    cx.run_until_parked();
    let origin = panel.read_with(cx, |panel, _| panel.lanes()).origin;
    let none = Modifiers::none();

    cx.simulate_mouse_down(origin + point(px(500.), px(40.)), MouseButton::Middle, none);
    // Out of the lanes: a drag does not end at their border.
    cx.simulate_mouse_move(origin + point(px(700.), px(-60.)), MouseButton::Middle, none);
    assert_eq!(panel.read_with(cx, |panel, _| panel.visible_time()), (180., 280.));
    cx.simulate_mouse_up(origin + point(px(700.), px(-60.)), MouseButton::Middle, none);
    cx.simulate_mouse_move(origin + point(px(100.), px(40.)), None, none);
    assert_eq!(panel.read_with(cx, |panel, _| panel.visible_time()), (180., 280.));
}

#[gpui::test]
fn n_and_p_step_along_the_selected_signal(cx: &mut TestAppContext) {
    let project = Project::new(cx);
    let (panel, cx) = project.show_wave(cx);
    let origin = panel.read_with(cx, |panel, _| panel.lanes()).origin;
    // Rows: tb, clk, dut, count. The click is two pixels away from the falling edge at 205 ns.
    cx.simulate_click(origin + point(px(207.), px(36.)), Modifiers::none());
    assert_eq!(panel.read_with(cx, |panel, _| panel.cursor()), Some(205), "on the edge");
    cx.simulate_keystrokes("n n");
    assert_eq!(panel.read_with(cx, |panel, _| panel.cursor()), Some(215));
    cx.simulate_keystrokes("p");
    assert_eq!(panel.read_with(cx, |panel, _| panel.cursor()), Some(210));

    // Two rows further down is the bus, which changes at rising edges only.
    cx.simulate_keystrokes("down down n");
    assert_eq!(panel.read_with(cx, |panel, _| panel.cursor()), Some(220));

    // The view follows the cursor out of the visible time.
    panel.update(cx, |panel, cx| panel.show_time(100., 200., cx));
    cx.simulate_keystrokes("n");
    let (start, end) = panel.read_with(cx, |panel, _| panel.visible_time());
    assert!(start < 230. && 230. < end && (end - start - 100.).abs() < 1e-6, "{start} {end}");
}

#[gpui::test]
fn letters_typed_into_the_filter_are_not_commands(cx: &mut TestAppContext) {
    let project = Project::new(cx);
    let (panel, cx) = project.show_wave(cx);
    assert_eq!(panel.read_with(cx, |panel, _| panel.row_names()), ["tb", "clk", "dut", "count"]);
    panel.update_in(cx, |panel, window, cx| panel.focus_filter(window, cx));
    cx.simulate_keystrokes("c o u n");
    assert_eq!(panel.read_with(cx, |panel, _| panel.row_names()), ["tb.dut.count"]);
    assert_eq!(panel.read_with(cx, |panel, _| panel.cursor()), None);
    cx.simulate_keystrokes("escape");
    assert_eq!(panel.read_with(cx, |panel, _| panel.row_names()).len(), 4);
}

#[gpui::test]
fn the_waveform_of_another_testbench_opens_its_own_scopes(cx: &mut TestAppContext) {
    let project = Project::new(cx);
    std::fs::write(project.path("other.vcd"), waveform().replace("tb", "tb_2")).unwrap();
    let (panel, cx) = project.show_wave(cx);
    let names = |cx: &mut VisualTestContext| panel.read_with(cx, |panel, _| panel.row_names());
    let load = |cx: &mut VisualTestContext, name: &str| {
        let path = project.path(name);
        project.state.update(cx, |state, cx| state.load_wave(path, cx));
        cx.run_until_parked();
    };
    let origin = panel.read_with(cx, |panel, _| panel.lanes()).origin;
    cx.simulate_click(origin + point(px(207.), px(36.)), Modifiers::none());
    // From the signal to its scope, and then the scope is closed.
    cx.simulate_keystrokes("left left");
    assert_eq!(names(cx), ["tb"]);
    load(cx, "other.vcd");
    assert_eq!(names(cx), ["tb_2", "clk", "dut", "count"]);
    load(cx, "w.vcd");
    assert_eq!(names(cx), ["tb"], "still closed");
}

#[gpui::test]
fn a_right_click_sets_the_radix_and_colour_of_a_signal(cx: &mut TestAppContext) {
    use eda_wave::Radix;

    let project = Project::new(cx);
    let (panel, cx) = project.show_wave(cx);
    let origin = panel.read_with(cx, |panel, _| panel.lanes()).origin;
    // Rows: tb, clk, dut, count. Once in the lanes, once on the name.
    let lane = origin + point(px(300.), px(3.5 * 24.));
    let name = point(px(60.), lane.y);
    let none = Modifiers::none();
    let right_click = |cx: &mut VisualTestContext, position: Point<Pixels>| {
        cx.simulate_mouse_down(position, MouseButton::Right, none);
        cx.simulate_mouse_up(position, MouseButton::Right, none);
        cx.run_until_parked();
    };
    let format = |cx: &mut VisualTestContext| {
        panel.read_with(cx, |panel, _| panel.format_of("tb.dut.count"))
    };
    let is_open = |cx: &mut VisualTestContext| panel.read_with(cx, |panel, _| panel.has_menu());

    right_click(cx, lane);
    assert!(is_open(cx));
    let binary = cx.debug_bounds("wave-radix-Binary").expect("a bus has a radix");
    cx.simulate_click(binary.center(), none);
    assert_eq!(format(cx), (Radix::Binary, None));
    assert!(!is_open(cx), "a choice closes the menu");

    right_click(cx, name);
    let teal = cx.debug_bounds("wave-color-1").expect("colours to choose");
    cx.simulate_click(teal.center(), none);
    assert_eq!(format(cx), (Radix::Binary, Some(1)));

    right_click(cx, name);
    cx.simulate_keystrokes("escape");
    assert!(!is_open(cx), "Escape closes it");
    right_click(cx, lane);
    // In the toolbar, right of the menu.
    cx.simulate_click(point(px(1_300.), px(14.)), none);
    assert!(!is_open(cx), "so does a click elsewhere");

    // A single bit has no radix.
    right_click(cx, origin + point(px(300.), px(1.5 * 24.)));
    assert!(cx.debug_bounds("wave-radix-Binary").is_none());
    assert!(cx.debug_bounds("wave-color-theme").is_some());
    cx.simulate_keystrokes("escape");

    right_click(cx, name);
    let reset = cx.debug_bounds("wave-menu-reset").expect("the format can be reset");
    cx.simulate_click(reset.center(), none);
    assert_eq!(format(cx), (Radix::Hex, None));
}

#[gpui::test]
fn a_double_click_on_a_signal_opens_its_declaration(cx: &mut TestAppContext) {
    let project = Project::open(cx, Script::default());
    let expected = Location::new(
        project.state.read_with(cx, |state, _| state.graph().unwrap().sources[0].path.to_tool()),
        3,
        None,
    );
    let (panel, cx) = project.show_wave(cx);
    let origin = panel.read_with(cx, |panel, _| panel.lanes()).origin;
    // The name of `count`, left of the lanes.
    let position = point(px(60.), origin.y + px(3.5 * 24.));
    project.drain_events();
    for click_count in [1, 2] {
        let button = MouseButton::Left;
        let modifiers = Modifiers::none();
        cx.simulate_event(MouseDownEvent {
            position,
            button,
            modifiers,
            click_count,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent { position, button, modifiers, click_count });
    }
    assert_eq!(project.drain_events(), [EdaEvent::OpenSource(expected)]);
}

#[gpui::test]
fn a_click_on_a_message_goes_to_its_time_and_line(cx: &mut TestAppContext) {
    let project = Project::new(cx);
    let wave = Some(project.path("w.vcd"));
    let manifest = project.path("ide.toml");
    project.state.update(cx, |state, cx| {
        state.set_remote(Some(Arc::new(Script { wave, ..Script::default() })), cx);
        state.open(manifest, cx);
        state.run_sweep(cx);
    });
    project.wait(cx, |state| !state.is_busy() && state.log_seed().is_some());
    let waveform = cx.new(|cx| WaveformPanel::new(project.state.clone(), cx));
    let state = project.state.clone();
    let (log, cx) = cx.add_window_view(|_, cx| UvmLogPanel::new(state, cx));
    cx.simulate_resize(size(px(1_000.), px(300.)));
    cx.run_until_parked();
    assert_eq!(log.read_with(cx, |log, _| log.shown_lines().to_vec()), [0, 1]);
    project.drain_events();

    // The second line below the toolbar.
    cx.simulate_click(point(px(500.), px(28. + 30.)), Modifiers::none());
    assert_eq!(
        project.drain_events(),
        [
            EdaEvent::OpenSource(Location::new("C:/p/scoreboard.sv", 41, None)),
            EdaEvent::JumpToTime(700_000),
        ]
    );
    assert_eq!(waveform.read_with(cx, |waveform, _| waveform.cursor()), Some(700));
    // Close enough to read, with more of what came before.
    assert_eq!(waveform.read_with(cx, |waveform, _| waveform.visible_time()), (540., 780.));

    // Its time leads to the waveform, and so does the button at the end of the toolbar.
    let to_waveform = [EdaEvent::JumpToTime(700_000), EdaEvent::Reveal(crate::View::Waveform)];
    for place in [point(px(138.), px(28. + 30.)), point(px(960.), px(14.))] {
        cx.simulate_click(place, Modifiers::none());
        assert_eq!(project.drain_events(), to_waveform);
    }
}

/// What Yosys writes for `counter`, shortened.
const NETLIST: &str = r#"{ "modules": { "counter": {
  "attributes": { "top": "1" },
  "ports": {
    "clk": { "direction": "input", "bits": [2] },
    "count": { "direction": "output", "bits": [3, 4, 5, 6] }
  },
  "cells": {
    "$add$counter.sv:5$1": {
      "type": "$add",
      "attributes": { "src": "counter.sv:5.37-5.46" },
      "port_directions": { "A": "input", "B": "input", "Y": "output" },
      "connections": { "A": [3, 4, 5, 6], "B": ["1", "0", "0", "0"], "Y": [7, 8, 9, 10] }
    },
    "$procdff$2": {
      "type": "$dff",
      "attributes": { "src": "counter.sv:5.3-5.47" },
      "port_directions": { "CLK": "input", "D": "input", "Q": "output" },
      "connections": { "CLK": [2], "D": [7, 8, 9, 10], "Q": [3, 4, 5, 6] }
    }
  },
  "netnames": {
    "clk": { "hide_name": 0, "bits": [2], "attributes": { "src": "counter.sv:2.16-2.19" } },
    "count": { "hide_name": 0, "bits": [3, 4, 5, 6], "attributes": { "src": "counter.sv:3.22-3.27" } }
  }
} } }"#;

#[gpui::test]
fn the_schematic_shows_the_selected_signal(cx: &mut TestAppContext) {
    let project = Project::new(cx);
    let schematic = cx.new(|cx| SchematicPanel::new(project.state.clone(), cx));
    let (panel, cx) = project.show_wave(cx);
    panel.update_in(cx, |panel, window, cx| window.focus(&panel.focus_handle(cx), cx));
    cx.simulate_keystrokes("down down down down");
    cx.dispatch_action(ShowSchematic);
    assert!(project.drain_events().contains(&EdaEvent::InspectNet("tb.dut.count".into())));
    assert!(schematic.read_with(cx, |schematic, _| schematic.cone().is_none()));
    // As when the extraction has finished.
    let netlist = eda_netlist::Netlist::parse(NETLIST.as_bytes(), str::to_owned).unwrap();
    project.state.update(cx, |state, cx| state.set_netlist(netlist, cx));
    let titles = schematic.read_with(cx, |schematic, _| {
        let cone = schematic.cone().expect("a drawing");
        assert_eq!((cone.net.as_str(), cone.width), ("count", 4));
        cone.nodes.iter().map(|node| node.title.clone()).collect::<Vec<_>>()
    });
    assert_eq!(titles.len(), 3, "register, adder and output: {titles:?}");
}

/// Drawing must not depend on what a signal does.
#[gpui::test]
fn every_kind_of_value_can_be_drawn(cx: &mut TestAppContext) {
    let project = Project::new(cx);
    let mut vcd = String::from(
        "$timescale 1ps $end\n$scope module t $end\n$var wire 1 a a $end\n$var wire 8 b b $end\n\
         $var real 64 c c $end\n$var event 1 d d $end\n$var string 1 e e $end\n$upscope $end\n\
         $enddefinitions $end\n",
    );
    for step in 0..4_000u32 {
        let bit = ["0", "1", "x", "z"][(step % 4) as usize];
        // Dense at first, then wide enough for labels.
        let time = if step < 2_000 { step } else { 2_000 + (step - 2_000) * 97 };
        writeln!(vcd, "#{time}\n{bit}a\nb{bit}{:b} b\nr{step}.5 c\n1d\ns{step} e", step % 128)
            .unwrap();
    }
    std::fs::write(project.path("w.vcd"), vcd).unwrap();
    let (panel, cx) = project.show_wave(cx);
    for (start, end) in [(0., 200_000.), (0., 3_000.), (1_900., 2_100.), (100_000., 100_300.)] {
        panel.update(cx, |panel, cx| panel.show_time(start, end, cx));
        cx.run_until_parked();
        assert!(panel.read_with(cx, |panel, _| panel.last_frame()) > Duration::ZERO);
    }
    for scale in [1.25, 2.] {
        cx.simulate_scale_factor_change(scale);
        cx.run_until_parked();
    }
}

#[gpui::test]
fn a_project_without_toolchain_says_so(cx: &mut TestAppContext) {
    let project = Project::new(cx);
    project.state.update(cx, |state, cx| state.run_sim(cx));
    project.wait(cx, |state| !state.is_busy());
    project.state.read_with(cx, |state, _| {
        let RunState::Failed(error) = state.run_state() else {
            panic!("{:?}", state.run_state());
        };
        assert_eq!(error, "no ide.toml is open");
        let last = state.log().numbers().last().and_then(|number| state.log().line(number));
        assert!(matches!(last.unwrap().content, Content::Problem(_)));
    });
    assert!(Path::new(&project.path("ide.toml")).is_file());
}
