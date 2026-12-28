//! Gives everything the IDE writes to the real tools. Needs `toolchains/`; start with
//! `cargo test -p eda_project --test tools --release -- --ignored`.

use eda_core::{RunSummary, Severity, SimEngine};
use eda_manifest::{BuildGraph, FactsCache, sync_language_servers};
use eda_project::edit::ManifestEditor;
use eda_project::{
    Import, Template, UvmComponent, UvmPackage, create_project, include_in_package, new_module,
    new_uvm_component, testbench_for, uvm_package_for,
};
use eda_sim::{Backend, LintReport, LocalBackend, SimError, SimRequest};
use eda_toolchain::{Tool, ToolCommand, Toolchain, Verify};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

fn backend() -> LocalBackend {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let toolchain = Toolchain::open(&repository.join("toolchains"), Verify::Cached).unwrap();
    LocalBackend::new(Arc::new(toolchain))
}

fn graph(root: &Path, backend: &LocalBackend) -> Arc<BuildGraph> {
    let home = backend.toolchain().uvm_home();
    let graph = BuildGraph::resolve(&root.join("ide.toml"), Some(home), &FactsCache::default());
    Arc::new(graph.unwrap())
}

async fn lint(root: &Path, backend: &LocalBackend) -> LintReport {
    let sink = Arc::new(|_| {});
    backend.lint(graph(root, backend), sink, CancellationToken::new()).await.unwrap()
}

async fn run(root: &Path, backend: &LocalBackend, engine: SimEngine) -> Arc<RunSummary> {
    let request = SimRequest { engine: Some(engine), seeds: vec![1], ..SimRequest::default() };
    let sink = Arc::new(|_| {});
    match backend.simulate(graph(root, backend), request, sink, CancellationToken::new()).await {
        Ok(summary) => summary,
        Err(SimError::Build { log, .. }) => {
            let text = std::fs::read_to_string(log).unwrap();
            let problems: Vec<_> = text.lines().filter(|line| line.contains("rror")).collect();
            panic!("build failed:\n{}", problems.join("\n"));
        }
        Err(error) => panic!("{error}"),
    }
}

fn assert_passes(summary: &RunSummary) {
    let result = &summary.seeds[0];
    let log = std::fs::read_to_string(&result.log).unwrap_or_default();
    assert!(result.verdict.passed(), "{:?}\n{log}", result.verdict);
    assert!(result.wave.as_ref().is_some_and(|wave| wave.is_file()), "there is no waveform");
}

fn edit_manifest(root: &Path, edit: impl FnOnce(&mut ManifestEditor)) {
    let path = root.join("ide.toml");
    let mut editor = ManifestEditor::parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
    edit(&mut editor);
    std::fs::write(path, editor.finish()).unwrap();
}

/// Writes a testbench the way the editor does and makes it the top.
fn add_testbench(root: &Path, source: &str) -> PathBuf {
    let path = root.join(source);
    let sources: Vec<PathBuf> = walk(root);
    let text = std::fs::read_to_string(&path).unwrap();
    let bench = testbench_for(root, &path, &text, 1, sources.iter().map(PathBuf::as_path)).unwrap();
    let target = bench.directory.join(&bench.file.name);
    std::fs::write(&target, bench.file.text).unwrap();
    edit_manifest(root, |editor| {
        editor.add_file(&format!("tb/{}", bench.file.name));
        editor.set_top(&eda_project::testbench_name(&bench.module));
    });
    target
}

fn walk(root: &Path) -> Vec<PathBuf> {
    ["rtl", "tb"]
        .iter()
        .flat_map(|directory| std::fs::read_dir(root.join(directory)).unwrap())
        .map(|entry| entry.unwrap().path())
        .collect()
}

#[tokio::test]
#[ignore = "needs the toolchain"]
async fn the_verilog_template_passes_on_both_engines() {
    let parent = tempfile::tempdir().unwrap();
    let backend = backend();
    let project = create_project(parent.path(), "plain_counter", Template::Verilog).unwrap();
    assert!(project.start.ends_with("rtl/plain_counter.v"));
    assert!(project.root.join("tb/plain_counter_tb.v").is_file());
    for engine in [SimEngine::Icarus, SimEngine::Verilator] {
        assert_passes(&*run(&project.root, &backend, engine).await);
    }
}

