//! Runs the real tools. Needs `toolchains/`; start with
//! `cargo test -p eda_sim --test engine --release -- --ignored`.

use eda_core::{
    CacheOutcome, EngineEvent, EventSink, FailReason, RunSummary, Severity, SimEngine, Verdict,
};
use eda_manifest::{BuildGraph, FactsCache};
use eda_sim::{Backend, LocalBackend, SimError, SimRequest};
use eda_toolchain::{Toolchain, Verify};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn backend() -> LocalBackend {
    let toolchain = Toolchain::open(&repository().join("toolchains"), Verify::Cached).unwrap();
    LocalBackend::new(Arc::new(toolchain))
}

struct Project {
    dir: PathBuf,
    _temporary: tempfile::TempDir,
    backend: LocalBackend,
    events: Arc<Mutex<Vec<EngineEvent>>>,
}

impl Project {
    fn new(folder: &str, files: &[(&str, &str)]) -> Self {
        let temporary = tempfile::tempdir().unwrap();
        let dir = temporary.path().join(folder);
        let project =
            Self { dir, _temporary: temporary, backend: backend(), events: Arc::default() };
        for (path, text) in files {
            project.write(path, text);
        }
        project
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn graph(&self) -> Arc<BuildGraph> {
        let home = self.backend.toolchain().uvm_home();
        let facts = FactsCache::default();
        Arc::new(BuildGraph::resolve(&self.dir.join("ide.toml"), Some(home), &facts).unwrap())
    }

    fn sink(&self) -> EventSink {
        let events = self.events.clone();
        Arc::new(move |event| events.lock().unwrap().push(event))
    }

    async fn run(&self, request: SimRequest) -> Result<Arc<RunSummary>, SimError> {
        self.events.lock().unwrap().clear();
        self.backend.simulate(self.graph(), request, self.sink(), CancellationToken::new()).await
    }

    async fn seeds(&self, engine: SimEngine, seeds: &[u32]) -> Arc<RunSummary> {
        let request =
            SimRequest { engine: Some(engine), seeds: seeds.to_vec(), ..SimRequest::default() };
        match self.run(request).await {
            Ok(summary) => summary,
            Err(SimError::Build { log, .. }) => {
                let text = std::fs::read_to_string(log).unwrap();
                let tail: Vec<_> = text.lines().rev().take(25).collect();
                panic!("build failed, last lines first:\n{}", tail.join("\n"));
            }
            Err(error) => panic!("{error}"),
        }
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        // The cache of a workspace with spaces or a long path lives outside of it.
        if let Ok(cache) = eda_sim::BuildCache::open(&self.graph())
            && !cache.dir().starts_with(&self.dir)
        {
            let _ = std::fs::remove_dir_all(cache.dir());
        }
    }
}

fn log(summary: &RunSummary, index: usize) -> String {
    // The first line is the command, which names the seed and the directory.
    let text = std::fs::read_to_string(&summary.seeds[index].log).unwrap();
    text.split_once('\n').unwrap().1.to_owned()
}

fn manifest(rest: &str) -> String {
    format!("[project]\nname = 'test'\ntop = 'tb'\n{rest}")
}

const DRAWS: &str = r#"
`timescale 1ns/1ps
module tb;
  int early = $urandom;
  initial begin
    #1 $display("draw %08h", $urandom);
    if ($test$plusargs("shout")) $display("shouted");
    #1 $finish;
  end
endmodule
"#;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the toolchain"]
async fn a_workspace_path_with_spaces_builds_caches_and_seeds() {
    let project = Project::new(
        "my rtl project",
        &[
            ("ide.toml", &manifest("[sources]\ntb = ['tests dir/tb.sv']\n")),
            ("tests dir/tb.sv", DRAWS),
        ],
    );
    let first = project.seeds(SimEngine::Verilator, &[1, 2, 3]).await;
    assert_eq!(first.cache, CacheOutcome::Miss);
    assert_eq!(first.passed(), 3);
    assert_ne!(log(&first, 0), log(&first, 1), "seeds must differ");
    assert_ne!(log(&first, 1), log(&first, 2), "seeds must differ");

    let mut again = SimRequest { seeds: vec![1], ..SimRequest::default() };
    again.plusargs.push("+shout".into());
    let second = project.run(again).await.unwrap();
    assert_eq!(second.cache, CacheOutcome::Hit, "a plusarg must not rebuild");
    assert!(log(&second, 0).contains("shouted"));
    let draw =
        |text: String| text.lines().find(|line| line.starts_with("draw")).unwrap().to_owned();
    assert_eq!(draw(log(&first, 0)), draw(log(&second, 0)), "a seed must reproduce");

    project.write("tests dir/tb.sv", &DRAWS.replace("#1 $finish", "#2 $finish"));
    assert_eq!(project.seeds(SimEngine::Verilator, &[1]).await.cache, CacheOutcome::Miss);
    project.write("tests dir/tb.sv", DRAWS);
    assert_eq!(project.seeds(SimEngine::Verilator, &[1]).await.cache, CacheOutcome::Hit);

    let icarus = project.seeds(SimEngine::Icarus, &[1, 2, 3]).await;
    assert_eq!(icarus.passed(), 3);
    assert_ne!(log(&icarus, 0), log(&icarus, 1), "seeds must differ on Icarus too");
    let repeated = project.seeds(SimEngine::Icarus, &[2]).await;
    assert_eq!(draw(log(&icarus, 1)), draw(log(&repeated, 0)));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the toolchain"]
async fn a_cancelled_endless_run_keeps_its_waveform() {
    let endless = "`timescale 1ns/1ps\nmodule tb;\n  logic clk = 0;\n  int n = 0;\n  \
                   always #5 clk = ~clk;\n  always @(posedge clk) n++;\nendmodule\n";
    let project = Project::new(
        "endless",
        &[("ide.toml", &manifest("[sources]\ntb = ['tb.sv']\n")), ("tb.sv", endless)],
    );
    let cancel = CancellationToken::new();
    let events = project.events.clone();
    let trigger = cancel.clone();
    tokio::spawn(async move {
        let started = |event: &EngineEvent| matches!(event, EngineEvent::SeedStarted { .. });
        while !events.lock().unwrap().iter().any(started) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        trigger.cancel();
    });
    let request = SimRequest::default();
    let summary =
        project.backend.simulate(project.graph(), request, project.sink(), cancel).await.unwrap();
    let result = &summary.seeds[0];
    assert_eq!(result.verdict, Verdict::Fail(vec![FailReason::Cancelled]));
    assert!(result.duration < Duration::from_secs(5), "{:?}", result.duration);
    let wave = wellen::simple::read(result.wave.as_ref().unwrap()).unwrap();
    assert!(wave.time_table().len() > 1000, "{} time steps", wave.time_table().len());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the toolchain"]
async fn a_run_over_its_time_limit_is_stopped() {
    let stuck =
        "module tb;\n  bit a;\n  initial begin $display(\"stuck\"); while (!a) ; end\nendmodule\n";
    let project = Project::new(
        "stuck",
        &[
            ("ide.toml", &manifest("[sources]\ntb = ['tb.sv']\n[sim]\ntimeout_secs = 1\n")),
            ("tb.sv", stuck),
        ],
    );
    let started = Instant::now();
    let summary = project.seeds(SimEngine::Icarus, &[1]).await;
    assert_eq!(summary.seeds[0].verdict, Verdict::Fail(vec![FailReason::Timeout]));
    assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the toolchain"]
async fn defines_headers_and_runtime_files_reach_both_engines() {
    let source = r#"
`include "sizes.svh"
module tb;
  logic [7:0] rom [4];
  initial begin
    $readmemh(`ROM_FILE, rom);
    #1;
    if (rom[2] !== 8'hC3) $error("rom[2] is %h", rom[2]);
    if (`WIDTH + `SCALE !== 24) $error("wrong width");
`ifndef PLAIN_FLAG
    $error("PLAIN_FLAG is missing");
`endif
    $display("checked");
    $finish;
  end
endmodule
"#;
    let project = Project::new(
        "defines",
        &[
            (
                "ide.toml",
                &manifest(
                    "[sources]\ntb = ['tb/list.f']\ndefines = { PLAIN_FLAG = true, SCALE = 8 }\n\
                     [sim]\nruntime_files = ['data dir/*.hex']\n",
                ),
            ),
            (
                "tb/list.f",
                "+incdir+\"tb/inc dir\"\n\"+define+ROM_FILE=\\\"data dir/rom.hex\\\"\"\ntb\\tb.sv\n",
            ),
            ("tb/tb.sv", source),
            ("tb/inc dir/sizes.svh", "`define WIDTH 16\n"),
            ("data dir/rom.hex", "00 11 C3 FF\n"),
        ],
    );
    for engine in [SimEngine::Verilator, SimEngine::Icarus] {
        let summary = project.seeds(engine, &[1]).await;
        assert_eq!(summary.passed(), 1, "{engine}: {}", log(&summary, 0));
        assert!(log(&summary, 0).contains("checked"));
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the toolchain"]
async fn a_failing_testbench_fails_on_both_engines() {
    let source = "module tb;\n  initial begin\n    #1;\n    if ($test$plusargs(\"stop\")) $stop;\n    \
                  $error(\"bad\");\n    #1 $finish;\n  end\nendmodule\n";
    let project = Project::new(
        "failing",
        &[("ide.toml", &manifest("[sources]\ntb = ['tb.sv']\n")), ("tb.sv", source)],
    );
    for engine in [SimEngine::Verilator, SimEngine::Icarus] {
        for plusarg in ["+none", "+stop"] {
            let request = SimRequest {
                engine: Some(engine),
                plusargs: vec![plusarg.into()],
                ..SimRequest::default()
            };
            let summary = project.run(request).await.unwrap();
            assert_eq!(summary.failed(), 1, "{engine} {plusarg}: {}", log(&summary, 0));
        }
    }
    let summary = project.seeds(SimEngine::Verilator, &[1]).await;
    assert!(summary.seeds[0].wave.is_some());
    let events = project.events.lock().unwrap();
    let located = events.iter().any(|event| match event {
        EngineEvent::Diagnostic(diagnostic) => {
            diagnostic.severity == Severity::Error
                && diagnostic
                    .location
                    .as_ref()
                    .is_some_and(|l| l.file.ends_with("/failing/tb.sv") && l.line == 5)
        }
        _ => false,
    });
    assert!(located, "{events:#?}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the toolchain"]
async fn a_verilator_limitation_offers_icarus() {
    let source = "module tb;\n  wire a, b;\n  reg r = 1;\n  assign a = r;\n  tran link (a, b);\n  \
                  initial begin #1 if (b !== 1) $error(\"open\"); $finish; end\nendmodule\n";
    let project = Project::new(
        "tran",
        &[("ide.toml", &manifest("[sources]\ntb = ['tb.sv']\n")), ("tb.sv", source)],
    );
    let error = project.run(SimRequest::default()).await.unwrap_err();
    assert!(matches!(&error, SimError::Build { log, .. } if log.metadata().unwrap().len() > 100));
    let offered = project.events.lock().unwrap().iter().any(|event| {
        matches!(event, EngineEvent::FallbackAvailable { engine: SimEngine::Icarus, .. })
    });
    assert!(offered);
    assert_eq!(project.seeds(SimEngine::Icarus, &[1]).await.passed(), 1);

    project.write("tb.sv", "module tb;\n  initial $display(\"x\") $finish;\nendmodule\n");
    assert!(project.run(SimRequest::default()).await.is_err());
    let events = project.events.lock().unwrap();
    let offered = |event: &EngineEvent| matches!(event, EngineEvent::FallbackAvailable { .. });
    assert!(!events.iter().any(offered), "a syntax error is not a limitation");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the toolchain"]
async fn a_design_without_a_testbench_gets_a_driver() {
    let source = "module tb (input logic clk_i, input logic rst_ni, input logic [7:0] step,\n\
                  output logic [7:0] n);\n  always_ff @(posedge clk_i or negedge rst_ni)\n    \
                  if (!rst_ni) n <= #1 8'd0; else n <= #1 n + 8'd1 + step;\nendmodule\n";
    let project = Project::new(
        "driver",
        &[
            (
                "ide.toml",
                &manifest(
                    "[sources]\nrtl = ['dut.sv']\n[harness]\nmax_cycles = 50\nreset_cycles = 4\n",
                ),
            ),
            ("dut.sv", source),
        ],
    );
    let summary = project.seeds(SimEngine::Verilator, &[1]).await;
    assert_eq!(summary.passed(), 1, "{}", log(&summary, 0));
    let mut wave = wellen::simple::read(summary.seeds[0].wave.as_ref().unwrap()).unwrap();
    let hierarchy = wave.hierarchy();
    let var = hierarchy.all_vars().find(|&var| hierarchy[var].name(hierarchy) == "n").unwrap();
    let signal = hierarchy[var].signal_ref();
    wave.load_signals(&[signal]);
    let last = wave.get_signal(signal).unwrap().iter_changes().last().unwrap().1;
    // Reset covers the first 4 of 50 rising edges.
    assert_eq!(last.to_bit_string().unwrap(), format!("{:08b}", 46));

    let error = project
        .run(SimRequest { engine: Some(SimEngine::Icarus), ..SimRequest::default() })
        .await
        .unwrap_err();
    assert!(matches!(error, SimError::Unsupported(_)));
}
