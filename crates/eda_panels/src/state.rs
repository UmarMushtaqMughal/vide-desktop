//! The state every panel of a window shares.
//!
//! [`EdaWorkspaceState`] is one GPUI entity. Panels observe it for what to draw and subscribe to
//! [`EdaEvent`] for things that happen once. They never refer to each other. Each window has its
//! own, so a regression goes on while somebody works in another window.

use crate::log::{Content, Log, LogLine};
use eda_core::{
    BuildKey, CacheOutcome, CanonPath, Diagnostic, EngineEvent, EventSink, Location, LogStream,
    RunState, RunSummary, SeedResult, Severity, SimEngine, ToolKind, UvmEvent, UvmSeverity,
    Verdict,
};
use eda_manifest::{
    BuildGraph, FactsCache, LspSync, MANIFEST_NAME, ResolveError, Snapshot, SourceIndex,
    sync_language_servers,
};
use eda_netlist::{Netlist, extract};
use eda_sim::{Backend, LocalBackend, SimError, SimRequest};
use eda_toolchain::{ToolCommand, Toolchain, Verify};
use eda_wave::WaveSource;
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use futures::future::Shared;
use futures::{FutureExt, StreamExt};
use gpui::{App, AppContext, AsyncApp, Context, Entity, EventEmitter, Global, Task, WeakEntity};
use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tokio::runtime::Runtime;
use tokio_util::sync::CancellationToken;

/// Simulations print more lines per second than anyone can draw, so events arrive in batches.
const BATCH_INTERVAL: Duration = Duration::from_millis(16);
const WATCH_INTERVAL: Duration = Duration::from_secs(1);
const DEFAULT_WAVE_BUDGET_MB: usize = 512;

/// Backends use Tokio for processes and gRPC, which GPUI's executors do not offer.
static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| {
    let mut builder = tokio::runtime::Builder::new_multi_thread();
    builder.worker_threads(2).thread_name("eda").enable_all();
    builder.build().expect("the runtime needs two threads")
});

#[derive(Clone, Debug, PartialEq)]
pub enum EdaEvent {
    /// The manifest or a filelist changed what is built.
    ManifestReloaded,
    /// The complete list, replacing the previous one.
    DiagnosticsUpdated(Vec<Diagnostic>),
    UvmLogAppended(UvmEvent),
    SimCompleted(Arc<RunSummary>),
    /// Picoseconds.
    JumpToTime(u64),
    /// Hierarchical name of a net.
    InspectNet(String),
    /// Show this place in an editor. The host answers it, since the panels have no editor.
    OpenSource(Location),
    /// Bring this view to the front, if it is hidden behind another one.
    Reveal(View),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Log,
    Waveform,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SeedState {
    Queued,
    Running,
    Finished(SeedResult),
}

#[derive(Clone, Debug, Default)]
pub enum NetlistState {
    #[default]
    Absent,
    Extracting,
    Ready(Arc<Netlist>),
    Failed(String),
}

/// Verilator refused the design; another engine may accept it.
#[derive(Clone, Debug, PartialEq)]
pub struct Fallback {
    pub engine: SimEngine,
    pub reason: String,
}

/// How the last run of a test or testbench went. Without any seed, it did not build.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Outcome {
    pub passed: usize,
    pub failed: usize,
    /// The sources have not changed since.
    pub is_current: bool,
}

/// What the last check found.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LintOutcome {
    pub errors: usize,
    pub warnings: usize,
    /// The sources have not changed since.
    pub is_current: bool,
}

/// What a job was asked to do.
#[derive(Clone, Debug, Default)]
struct Order {
    /// A testbench other than the top of the manifest.
    top: Option<String>,
    request: SimRequest,
    /// Every seed of the regression.
    is_sweep: bool,
}

/// Problems by origin, so that a new lint does not remove what the last build reported.
#[derive(Default)]
struct Problems {
    manifest: Vec<Diagnostic>,
    lint: Vec<Diagnostic>,
    run: Vec<Diagnostic>,
    published: Vec<Diagnostic>,
}

/// Work in the background. Dropping it ends the work, including every process it started.
struct Job {
    cancel: CancellationToken,
    _task: Task<()>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// What a job works with.
struct Project {
    graph: Arc<BuildGraph>,
    backend: Arc<dyn Backend>,
    toolchain: Option<Arc<Toolchain>>,
}

struct Resolved {
    graph: BuildGraph,
    index: Arc<SourceIndex>,
    lsp: io::Result<LspSync>,
}

#[derive(Default)]
pub struct EdaWorkspaceState {
    manifest: Option<PathBuf>,
    facts: Arc<FactsCache>,
    /// `None` until it has been checked.
    toolchain: Option<Result<Arc<Toolchain>, String>>,
    /// Replaces the local tools.
    remote: Option<Arc<dyn Backend>>,
    graph: Option<Arc<BuildGraph>>,
    index: Arc<SourceIndex>,
    lsp: Option<LspSync>,

