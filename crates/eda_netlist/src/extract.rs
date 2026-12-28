//! Runs Yosys on the RTL sources and caches the result.

use crate::graph::{Netlist, NetlistError};
use eda_core::{
    CanonPath, Diagnostic, Location, Severity, ToolKind, space_free_alias, to_tool_string,
};
use eda_manifest::BuildGraph;
use eda_toolchain::{ExitCause, Tool, Toolchain};
use regex::Regex;
use std::io;
use std::path::Path;
use std::sync::LazyLock;
use tokio_util::sync::CancellationToken;

const NETLIST: &str = "netlist.json";
/// `flatten` gives every net and cell a hierarchical name, so a cone can cross module boundaries
/// and cells can be grouped by instance.
const PASSES: &str = "proc\nflatten\nopt_clean\n";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrontEnd {
    /// `read_verilog -sv` of the native build.
    Yosys,
    /// `read_slang`. Accepts far more SystemVerilog, for example `import` in a module header.
    Slang,
}

#[derive(Debug, thiserror::Error)]
pub enum ExtractError {
    #[error("there is no RTL below the top module: name its top in `schematic.top`")]
    NoSources,
    #[error("Yosys could not read the design:\n{}", list(.0))]
    Rejected(Vec<Diagnostic>),
    #[error("cancelled")]
    Cancelled,
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Netlist(#[from] NetlistError),
}

fn list(diagnostics: &[Diagnostic]) -> String {
    let lines: Vec<_> = diagnostics.iter().map(ToString::to_string).collect();
    lines.join("\n")
}

#[derive(Debug)]
pub struct Extraction {
    pub netlist: Netlist,
    pub front_end: FrontEnd,
    pub from_cache: bool,
}

/// Extracts the netlist of the RTL, or loads it if this exact RTL was extracted before.
pub async fn extract(
    graph: &BuildGraph,
    toolchain: &Toolchain,
    cancel: &CancellationToken,
) -> Result<Extraction, ExtractError> {
    if graph.rtl().next().is_none() {
        return Err(ExtractError::NoSources);
    }
    let mounts = Mounts::new(graph);
    let key = graph.netlist_key(toolchain.hash(), &[PASSES.to_owned()]);
    let dir = graph.cache_dir().join("netlists").join(key.dir_name());
    for front_end in [FrontEnd::Yosys, FrontEnd::Slang] {
        let path = dir.join(file_name(front_end));
        if let Ok(text) = std::fs::read(&path)
            && let Ok(netlist) = Netlist::parse(&text, |file| mounts.host(file))
        {
            return Ok(Extraction { netlist, front_end, from_cache: true });
        }
    }

    std::fs::create_dir_all(&dir)?;
    let native = run_native(graph, toolchain, &dir, &mounts, cancel).await?;
    let (front_end, diagnostics) = if native.is_empty() {
        (FrontEnd::Yosys, native)
    } else {
        (FrontEnd::Slang, run_slang(graph, toolchain, &dir, &mounts, cancel).await?)
    };
    if !diagnostics.is_empty() {
        return Err(ExtractError::Rejected(diagnostics));
    }
    let text = std::fs::read(dir.join(NETLIST))?;
    let netlist = Netlist::parse(&text, |file| mounts.host(file))?;
    // Renamed last, so an interrupted run is not taken for a result.
    std::fs::rename(dir.join(NETLIST), dir.join(file_name(front_end)))?;
    Ok(Extraction { netlist, front_end, from_cache: false })
}

fn file_name(front_end: FrontEnd) -> &'static str {
    match front_end {
        FrontEnd::Yosys => "yosys.json",
        FrontEnd::Slang => "slang.json",
    }
}

/// Returns the name of the copy, relative to the directory Yosys runs in.
fn copy_headers(graph: &BuildGraph, incdir: &CanonPath, target: &Path) -> io::Result<String> {
    for include in &graph.includes {
        if let Some(relative) = include.path.relative_to(incdir) {
            let copy = target.join(relative);
            std::fs::create_dir_all(copy.parent().unwrap_or(target))?;
            std::fs::copy(&include.path, copy)?;
        }
    }
    std::fs::create_dir_all(target)?;
    Ok(target.file_name().unwrap_or_default().to_string_lossy().into_owned())
}

