//! Runs Yosys. Needs `toolchains/`; start with
//! `cargo test -p eda_netlist --test extract -- --ignored`.

use eda_manifest::{BuildGraph, FactsCache};
use eda_netlist::{ConeOptions, ExtractError, Extraction, FrontEnd, NodeKind, extract};
use eda_toolchain::{Toolchain, Verify};
use std::path::{Path, PathBuf};
use tokio_util::sync::CancellationToken;

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

async fn run(dir: &Path) -> Result<Extraction, ExtractError> {
    let toolchain = Toolchain::open(&repository().join("toolchains"), Verify::Cached).unwrap();
    let graph = BuildGraph::resolve(&dir.join("ide.toml"), None, &FactsCache::default()).unwrap();
    extract(&graph, &toolchain, &CancellationToken::new()).await
}

fn copy(name: &str) -> tempfile::TempDir {
    let target = tempfile::tempdir().unwrap();
    let source = repository().join("examples").join(name);
    let mut dirs = vec![PathBuf::new()];
    while let Some(dir) = dirs.pop() {
        std::fs::create_dir_all(target.path().join(&dir)).unwrap();
        for entry in std::fs::read_dir(source.join(&dir)).unwrap().flatten() {
            let inner = dir.join(entry.file_name());
            if entry.file_name() == ".sv-cache" {
                continue;
            }
            if entry.file_type().unwrap().is_dir() {
                dirs.push(inner);
            } else {
                std::fs::copy(entry.path(), target.path().join(inner)).unwrap();
            }
        }
    }
    target
}

#[tokio::test]
#[ignore = "needs the toolchain"]
async fn the_fifo_is_read_by_native_yosys_and_cached() {
    let dir = copy("fifo");
    let first = run(dir.path()).await.unwrap();
    assert_eq!((first.front_end, first.from_cache), (FrontEnd::Yosys, false));
    assert!(run(dir.path()).await.unwrap().from_cache);

    let cone = first.netlist.cone("tb_fifo.dut.full", &ConeOptions::default()).unwrap();
    assert_eq!(cone.net, "full");
    let declaration = cone.declaration.unwrap();
    assert!(declaration.file.ends_with("/rtl/sync_fifo.sv"), "{declaration}");
    assert_eq!(declaration.line, 25);
    let has = |title: &str, distance| {
        cone.nodes.iter().any(|n| n.title == title && n.distance == distance)
    };
    assert!(has("&&", -1) && has("==", -2) && has("!=", -2), "{:#?}", cone.nodes);
    assert!(has("!", 1), "wr_ready = !full: {:#?}", cone.nodes);

    std::fs::write(dir.path().join("tb/tb_fifo.sv"), "module tb_fifo; endmodule").unwrap();
    assert!(run(dir.path()).await.unwrap().from_cache, "the testbench does not matter");
}

#[tokio::test]
#[ignore = "needs the toolchain"]
async fn a_package_import_falls_back_to_slang() {
    let dir = copy("uvm_alu");
    let extraction = run(dir.path()).await.unwrap();
    assert_eq!(extraction.front_end, FrontEnd::Slang);
    let cone = extraction.netlist.cone("tb_top.dut.result", &ConeOptions::default()).unwrap();
    let register = cone.nodes.iter().find(|node| node.kind == NodeKind::Register).unwrap();
    assert_eq!(register.title, "result");
    let location = register.location.as_ref().unwrap();
    assert!(location.file.ends_with("/rtl/alu.sv"), "{location}");
    assert!(Path::new(&location.file).exists(), "{location}");
}

#[tokio::test]
#[ignore = "needs the toolchain"]
async fn paths_with_spaces_and_black_boxes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("my design");
    std::fs::create_dir_all(root.join("inc dir")).unwrap();
    let write = |name: &str, text: &str| std::fs::write(root.join(name), text).unwrap();
    write("inc dir/sizes.svh", "`define W 4\n");
    write(
        "top.sv",
        "`include \"sizes.svh\"\nmodule top(input logic clk, input logic [`W-1:0] a, output logic [`W-1:0] y);\n  \
         logic [`W-1:0] m;\n  vendor_ram u_ram (.clk, .addr(a), .q(m));\n  assign y = m + `STEP;\nendmodule\n",
    );
    write(
        "ide.toml",
        "[project]\nname='x'\ntop='top'\n[sources]\nrtl=['top.sv']\ninclude_dirs=['inc dir']\ndefines={STEP=3}\n",
    );
    let extraction = run(&root).await.unwrap();
    let cone = extraction.netlist.cone("top.y", &ConeOptions::default()).unwrap();
    assert!(cone.nodes.iter().any(|node| node.title == "+ 3"), "{:#?}", cone.nodes);
    let ram = cone.nodes.iter().find(|node| node.kind == NodeKind::BlackBox).unwrap();
    assert_eq!((ram.title.as_str(), ram.distance), ("vendor_ram", -2), "it drives `m`");

    write("top.sv", "module top(output logic y);\n  assign y = (1 + ;\nendmodule\n");
    let Err(ExtractError::Rejected(errors)) = run(&root).await else {
        panic!("a syntax error was accepted");
    };
    let location = errors[0].location.as_ref().unwrap();
    assert!(location.file.ends_with("/my design/top.sv") && location.line == 2, "{errors:?}");
}