    run: RunState,
    /// Of the last job.
    order: Order,
    /// What the last job built. It can have another top than the project.
    ran: Option<Arc<BuildGraph>>,
    /// By name, with what each result depends on.
    outcomes: HashMap<String, (Outcome, Snapshot)>,
    linted: Option<(LintOutcome, Snapshot)>,
    cache: Option<CacheOutcome>,
    fallback: Option<Fallback>,
    seeds: BTreeMap<u32, SeedState>,
    /// The build and test `seeds` belong to.
    seeds_of: Option<(BuildKey, Option<String>)>,
    selected_seed: Option<u32>,
    log: Log,
    /// Set while `log` is the complete output of this seed.
    log_of: Option<u32>,
    /// Number of the log line the waveform cursor was sent to.
    current_line: Option<usize>,
    problems: Problems,
    wave: Option<Arc<WaveSource>>,
    /// Why there is no `wave`.
    wave_error: Option<String>,
    netlist: NetlistState,
    netlist_key: Option<BuildKey>,

    job: Option<Job>,
    linting: Option<Job>,
    extracting: Option<Job>,
    opening: Option<Shared<Task<()>>>,
    opening_wave: Option<Task<()>>,
    /// Where to go in the waveform that is being opened.
    pending_jump: Option<u64>,
    opening_log: Option<Task<()>>,
    _watch: Option<Task<()>>,
}

impl EventEmitter<EdaEvent> for EdaWorkspaceState {}

struct GlobalState(Entity<EdaWorkspaceState>);

impl Global for GlobalState {}

/// The verified toolchain, or why there is none.
pub type ToolchainResult = Result<Arc<Toolchain>, String>;

/// Checking the toolchain takes a moment, so everything that needs a tool shares one check.
struct SharedToolchain(Shared<Task<ToolchainResult>>);

impl Global for SharedToolchain {}

/// The bundled tools, once all their files have been compared with `manifest.lock`. A failed check
/// is repeated the next time.
pub fn verified_toolchain(cx: &mut App) -> Shared<Task<ToolchainResult>> {
    if let Some(SharedToolchain(present)) = cx.try_global()
        && present.peek().is_none_or(Result::is_ok)
    {
        return present.clone();
    }
    let checking = cx.background_spawn(async {
        let dir =
            Toolchain::locate().ok_or("no toolchain found: run tools/fetch-toolchains.ps1")?;
        Toolchain::open(&dir, Verify::Cached).map(Arc::new).map_err(|error| error.to_string())
    });
    let shared = checking.shared();
    cx.set_global(SharedToolchain(shared.clone()));
    shared
}

/// Runs a small tool to its end and returns the lines of its error output.
pub fn error_output(command: ToolCommand) -> impl Future<Output = io::Result<Vec<String>>> + use<> {
    let work = RUNTIME.spawn(async move {
        let mut lines = Vec::new();
        let on_line = |stream, line: &str| {
            if stream == LogStream::Stderr {
                lines.push(line.to_owned());
            }
        };
        command.run(&CancellationToken::new(), Some(Duration::from_secs(10)), on_line).await?;
        Ok(lines)
    });
    async move { work.await.unwrap_or_else(|error| Err(io::Error::other(error))) }
}

/// Reading.
impl EdaWorkspaceState {
    /// The one that application-wide commands go to. With several windows, that is the state of
    /// the window in front.
    pub fn global(cx: &App) -> Entity<Self> {
        cx.global::<GlobalState>().0.clone()
    }

    pub fn set_global(state: Entity<Self>, cx: &mut App) {
        cx.set_global(GlobalState(state));
    }

    /// A state without a project.
    pub fn create(cx: &mut App) -> Entity<Self> {
        cx.new(|_| Self::default())
    }

    pub fn manifest_path(&self) -> Option<&Path> {
        self.manifest.as_deref()
    }

    pub fn graph(&self) -> Option<&Arc<BuildGraph>> {
        self.graph.as_ref()
    }

    /// Where the language servers find their settings, and whether one has to be restarted.
    pub fn lsp(&self) -> Option<&LspSync> {
        self.lsp.as_ref()
    }

    pub fn run_state(&self) -> &RunState {
        &self.run
    }

    /// A build or simulation is under way.
    pub fn is_busy(&self) -> bool {
        self.job.is_some()
    }

    pub fn is_linting(&self) -> bool {
        self.linting.is_some()
    }

    pub fn cache(&self) -> Option<CacheOutcome> {
        self.cache
    }

    pub fn fallback(&self) -> Option<&Fallback> {
        self.fallback.as_ref()
    }

    pub fn seeds(&self) -> &BTreeMap<u32, SeedState> {
        &self.seeds
    }

    /// The seed whose waveform and log are shown.
    pub fn selected_seed(&self) -> Option<u32> {
        self.selected_seed
    }

    pub fn log(&self) -> &Log {
        &self.log
    }

    /// The seed `log` is the complete output of. `None` while seeds are running, when it collects
    /// the messages of all of them.
    pub fn log_seed(&self) -> Option<u32> {
        self.log_of
    }

    /// The message that was visited last, or the first error of the selected seed.
    pub fn current_line(&self) -> Option<usize> {
        self.current_line
    }

    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.problems.published
    }