/// Returns the errors; empty means success.
async fn run_native(
    graph: &BuildGraph,
    toolchain: &Toolchain,
    dir: &Path,
    mounts: &Mounts,
    cancel: &CancellationToken,
) -> Result<Vec<Diagnostic>, ExtractError> {
    let mut script = String::from("read_verilog -sv");
    for (name, value) in &graph.defines {
        script += &match value {
            Some(value) => format!(" -D{name}={value}"),
            None => format!(" -D{name}"),
        };
    }
    for (at, incdir) in graph.incdirs.iter().enumerate() {
        // Yosys only accepts quotes around a whole word, and `"-Idir"` is then taken for a file.
        // Many volumes have no short names either, so the headers in use are copied next to the
        // script. `Mounts::host` translates the copies back.
        let dir = match space_free_alias(incdir.as_path()) {
            Some(alias) => to_tool_string(alias),
            None => copy_headers(graph, incdir, &dir.join(format!("h{at}")))?,
        };
        script += &format!(" -I{dir}");
    }
    for source in graph.rtl() {
        script += &format!(" \"{}\"", source.path);
    }
    let top = match &graph.manifest.schematic.top {
        Some(top) => format!("-top {top}"),
        None => "-auto-top".into(),
    };
    let mut errors = Vec::new();
    for check in ["-check ", ""] {
        // A script file, because a long source list does not fit on a Windows command line.
        let text = format!("{script}\nhierarchy {check}{top}\n{PASSES}write_json {NETLIST}\n");
        std::fs::write(dir.join("extract.ys"), text)?;
        let command = toolchain.command(Tool::Yosys, dir).args(["-q", "-s", "extract.ys"]);
        errors =
            collect(command, cancel, |line| yosys_message(line, |file| mounts.host(file))).await?;
        // Vendor primitives and encrypted cores have no source. Without the check they stay in the
        // netlist as boxes.
        if !errors.iter().any(|error| error.message.contains("is not part of the design")) {
            break;
        }
    }
    Ok(errors)
}

async fn run_slang(
    graph: &BuildGraph,
    toolchain: &Toolchain,
    dir: &Path,
    mounts: &Mounts,
    cancel: &CancellationToken,
) -> Result<Vec<Diagnostic>, ExtractError> {
    let mut list = String::new();
    for (name, value) in &graph.defines {
        let value = value.as_deref().map(|value| format!("={value}")).unwrap_or_default();
        list += &format!("\"-D{name}{}\"\n", value.replace('"', "\\\""));
    }
    for dir in &graph.incdirs {
        list += &format!("\"-I{}\"\n", mounts.guest(dir));
    }
    for source in graph.rtl() {
        list += &format!("\"{}\"\n", mounts.guest(&source.path));
    }
    if let Some(top) = &graph.manifest.schematic.top {
        list += &format!("--top {top}\n");
    }
    std::fs::write(dir.join("extract.f"), list)?;
    // The module has no threads. Delays, initial blocks and assertions have no place in a
    // schematic. An empty module with ports is how slang expects vendor primitives to be declared.
    let script = format!(
        "read_slang --threads 1 --ignore-timing --ignore-initial --ignore-assertions \
         --empty-blackboxes -f /out/extract.f; {}; write_json /out/{NETLIST}",
        PASSES.trim().replace('\n', "; ")
    );
    let mut command = toolchain.command(Tool::Wasmtime, dir).args([
        "run",
        "-W",
        "exceptions=y",
        "-C",
        "cache=n",
        "--allow-precompiled",
        "--dir",
        &format!("{}::/out", to_tool_string(dir)),
    ]);
    for (host, guest) in &mounts.roots {
        command = command.args(["--dir", &format!("{host}::/{guest}")]);
    }
    let command = command.args([&toolchain.slang_module(), "-q", "-p", &script]);
    collect(command, cancel, |line| {
        slang_message(line, |file| mounts.host(file))
            .or_else(|| yosys_message(line, |file| mounts.host(file)))
    })
    .await
}

async fn collect(
    command: eda_toolchain::ToolCommand,
    cancel: &CancellationToken,
    parse: impl Fn(&str) -> Option<Diagnostic>,
) -> Result<Vec<Diagnostic>, ExtractError> {
    let mut errors = Vec::new();
    let mut last_line = String::new();
    let exit = command
        .run(cancel, None, |_, line| {
            errors.extend(parse(line).filter(|found| found.severity == Severity::Error));
            if !line.trim().is_empty() {
                last_line = line.to_owned();
            }
        })
        .await?;
    if exit.cause == ExitCause::Cancelled {
        return Err(ExtractError::Cancelled);
    }
    if exit.success() {
        return Ok(Vec::new());
    }
    if errors.is_empty() {
        let message = format!("exit code {}: {last_line}", exit.code);
        errors.push(Diagnostic::new(Severity::Error, ToolKind::Yosys, message));
    }
    Ok(errors)
}

static YOSYS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:(\S.*?):(\d+): )?(ERROR|Warning): (.*)$").expect("pattern is valid")
});
static SLANG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(\S.*?):(\d+):(\d+): (error|warning): (.*)$").expect("pattern is valid")
});

