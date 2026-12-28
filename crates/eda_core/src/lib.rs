//! Types every EDA crate agrees on: canonical paths, build keys, diagnostics and the events a
//! backend streams. Nothing here knows how to run a tool.

mod diagnostic;
mod event;
mod key;
mod names;
mod path;

pub use diagnostic::{Diagnostic, Location, Severity, ToolKind};
pub use event::{
    CacheOutcome, EngineEvent, EventSink, FailReason, LogStream, RunState, RunSummary, SeedResult,
    SimEngine, UvmEvent, UvmSeverity, Verdict,
};
pub use key::{BuildKey, FramedHasher};
pub use names::{clock_rank, is_active_low, reset_rank};
pub use path::{CanonPath, space_free_alias, to_tool_string, write_atomic};