    /// Why the project cannot be built as it is: the first error in the manifest or a filelist.
    pub fn manifest_error(&self) -> Option<&Diagnostic> {
        self.problems.manifest.iter().find(|problem| problem.severity == Severity::Error)
    }

    pub fn wave(&self) -> Option<&Arc<WaveSource>> {
        self.wave.as_ref()
    }

    /// What to say while there is no waveform.
    pub fn without_wave(&self) -> String {
        match &self.wave_error {
            _ if self.opening_wave.is_some() => "Opening the waveform…".to_owned(),
            Some(error) => error.clone(),
            None => "Run a simulation to see its waveform.".to_owned(),
        }
    }

    pub fn netlist(&self) -> &NetlistState {
        &self.netlist
    }

    pub fn toolchain(&self) -> Option<&Arc<Toolchain>> {
        self.toolchain.as_ref()?.as_ref().ok()
    }

    /// Why there is no backend, for example a damaged toolchain.
    pub fn toolchain_error(&self) -> Option<&str> {
        self.toolchain.as_ref()?.as_ref().err().map(String::as_str)
    }

    /// `verilator`, or the name of the farm that runs it.
    pub fn backend_name(&self) -> String {
        let engine = match &self.run {
            RunState::Done(summary) => summary.engine,
            _ => self.graph.as_ref().map_or(SimEngine::Verilator, |g| g.manifest.sim.engine),
        };
        match &self.remote {
            Some(remote) => format!("{engine} @ {}", remote.name()),
            None => engine.to_string(),
        }
    }

    pub fn uvm_test(&self) -> Option<&str> {
        let uvm = &self.graph.as_ref()?.manifest.uvm;
        uvm.test.as_deref().filter(|_| uvm.enabled)
    }

    /// Modules, instances and UVM tests of the project.
    pub fn index(&self) -> &Arc<SourceIndex> {
        &self.index
    }

    /// What [`Self::run_sim`] runs: the UVM test, or else the top.
    pub fn default_run(&self) -> Option<&str> {
        let top = self.graph.as_ref().map(|graph| graph.manifest.project.top.as_str());
        self.uvm_test().or(top)
    }

    /// The test or testbench that is running, or ran last.
    pub fn run_name(&self) -> Option<&str> {
        let Order { top, request, .. } = &self.order;
        request.test.as_deref().or(top.as_deref()).or(self.default_run())
    }

    /// The result of a test or testbench, if it has run.
    pub fn outcome(&self, name: &str) -> Option<Outcome> {
        self.outcomes.get(name).map(|(outcome, _)| *outcome)
    }

    pub fn lint_outcome(&self) -> Option<LintOutcome> {
        self.linted.as_ref().map(|(outcome, _)| *outcome)
    }

    /// Where a signal of the waveform or netlist is declared.
    pub fn declaration(&self, path: &str) -> Option<Location> {
        self.index.declaration(path).or_else(|| match &self.netlist {
            NetlistState::Ready(netlist) => netlist.declaration(path).cloned(),
            _ => None,
        })
    }
}

/// The project.
impl EdaWorkspaceState {
    /// Makes `manifest` the current project. Does nothing if it already is.
    pub fn open(&mut self, manifest: impl Into<PathBuf>, cx: &mut Context<Self>) {
        let manifest = manifest.into();
        if self.manifest.as_ref() == Some(&manifest) {
            return;
        }
        *self = Self { remote: self.remote.take(), manifest: Some(manifest), ..Self::default() };

        let toolchain = verified_toolchain(cx);
        let opening = cx.spawn(async move |this, cx| {
            let toolchain = toolchain.await;
            let resolving = this.update(cx, |this, cx| {
                if let Err(error) = &toolchain {
                    this.report(error.clone(), cx);
                }
                this.toolchain = Some(toolchain);
                this.resolve(cx)
            });
            if let Ok(resolving) = resolving {
                resolving.await.ok();
            }
        });
        self.opening = Some(opening.shared());
        self._watch = Some(cx.spawn(watch));
        cx.notify();
    }

    /// Ends when the project has been read for the first time.
    pub fn opening(&self) -> Option<Shared<Task<()>>> {
        self.opening.clone()
    }

    /// Runs jobs elsewhere, or on this machine again with `None`.
    pub fn set_remote(&mut self, remote: Option<Arc<dyn Backend>>, cx: &mut Context<Self>) {
        self.remote = remote;
        cx.notify();
    }

