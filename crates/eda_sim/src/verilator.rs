//! Verilator command lines.

use crate::SimError;
use crate::cache::{BuildCache, Stage};
use crate::harness::{self, DRIVER, PROBE, Ports, STOP, WAIVER};
use eda_manifest::{BuildGraph, Profile, Role};
use eda_toolchain::{Tool, ToolCommand, Toolchain};
use std::path::Path;

pub(crate) const PROGRAM: &str = "Vtop.exe";
pub(crate) const FILELIST: &str = "resolved.f";

/// Verilator error codes that name a limitation of Verilator, not a mistake in the design.
pub(crate) const LIMITATIONS: &[&str] = &["UNSUPPORTED", "NOTIMING", "NEEDTIMINGOPT"];

/// Options that change the result. They go into the build key and onto the command line.
pub(crate) fn flags(graph: &BuildGraph) -> Vec<String> {
    let mut flags: Vec<String> =
        ["--timing", "--relative-includes", "--timescale"].into_iter().map(String::from).collect();
    flags.push(graph.timescale.clone());
    // Warnings are fatal by default, which would leave a design with one width mismatch without
    // any simulation. They are still reported.
    flags.push("-Wno-fatal".into());
    if graph.manifest.sim.profile == Profile::DebugWaves {
        for flag in ["--trace-fst", "--trace-structs", "--trace-max-array", "1024"] {
            flags.push(flag.into());
        }
    }
    flags.extend(graph.verilator_flags.iter().cloned());
    flags.extend(graph.manifest.sim.verilator_flags.iter().cloned());
    flags
}

/// Compiler settings, also part of the key.
///
/// `OPT_GLOBAL` covers Verilator's runtime with the FST writer. It stays optimised in every profile
/// because it is compiled once and then comes from the object cache.
pub(crate) fn optimisation(profile: Profile) -> &'static str {
    match profile {
        Profile::DebugWaves => "OPT_FAST=-O0 OPT_SLOW=-O0 OPT_GLOBAL=-O2",
        Profile::Fast => "OPT_FAST=-O2 OPT_SLOW=-O0 OPT_GLOBAL=-O2",
    }
}

/// Text of everything generated, for the build key.
pub(crate) fn harness_text(graph: &BuildGraph, toolchain: &Toolchain) -> String {
    let driver = if graph.has_testbench {
        harness::verilator_probe(graph)
    } else {
        // Port names follow from the sources, which are hashed separately.
        format!("{:?}\n{}", graph.manifest.harness, harness::driver(graph, &Ports::default()))
    };
    let parts = [
        driver.as_str(),
        harness::STOP_SOURCE,
        &harness::waiver(uvm_home(graph, toolchain).as_deref()),
        optimisation(graph.manifest.sim.profile),
    ];
    parts.join("\0")
}

fn uvm_home(graph: &BuildGraph, toolchain: &Toolchain) -> Option<String> {
    graph.manifest.uvm.enabled.then(|| toolchain.uvm_home().to_tool())
}

/// Which part of the design a command sees.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    Everything,
    RtlOnly,
}

/// Verilator's filelist dialect: entries are quoted and backslash is an escape.
pub(crate) fn filelist(graph: &BuildGraph, toolchain: &Toolchain, scope: Scope) -> String {
    let quote = |text: &str| format!("\"{}\"\n", text.replace('\\', r"\\").replace('"', "\\\""));
    let mut list = String::new();
    let uvm = uvm_home(graph, toolchain).filter(|_| scope == Scope::Everything);
    if let Some(home) = &uvm {
        list += &quote(&format!("+incdir+{home}"));
        // UVM derives UVM_REGEX_NO_DPI from this one, and Verilator predefines VERILATOR. Giving
        // either on the command line as well is reported as a conflicting definition.
        list += &quote("+define+UVM_NO_DPI");
    }
    for dir in &graph.incdirs {
        list += &quote(&format!("+incdir+{dir}"));
    }
    for (name, value) in &graph.defines {
        list += &match value {
            Some(value) => quote(&format!("+define+{name}={value}")),
            None => quote(&format!("+define+{name}")),
        };
    }
    for config in &graph.verilator_configs {
        list += &quote(&config.path.to_tool());
    }
    for dir in &graph.lib_dirs {
        list += &format!("-y {}", quote(&dir.to_tool()));
    }
    if !graph.lib_dirs.is_empty() {
        list += &quote(&format!("+libext+{}", graph.lib_exts.join("+")));
    }
    if let Some(home) = &uvm {
        list += &quote(&format!("{home}/uvm_pkg.sv"));
    }
    for source in &graph.sources {
        let is_wanted = match scope {
            Scope::Everything => source.role != Role::Unused,
            Scope::RtlOnly => source.role == Role::Rtl,
        };
        if is_wanted {
            list += &quote(&source.path.to_tool());
        }
    }
    for library in &graph.lib_files {
        list += &format!("-v {}", quote(&library.path.to_tool()));
    }
    list
}

