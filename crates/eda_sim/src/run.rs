//! Runs one seed and judges it.

use crate::backend::SimRequest;
use crate::cache::Entry;
use crate::diagnostics::RuntimeParser;
use crate::harness::STOP_VARIABLE;
use crate::uvm_log::UvmLogParser;
use eda_core::{EngineEvent, EventSink, FailReason, SeedResult, SimEngine, UvmSeverity, Verdict};
use eda_manifest::{BuildGraph, Profile};
use eda_toolchain::{Exit, Tool, ToolCommand, Toolchain};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

pub(crate) const LOG: &str = "sim.log";
const WAVES: &str = "waves.fst";
const STOP_FILE: &str = ".stop";

/// How long a simulation may take to close its waveform after being asked to stop.
const GRACE: Duration = Duration::from_secs(3);

/// Windows makes no temporary files in a folder with a longer path.
const LONGEST_TEMP: usize = 240;

/// Files up to this size are copied into the run directory. Larger ones are hard links, so a sweep
/// over a big memory image does not multiply it on disk.
const COPY_LIMIT: u64 = 8 << 20;

pub(crate) struct SeedRun<'a> {
    pub toolchain: &'a Toolchain,
    pub graph: &'a BuildGraph,
    pub entry: &'a Entry,
    pub request: &'a SimRequest,
    pub dir: PathBuf,
    pub seed: u32,
    /// Forward every line. Off in a sweep, where only errors are forwarded and the rest is in the
    /// log file.
    pub verbose: bool,
}