    /// Reads the manifest and the filelists again. Happens by itself when one of them is saved.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.resolve(cx).detach();
    }

    fn resolve(&mut self, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let Some(manifest) = self.manifest.clone() else {
            return Task::ready(Err(format!("no {MANIFEST_NAME} is open")));
        };
        let facts = self.facts.clone();
        let uvm_home = self.toolchain().map(|toolchain| toolchain.uvm_home().clone());
        let previous = self.graph.clone();
        let index = self.index.clone();
        let resolving = cx.background_spawn(async move {
            let graph = BuildGraph::resolve(&manifest, uvm_home.as_ref(), &facts)?;
            let unchanged = previous
                .is_some_and(|old| old.sources == graph.sources && old.includes == graph.includes);
            let index = if unchanged {
                index
            } else {
                Arc::new(SourceIndex::build(&graph).unwrap_or_default())
            };
            let lsp = sync_language_servers(&graph, uvm_home.as_ref());
            Ok(Resolved { graph, index, lsp })
        });
        cx.spawn(async move |this, cx| {
            let resolved = resolving.await;
            this.update(cx, |this, cx| this.adopt(resolved, cx)).map_err(|e| e.to_string())?
        })
    }

    fn adopt(
        &mut self,
        resolved: Result<Resolved, ResolveError>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let result = match resolved {
            Ok(Resolved { graph, index, lsp }) => {
                self.problems.manifest = graph.warnings.clone();
                match lsp {
                    Ok(lsp) => self.lsp = Some(lsp),
                    Err(error) => {
                        let message = format!("cannot update the language servers: {error}");
                        let problem =
                            Diagnostic::new(Severity::Warning, ToolKind::Manifest, message);
                        self.problems.manifest.push(problem);
                    }
                }
                let same = self.graph.as_ref().is_some_and(|old| builds_the_same(old, &graph));
                for (outcome, sources) in self.outcomes.values_mut() {
                    outcome.is_current = graph.still_has(sources);
                }
                if let Some((outcome, sources)) = &mut self.linted {
                    outcome.is_current = graph.still_has(sources);
                }
                self.graph = Some(Arc::new(graph));
                self.index = index;
                if !same {
                    cx.emit(EdaEvent::ManifestReloaded);
                }
                Ok(())
            }
            Err(ResolveError(problems)) => {
                self.problems.manifest = problems;
                Err(format!("{MANIFEST_NAME} has errors"))
            }
        };
        self.publish_problems(cx);
        cx.notify();
        result
    }

    /// Resolves the project as the files are now. Unchanged files are not read again, so every job
    /// can afford to begin with this.
    fn prepare(&mut self, cx: &mut Context<Self>) -> Task<Result<Project, String>> {
        let opening = self.opening.clone();
        cx.spawn(async move |this, cx| {
            if let Some(opening) = opening {
                opening.await;
            }
            let gone = |error: anyhow::Error| error.to_string();
            this.update(cx, |this, cx| this.resolve(cx)).map_err(gone)?.await?;
            this.read_with(cx, |this, _| this.project()).map_err(gone)?
        })
    }

    fn project(&self) -> Result<Project, String> {
        let graph = self.graph.clone().ok_or_else(|| format!("no {MANIFEST_NAME} is open"))?;
        let toolchain = self.toolchain().cloned();
        let local = || -> Option<Arc<dyn Backend>> {
            Some(Arc::new(LocalBackend::new(toolchain.clone()?)))
        };
        let backend = self.remote.clone().or_else(local).ok_or_else(|| {
            self.toolchain_error().unwrap_or("the toolchain is still being checked").to_owned()
        })?;
        Ok(Project { graph, backend, toolchain })
    }

    fn publish_problems(&mut self, cx: &mut Context<Self>) {
        let Problems { manifest, lint, run, published } = &mut self.problems;
        let mut all: Vec<Diagnostic> = Vec::new();
        for problem in manifest.iter().chain(lint.iter()).chain(run.iter()) {
            // A build repeats what the linter said.
            if !all.contains(problem) {
                all.push(problem.clone());
            }
        }
        if *published != all {
            published.clone_from(&all);
            cx.emit(EdaEvent::DiagnosticsUpdated(all));
        }
    }

    /// Tells the user about a problem that belongs to no source file.
    fn report(&mut self, message: String, cx: &mut Context<Self>) {
        self.log.push(LogLine { seed: None, content: Content::Problem(message) });
        cx.notify();
    }
}

/// Jobs.
impl EdaWorkspaceState {
    /// Builds if necessary and runs the selected seed, or the first one of the manifest.
    pub fn run_sim(&mut self, cx: &mut Context<Self>) {
        self.start(Order { request: self.with_selected_seed(), ..Order::default() }, cx);
    }

    /// Runs one UVM test, whatever the manifest says.
    pub fn run_test(&mut self, test: String, cx: &mut Context<Self>) {
        let request = SimRequest { test: Some(test), ..self.with_selected_seed() };
        self.start(Order { request, ..Order::default() }, cx);
    }

    /// Runs one testbench, whatever the manifest says.
    pub fn run_testbench(&mut self, top: String, cx: &mut Context<Self>) {
        let request = self.with_selected_seed();
        self.start(Order { top: Some(top), request, is_sweep: false }, cx);
    }

    /// Runs every seed of `regression.seeds`.
    pub fn run_sweep(&mut self, cx: &mut Context<Self>) {
        self.start(Order { is_sweep: true, ..Order::default() }, cx);
    }

    pub fn run_seeds(&mut self, seeds: Vec<u32>, cx: &mut Context<Self>) {
        let request = SimRequest { seeds, ..SimRequest::default() };
        self.start(Order { request, ..Order::default() }, cx);
    }

