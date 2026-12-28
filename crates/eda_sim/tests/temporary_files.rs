//! Runs both engines. Needs `toolchains/`; start with
//! `cargo test -p eda_sim --test temporary_files --release -- --ignored`.
//!
//! This is a program of its own because it changes environment variables.

use eda_core::SimEngine;
use eda_manifest::{BuildGraph, FactsCache};
use eda_sim::{Backend, LocalBackend, SimRequest};
use eda_toolchain::{Toolchain, Verify};
use std::path::Path;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

const TESTBENCH: &str =
    "module tb;\n  bit a;\n  initial #1 a = 1;\n  initial #2 $finish;\nendmodule\n";
const MANIFEST: &str = "[project]\nname='t'\ntop='tb'\n[sources]\ntb=['tb.sv']\n";

/// The waveform writer of both engines makes temporary files. In a common folder, runs that start at
/// the same time take each other's: with 24 at once, it was one in eight.
#[test]
#[ignore = "needs the toolchain"]
fn a_run_does_not_use_the_common_folder_for_temporary_files() {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let toolchain = Toolchain::open(&repository.join("toolchains"), Verify::Cached).unwrap();
    let backend = LocalBackend::new(Arc::new(toolchain));
    let project = tempfile::tempdir().unwrap();
    let manifest = project.path().join("ide.toml");
    std::fs::write(&manifest, MANIFEST).unwrap();
    std::fs::write(project.path().join("tb.sv"), TESTBENCH).unwrap();

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let run = |engine, seed| {
        let graph = BuildGraph::resolve(&manifest, None, &FactsCache::default()).unwrap();
        let request =
            SimRequest { engine: Some(engine), seeds: vec![seed], ..SimRequest::default() };
        let cancel = CancellationToken::new();
        let simulation = backend.simulate(Arc::new(graph), request, Arc::new(|_| {}), cancel);
        let summary = runtime.block_on(simulation).unwrap();
        let result = &summary.seeds[0];
        let log = std::fs::read_to_string(&result.log).unwrap_or_default();
        assert!(result.verdict.passed(), "{engine:?}: {:?}\n{log}", result.verdict);
        assert!(result.wave.is_some(), "{engine:?}: there is no waveform");
    };
    const ENGINES: [SimEngine; 2] = [SimEngine::Verilator, SimEngine::Icarus];
    ENGINES.into_iter().for_each(|engine| run(engine, 1));
    // The compilers need such a folder. What they built must do without.
    let missing = project.path().join("missing");
    // SAFETY: nothing else runs in this program.
    unsafe {
        std::env::set_var("TEMP", &missing);
        std::env::set_var("TMP", &missing);
    }
    ENGINES.into_iter().for_each(|engine| run(engine, 2));
}