impl SeedRun<'_> {
    pub async fn run(self, sink: &EventSink, cancel: &CancellationToken) -> SeedResult {
        let started = Instant::now();
        let mut result = SeedResult {
            seed: self.seed,
            verdict: Verdict::Fail(vec![FailReason::Cancelled]),
            uvm_warnings: 0,
            uvm_errors: 0,
            uvm_fatals: 0,
            duration: Duration::ZERO,
            log: self.dir.join(LOG),
            run_dir: self.dir.clone(),
            wave: None,
        };
        if cancel.is_cancelled() {
            return result;
        }
        sink(EngineEvent::SeedStarted { seed: self.seed });
        if let Err(error) = self.simulate(sink, cancel, &mut result).await {
            result.verdict = Verdict::Fail(vec![FailReason::Launch(error.to_string())]);
        }
        result.duration = started.elapsed();
        result
    }

    async fn simulate(
        &self,
        sink: &EventSink,
        cancel: &CancellationToken,
        result: &mut SeedResult,
    ) -> io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        self.provide_runtime_files()?;
        let command = self.command();
        let mut log = io::BufWriter::new(std::fs::File::create(&result.log)?);
        writeln!(log, "$ {}", command.display())?;

        let design = self.graph.sources.iter().map(|source| &source.path);
        let headers = self.graph.includes.iter().map(|include| &include.path);
        let mut runtime = RuntimeParser::new(design.chain(headers));
        let mut uvm = UvmLogParser::new(self.graph.precision_fs);
        let mut log_error = None;
        let on_line = |stream, line: &str| {
            if let Err(error) = writeln!(log, "{line}") {
                log_error.get_or_insert(error);
            }
            if self.verbose {
                sink(EngineEvent::Log { seed: Some(self.seed), stream, line: line.to_owned() });
            }
            if let Some(event) = uvm.line(line) {
                if self.verbose || event.severity >= UvmSeverity::Error {
                    sink(EngineEvent::Uvm { seed: self.seed, event });
                }
            } else if let Some(diagnostic) = runtime.line(line) {
                sink(EngineEvent::Diagnostic(diagnostic));
            }
        };

        // Stopping happens in two steps: ask through the stop file, then end the job.
        let force = CancellationToken::new();
        let interrupted = Mutex::new(None);
        let supervise = async {
            let reason = tokio::select! {
                () = cancel.cancelled() => FailReason::Cancelled,
                () = after(self.graph.manifest.sim.timeout_secs) => FailReason::Timeout,
            };
            *interrupted.lock().unwrap() = Some(reason);
            let asked = self.entry.engine == SimEngine::Verilator
                && std::fs::write(self.dir.join(STOP_FILE), "").is_ok();
            if asked {
                tokio::time::sleep(GRACE).await;
            }
            force.cancel();
            std::future::pending::<()>().await;
        };
        let exit = tokio::select! {
            exit = command.run(&force, None, on_line) => exit?,
            () = supervise => unreachable!("supervision never finishes"),
        };
        log.flush()?;
        if let Some(error) = log_error {
            return Err(error);
        }
        let _ = std::fs::remove_file(self.dir.join(STOP_FILE));

        let counts = uvm.counts();
        result.uvm_warnings = counts.get(UvmSeverity::Warning);
        result.uvm_errors = counts.get(UvmSeverity::Error);
        result.uvm_fatals = counts.get(UvmSeverity::Fatal);
        result.verdict = judge(
            interrupted.into_inner().unwrap(),
            exit,
            self.graph.manifest.uvm.enabled.then_some(&uvm),
            runtime.errors,
        );
        result.wave = self.find_wave();
        Ok(())
    }

    fn command(&self) -> ToolCommand {
        let engine = self.entry.engine;
        let program = eda_core::to_tool_string(self.entry.program());
        let command = match engine {
            SimEngine::Verilator => self.toolchain.simulation(&self.entry.program(), &self.dir),
            // Without -N a `$stop` opens a prompt, continues when it finds no input, and exits
            // with success.
            SimEngine::Icarus => {
                self.toolchain.command(Tool::Vvp, &self.dir).arg("-N").arg(program).arg("-fst")
            }
        };
        let command = command
            .args(self.plusargs())
            .env(STOP_VARIABLE, self.dir.join(STOP_FILE).into_os_string());
        if self.dir.as_os_str().len() > LONGEST_TEMP {
            return command;
        }
        // The waveform writer of both engines makes temporary files and opens them only afterwards.
        // In a common folder, seeds that start together take each other's.
        command.env("TEMP", self.dir.as_os_str()).env("TMP", self.dir.as_os_str())
    }

    fn plusargs(&self) -> Vec<String> {
        let manifest = &self.graph.manifest;
        // Settings chosen here must not appear twice: UVM uses the first +UVM_TESTNAME it finds.
        const OWNED: &[&str] =
            &["+UVM_TESTNAME=", "+UVM_VERBOSITY=", "+ntb_random_seed=", "+verilator+seed+"];
        let listed = self.graph.plusargs.iter().chain(&manifest.sim.plusargs);
        let listed: Vec<&String> = listed.chain(&self.request.plusargs).collect();
        let from_list = |prefix: &str| {
            listed
                .iter()
                .rev()
                .find_map(|argument| argument.strip_prefix(prefix))
                .map(str::to_owned)
        };

        let mut arguments = Vec::new();
        if manifest.uvm.enabled {
            let test = self.request.test.clone().or_else(|| manifest.uvm.test.clone());
            if let Some(test) = test.or_else(|| from_list("+UVM_TESTNAME=")) {
                arguments.push(format!("+UVM_TESTNAME={test}"));
            }
            let verbosity = self.request.verbosity.as_ref().unwrap_or(&manifest.uvm.verbosity);
            arguments.push(format!("+UVM_VERBOSITY={verbosity}"));
        }
        arguments.push(format!("+ntb_random_seed={}", self.seed));
        if self.entry.engine == SimEngine::Verilator {
            // Verilator ignores +ntb_random_seed. With that alone every seed is the same run.
            arguments.push(format!("+verilator+seed+{}", self.seed));
        }
        if manifest.sim.profile == Profile::DebugWaves {
            arguments.push(format!("+eda_dump={}", eda_core::to_tool_string(self.dir.join(WAVES))));
        }
        let others = listed.into_iter().filter(|a| !OWNED.iter().any(|owned| a.starts_with(owned)));
        arguments.extend(others.cloned());
        arguments
    }

    /// Relative paths in `$readmemh` are looked up in the working directory, which is private to
    /// the seed.
    fn provide_runtime_files(&self) -> io::Result<()> {
        for (relative, source) in &self.graph.runtime_files {
            let target = self.dir.join(relative);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let large = std::fs::metadata(source)?.len() > COPY_LIMIT;
            if !(large && std::fs::hard_link(source, &target).is_ok()) {
                std::fs::copy(source, &target)?;
            }
        }
        Ok(())
    }

    /// The injected dump, or whatever the testbench wrote itself.
    fn find_wave(&self) -> Option<PathBuf> {
        let has_content = |path: &Path| path.metadata().is_ok_and(|metadata| metadata.len() > 0);
        let own = self.dir.join(WAVES);
        if has_content(&own) {
            return Some(own);
        }
        let entries = std::fs::read_dir(&self.dir).ok()?.flatten().map(|entry| entry.path());
        entries
            .filter(|path| {
                path.extension().is_some_and(|ext| ["fst", "vcd"].iter().any(|e| ext == *e))
            })
            .filter(|path| has_content(path))
            .max_by_key(|path| path.metadata().and_then(|metadata| metadata.modified()).ok())
    }
}