#[tokio::test]
#[ignore = "needs the toolchain"]
async fn the_directed_template_passes_on_both_engines() {
    let parent = tempfile::tempdir().unwrap();
    let backend = backend();
    let root = create_project(parent.path(), "counter", Template::Directed).unwrap().root;
    let report = lint(&root, &backend).await;
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    for engine in [SimEngine::Verilator, SimEngine::Icarus] {
        assert_passes(&*run(&root, &backend, engine).await);
    }
}

#[tokio::test]
#[ignore = "needs the toolchain"]
async fn the_uvm_template_passes_also_with_every_kind_of_component_added() {
    let parent = tempfile::tempdir().unwrap();
    let backend = backend();
    let root = create_project(parent.path(), "my bench", Template::Uvm).unwrap().root;
    let report = lint(&root, &backend).await;
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    assert_passes(&*run(&root, &backend, SimEngine::Verilator).await);

    let tb = root.join("tb");
    for kind in UvmComponent::ALL {
        let file = new_uvm_component(kind, &format!("extra_{}", &kind.base_class()[4..]));
        std::fs::write(tb.join(&file.name), &file.text).unwrap();
        let sources = walk(&root);
        let package = uvm_package_for(&tb, "my bench", sources.iter().map(PathBuf::as_path));
        let UvmPackage::Present(package) = package else {
            panic!("the package of the template was not found");
        };
        let read = |name: &str| std::fs::read_to_string(tb.join(name)).ok();
        let text = std::fs::read_to_string(&package).unwrap();
        std::fs::write(&package, include_in_package(&text, &file.name, kind, &read)).unwrap();
    }
    assert_passes(&*run(&root, &backend, SimEngine::Verilator).await);
}

#[tokio::test]
#[ignore = "needs the toolchain"]
async fn a_blank_project_grows_a_module_and_a_testbench() {
    let parent = tempfile::tempdir().unwrap();
    let backend = backend();
    let root = create_project(parent.path(), "blank", Template::Blank).unwrap().root;
    let sink = Arc::new(|_| {});
    let empty = backend.lint(graph(&root, &backend), sink, CancellationToken::new()).await;
    assert!(matches!(empty, Err(SimError::NoSources)));

    let module = new_module("first");
    std::fs::write(root.join("rtl").join(&module.name), module.text).unwrap();
    edit_manifest(&root, |editor| {
        editor.add_file("rtl/first.sv");
        editor.set_top("first");
    });
    let report = lint(&root, &backend).await;
    let errors = report.diagnostics.iter().filter(|d| d.severity == Severity::Error);
    assert_eq!(errors.count(), 0, "{:?}", report.diagnostics);
    add_testbench(&root, "rtl/first.sv");
    assert_passes(&*run(&root, &backend, SimEngine::Icarus).await);
}

const HARD: &[(&str, &str)] = &[
    (
        "rtl/bus_pkg.sv",
        "package bus_pkg;\n  typedef enum logic [1:0] {READ = 2'd1, WRITE = 2'd2} op_e;\n  \
         typedef struct packed {logic [7:0] tag; op_e op;} req_t;\nendpackage\n",
    ),
    (
        "rtl/bus_if.sv",
        "interface bus_if #(parameter int W = 8) (input logic clk, input logic rst_n);\n  \
         logic [W-1:0] data;\n  modport master (input clk, input rst_n, output data);\nendinterface\n",
    ),
    (
        "rtl/hard.sv",
        r#"module hard
  import bus_pkg::*;
#(
  parameter int unsigned WIDTH = 32, DEPTH = 16,
  parameter type T = logic [7:0],
  localparam int AW = $clog2(DEPTH)
) (
  input  logic                clk_i, rst_ni,
  input  logic [WIDTH-1:0]    a, b,
  input  logic [3:0][7:0]     lanes,
  input  op_e                 op,
  input  req_t                req,
  input  T                    word,
  input  logic [7:0]          memory [4],
  input                       en,
  output logic [WIDTH:0]      sum,
  output logic signed [AW:0]  level,
  output reg [7:0]            first,
  bus_if.master               bus
);
  always_ff @(posedge clk_i or negedge rst_ni) begin
    if (!rst_ni) begin
      sum      <= '0;
      level    <= '0;
      first    <= '0;
      bus.data <= '0;
    end else if (en) begin
      sum      <= {1'b0, a} + {1'b0, b};
      level    <= level + 1'b1;
      first    <= lanes[0] ^ memory[0] ^ word ^ req.tag;
      bus.data <= {6'd0, op};
    end
  end
endmodule
"#,
    ),
];

