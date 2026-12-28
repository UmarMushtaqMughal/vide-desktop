use crate::backend::{Backend, LintReport, SimError, SimRequest};
use crate::cache::{BuildCache, Entry, FinishedBuild, Stage};
use crate::diagnostics::{ClangParser, DiagnosticParser, IcarusParser, VerilatorParser};
use crate::harness::Ports;
use crate::run::SeedRun;
use crate::verilator::Scope;
use crate::{icarus, verilator};
use eda_core::{
    BuildKey, CacheOutcome, Diagnostic, EngineEvent, EventSink, RunSummary, Severity, SimEngine,
    ToolKind,
};
use eda_manifest::{BuildGraph, KeyInputs};
use eda_toolchain::{ExitCause, ToolCommand, Toolchain};
use futures::future::BoxFuture;
use futures::{FutureExt, StreamExt};
use std::io::{self, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use tokio_util::sync::CancellationToken;

const BUILD_LOG: &str = "build.log";

/// Runs everything on this machine with the bundled tools.
#[derive(Clone)]
pub struct LocalBackend {
    toolchain: Arc<Toolchain>,
}

impl LocalBackend {
    pub fn new(toolchain: Arc<Toolchain>) -> Self {
        Self { toolchain }
    }

    pub fn toolchain(&self) -> &Arc<Toolchain> {
        &self.toolchain
    }

    pub fn key(&self, graph: &BuildGraph, engine: SimEngine) -> BuildKey {
        let (flags, harness) = match engine {
            SimEngine::Verilator => {
                (verilator::flags(graph), verilator::harness_text(graph, &self.toolchain))
            }
            SimEngine::Icarus => (icarus::flags(graph), crate::harness::icarus_probe(graph)),
        };
        graph.build_key(&KeyInputs {
            toolchain: self.toolchain.hash(),
            engine,
            flags: &flags,
            harness: harness.as_bytes(),
        })
    }

    async fn run_lint(
        &self,
        graph: &BuildGraph,
        sink: &EventSink,
        cancel: &CancellationToken,
    ) -> Result<LintReport, SimError> {
        let started = Instant::now();
        let dir = graph.cache_dir().join("lint");
        std::fs::create_dir_all(&dir)?;
        // Elaborating UVM alone takes over ten seconds, so with UVM the quick check covers the
        // RTL. The testbench is checked by every build.
        let has_rtl = graph.rtl().next().is_some();
        let scope =
            if graph.manifest.uvm.enabled && has_rtl { Scope::RtlOnly } else { Scope::Everything };
        let (command, mut parsers): (_, Parsers) = match graph.manifest.sim.engine {
            SimEngine::Verilator => (
                verilator::lint(graph, &self.toolchain, &dir, scope)?,
                vec![Box::new(VerilatorParser::default())],
            ),
            SimEngine::Icarus => {
                (icarus::lint(graph, &self.toolchain, &dir)?, vec![Box::new(IcarusParser)])
            }
        };
        let mut output = Output::new(sink, None);
        let exit = command.run(cancel, None, |_, line| output.line(line, &mut parsers)).await?;
        output.finish(&mut parsers);
        if exit.cause == ExitCause::Cancelled {
            return Err(SimError::Cancelled);
        }
        Ok(LintReport { diagnostics: output.diagnostics, seconds: started.elapsed().as_secs_f64() })
    }

    /// Returns the cached executable for this configuration, building it when there is none.
    pub async fn build(
        &self,
        graph: &BuildGraph,
        engine: SimEngine,
        sink: &EventSink,
        cancel: &CancellationToken,
    ) -> Result<(Entry, CacheOutcome), SimError> {
        if engine == SimEngine::Icarus
            && let Some(obstacle) = icarus::obstacle(graph)
        {
            return Err(SimError::Unsupported(obstacle.into()));
        }
        let cache = BuildCache::open(graph)?;
        let key = self.key(graph, engine);
        sink(EngineEvent::BuildStarted { key, engine });
        if let Some(entry) = cache.lookup(&key) {
            sink(EngineEvent::Cache { key, outcome: CacheOutcome::Hit });
            for diagnostic in &entry.diagnostics {
                sink(EngineEvent::Diagnostic(diagnostic.clone()));
            }
            return Ok((entry, CacheOutcome::Hit));
        }
        sink(EngineEvent::Cache { key, outcome: CacheOutcome::Miss });

        let started = Instant::now();
        let stage = cache.stage()?;
        let log = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(stage.dir().join(BUILD_LOG))?;
        let mut output = Output::new(sink, Some(io::BufWriter::new(log)));
        let program = match engine {
            SimEngine::Verilator => {
                self.verilate(graph, &cache, &stage, &mut output, cancel).await?;
                verilator::PROGRAM
            }
            SimEngine::Icarus => {
                let command = icarus::build(graph, &self.toolchain, &stage)?;
                let parsers: Parsers = vec![Box::new(IcarusParser)];
                output.run(command, parsers, engine, graph, cancel).await?;
                icarus::PROGRAM
            }
        };
        let build = FinishedBuild {
            key,
            engine,
            profile: graph.manifest.sim.profile.to_string(),
            program,
            build_time: started.elapsed(),
            diagnostics: output.close()?,
        };
        Ok((cache.commit(stage, build)?, CacheOutcome::Miss))
    }

    async fn verilate(
        &self,
        graph: &BuildGraph,
        cache: &BuildCache,
        stage: &Stage,
        output: &mut Output<'_>,
        cancel: &CancellationToken,
    ) -> Result<(), SimError> {
        let engine = SimEngine::Verilator;
        verilator::prepare(graph, &self.toolchain, stage)?;
        let parsers =
            || -> Parsers { vec![Box::new(VerilatorParser::default()), Box::new(ClangParser)] };
        let ports = if graph.has_testbench {
            None
        } else {
            let command = verilator::describe(graph, &self.toolchain, stage);
            output.run(command, parsers(), engine, graph, cancel).await?;
            // The build reports the same warnings again.
            output.diagnostics.clear();
            let tree = std::fs::read(stage.dir().join("json/Vtop.tree.json"))?;
            let tree = serde_json::from_slice(&tree).map_err(io::Error::from)?;
            let ports = Ports::from_tree(&tree, &graph.manifest.harness)
                .map_err(|problem| SimError::Unsupported(format!("`[harness]`: {problem}")))?;
            Some(ports)
        };
        let jobs = compiler_jobs();
        let command = verilator::build(graph, &self.toolchain, cache, stage, ports.as_ref(), jobs)?;
        output.count_units_in = Some(stage.dir().to_path_buf());
        output.run(command, parsers(), engine, graph, cancel).await
    }

    async fn run_simulation(
        &self,
        graph: &BuildGraph,
        mut request: SimRequest,
        sink: &EventSink,
        cancel: &CancellationToken,
    ) -> Result<Arc<RunSummary>, SimError> {
        let started = Instant::now();
        let engine = request.engine.unwrap_or(graph.manifest.sim.engine);
        let (entry, cache) = self.build(graph, engine, sink, cancel).await?;
        let build_time = started.elapsed();

        let mut seeds = std::mem::take(&mut request.seeds);
        if seeds.is_empty() {
            seeds.extend(graph.manifest.regression.seeds.0.first());
        }
        seeds.sort_unstable();
        seeds.dedup();
        let configured = [request.jobs, graph.manifest.regression.jobs];
        let jobs = configured.into_iter().find(|&jobs| jobs > 0).unwrap_or_else(default_seed_jobs);

        let (run_id, run_dir) = new_run_dir(&graph.cache_dir().join("runs"))?;
        let total = seeds.len() as u32;
        let verbose = total == 1;
        let (request, entry) = (&request, &entry);
        let mut running = futures::stream::iter(seeds)
            .map(|seed| {
                let run = SeedRun {
                    toolchain: &self.toolchain,
                    graph,
                    entry,
                    request,
                    dir: run_dir.join(format!("seed_{seed}")),
                    seed,
                    verbose,
                };
                run.run(sink, cancel)
            })
            .buffer_unordered(jobs);
        let mut results = Vec::with_capacity(total as usize);
        while let Some(result) = running.next().await {
            let finished = results.len() as u32 + 1;
            sink(EngineEvent::SeedFinished { result: result.clone(), finished, total });
            results.push(result);
        }
        results.sort_by_key(|result| result.seed);

        let uvm = &graph.manifest.uvm;
        let summary = Arc::new(RunSummary {
            run_id,
            engine,
            key: entry.key,
            cache,
            test: uvm.enabled.then(|| request.test.clone().or_else(|| uvm.test.clone())).flatten(),
            seeds: results,
            build_time,
            total_time: started.elapsed(),
        });
        let text = serde_json::to_vec_pretty(&*summary).map_err(io::Error::from)?;
        std::fs::write(run_dir.join("summary.json"), text)?;
        sink(EngineEvent::Done(summary.clone()));
        Ok(summary)
    }
}

impl Backend for LocalBackend {
    fn name(&self) -> String {
        "local".into()
    }

    fn lint(
        &self,
        graph: Arc<BuildGraph>,
        sink: EventSink,
        cancel: CancellationToken,
    ) -> BoxFuture<'_, Result<LintReport, SimError>> {
        async move {
            has_sources(&graph)?;
            self.run_lint(&graph, &sink, &cancel).await
        }
        .boxed()
    }

    fn simulate(
        &self,
        graph: Arc<BuildGraph>,
        request: SimRequest,
        sink: EventSink,
        cancel: CancellationToken,
    ) -> BoxFuture<'_, Result<Arc<RunSummary>, SimError>> {
        async move {
            has_sources(&graph)?;
            self.run_simulation(&graph, request, &sink, &cancel).await
        }
        .boxed()
    }
}