    fn with_selected_seed(&self) -> SimRequest {
        SimRequest { seeds: self.selected_seed.into_iter().collect(), ..SimRequest::default() }
    }

    /// Repeats the refused run with the engine that was offered instead.
    pub fn accept_fallback(&mut self, cx: &mut Context<Self>) {
        if let Some(Fallback { engine, .. }) = self.fallback.take() {
            let mut order = self.order.clone();
            order.request.engine = Some(engine);
            self.start(order, cx);
        }
    }

    /// Ends whatever is running. A simulation is reported as cancelled once it has closed its
    /// waveform.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(job) = &self.job {
            job.cancel.cancel();
        }
        self.linting = None;
        cx.notify();
    }

    /// Does nothing while another job is running: a second F5 must not throw away a long build.
    fn start(&mut self, order: Order, cx: &mut Context<Self>) {
        if self.job.is_some() {
            return;
        }
        self.run = RunState::Compiling { units: None };
        self.cache = None;
        self.fallback = None;
        self.log.replace(Log::default());
        self.log_of = None;
        self.current_line = None;
        self.problems.run.clear();
        self.order = order.clone();
        self.ran = None;
        let project = self.prepare(cx);
        let facts = self.facts.clone();
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        let task = cx.spawn(async move |this, cx| {
            let outcome = async {
                let Project { mut graph, backend, toolchain } = project.await?;
                let Order { top, mut request, is_sweep } = order;
                if let Some(top) = top.filter(|top| *top != graph.manifest.project.top) {
                    let resolving = cx.background_spawn(async move {
                        let uvm_home = toolchain.as_ref().map(|toolchain| toolchain.uvm_home());
                        let manifest = graph.manifest_path.as_path();
                        BuildGraph::resolve_for(manifest, Some(&top), uvm_home, &facts)
                    });
                    graph = Arc::new(resolving.await.map_err(|error| error.to_string())?);
                }
                let regression = &graph.manifest.regression.seeds.0;
                if is_sweep {
                    request.seeds.clone_from(regression);
                } else if request.seeds.is_empty() {
                    request.seeds.extend(regression.first());
                }
                this.update(cx, |this, cx| {
                    let queued = request.seeds.iter().map(|seed| (*seed, SeedState::Queued));
                    this.seeds.extend(queued);
                    this.order.request = request.clone();
                    this.ran = Some(graph.clone());
                    cx.notify();
                })
                .map_err(|error| error.to_string())?;
                let (sink, events) = event_channel();
                let work = RUNTIME
                    .spawn(async move { backend.simulate(graph, request, sink, token).await });
                pass_on(&this, events, cx).await;
                match work.await {
                    Ok(Ok(summary)) => Ok(Some(summary)),
                    Ok(Err(SimError::Cancelled)) => Ok(None),
                    Ok(Err(error)) => Err(error.to_string()),
                    Err(error) => Err(error.to_string()),
                }
            }
            .await;
            this.update(cx, |this, cx| this.finish(outcome, cx)).ok();
        });
        self.job = Some(Job { cancel, _task: task });
        cx.notify();
    }

    fn apply(&mut self, events: Vec<EngineEvent>, cx: &mut Context<Self>) {
        for event in events {
            match event {
                EngineEvent::BuildStarted { .. } => {
                    self.run = RunState::Compiling { units: None };
                }
                EngineEvent::Cache { key, outcome } => {
                    self.cache = Some(outcome);
                    let test = self.order.request.test.as_deref().or(self.uvm_test());
                    let build = Some((key, test.map(str::to_owned)));
                    // Results of the same build and test stay next to the new ones.
                    if self.seeds_of != build {
                        self.seeds.retain(|_, state| *state == SeedState::Queued);
                        self.seeds_of = build;
                    }
                }
                EngineEvent::CompileProgress { done, total } => {
                    self.run = RunState::Compiling { units: Some((done, total)) };
                }
                EngineEvent::Log { seed, line, .. } => {
                    if self.shows_output_of(seed) {
                        self.log.push(LogLine { seed, content: Content::Text(line) });
                    }
                }
                EngineEvent::Uvm { seed, event } => {
                    if self.shows_output_of(Some(seed)) {
                        self.log.push_event(seed, event.clone());
                    }
                    cx.emit(EdaEvent::UvmLogAppended(event));
                }
                EngineEvent::Diagnostic(problem) => self.problems.run.push(problem),
                EngineEvent::FallbackAvailable { engine, reason } => {
                    self.fallback = Some(Fallback { engine, reason });
                }
                EngineEvent::SeedStarted { seed } => {
                    if !matches!(self.run, RunState::Running { .. }) {
                        self.run = RunState::Running { progress: 0.0 };
                    }
                    self.seeds.insert(seed, SeedState::Running);
                }
                EngineEvent::SeedFinished { result, finished, total } => {
                    let progress = finished as f32 / total.max(1) as f32;
                    self.run = RunState::Running { progress };
                    self.seeds.insert(result.seed, SeedState::Finished(result));
                }
                // The summary also is what `simulate` returns.
                EngineEvent::Done(_) => {}
            }
        }
        self.publish_problems(cx);
        cx.notify();
    }

    /// While a sweep is running, the log of a seed that has already finished may be open.
    fn shows_output_of(&self, seed: Option<u32>) -> bool {
        self.log_of.is_none() || self.log_of == seed
    }

    /// `Ok(None)` means cancelled.
    fn finish(&mut self, outcome: Result<Option<Arc<RunSummary>>, String>, cx: &mut Context<Self>) {
        self.job = None;
        self.seeds.retain(|_, state| matches!(state, SeedState::Finished(_)));
        let (passed, failed) = match &outcome {
            Ok(Some(summary)) => (summary.passed(), summary.failed()),
            _ => (0, 0),
        };
        if let (Some(ran), Some(graph), Some(name)) = (&self.ran, &self.graph, self.run_name())
            && !matches!(outcome, Ok(None))
        {
            // Somebody may have gone on writing in the meantime.
            let sources = ran.snapshot();
            let result = Outcome { passed, failed, is_current: graph.still_has(&sources) };
            self.outcomes.insert(name.to_owned(), (result, sources));
        }
        match outcome {
            Ok(Some(summary)) => {
                self.run = RunState::Done(summary.clone());
                if let [only] = &summary.seeds[..] {
                    self.log_of = Some(only.seed);
                }
                // A seed the user opened during the sweep stays open.
                let failed = summary.seeds.iter().find(|seed| !seed.verdict.passed());
                let shown = self.log_of.filter(|_| summary.seeds.len() > 1);
                if let Some(result) = failed.or(summary.seeds.first()).filter(|_| shown.is_none()) {
                    self.select_seed(result.seed, cx);
                }
                cx.emit(EdaEvent::SimCompleted(summary));
            }
            Ok(None) => self.run = RunState::Idle,
            Err(error) => {
                self.report(error.clone(), cx);
                self.run = RunState::Failed(error);
            }
        }
        self.publish_problems(cx);
        cx.notify();
    }

    /// Makes `seed` the one that runs next, and shows its results if it has any.
    pub fn set_seed(&mut self, seed: u32, cx: &mut Context<Self>) {
        self.selected_seed = Some(seed);
        self.select_seed(seed, cx);
        cx.notify();
    }

    /// Shows the complete log of a finished seed, wherever the log is at the moment.
    pub fn show_seed(&mut self, seed: u32, cx: &mut Context<Self>) {
        self.select_seed(seed, cx);
        cx.emit(EdaEvent::Reveal(View::Log));
    }

    /// Shows the waveform and the complete log of a finished seed, at its first error if it has
    /// one.
    pub fn select_seed(&mut self, seed: u32, cx: &mut Context<Self>) {
        self.open_seed(seed, None, cx);
    }

    /// Goes to `wanted` in the log, or else to the first error.
    fn open_seed(&mut self, seed: u32, wanted: Option<UvmEvent>, cx: &mut Context<Self>) {
        let Some(SeedState::Finished(result)) = self.seeds.get(&seed) else {
            return;
        };
        let (wave, log) = (result.wave.clone(), result.log.clone());
        self.selected_seed = Some(seed);
        match wave {
            Some(wave) => self.load_wave(wave, cx),
            None => self.wave = None,
        }
        if self.log_of == Some(seed) {
            self.show_message(wanted, cx);
            return;
        }
        let built = self.ran.as_ref().or(self.graph.as_ref());
        let precision = built.map_or(1_000, |graph| graph.precision_fs);
        let reading = cx.background_spawn(async move { Log::read(&log, seed, precision) });
        self.opening_log = Some(cx.spawn(async move |this, cx| {
            let log = reading.await;
            this.update(cx, |this, cx| match log {
                Ok(log) => {
                    this.log.replace(log);
                    this.log_of = Some(seed);
                    this.show_message(wanted, cx);
                }
                Err(error) => this.report(format!("cannot read the log: {error}"), cx),
            })
            .ok();
        }));
        cx.notify();
    }

    fn show_message(&mut self, wanted: Option<UvmEvent>, cx: &mut Context<Self>) {
        let is_wanted = |event: &UvmEvent| match &wanted {
            Some(wanted) => event == wanted,
            None => event.severity >= UvmSeverity::Error,
        };
        let found = self.log.numbers().find_map(|number| match &self.log.line(number)?.content {
            Content::Uvm(event) if is_wanted(event) => Some((number, event.time_ps)),
            _ => None,
        });
        self.current_line = found.map(|(number, _)| number);
        if let Some((_, time)) = found {
            self.jump_to_time(time, cx);
        }
        cx.notify();
    }

    /// Checks the design, or a file the design does not use yet. A new check replaces one that is
    /// still running.
    pub fn lint(&mut self, file: Option<PathBuf>, cx: &mut Context<Self>) {
        let project = self.prepare(cx);
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        let task = cx.spawn(async move |this, cx| {
            let mut sources = None;
            let outcome = async {
                let Project { mut graph, backend, .. } = project.await?;
                let file = file.and_then(|file| CanonPath::new(file).ok());
                if let Some(focused) = file.and_then(|file| graph.focused_on(&file)) {
                    graph = Arc::new(focused);
                }
                sources = Some(graph.snapshot());
                // The report repeats the events.
                let sink: EventSink = Arc::new(|_| {});
                let work = RUNTIME.spawn(async move { backend.lint(graph, sink, token).await });
                match work.await {
                    Ok(Ok(report)) => Ok(Some(report.diagnostics)),
                    Ok(Err(SimError::Cancelled)) => Ok(None),
                    Ok(Err(error)) => Err(error.to_string()),
                    Err(error) => Err(error.to_string()),
                }
            }
            .await;
            this.update(cx, |this, cx| {
                this.linting = None;
                match outcome {
                    Ok(Some(problems)) => {
                        let count = |severity| {
                            problems.iter().filter(|found| found.severity == severity).count()
                        };
                        let found = LintOutcome {
                            errors: count(Severity::Error),
                            warnings: count(Severity::Warning),
                            is_current: true,
                        };
                        this.linted = sources.map(|sources| (found, sources));
                        this.problems.lint = problems;
                    }
                    Ok(None) => {}
                    Err(error) => this.report(error, cx),
                }
                this.publish_problems(cx);
                cx.notify();
            })
            .ok();
        });
        self.linting = Some(Job { cancel, _task: task });
        cx.notify();
    }

    /// Finds the declarations of signals in the sources of a project. For a waveform that comes
    /// from elsewhere.
    pub fn use_index(&mut self, index: Arc<SourceIndex>, cx: &mut Context<Self>) {
        if !Arc::ptr_eq(&self.index, &index) {
            self.index = index;
            cx.notify();
        }
    }

    pub fn load_wave(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let budget = self
            .graph
            .as_ref()
            .map_or(DEFAULT_WAVE_BUDGET_MB, |graph| graph.manifest.waves.memory_budget_mb);
        let opening =
            cx.background_spawn(async move { WaveSource::open(&path, budget * 1024 * 1024) });
        self.opening_wave = Some(cx.spawn(async move |this, cx| {
            let wave = opening.await;
            this.update(cx, |this, cx| {
                this.opening_wave = None;
                this.wave_error = wave.as_ref().err().map(ToString::to_string);
                this.wave = wave.ok().map(Arc::new);
                if let Some(error) = this.wave_error.clone() {
                    this.report(error, cx);
                }
                cx.notify();
                if let Some(time) = this.pending_jump.take() {
                    cx.emit(EdaEvent::JumpToTime(time));
                }
            })
            .ok();
        }));
        cx.notify();
    }
}