#[tokio::test]
#[ignore = "needs the toolchain"]
async fn a_testbench_for_a_parameterised_module_with_every_kind_of_port() {
    let parent = tempfile::tempdir().unwrap();
    let backend = backend();
    let root = create_project(parent.path(), "hard", Template::Blank).unwrap().root;
    for (path, text) in HARD {
        std::fs::write(root.join(path), text).unwrap();
        edit_manifest(&root, |editor| editor.add_file(path));
    }
    add_testbench(&root, "rtl/hard.sv");
    let report = lint(&root, &backend).await;
    let is_mismatch = |code: &str| code.starts_with("WIDTH") || code.starts_with("PIN");
    let mismatches: Vec<_> = report
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error || d.code.as_deref().is_some_and(is_mismatch))
        .collect();
    assert!(mismatches.is_empty(), "{mismatches:?}");
    assert_passes(&*run(&root, &backend, SimEngine::Verilator).await);
}

#[tokio::test]
#[ignore = "needs the toolchain"]
async fn an_old_module_gets_a_testbench_that_runs_on_both_engines() {
    let parent = tempfile::tempdir().unwrap();
    let backend = backend();
    let root = create_project(parent.path(), "old", Template::Blank).unwrap().root;
    let text = "module shift (q, clk, rst, d);\n  parameter N = 4;\n  input clk, rst;\n  input [N-1:0] d;\n  \
                output [N-1:0] q;\n  reg [N-1:0] q;\n  always @(posedge clk)\n    if (rst) q <= 0; else q <= d;\n\
                endmodule\n";
    std::fs::write(root.join("rtl/shift.v"), text).unwrap();
    edit_manifest(&root, |editor| editor.add_file("rtl/shift.v"));
    add_testbench(&root, "rtl/shift.v");
    for engine in [SimEngine::Verilator, SimEngine::Icarus] {
        assert_passes(&*run(&root, &backend, engine).await);
    }
}

