//! The engine without the editor, for scripts, CI and debugging.

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand, ValueEnum};
use eda_core::{
    CacheOutcome, CanonPath, EngineEvent, EventSink, Severity, SimEngine, UvmSeverity, Verdict,
};
use eda_manifest::{BuildGraph, FactsCache, MANIFEST_NAME, Seeds, sync_language_servers};
use eda_netlist::{ConeOptions, extract};
use eda_project::edit::ManifestEditor;
use eda_project::{Import, Template, create_project, testbench_for, testbench_name};
use eda_sim::{Backend, BuildCache, LocalBackend, SimRequest};
use eda_toolchain::{Lock, Toolchain, Verify};
use std::io::{IsTerminal, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;
use tokio_util::sync::CancellationToken;

#[derive(Parser)]
#[command(name = env!("CARGO_BIN_NAME"), version = include_str!("../../../VERSION").trim_ascii_end(), about)]
struct Cli {
    /// Workspace directory containing ide.toml. Defaults to the nearest one above the current
    /// directory.
    #[arg(short = 'C', long, global = true)]
    workspace: Option<PathBuf>,
    /// Toolchain directory. Defaults to $EDA_TOOLCHAINS, then to `toolchains` next to the
    /// executable.
    #[arg(long, global = true)]
    toolchains: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create a project in a new directory.
    New {
        /// Also the name of the first module.
        path: PathBuf,
        #[arg(long, value_enum, default_value_t = NewTemplate::Directed)]
        template: NewTemplate,
    },
    /// Make an ide.toml for a folder of existing sources.
    Import {
        #[arg(default_value = ".")]
        folder: PathBuf,
        /// Print the manifest and write nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Write a testbench for a module and add it to the project.
    Testbench {
        /// The file with the module.
        file: PathBuf,
    },
    /// Check the sources without building.
    Lint,
    /// Build and run one seed, or several with --seeds.
    Run(RunArgs),
    /// Print the resolved build graph as JSON.
    Graph,
    /// Print the build key.
    Key {
        #[arg(long, value_parser = parse_engine)]
        engine: Option<SimEngine>,
    },
    /// List the logic around a net: its drivers and loads.
    Cone {
        /// Hierarchical name, for example tb.dut.full.
        net: String,
        #[arg(long)]
        cross_registers: bool,
    },
    /// Write the configuration files of the language servers.
    Lsp,
    /// Show what the workspace cache holds.
    Cache,
    /// Check or record the bundled tools.
    Toolchain {
        #[command(subcommand)]
        action: ToolchainAction,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum NewTemplate {
    /// A plain Verilog-2001 design and testbench (.v).
    Verilog,
    /// ide.toml and empty directories.
    Blank,
    /// A design and a testbench that checks it.
    Directed,
    /// A design in a complete UVM environment.
    Uvm,
}

#[derive(Args)]
struct RunArgs {
    /// A seed, a list or a range: 7, 1,5,9 or 1..20. `all` takes regression.seeds.
    #[arg(long)]
    seeds: Option<String>,
    #[arg(long, value_parser = parse_engine)]
    engine: Option<SimEngine>,
    /// UVM test name.
    #[arg(long)]
    test: Option<String>,
    #[arg(long)]
    verbosity: Option<String>,
    #[arg(short, long, default_value_t = 0)]
    jobs: usize,
    /// Do not print the simulator's output.
    #[arg(short, long)]
    quiet: bool,
    /// Further plusargs.
    plusargs: Vec<String>,
}

#[derive(Subcommand)]
enum ToolchainAction {
    /// Hash every file and compare with manifest.lock.
    Verify,
    /// Write manifest.lock for the files as they are now.
    Lock {
        /// JSON file with versions and origins.
        #[arg(long)]
        sources: PathBuf,
    },
}

fn parse_engine(text: &str) -> Result<SimEngine, String> {
    match text {
        "verilator" => Ok(SimEngine::Verilator),
        "icarus" => Ok(SimEngine::Icarus),
        _ => Err("expected `verilator` or `icarus`".into()),
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    match run(Cli::parse()).await {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::from(2)
        }
    }
}

/// `Ok(false)` means the tools ran and the design failed.
async fn run(cli: Cli) -> Result<bool> {
    if let Command::Toolchain { action } = &cli.command {
        return toolchain_command(&toolchain_dir(&cli)?, action);
    }
    if let Command::New { path, template } = &cli.command {
        return new_command(path, *template);
    }
    if let Command::Import { folder, dry_run } = &cli.command {
        let import = Import::scan(&std::path::absolute(folder)?)?;
        if *dry_run {
            print!("{}", import.manifest);
        } else {
            println!("{}", import.write()?.display());
        }
        for note in &import.notes {
            eprintln!("note: {note}");
        }
        return Ok(true);
    }
    let manifest = manifest_path(&cli)?;
    let facts = FactsCache::default();
    let toolchain = toolchain_dir(&cli).ok().map(|dir| Toolchain::open(&dir, Verify::Cached));
    let uvm_home = toolchain.as_ref().and_then(|t| t.as_ref().ok()).map(|t| t.uvm_home().clone());
    let graph = Arc::new(BuildGraph::resolve(&manifest, uvm_home.as_ref(), &facts)?);
    let backend = || -> Result<LocalBackend> {
        let toolchain =
            toolchain.context("no toolchain found: run tools/fetch-toolchains.ps1")??;
        Ok(LocalBackend::new(Arc::new(toolchain)))
    };

    match cli.command {
        Command::Graph => println!("{}", serde_json::to_string_pretty(&*graph)?),
        Command::Key { engine } => {
            println!("{}", backend()?.key(&graph, engine.unwrap_or(graph.manifest.sim.engine)));
        }
        Command::Cone { net, cross_registers } => {
            let backend = backend()?;
            let extraction = extract(&graph, backend.toolchain(), &cancel_on_ctrl_c()).await?;
            let schematic = &graph.manifest.schematic;
            let options = ConeOptions {
                fan_in: schematic.fan_in,
                fan_out: schematic.fan_out,
                cross_registers: cross_registers || schematic.cross_registers,
                max_nodes: schematic.max_nodes,
            };
            let cone = extraction.netlist.cone(&net, &options);
            let cone = cone.with_context(|| format!("`{net}` is not in the netlist"))?;
            let source = if extraction.from_cache { "cached" } else { "extracted" };
            println!(
                "{} [{}] ({source}, {:?} front end)",
                cone.net, cone.width, extraction.front_end
            );
            for node in &cone.nodes {
                let place = node.location.as_ref().map(ToString::to_string).unwrap_or_default();
                println!("{:>+3}  {:<14} {:<20} {place}", node.distance, node.title, node.detail);
            }
        }
        Command::Lsp => {
            let sync = sync_language_servers(&graph, uvm_home.as_ref())?;
            println!("SVLS_CONFIG={}  ({:?})", sync.svls_config.display(), sync.svls);
            if let Some(rules) = &sync.svlint_config {
                println!("SVLINT_CONFIG={}", rules.display());
            }
            println!("{}  ({:?})", sync.verible_options().join(" "), sync.verible);
        }
        Command::Cache => {
            let usage = BuildCache::open(&graph)?.usage(&graph);
            let megabytes = |bytes: u64| bytes as f64 / 1e6;
            println!(
                "builds   {:>9.1} MB in {} entries",
                megabytes(usage.build_bytes),
                usage.builds
            );
            println!("objects  {:>9.1} MB", megabytes(usage.object_bytes));
            println!("limit    {:>9.1} MB for both", megabytes(usage.limit_bytes));
            println!(
                "runs     {:>9.1} MB (logs and waveforms, not limited)",
                megabytes(usage.run_bytes)
            );
        }
        Command::Lint => {
            print_warnings(&graph);
            let report =
                backend()?.lint(graph.clone(), printer(graph, true), cancel_on_ctrl_c()).await?;
            let count =
                |severity| report.diagnostics.iter().filter(|d| d.severity == severity).count();
            let errors = count(Severity::Error);
            println!(
                "{errors} errors, {} warnings in {:.2} s",
                count(Severity::Warning),
                report.seconds
            );
            return Ok(errors == 0);
        }
        Command::Run(arguments) => {
            print_warnings(&graph);
            let seeds = match arguments.seeds.as_deref() {
                None => Vec::new(),
                Some("all") => graph.manifest.regression.seeds.0.clone(),
                Some(text) => Seeds::parse(text).map_err(anyhow::Error::msg)?.0,
            };
            let request = SimRequest {
                engine: arguments.engine,
                seeds,
                jobs: arguments.jobs,
                test: arguments.test,
                verbosity: arguments.verbosity,
                plusargs: arguments.plusargs,
            };
            let sink = printer(graph.clone(), arguments.quiet);
            let summary = backend()?.simulate(graph, request, sink, cancel_on_ctrl_c()).await?;
            println!(
                "{} passed, {} failed; {} {} ({:.1} s), {:.1} s in total; run {}",
                summary.passed(),
                summary.failed(),
                summary.engine,
                match summary.cache {
                    CacheOutcome::Hit => "from cache",
                    CacheOutcome::Miss => "built",
                },
                summary.build_time.as_secs_f64(),
                summary.total_time.as_secs_f64(),
                summary.run_id,
            );
            return Ok(summary.failed() == 0);
        }
        Command::Testbench { file } => {
            let path = std::path::absolute(file)?;
            let text = std::fs::read_to_string(&path)?;
            let root = graph.root.as_path();
            let sources = graph.sources.iter().map(|source| source.path.as_path());
            let bench =
                testbench_for(root, &path, &text, 1, sources).map_err(anyhow::Error::msg)?;
            let target = bench.directory.join(&bench.file.name);
            let created = std::fs::File::create_new(&target)
                .and_then(|mut file| file.write_all(bench.file.text.as_bytes()));
            created.with_context(|| format!("cannot create {}", target.display()))?;
            let manifest_text = std::fs::read_to_string(&manifest)?;
            let mut editor = ManifestEditor::parse(&manifest_text)?;
            editor.add_file(&CanonPath::new(&target)?.key_name(&graph.root));
            editor.set_top(&testbench_name(&bench.module));
            eda_core::write_atomic(&manifest, editor.finish().as_bytes())?;
            println!("{}", target.display());
        }
        Command::New { .. } | Command::Import { .. } | Command::Toolchain { .. } => {
            unreachable!("handled above")
        }
    }
    Ok(true)
}

fn print_warnings(graph: &BuildGraph) {
    for warning in &graph.warnings {
        println!("{warning}");
    }
}

fn cancel_on_ctrl_c() -> CancellationToken {
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            eprintln!("stopping...");
            trigger.cancel();
        }
    });
    cancel
}

fn printer(graph: Arc<BuildGraph>, quiet: bool) -> EventSink {
    let interactive = std::io::stderr().is_terminal();
    let show = move |path: &str| {
        let root = format!("{}/", graph.root);
        path.strip_prefix(&root).unwrap_or(path).to_owned()
    };
    Arc::new(move |event| match event {
        EngineEvent::BuildStarted { key, engine } => println!("{engine} build {}", key.short()),
        EngineEvent::Cache { outcome, .. } => println!("cache {outcome:?}"),
        EngineEvent::CompileProgress { done, total } => {
            if interactive {
                eprint!("\rcompiling {done}/{total} ");
            }
            if done == total && interactive {
                eprintln!();
            }
        }
        EngineEvent::Diagnostic(mut diagnostic) => {
            if let Some(location) = &mut diagnostic.location {
                location.file = show(&location.file);
            }
            println!("{diagnostic}");
        }
        EngineEvent::FallbackAvailable { engine, reason } => {
            println!("{engine} may accept this design ({reason}): try --engine {engine}");
        }
        EngineEvent::Log { line, .. } if !quiet => println!("  {line}"),
        EngineEvent::Uvm { seed, event } if quiet && event.severity >= UvmSeverity::Error => {
            let place = match (&event.file, event.line) {
                (Some(file), Some(line)) => format!("{}:{line}", show(file)),
                _ => "-".into(),
            };
            println!(
                "  seed {seed} @ {} ps {} [{}] {} ({place})",
                event.time_ps, event.component, event.id, event.message
            );
        }
        EngineEvent::SeedFinished { result, finished, total } => {
            let seconds = result.duration.as_secs_f64();
            match &result.verdict {
                Verdict::Pass => {
                    println!("[{finished}/{total}] seed {:<4} pass  {seconds:.2} s", result.seed);
                }
                Verdict::Fail(reasons) => {
                    let reasons: Vec<_> = reasons.iter().map(ToString::to_string).collect();
                    println!(
                        "[{finished}/{total}] seed {:<4} FAIL  {seconds:.2} s  {}  {}",
                        result.seed,
                        reasons.join(", "),
                        result.log.display()
                    );
                }
            }
        }
        _ => {}
    })
}

fn manifest_path(cli: &Cli) -> Result<PathBuf> {
    if let Some(dir) = &cli.workspace {
        return Ok(dir.join(MANIFEST_NAME));
    }
    let here = std::env::current_dir()?;
    here.ancestors()
        .map(|dir| dir.join(MANIFEST_NAME))
        .find(|path| path.is_file())
        .with_context(|| format!("no {MANIFEST_NAME} in {} or above it", here.display()))
}

fn toolchain_dir(cli: &Cli) -> Result<PathBuf> {
    let variable = || std::env::var_os("EDA_TOOLCHAINS").map(PathBuf::from);
    let dir = cli.toolchains.clone().or_else(variable).or_else(Toolchain::locate);
    dir.context("no toolchain directory with a manifest.lock found: pass --toolchains")
}

fn new_command(path: &Path, template: NewTemplate) -> Result<bool> {
    let path = std::path::absolute(path)?;
    let name = path.file_name().context("the project needs a name")?.to_string_lossy().into_owned();
    let template = match template {
        NewTemplate::Verilog => Template::Verilog,
        NewTemplate::Blank => Template::Blank,
        NewTemplate::Directed => Template::Directed,
        NewTemplate::Uvm => Template::Uvm,
    };
    let project = create_project(path.parent().unwrap_or(Path::new(".")), &name, template)?;
    println!("{}", project.root.display());
    Ok(true)
}

fn toolchain_command(dir: &Path, action: &ToolchainAction) -> Result<bool> {
    let started = Instant::now();
    match action {
        ToolchainAction::Verify => {
            let lock = Lock::read(dir)?;
            let report = lock.verify(dir, Verify::Full)?;
            println!("{} files in {:.2} s", report.files_checked, started.elapsed().as_secs_f64());
            for (name, tool) in &lock.tools {
                println!("  {name:<11} {}", tool.source.version);
            }
            if !report.is_clean() {
                bail!("the toolchain does not match manifest.lock:\n{report}");
            }
            println!("all files match manifest.lock");
        }
        ToolchainAction::Lock { sources } => {
            let sources = std::fs::read(sources)
                .with_context(|| format!("cannot read {}", sources.display()))?;
            let lock = Lock::generate(dir, serde_json::from_slice(&sources)?)?;
            let path = dir.join("manifest.lock");
            std::fs::write(&path, lock.to_toml())?;
            println!("wrote {} in {:.2} s", path.display(), started.elapsed().as_secs_f64());
        }
    }
    Ok(true)
}