async fn after(seconds: u64) {
    match seconds {
        0 => std::future::pending().await,
        seconds => tokio::time::sleep(Duration::from_secs(seconds)).await,
    }
}

/// UVM: exit code 0, no UVM_ERROR, no UVM_FATAL, and the report summary was printed. A simulation
/// exits with 0 after a UVM_ERROR, so the exit code alone proves nothing.
///
/// Without UVM: exit code 0 and no `$error`, `$fatal` or failed assertion. Icarus exits with 0
/// after `$error`.
fn judge(
    interrupted: Option<FailReason>,
    exit: Exit,
    uvm: Option<&UvmLogParser>,
    logged_errors: u32,
) -> Verdict {
    if let Some(reason) = interrupted {
        return Verdict::Fail(vec![reason]);
    }
    let mut reasons = Vec::new();
    if let Some(uvm) = uvm {
        let counts = uvm.counts();
        match counts.get(UvmSeverity::Fatal) {
            0 => {}
            count => reasons.push(FailReason::UvmFatal(count)),
        }
        match counts.get(UvmSeverity::Error) {
            0 => {}
            count => reasons.push(FailReason::UvmError(count)),
        }
        if !uvm.summary_seen() {
            reasons.push(FailReason::NoUvmSummary);
        }
    }
    if logged_errors > 0 {
        reasons.push(FailReason::ErrorsLogged(logged_errors));
    }
    if exit.code != 0 {
        reasons.push(FailReason::ExitCode(exit.code));
    }
    if reasons.is_empty() { Verdict::Pass } else { Verdict::Fail(reasons) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eda_toolchain::ExitCause;

    fn exited(code: i32) -> Exit {
        Exit { cause: ExitCause::Exited, code }
    }

    fn uvm(lines: &[&str]) -> UvmLogParser {
        let mut parser = UvmLogParser::new(1_000);
        for line in lines {
            parser.line(line);
        }
        parser
    }

    #[test]
    fn a_uvm_pass_needs_all_four_conditions() {
        const SUMMARY: &str = "--- UVM Report Summary ---";
        const ERROR: &str = "UVM_ERROR a.sv(1) @ 0: t [E] m";
        const FATAL: &str = "UVM_FATAL @ 0: reporter [INVTST] m";
        let judged = |code, lines: &[&str]| judge(None, exited(code), Some(&uvm(lines)), 0);
        assert_eq!(judged(0, &[SUMMARY]), Verdict::Pass);
        assert_eq!(judged(0, &[ERROR, SUMMARY]), Verdict::Fail(vec![FailReason::UvmError(1)]));
        assert_eq!(judged(0, &[FATAL, SUMMARY]), Verdict::Fail(vec![FailReason::UvmFatal(1)]));
        assert_eq!(judged(0, &[]), Verdict::Fail(vec![FailReason::NoUvmSummary]));
        let crash = 0xC000_0005_u32 as i32;
        let reasons = vec![FailReason::NoUvmSummary, FailReason::ExitCode(crash)];
        assert_eq!(judged(crash, &[]), Verdict::Fail(reasons));
        assert_eq!(FailReason::ExitCode(crash).to_string(), "crashed (0xC0000005)");
    }

    #[test]
    fn errors_only_counted_in_the_summary_still_fail() {
        let parser = uvm(&["--- UVM Report Summary ---", "UVM_ERROR :    2"]);
        let verdict = judge(None, exited(0), Some(&parser), 0);
        assert_eq!(verdict, Verdict::Fail(vec![FailReason::UvmError(2)]));
    }

    #[test]
    fn without_uvm_logged_errors_decide() {
        assert_eq!(judge(None, exited(0), None, 0), Verdict::Pass);
        assert!(!judge(None, exited(0), None, 1).passed());
        assert!(!judge(None, exited(1), None, 0).passed());
        assert!(!judge(Some(FailReason::Cancelled), exited(0), None, 0).passed());
    }
}
