use crate::{BuildKey, Diagnostic};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SimEngine {
    Verilator,
    Icarus,
}

impl fmt::Display for SimEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Verilator => "verilator",
            Self::Icarus => "icarus",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum UvmSeverity {
    Info,
    Warning,
    Error,
    Fatal,
}

/// One UVM report line. `file` and `line` are optional because UVM leaves them out for its own
/// messages, among them `UVM_FATAL @ 0: reporter [INVTST]` for an unknown test name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UvmEvent {
    pub severity: UvmSeverity,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub time_ps: u64,
    /// Full hierarchical name, including indices such as `env.agents[0].monitor`.
    pub component: String,
    /// What follows `@@` in a sequence's report context.
    pub context: Option<String>,
    pub id: String,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheOutcome {
    Hit,
    Miss,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "value")]
pub enum FailReason {
    /// Non-zero exit. Windows reports crashes this way, for example 0xC0000005.
    ExitCode(i32),
    UvmFatal(u32),
    UvmError(u32),
    /// The run ended without `--- UVM Report Summary ---`, so it died before finishing.
    NoUvmSummary,
    /// `$error`, `$fatal` or a failed assertion in a testbench without UVM.
    ErrorsLogged(u32),
    Timeout,
    Cancelled,
    /// The process could not be started.
    Launch(String),
    /// In the words of a compute farm.
    Remote(String),
}

impl fmt::Display for FailReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ExitCode(code) if *code < 0 => write!(f, "crashed (0x{:08X})", *code as u32),
            Self::ExitCode(code) => write!(f, "exit code {code}"),
            Self::UvmFatal(count) => write!(f, "{count} UVM_FATAL"),
            Self::UvmError(count) => write!(f, "{count} UVM_ERROR"),
            Self::NoUvmSummary => f.write_str("no UVM report summary"),
            Self::ErrorsLogged(count) => write!(f, "{count} errors logged"),
            Self::Timeout => f.write_str("timed out"),
            Self::Cancelled => f.write_str("cancelled"),
            Self::Launch(error) => write!(f, "could not start: {error}"),
            Self::Remote(reason) => f.write_str(reason),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Pass,
    Fail(Vec<FailReason>),
}

impl Verdict {
    pub fn passed(&self) -> bool {
        matches!(self, Self::Pass)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeedResult {
    pub seed: u32,
    pub verdict: Verdict,
    pub uvm_warnings: u32,
    pub uvm_errors: u32,
    pub uvm_fatals: u32,
    pub duration: Duration,
    pub run_dir: PathBuf,
    pub log: PathBuf,
    pub wave: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSummary {
    pub run_id: String,
    pub engine: SimEngine,
    pub key: BuildKey,
    pub cache: CacheOutcome,
    pub test: Option<String>,
    /// Sorted by seed.
    pub seeds: Vec<SeedResult>,
    pub build_time: Duration,
    pub total_time: Duration,
}

impl RunSummary {
    pub fn passed(&self) -> usize {
        self.seeds.iter().filter(|seed| seed.verdict.passed()).count()
    }

    pub fn failed(&self) -> usize {
        self.seeds.len() - self.passed()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum RunState {
    #[default]
    Idle,
    Compiling {
        /// Finished and known translation units, once the C++ stage has begun.
        units: Option<(u32, u32)>,
    },
    Running {
        /// 0.0 to 1.0.
        progress: f32,
    },
    Done(Arc<RunSummary>),
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogStream {
    Stdout,
    Stderr,
}

/// What a backend reports while it works. Local and remote backends emit the same sequence.
#[derive(Clone, Debug, PartialEq)]
pub enum EngineEvent {
    BuildStarted {
        key: BuildKey,
        engine: SimEngine,
    },
    Cache {
        key: BuildKey,
        outcome: CacheOutcome,
    },
    CompileProgress {
        done: u32,
        total: u32,
    },
    Log {
        seed: Option<u32>,
        stream: LogStream,
        line: String,
    },
    Diagnostic(Diagnostic),
    /// Verilator refused the design and the other engine may accept it. The user decides.
    FallbackAvailable {
        engine: SimEngine,
        reason: String,
    },
    SeedStarted {
        seed: u32,
    },
    Uvm {
        seed: u32,
        event: UvmEvent,
    },
    SeedFinished {
        result: SeedResult,
        finished: u32,
        total: u32,
    },
    Done(Arc<RunSummary>),
}

pub type EventSink = Arc<dyn Fn(EngineEvent) + Send + Sync>;
