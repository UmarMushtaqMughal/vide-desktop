//! Compiles and runs simulations.
//!
//! [`Backend`] is what the IDE talks to. [`LocalBackend`] implements it with the bundled tools;
//! `eda_remote` implements it over gRPC. Both report through the same [`eda_core::EngineEvent`]s.

mod backend;
mod cache;
mod diagnostics;
mod harness;
mod icarus;
mod local;
mod run;
mod uvm_log;
mod verilator;

pub use backend::{Backend, LintReport, SimError, SimRequest};
pub use cache::{BuildCache, CacheUsage, Entry};
pub use diagnostics::{ClangParser, DiagnosticParser, IcarusParser, VerilatorParser};
pub use local::{LocalBackend, compiler_jobs, default_seed_jobs};
pub use uvm_log::{ReportCounts, UvmLogParser};