fn has_sources(graph: &BuildGraph) -> Result<(), SimError> {
    if graph.sources.is_empty() { Err(SimError::NoSources) } else { Ok(()) }
}

type Parsers = Vec<Box<dyn DiagnosticParser + Send>>;

/// Collects what a build prints: the log file, diagnostics and progress.
struct Output<'a> {
    sink: &'a EventSink,
    log: Option<io::BufWriter<std::fs::File>>,
    log_error: Option<io::Error>,
    diagnostics: Vec<Diagnostic>,
    /// Set while compiler command lines are expected.
    count_units_in: Option<PathBuf>,
    units: (u32, u32),
}

impl<'a> Output<'a> {
    fn new(sink: &'a EventSink, log: Option<io::BufWriter<std::fs::File>>) -> Self {
        Self {
            sink,
            log,
            log_error: None,
            diagnostics: Vec::new(),
            count_units_in: None,
            units: (0, 0),
        }
    }

    fn line(&mut self, line: &str, parsers: &mut Parsers) {
        if let Some(log) = &mut self.log
            && let Err(error) = writeln!(log, "{line}")
        {
            self.log_error.get_or_insert(error);
        }
        if let Some(dir) = &self.count_units_in
            && line.contains("clang++")
            && line.contains(" -c ")
        {
            if self.units.1 == 0 {
                self.units.1 = verilator::translation_units(dir);
            }
            self.units.0 += 1;
            let (done, total) = (self.units.0, self.units.1.max(self.units.0));
            (self.sink)(EngineEvent::CompileProgress { done, total });
            return;
        }
        for parser in parsers {
            if let Some(diagnostic) = parser.line(line) {
                self.report(diagnostic);
            }
        }
    }