/// Going from one view to another.
impl EdaWorkspaceState {
    pub fn jump_to_time(&mut self, picoseconds: u64, cx: &mut Context<Self>) {
        if self.opening_wave.is_some() {
            self.pending_jump = Some(picoseconds);
        } else {
            cx.emit(EdaEvent::JumpToTime(picoseconds));
        }
    }

    /// Goes to the time and to the source line of a message in the log.
    pub fn visit_line(&mut self, number: usize, cx: &mut Context<Self>) {
        if let Some(LogLine { content: Content::Uvm(event), .. }) = self.log.line(number)
            && let (Some(file), Some(line)) = (&event.file, event.line)
        {
            self.open_source(Location::new(file, line, None), cx);
        }
        self.go_to_time_of(number, cx);
    }

    /// Shows the waveform at the time of a message in the log.
    pub fn show_line_in_waveform(&mut self, number: usize, cx: &mut Context<Self>) {
        self.go_to_time_of(number, cx);
        cx.emit(EdaEvent::Reveal(View::Waveform));
    }

    fn go_to_time_of(&mut self, number: usize, cx: &mut Context<Self>) {
        let Some(LogLine { seed, content: Content::Uvm(event) }) = self.log.line(number).cloned()
        else {
            return;
        };
        self.current_line = Some(number);
        let is_finished = |seed: &u32| matches!(self.seeds.get(seed), Some(SeedState::Finished(_)));
        match seed.filter(is_finished) {
            // During a sweep the messages come from several seeds.
            Some(seed) if self.log_of != Some(seed) => self.open_seed(seed, Some(event), cx),
            _ => self.jump_to_time(event.time_ps, cx),
        }
        cx.notify();
    }