fn yosys_message(line: &str, host: impl Fn(&str) -> String) -> Option<Diagnostic> {
    let found = YOSYS.captures(line)?;
    let severity = if &found[3] == "ERROR" { Severity::Error } else { Severity::Warning };
    let mut diagnostic = Diagnostic::new(severity, ToolKind::Yosys, &found[4]);
    diagnostic.location = found
        .get(1)
        .map(|file| Location::new(host(file.as_str()), found[2].parse().unwrap_or(1), None));
    Some(diagnostic)
}

fn slang_message(line: &str, host: impl Fn(&str) -> String) -> Option<Diagnostic> {
    let found = SLANG.captures(line)?;
    let severity = if &found[4] == "error" { Severity::Error } else { Severity::Warning };
    let place =
        Location::new(host(&found[1]), found[2].parse().unwrap_or(1), found[3].parse().ok());
    Some(Diagnostic::new(severity, ToolKind::Yosys, &found[5]).at(place))
}

/// Names under which the tools see directories of the host.
struct Mounts {
    /// Host directory and its name inside the WebAssembly module, which sees nothing else of the
    /// disk.
    roots: Vec<(String, String)>,
    /// Include directories by position: `h0` is the copy of the first.
    incdirs: Vec<String>,
}

impl Mounts {
    fn new(graph: &BuildGraph) -> Self {
        let mut roots = vec![graph.root.to_tool()];
        let files = graph.rtl().map(|source| &source.path);
        let headers = graph.includes.iter().map(|include| &include.path);
        let incdirs: Vec<String> = graph.incdirs.iter().map(CanonPath::to_tool).collect();
        let parents = files
            .chain(headers)
            .filter_map(|file| file.as_path().parent())
            .map(to_tool_string)
            .chain(incdirs.iter().cloned());
        for dir in parents {
            if !roots.iter().any(|root| below(&dir, root).is_some()) {
                roots.push(dir);
            }
        }
        let roots = roots.into_iter().enumerate().map(|(at, root)| (root, format!("m{at}")));
        Self { roots: roots.collect(), incdirs }
    }

    fn guest(&self, path: &CanonPath) -> String {
        let path = path.to_tool();
        let place = self.roots.iter().find_map(|(host, guest)| Some((guest, below(&path, host)?)));
        match place {
            Some((guest, "")) => format!("/{guest}"),
            Some((guest, rest)) => format!("/{guest}/{rest}"),
            None => path,
        }
    }

    /// Yosys reports paths inside the module without the leading slash.
    fn host(&self, path: &str) -> String {
        let inner = path.trim_start_matches('/');
        let mounted =
            self.roots.iter().find_map(|(host, guest)| Some((host, below(inner, guest)?)));
        let copied = || {
            let mut copies = self.incdirs.iter().enumerate();
            copies.find_map(|(at, host)| Some((host, below(inner, &format!("h{at}"))?)))
        };
        match mounted.or_else(copied) {
            Some((host, rest)) if !rest.is_empty() => format!("{host}/{rest}"),
            _ => path.to_owned(),
        }
    }
}

/// The part of `path` below `dir`, or `None` if it is elsewhere.
fn below<'a>(path: &'a str, dir: &str) -> Option<&'a str> {
    let rest = path.strip_prefix(dir)?;
    if rest.is_empty() { Some(rest) } else { rest.strip_prefix('/') }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mounted_paths_translate_both_ways() {
        let mounts = Mounts {
            roots: vec![("C:/my ws".into(), "m0".into()), ("D:/ip".into(), "m1".into())],
            incdirs: vec!["C:/my ws/inc".into(), "D:/ip/my inc".into()],
        };
        assert_eq!(mounts.host("m0/rtl/a.sv"), "C:/my ws/rtl/a.sv");
        assert_eq!(mounts.host("h1/sub/x.svh"), "D:/ip/my inc/sub/x.svh");
        assert_eq!(mounts.host("/m1/b.sv"), "D:/ip/b.sv");
        assert_eq!(mounts.host("m10/b.sv"), "m10/b.sv");
        assert_eq!(below("C:/my ws2/a.sv", "C:/my ws"), None);
        assert_eq!(below("C:/my ws", "C:/my ws"), Some(""));
    }

    #[test]
    fn messages_of_both_front_ends() {
        let same = |file: &str| file.to_owned();
        let error =
            yosys_message("C:/w/a.sv:6: ERROR: syntax error, unexpected TOK_IMPORT", same).unwrap();
        assert_eq!(error.location.unwrap().to_string(), "C:/w/a.sv:6");
        assert_eq!(yosys_message("ERROR: Bad command", same).unwrap().location, None);
        let error =
            slang_message("m0/a.sv:3:14: error: use of undeclared identifier 'q'", same).unwrap();
        assert_eq!(error.location.unwrap().column, Some(14));
    }
}