    fn finish(&mut self, parsers: &mut Parsers) {
        for parser in parsers {
            if let Some(diagnostic) = parser.finish() {
                self.report(diagnostic);
            }
        }
    }

    fn report(&mut self, diagnostic: Diagnostic) {
        if !self.diagnostics.contains(&diagnostic) {
            (self.sink)(EngineEvent::Diagnostic(diagnostic.clone()));
            self.diagnostics.push(diagnostic);
        }
    }

    async fn run(
        &mut self,
        command: ToolCommand,
        mut parsers: Parsers,
        engine: SimEngine,
        graph: &BuildGraph,
        cancel: &CancellationToken,
    ) -> Result<(), SimError> {
        if let Some(log) = &mut self.log {
            writeln!(log, "$ {}", command.display())?;
        }
        let exit = command.run(cancel, None, |_, line| self.line(line, &mut parsers)).await?;
        self.finish(&mut parsers);
        if exit.cause == ExitCause::Cancelled {
            return Err(SimError::Cancelled);
        }
        if exit.success() {
            return Ok(());
        }
        self.offer_fallback(engine, graph);
        let errors = |d: &&Diagnostic| d.severity == Severity::Error;
        let mut count = self.diagnostics.iter().filter(errors).count();
        if count == 0 {
            // A crash of the tool itself leaves no message, so say what happened.
            let message = if exit.code < 0 {
                format!("{engine} crashed (0x{:08X})", exit.code as u32)
            } else {
                format!("{engine} failed with exit code {}; see the build log", exit.code)
            };
            let tool = match engine {
                SimEngine::Verilator => ToolKind::Verilator,
                SimEngine::Icarus => ToolKind::Icarus,
            };
            self.report(Diagnostic::new(Severity::Error, tool, message));
            count = 1;
        }
        Err(SimError::Build { engine, errors: count, log: self.keep_log(graph)? })
    }

