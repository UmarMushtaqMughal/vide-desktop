//! Between the wire types and the types the editor uses.

use crate::paths::VirtualPaths;
use eda_core::{
    BuildKey, CacheOutcome, Diagnostic, EngineEvent, FailReason, Location, LogStream, RunSummary,
    SeedResult, Severity, SimEngine, ToolKind, UvmEvent, UvmSeverity, Verdict,
};
use eda_manifest::{BuildGraph, Profile, Role};
use eda_proto::v1;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

pub(crate) fn design(graph: &BuildGraph, paths: &VirtualPaths, engine: SimEngine) -> v1::Design {
    let manifest = &graph.manifest;
    let flags = match engine {
        SimEngine::Verilator => graph.verilator_flags.iter().chain(&manifest.sim.verilator_flags),
        SimEngine::Icarus => [].iter().chain(&manifest.sim.icarus_flags),
    };
    let libraries = graph.lib_files.iter().chain(&graph.c_sources).chain(&graph.verilator_configs);
    v1::Design {
        top: manifest.project.top.clone(),
        sources: graph
            .sources
            .iter()
            .filter(|source| source.role != Role::Unused)
            .chain(libraries)
            .map(|source| v1::Source {
                path: paths.to_virtual(&source.path),
                testbench: source.role == Role::Tb,
            })
            .collect(),
        incdirs: graph.incdirs.iter().map(|dir| paths.to_virtual(dir)).collect(),
        defines: graph
            .defines
            .iter()
            .map(|(name, value)| v1::Define { name: name.clone(), value: value.clone() })
            .collect(),
        parameters: graph.parameters.clone().into_iter().collect(),
        timescale: graph.timescale.clone(),
        uvm: manifest.uvm.enabled,
        waves: manifest.sim.profile == Profile::DebugWaves,
        flags: flags.cloned().collect(),
        runtime_files: graph.runtime_files.iter().map(|(_, path)| paths.to_virtual(path)).collect(),
    }
}

pub(crate) fn engine(engine: SimEngine) -> v1::Engine {
    match engine {
        SimEngine::Verilator => v1::Engine::Verilator,
        SimEngine::Icarus => v1::Engine::Icarus,
    }
}

/// A commercial simulator is shown like the default engine; which one ran is in the farm's log.
fn local_engine(engine: i32) -> SimEngine {
    match v1::Engine::try_from(engine) {
        Ok(v1::Engine::Icarus) => SimEngine::Icarus,
        _ => SimEngine::Verilator,
    }
}

fn key(bytes: &[u8]) -> BuildKey {
    BuildKey::from_bytes(bytes.try_into().unwrap_or_default())
}

fn location(location: Option<v1::Location>, paths: &VirtualPaths) -> Option<Location> {
    let location = location?;
    Some(Location::new(paths.to_local(&location.path), location.line, location.column))
}

/// What one message from the farm means here. Log chunks become one event per line.
pub(crate) enum Incoming {
    Events(Vec<EngineEvent>),
    Summary(Arc<RunSummary>),
    Failed(String),
}

pub(crate) fn event(event: v1::job_event::Event, paths: &VirtualPaths) -> Incoming {
    use v1::job_event::Event;
    let one = |event| Incoming::Events(vec![event]);
    match event {
        Event::BuildStarted(started) => one(EngineEvent::BuildStarted {
            key: key(&started.key),
            engine: local_engine(started.engine),
        }),
        Event::Cache(cache) => {
            let outcome = if cache.hit { CacheOutcome::Hit } else { CacheOutcome::Miss };
            one(EngineEvent::Cache { key: key(&cache.key), outcome })
        }
        Event::Progress(progress) => {
            one(EngineEvent::CompileProgress { done: progress.done, total: progress.total })
        }
        Event::Log(chunk) => {
            let stream = if chunk.stderr { LogStream::Stderr } else { LogStream::Stdout };
            let line = |line| EngineEvent::Log { seed: chunk.seed, stream, line };
            Incoming::Events(chunk.lines.into_iter().map(line).collect())
        }
        Event::Diagnostic(found) => {
            let severity = match found.severity() {
                v1::Severity::Info => Severity::Info,
                v1::Severity::Warning => Severity::Warning,
                _ => Severity::Error,
            };
            one(EngineEvent::Diagnostic(Diagnostic {
                severity,
                tool: ToolKind::Simulation,
                code: found.code,
                message: found.message,
                location: location(found.location, paths),
                related: Vec::new(),
            }))
        }
        Event::Fallback(fallback) => one(EngineEvent::FallbackAvailable {
            engine: local_engine(fallback.engine),
            reason: fallback.reason,
        }),
        Event::SeedStarted(started) => one(EngineEvent::SeedStarted { seed: started.seed }),
        Event::Uvm(found) => {
            let severity = match found.severity() {
                v1::Severity::Warning => UvmSeverity::Warning,
                v1::Severity::Error => UvmSeverity::Error,
                v1::Severity::Fatal => UvmSeverity::Fatal,
                _ => UvmSeverity::Info,
            };
            let place = location(found.location, paths);
            one(EngineEvent::Uvm {
                seed: found.seed,
                event: UvmEvent {
                    severity,
                    line: place.as_ref().map(|place| place.line),
                    file: place.map(|place| place.file),
                    time_ps: found.time_ps,
                    component: found.component,
                    context: found.context,
                    id: found.id,
                    message: found.message,
                },
            })
        }
        Event::SeedFinished(done) => one(EngineEvent::SeedFinished {
            result: seed(done.result.unwrap_or_default()),
            finished: done.finished,
            total: done.total,
        }),
        Event::Built(_) => Incoming::Events(Vec::new()),
        Event::Summary(done) => Incoming::Summary(Arc::new(RunSummary {
            run_id: done.run_id,
            engine: local_engine(done.engine),
            key: key(&done.key),
            cache: if done.cache_hit { CacheOutcome::Hit } else { CacheOutcome::Miss },
            test: None,
            seeds: done.seeds.into_iter().map(seed).collect(),
            build_time: Duration::from_millis(done.build_ms),
            total_time: Duration::from_millis(done.total_ms),
        })),
        Event::Failed(failed) => Incoming::Failed(failed.message),
    }
}

/// Marks a waveform that is on the farm.
pub(crate) const REMOTE_WAVE: &str = "remote:";

fn seed(result: v1::SeedResult) -> SeedResult {
    let verdict = if result.passed {
        Verdict::Pass
    } else {
        Verdict::Fail(result.reasons.into_iter().map(FailReason::Remote).collect())
    };
    let wave = (!result.wave_id.is_empty())
        .then(|| PathBuf::from(format!("{REMOTE_WAVE}{}", result.wave_id)));
    SeedResult {
        seed: result.seed,
        verdict,
        uvm_warnings: result.uvm_warnings,
        uvm_errors: result.uvm_errors,
        uvm_fatals: result.uvm_fatals,
        duration: Duration::from_millis(result.duration_ms),
        run_dir: PathBuf::new(),
        log: PathBuf::new(),
        wave,
    }
}
