//! Icarus Verilog command lines.

use crate::SimError;
use crate::cache::Stage;
use crate::harness::{self, PROBE};
use eda_manifest::{BuildGraph, Role};
use eda_toolchain::{Tool, ToolCommand, Toolchain};
use std::path::Path;

pub(crate) const PROGRAM: &str = "sim.vvp";
const FILELIST: &str = "resolved.f";

pub(crate) fn flags(graph: &BuildGraph) -> Vec<String> {
    let mut flags = vec!["-g2012".to_owned(), "-grelative-include".to_owned()];
    flags.extend(graph.manifest.sim.icarus_flags.iter().cloned());
    flags
}

/// Why this design cannot run on Icarus at all.
pub(crate) fn obstacle(graph: &BuildGraph) -> Option<&'static str> {
    if graph.manifest.uvm.enabled {
        Some("Icarus Verilog does not support the SystemVerilog classes UVM is built on")
    } else if !graph.has_testbench {
        Some("the generated C++ driver needs Verilator; for Icarus, write a testbench")
    } else if !graph.c_sources.is_empty() {
        Some("Icarus Verilog cannot link DPI-C sources")
    } else {
        None
    }
}

/// Icarus takes quotes in a command file literally, so entries are bare, one per line. A space in
/// `+incdir+` ends the entry whatever the quoting, so include directories and defines go on the
/// command line instead.
fn filelist(graph: &BuildGraph) -> String {
    let mut list = format!("+timescale+{}\n", graph.timescale);
    for library in &graph.lib_files {
        list += &format!("-v {}\n", library.path);
    }
    for source in graph.sources.iter().filter(|source| source.role != Role::Unused) {
        list += &format!("{}\n", source.path);
    }
    list
}

fn command(graph: &BuildGraph, toolchain: &Toolchain, dir: &Path) -> ToolCommand {
    let top = &graph.manifest.project.top;
    toolchain
        .command(Tool::Iverilog, dir)
        .args(flags(graph))
        .args(["-s", top])
        .args(graph.incdirs.iter().map(|dir| format!("-I{dir}")))
        .args(graph.defines.iter().map(|(name, value)| match value {
            Some(value) => format!("-D{name}={value}"),
            None => format!("-D{name}"),
        }))
        .args(graph.parameters.iter().map(|(name, value)| format!("-P{top}.{name}={value}")))
        .args(graph.lib_dirs.iter().map(|dir| format!("-y{dir}")))
        .args(graph.lib_exts.iter().map(|ext| format!("-Y{ext}")))
}

pub(crate) fn lint(
    graph: &BuildGraph,
    toolchain: &Toolchain,
    dir: &Path,
) -> Result<ToolCommand, SimError> {
    std::fs::write(dir.join(FILELIST), filelist(graph))?;
    Ok(command(graph, toolchain, dir).args([
        "-t",
        "null",
        "-Wall",
        "-Wno-timescale",
        "-f",
        FILELIST,
    ]))
}

pub(crate) fn build(
    graph: &BuildGraph,
    toolchain: &Toolchain,
    stage: &Stage,
) -> Result<ToolCommand, SimError> {
    stage.write(FILELIST, &filelist(graph))?;
    stage.write(PROBE, &harness::icarus_probe(graph))?;
    Ok(command(graph, toolchain, stage.dir()).args([
        "-s",
        "eda_probe",
        "-o",
        PROGRAM,
        "-f",
        FILELIST,
        PROBE,
    ]))
}