    /// The build directory of a failed build is removed, its log is not.
    fn keep_log(&mut self, graph: &BuildGraph) -> io::Result<PathBuf> {
        let kept = graph.cache_dir().join("last_failed_build.log");
        if let Some(log) = self.log.take() {
            let mut log = log.into_inner().map_err(|error| error.into_error())?;
            log.rewind()?;
            io::copy(&mut log, &mut std::fs::File::create(&kept)?)?;
        }
        Ok(kept)
    }

    fn offer_fallback(&self, engine: SimEngine, graph: &BuildGraph) {
        if engine != SimEngine::Verilator || icarus::obstacle(graph).is_some() {
            return;
        }
        let limitation = self.diagnostics.iter().find(|diagnostic| {
            diagnostic.severity == Severity::Error
                && diagnostic.code.as_deref().is_some_and(|c| verilator::LIMITATIONS.contains(&c))
        });
        if let Some(limitation) = limitation {
            let reason = limitation.message.clone();
            (self.sink)(EngineEvent::FallbackAvailable { engine: SimEngine::Icarus, reason });
        }
    }

    fn close(mut self) -> io::Result<Vec<Diagnostic>> {
        if let Some(log) = &mut self.log {
            log.flush()?;
        }
        match self.log_error {
            Some(error) => Err(error),
            None => Ok(self.diagnostics),
        }
    }
}

/// `runs/00001`, `runs/00002`, ... Creating the directory claims the number.
fn new_run_dir(runs: &Path) -> io::Result<(String, PathBuf)> {
    std::fs::create_dir_all(runs)?;
    let numbers = std::fs::read_dir(runs)?.flatten();
    let last = numbers.filter_map(|dir| dir.file_name().to_str()?.parse::<u32>().ok()).max();
    let mut number = last.unwrap_or(0) + 1;
    loop {
        let id = format!("{number:05}");
        let dir = runs.join(&id);
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok((id, dir)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => number += 1,
            Err(error) => return Err(error),
        }
    }
}

/// One less than the physical cores, so the editor stays responsive.
pub fn default_seed_jobs() -> usize {
    num_cpus::get_physical().saturating_sub(1).max(1)
}

/// One compiler per logical processor, unless memory is short: clang needs up to 1.5 GB for one of
/// Verilator's grouped UVM files.
pub fn compiler_jobs() -> usize {
    let by_memory = physical_memory().map_or(usize::MAX, |bytes| (bytes / 1_500_000_000) as usize);
    num_cpus::get().min(by_memory).max(1)
}

#[cfg(windows)]
fn physical_memory() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: plain data; `dwLength` is set as the API requires.
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: `status` is writable and correctly sized.
    (unsafe { GlobalMemoryStatusEx(&raw mut status) } != 0).then_some(status.ullTotalPhys)
}

#[cfg(not(windows))]
fn physical_memory() -> Option<u64> {
    None
}