#[tokio::test]
#[ignore = "needs the toolchain"]
async fn an_imported_folder_simulates() {
    let folder = tempfile::tempdir().unwrap();
    for (path, text) in [
        ("hdl/zz_pkg.sv", "package zz_pkg; localparam int N = 3; endpackage\n"),
        (
            "hdl/core.sv",
            "`include \"defs.vh\"\nmodule core import zz_pkg::*; (input logic clk, output logic [`W-1:0] q);\n  initial q = '0;\n  always_ff @(posedge clk) q <= q + `W'(N);\nendmodule\n",
        ),
        ("inc/defs.vh", "`define W 8\n"),
        (
            "sim/core_tb.sv",
            "module core_tb;\n  logic clk; logic [7:0] q;\n  core dut(.clk(clk), .q(q));\n  initial begin clk = 0; repeat (8) #5 clk = ~clk; if (q != 12) $fatal(1, \"q = %0d\", q); $finish; end\nendmodule\n",
        ),
        ("old/core.sv", "module core(input logic clk); this does not compile\n"),
        ("fpga/top.sv", "module fpga_top(input logic clk); missing_primitive p(clk); endmodule\n"),
    ] {
        let path = folder.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let import = Import::scan(folder.path()).unwrap();
    import.write().unwrap();
    let backend = backend();
    let report = lint(folder.path(), &backend).await;
    let errors = report.diagnostics.iter().filter(|d| d.severity == Severity::Error);
    assert_eq!(errors.count(), 0, "{:?}\n{}", report.diagnostics, import.manifest);
    assert_passes(&*run(folder.path(), &backend, SimEngine::Verilator).await);
}

/// Every line with a comment has the mistake that the rule in the comment finds.
const MISTAKES: &str = r#"module mistakes (
  input  logic       clk, rst_n,
  input  logic [3:0] a,
  output logic [3:0] b, c, f,
  output reg   [3:0] d, e
);
  always_ff @(posedge clk) begin
    b = a;  // always-ff-non-blocking
  end
  always_comb c <= a;  // always-comb-blocking
  always @(posedge clk) d = a;  // blocking_assignment_in_always_at_edge
  always @* e <= a;  // non_blocking_assignment_in_always_no_edge
  always_comb begin
    case (a[1:0])
      2'd0: f = 4'd1;  // implicit_case_default
    endcase
  end
  initial begin
    if (rst_n);  // suspicious-semicolon
    begin : first
      $display("%d", 4'd77);  // truncated-numeric-literal
    end : second  // mismatched-labels
    assign d = 0;  // procedural_continuous_assignment
  end
  child u_child (clk, a);  // module-port
endmodule
module child (input logic clk, input logic [3:0] a);
endmodule
"#;

/// Opens a file in a language server, as an editor does, and returns the remarks by line and rule.
fn remarks(command: &ToolCommand, root: &Path, file: &Path) -> BTreeSet<(u64, String)> {
    let mut server = std::process::Command::new(command.program())
        .args(command.arguments())
        .env_clear()
        .envs(command.environment().iter().map(|(name, value)| (name, value)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut input = server.stdin.take().unwrap();
    let mut send = |mut message: Value| {
        message["jsonrpc"] = "2.0".into();
        let text = message.to_string();
        write!(input, "Content-Length: {}\r\n\r\n{text}", text.len()).unwrap();
        input.flush().unwrap();
    };
    let uri = |path: &Path| format!("file:///{}", eda_core::to_tool_string(path));
    let text = std::fs::read_to_string(file).unwrap();
    let document =
        json!({ "uri": uri(file), "languageId": "systemverilog", "version": 1, "text": text });
    let mut output = BufReader::new(server.stdout.take().unwrap());
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        while let Some(message) = next_message(&mut output) {
            if sender.send(message).is_err() {
                break;
            }
        }
    });
    let wait_for = |is_wanted: fn(&Value) -> bool| loop {
        let message = receiver.recv_timeout(Duration::from_secs(30)).expect("the server is silent");
        if is_wanted(&message) {
            break message;
        }
    };
    let params = json!({ "processId": null, "rootUri": uri(root), "capabilities": {} });
    send(json!({ "id": 1, "method": "initialize", "params": params }));
    // svls ignores what comes before its answer.
    wait_for(|message| message["id"] == 1);
    send(json!({ "method": "initialized", "params": {} }));
    send(json!({ "method": "textDocument/didOpen", "params": { "textDocument": document } }));
    let message = wait_for(|message| message["method"] == "textDocument/publishDiagnostics");
    server.kill().unwrap();
    server.wait().unwrap();
    let rule = |remark: &Value| match remark["code"].as_str() {
        Some(code) => code.to_owned(),
        // Verible has it at the end of the message.
        None => {
            let message = remark["message"].as_str().unwrap();
            message.rsplit(['[', ']']).nth(1).unwrap_or(message).to_owned()
        }
    };
    let remarks = message["params"]["diagnostics"].as_array().unwrap().iter();
    remarks.map(|r| (r["range"]["start"]["line"].as_u64().unwrap() + 1, rule(r))).collect()
}

/// `None` when the server has ended.
fn next_message(output: &mut impl BufRead) -> Option<Value> {
    let mut length = 0;
    loop {
        let mut header = String::new();
        if output.read_line(&mut header).ok()? == 0 {
            return None;
        }
        if header.trim().is_empty() {
            break;
        }
        if let Some(number) = header.strip_prefix("Content-Length: ") {
            length = number.trim().parse().ok()?;
        }
    }
    let mut content = vec![0; length];
    output.read_exact(&mut content).ok()?;
    serde_json::from_slice(&content).ok()
}

/// A rule that svls does not know makes it apply all rules, so the names have to stay right.
#[test]
#[ignore = "needs the toolchain"]
fn the_language_servers_find_mistakes_and_nothing_else() {
    let parent = tempfile::tempdir().unwrap();
    let backend = backend();
    let root = create_project(parent.path(), "mistakes", Template::Blank).unwrap().root;
    let file = root.join("rtl/mistakes.sv");
    std::fs::write(&file, MISTAKES).unwrap();
    edit_manifest(&root, |editor| editor.add_file("rtl/mistakes.sv"));
    let settings = sync_language_servers(&graph(&root, &backend), None).unwrap();
    let toolchain = backend.toolchain();
    let svls = toolchain
        .command(Tool::Svls, &root)
        .env("SVLS_CONFIG", &settings.svls_config)
        .env("SVLINT_CONFIG", settings.svlint_config.as_ref().unwrap());
    let verible = toolchain.command(Tool::VeribleLs, &root).args(settings.verible_options());
    let mut found = remarks(&svls, &root, &file);
    found.extend(remarks(&verible, &root, &file));
    let expected = MISTAKES.lines().zip(1..).filter_map(|(line, number)| {
        line.split_once("// ").map(|(_, rule)| (number, rule.to_owned()))
    });
    assert_eq!(found, expected.collect());
}