    pub fn open_source(&mut self, location: Location, cx: &mut Context<Self>) {
        cx.emit(EdaEvent::OpenSource(location));
    }

    /// Opens the declaration of a signal. Returns whether there is one.
    pub fn open_declaration(&mut self, path: &str, cx: &mut Context<Self>) -> bool {
        let declaration = self.declaration(path);
        let found = declaration.is_some();
        if let Some(location) = declaration {
            self.open_source(location, cx);
        }
        found
    }

    /// Shows the logic around a net given by its hierarchical name.
    pub fn inspect(&mut self, net: impl Into<String>, cx: &mut Context<Self>) {
        self.update_netlist(cx);
        cx.emit(EdaEvent::InspectNet(net.into()));
    }

    /// Shows the logic around a name in the source, as seen from the first instance of the module
    /// it is in.
    pub fn inspect_symbol(&mut self, file: &Path, line: u32, symbol: &str, cx: &mut Context<Self>) {
        let instance = CanonPath::new(file).ok().and_then(|file| {
            let module = self.index.module_at(&file, line)?;
            self.index.path_to(module, None)
        });
        let net = match instance {
            Some(instance) if !instance.is_empty() => format!("{instance}.{symbol}"),
            _ => symbol.to_owned(),
        };
        self.inspect(net, cx);
    }