pub(crate) fn lint(
    graph: &BuildGraph,
    toolchain: &Toolchain,
    dir: &Path,
    scope: Scope,
) -> Result<ToolCommand, SimError> {
    let uvm = uvm_home(graph, toolchain).filter(|_| scope == Scope::Everything);
    std::fs::write(dir.join(WAIVER), harness::waiver(uvm.as_deref()))?;
    std::fs::write(dir.join(FILELIST), filelist(graph, toolchain, scope))?;
    let command = toolchain
        .command(Tool::Verilator, dir)
        .args(["--lint-only", "-Wall"])
        .args(["--timing", "--relative-includes", "--timescale", &graph.timescale])
        .args(&graph.verilator_flags)
        .args(&graph.manifest.sim.verilator_flags);
    let command = match (scope, &graph.manifest.schematic.top) {
        (Scope::Everything, _) => command.args(["--top-module", &graph.manifest.project.top]),
        (Scope::RtlOnly, Some(top)) => command.args(["--top-module", top]),
        // Several roots are normal while only part of the design is looked at.
        (Scope::RtlOnly, None) => command.arg("-Wno-MULTITOP"),
    };
    Ok(command.args([WAIVER, "-f", FILELIST]))
}

/// Asks Verilator for the parsed design, to learn the ports of a top without a testbench.
pub(crate) fn describe(graph: &BuildGraph, toolchain: &Toolchain, stage: &Stage) -> ToolCommand {
    toolchain
        .command(Tool::Verilator, stage.dir())
        .args(["--json-only", "--prefix", "Vtop", "--Mdir", &stage.tool_path("json")])
        .args(["--top-module", &graph.manifest.project.top])
        .args(flags(graph))
        .args(["-f", FILELIST])
}

pub(crate) fn build(
    graph: &BuildGraph,
    toolchain: &Toolchain,
    cache: &BuildCache,
    stage: &Stage,
    ports: Option<&Ports>,
    jobs: usize,
) -> Result<ToolCommand, SimError> {
    stage.write(STOP, harness::STOP_SOURCE)?;
    let (mode, generated): (&[&str], _) = match ports {
        None => {
            stage.write(PROBE, &harness::verilator_probe(graph))?;
            (&["--binary"], PROBE)
        }
        Some(ports) => {
            stage.write(DRIVER, &harness::driver(graph, ports))?;
            (&["--cc", "--exe", "--build"], DRIVER)
        }
    };
    // VM_PARALLEL_BUILDS also avoids `verilator_includer`, which would need Python.
    let make_flags = format!(
        "CXX={} LINK={} VM_PARALLEL_BUILDS=1 {}",
        toolchain.tool_path("mingw-llvm/bin/clang++.exe"),
        toolchain.tool_path("mingw-llvm/bin/clang++.exe"),
        optimisation(graph.manifest.sim.profile),
    );
    Ok(toolchain
        .command(Tool::Verilator, stage.dir())
        .args(mode)
        .args(flags(graph))
        .args(["-j", &jobs.to_string()])
        .args(["--prefix", "Vtop", "--Mdir", &eda_core::to_tool_string(stage.dir()), "-o", PROGRAM])
        .args(["--top-module", &graph.manifest.project.top])
        .args(["--MAKEFLAGS", &make_flags])
        // --binary defines VL_TIME_CONTEXT by itself. The generated driver needs it as well, or the
        // runtime asks for SystemC's sc_time_stamp().
        .args(["-CFLAGS", "-Wno-deprecated-declarations -DVL_TIME_CONTEXT"])
        // Static, so the executable does not depend on the compiler's DLLs, and with more than
        // Windows' 1 MiB of stack for deep class hierarchies.
        .args(["-LDFLAGS", "-static -Wl,--stack,67108864"])
        .args([WAIVER, "-f", FILELIST])
        .args(graph.parameters.iter().map(|(name, value)| format!("-G{name}={value}")))
        .args(graph.c_sources.iter().map(|source| source.path.to_tool()))
        .args([generated, STOP])
        // Verilator's supported way to rebuild only what changed. Each key gets a new directory,
        // so make alone would compile everything again.
        .env("OBJCACHE", "ccache")
        .env("CCACHE_DIR", cache.object_dir())
        // Cached precompiled headers name this directory, see `Stage`.
        .env("CCACHE_NAMESPACE", eda_core::to_tool_string(stage.dir()))
        .env("CCACHE_MAXSIZE", format!("{}k", (cache.object_limit() / 1000).max(1)))
        .env("USERPROFILE", cache.home()?))
}

pub(crate) fn prepare(
    graph: &BuildGraph,
    toolchain: &Toolchain,
    stage: &Stage,
) -> Result<(), SimError> {
    stage.write(WAIVER, &harness::waiver(uvm_home(graph, toolchain).as_deref()))?;
    stage.write(FILELIST, &filelist(graph, toolchain, Scope::Everything))?;
    Ok(())
}

/// Number of compiler runs make is about to start, from the makefiles Verilator wrote.
pub(crate) fn translation_units(dir: &Path) -> u32 {
    const LISTS: &[&str] = &["VM_CLASSES_", "VM_SUPPORT_", "VM_GLOBAL_", "VM_USER_CLASSES"];
    let mut units = 0;
    for makefile in ["Vtop_classes.mk", "Vtop.mk"] {
        let mut counting = false;
        for line in std::fs::read_to_string(dir.join(makefile)).unwrap_or_default().lines() {
            if line.starts_with("  ") {
                units += u32::from(counting);
            } else {
                counting = LISTS.iter().any(|list| line.starts_with(list));
            }
        }
    }
    // Two precompiled headers, one per optimisation level.
    units + 2
}
