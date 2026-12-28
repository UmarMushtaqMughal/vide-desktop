use eda_core::CanonPath;
use eda_manifest::{BuildGraph, FactsCache, SourceIndex};
use std::path::{Path, PathBuf};

fn read(dir: &Path) -> SourceIndex {
    let graph = BuildGraph::resolve(&dir.join("ide.toml"), None, &FactsCache::default()).unwrap();
    SourceIndex::build(&graph).unwrap()
}

fn example(name: &str) -> (PathBuf, SourceIndex) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples").join(name);
    let index = read(&dir);
    (dir, index)
}

/// Each instance as `name: module @ line`.
fn parts(index: &SourceIndex, module: &str) -> Vec<String> {
    let parts = index.instances(module).into_iter();
    parts.map(|part| format!("{}: {} @ {}", part.name, part.module, part.location.line)).collect()
}

/// The text of the line a name is declared on.
fn declared(index: &SourceIndex, path: &str) -> String {
    let location = index.declaration(path).unwrap_or_else(|| panic!("{path} was not found"));
    let text = std::fs::read_to_string(&location.file).unwrap();
    let line = text.lines().nth(location.line as usize - 1).unwrap();
    let file = location.file.rsplit('/').next().unwrap();
    format!("{file}: {}", line.split_whitespace().collect::<Vec<_>>().join(" "))
}

#[test]
fn signals_of_the_testbench_and_of_nested_instances() {
    let (dir, index) = example("fifo");
    assert_eq!(declared(&index, "tb_fifo.clk"), "tb_fifo.sv: logic clk = 1'b0;");
    assert_eq!(
        declared(&index, "tb_fifo.dut.wr_ptr[3:0]"),
        "sync_fifo.sv: logic [LOG2_D:0] wr_ptr;"
    );
    assert_eq!(
        declared(&index, "tb_fifo.dut.mem[2]"),
        "sync_fifo.sv: logic [DATA_W-1:0] mem [2**LOG2_D];"
    );
    let pointer = "fifo_ptr.sv: output logic [WIDTH-1:0] ptr";
    assert_eq!(declared(&index, "tb_fifo.dut.u_wr_ptr.ptr"), pointer);
    assert_eq!(declared(&index, "tb_fifo.dut.u_rd_ptr.ptr[0]"), pointer);
    assert!(index.declaration("tb_fifo.dut.no_such_signal").is_none());

    let file = CanonPath::new(dir.join("rtl/fifo_ptr.sv")).unwrap();
    assert_eq!(index.module_at(&file, 13), Some("fifo_ptr"));
    assert_eq!(index.path_to("fifo_ptr", None).as_deref(), Some("dut.u_rd_ptr"));
    assert_eq!(index.path_to("fifo_ptr", Some("sync_fifo")).as_deref(), Some("u_rd_ptr"));
}

#[test]
fn a_package_import_in_the_header_and_a_generated_top_scope() {
    let (_, index) = example("uvm_alu");
    assert_eq!(declared(&index, "tb_top.dut.wide"), "alu.sv: logic [W:0] wide;");
    assert_eq!(declared(&index, "tb_top.vif.result"), "alu_if.sv: logic [7:0] result;");
    let (_, index) = example("raw_dut");
    assert_eq!(declared(&index, "TOP.breather.duty"), "breather.sv: output logic [BITS-1:0] duty,");
}

#[test]
fn the_hierarchy_in_the_order_it_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let files = [
        ("ide.toml", "[project]\nname = 'a'\ntop = 'tb'\n[sources]\nfiles = ['*.sv']\n"),
        (
            "a.sv",
            "interface bus_if (input logic clk);\nendinterface\n\
             module leaf #(parameter W = 1) (input logic a);\nendmodule\n\
             module dut (bus_if bus);\n\
             \x20 leaf u_z (.a(bus.clk));\n\
             \x20 for (genvar i = 0; i < 2; i++) begin : g\n\
             \x20   leaf #(.W(i)) u_a [3:0] (.a(1'b0));\n\
             \x20 end\n\
             endmodule\n",
        ),
        ("b.sv", "module spare (input logic a);\nendmodule\nmodule other_tb;\nendmodule\n"),
        ("tb.sv", "module tb;\n  logic clk;\n  bus_if bus (clk);\n  dut u_dut (bus);\nendmodule\n"),
    ];
    for (name, text) in files {
        std::fs::write(dir.path().join(name), text).unwrap();
    }
    let index = read(dir.path());
    assert_eq!(index.top(), "tb");
    assert_eq!(parts(&index, "tb"), ["bus: bus_if @ 3", "u_dut: dut @ 4"]);
    assert_eq!(parts(&index, "dut"), ["u_z: leaf @ 6", "u_a: leaf @ 8"]);
    assert_eq!(parts(&index, "missing"), Vec::<String>::new());
    assert!(index.is_interface("bus_if") && !index.is_interface("dut"));
    assert_eq!(index.definition("dut").unwrap().line, 5);
    // Testbenches first. Neither the leaf nor the interface can be simulated by itself.
    assert_eq!(index.tops(), ["other_tb", "tb", "spare"]);
    assert!(index.is_testbench("tb") && !index.is_testbench("spare"));
    let file = CanonPath::new(dir.path().join("a.sv")).unwrap();
    assert_eq!(index.modules_in(&file), ["bus_if", "leaf", "dut"]);
}

#[test]
fn uvm_tests_are_found_through_their_base_classes() {
    let dir = tempfile::tempdir().unwrap();
    let files = [
        ("ide.toml", "[project]\nname = 'a'\ntop = 'tb'\n[sources]\nfiles = ['*.sv']\n"),
        (
            "tests.sv",
            "package tests;\n  import uvm_pkg::*;\n  `include \"smoke.svh\"\n\
             \x20 typedef class late;\n\
             \x20 virtual class base extends uvm_pkg::uvm_test;\n  endclass\n\
             \x20 class late extends base;\n  endclass\n\
             \x20 class sized #(int N = 4) extends smoke #(N);\n  endclass\n\
             \x20 class env extends uvm_env;\n  endclass\n\
             \x20 class loop_a extends loop_b;\n  endclass\n\
             \x20 class loop_b extends loop_a;\n  endclass\n\
             endpackage\n",
        ),
        ("smoke.svh", "class smoke extends base;\nendclass\n"),
        ("tb.sv", "module tb;\n  initial tests::run();\nendmodule\n"),
        ("unused.sv", "module unused;\n  class lost extends uvm_test;\n  endclass\nendmodule\n"),
    ];
    for (name, text) in files {
        std::fs::write(dir.path().join(name), text).unwrap();
    }
    let index = read(dir.path());
    let tests = index.uvm_tests();
    let names: Vec<_> = tests.iter().map(|test| test.name).collect();
    assert_eq!(names, ["late", "sized", "smoke"]);
    assert!(tests[2].location.file.ends_with("smoke.svh"));
    assert_eq!(tests[0].location.line, 7);
}