    #[cfg(test)]
    pub(crate) fn set_netlist(&mut self, netlist: Netlist, cx: &mut Context<Self>) {
        self.netlist = NetlistState::Ready(Arc::new(netlist));
        cx.notify();
    }

    /// Extracts the netlist, unless the present one still belongs to the RTL.
    fn update_netlist(&mut self, cx: &mut Context<Self>) {
        if self.extracting.is_some() {
            return;
        }
        let present = self.netlist_key.filter(|_| matches!(self.netlist, NetlistState::Ready(_)));
        if present.is_none() {
            self.netlist = NetlistState::Extracting;
        }
        let project = self.prepare(cx);
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        let task = cx.spawn(async move |this, cx| {
            let outcome = async {
                let Project { graph, toolchain, .. } = project.await?;
                let toolchain = toolchain.ok_or("the schematic needs the local toolchain")?;
                let key = graph.netlist_key(toolchain.hash(), &[]);
                if present == Some(key) {
                    return Ok(None);
                }
                let work = RUNTIME.spawn(async move { extract(&graph, &toolchain, &token).await });
                let extraction = work.await.map_err(|error| error.to_string())?;
                let extraction = extraction.map_err(|error| error.to_string())?;
                Ok::<_, String>(Some((key, Arc::new(extraction.netlist))))
            }
            .await;
            this.update(cx, |this, cx| {
                this.extracting = None;
                match outcome {
                    Ok(Some((key, netlist))) => {
                        this.netlist = NetlistState::Ready(netlist);
                        this.netlist_key = Some(key);
                    }
                    Ok(None) => {}
                    Err(error) => this.netlist = NetlistState::Failed(error),
                }
                cx.notify();
            })
            .ok();
        });
        self.extracting = Some(Job { cancel, _task: task });
        cx.notify();
    }
}

fn event_channel() -> (EventSink, UnboundedReceiver<EngineEvent>) {
    let (sender, receiver) = unbounded();
    let sink = move |event| {
        // Fails only when the state is gone, and then nobody is interested.
        sender.unbounded_send(event).ok();
    };
    (Arc::new(sink), receiver)
}

/// Returns when the backend has dropped its sink.
async fn pass_on(
    state: &WeakEntity<EdaWorkspaceState>,
    mut events: UnboundedReceiver<EngineEvent>,
    cx: &mut AsyncApp,
) {
    while let Some(first) = events.next().await {
        let mut batch = vec![first];
        while let Ok(event) = events.try_recv() {
            batch.push(event);
        }
        if state.update(cx, |state, cx| state.apply(batch, cx)).is_err() {
            return;
        }
        cx.background_executor().timer(BATCH_INTERVAL).await;
    }
}

/// Reloads the project when its manifest or one of its filelists is saved, by whatever program.
async fn watch(state: WeakEntity<EdaWorkspaceState>, cx: &mut AsyncApp) {
    let mut seen = HashMap::new();
    loop {
        let files = state.read_with(cx, |state, _| {
            let filelists = state.graph.iter().flat_map(|graph| &graph.filelists);
            let filelists = filelists.map(|file| file.as_path().to_path_buf());
            state.manifest.iter().cloned().chain(filelists).collect::<Vec<_>>()
        });
        let Ok(files) = files else {
            return;
        };
        let stamps = cx.background_spawn(async move {
            let stamp = |file: PathBuf| {
                let metadata = file.metadata().ok();
                (file, metadata.map(|metadata| (metadata.modified().ok(), metadata.len())))
            };
            files.into_iter().map(stamp).collect::<Vec<_>>()
        });
        let mut changed = false;
        for (file, stamp) in stamps.await {
            changed |= seen.insert(file, stamp).is_some_and(|previous| previous != stamp);
        }
        if changed && state.update(cx, |state, cx| state.reload(cx)).is_err() {
            return;
        }
        cx.background_executor().timer(WATCH_INTERVAL).await;
    }
}

/// Whether two graphs differ in file contents at most.
fn builds_the_same(a: &BuildGraph, b: &BuildGraph) -> bool {
    let files = |graph: &BuildGraph| {
        graph.sources.iter().map(|source| source.path.clone()).collect::<Vec<_>>()
    };
    a.manifest == b.manifest
        && a.defines == b.defines
        && a.incdirs == b.incdirs
        && files(a) == files(b)
}

impl SeedState {
    pub fn verdict(&self) -> Option<&Verdict> {
        match self {
            Self::Finished(result) => Some(&result.verdict),
            Self::Queued | Self::Running => None,
        }
    }
}
