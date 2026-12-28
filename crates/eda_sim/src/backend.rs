use eda_core::{Diagnostic, EventSink, RunSummary, SimEngine};
use eda_manifest::BuildGraph;
use eda_toolchain::ToolchainError;
use futures::future::BoxFuture;
use std::path::PathBuf;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// Run-time choices. None of them changes the build key.
#[derive(Clone, Debug, Default)]
pub struct SimRequest {
    /// Overrides `sim.engine`.
    pub engine: Option<SimEngine>,
    /// Empty means the first seed of `regression.seeds`.
    pub seeds: Vec<u32>,
    /// 0 means `regression.jobs`, and if that is 0 as well, one less than the physical cores.
    pub jobs: usize,
    pub test: Option<String>,
    pub verbosity: Option<String>,
    pub plusargs: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct LintReport {
    pub diagnostics: Vec<Diagnostic>,
    pub seconds: f64,
}

#[derive(Debug, thiserror::Error)]
pub enum SimError {
    #[error(transparent)]
    Toolchain(#[from] ToolchainError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("{engine} could not build the design ({errors} errors, log: {})", log.display())]
    Build { engine: SimEngine, errors: usize, log: PathBuf },
    #[error("cancelled")]
    Cancelled,
    #[error("there are no source files yet: create one, or list them in `sources.files`")]
    NoSources,
    #[error("{0}")]
    Unsupported(String),
    #[error(
        "no build directory without spaces is available for {0}; GNU make cannot build in a path \
         with spaces"
    )]
    NoWorkDir(PathBuf),
    /// Reported by a remote backend.
    #[error("{0}")]
    Remote(String),
}

/// Something that can check and simulate a design, on this machine or elsewhere.
pub trait Backend: Send + Sync {
    /// For the status bar.
    fn name(&self) -> String;

    fn lint(
        &self,
        graph: Arc<BuildGraph>,
        sink: EventSink,
        cancel: CancellationToken,
    ) -> BoxFuture<'_, Result<LintReport, SimError>>;

    fn simulate(
        &self,
        graph: Arc<BuildGraph>,
        request: SimRequest,
        sink: EventSink,
        cancel: CancellationToken,
    ) -> BoxFuture<'_, Result<Arc<RunSummary>, SimError>>;
}
