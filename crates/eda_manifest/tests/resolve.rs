use eda_core::{BuildKey, Severity, SimEngine};
use eda_manifest::{BuildGraph, FactsCache, KeyInputs, Role, ServerAction, sync_language_servers};
use std::path::Path;

struct Workspace {
    dir: tempfile::TempDir,
    facts: FactsCache,
}

impl Workspace {
    fn new(files: &[(&str, &str)]) -> Self {
        let workspace = Self { dir: tempfile::tempdir().unwrap(), facts: FactsCache::default() };
        for (path, text) in files {
            workspace.write(path, text);
        }
        workspace
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn try_resolve(&self) -> Result<BuildGraph, String> {
        BuildGraph::resolve(&self.dir.path().join("ide.toml"), None, &self.facts)
            .map_err(|error| error.to_string())
    }

    fn resolve(&self) -> BuildGraph {
        self.try_resolve().unwrap()
    }

    fn key(&self) -> BuildKey {
        key_of(&self.resolve())
    }
}

fn key_of(graph: &BuildGraph) -> BuildKey {
    graph.build_key(&KeyInputs {
        toolchain: b"toolchain",
        engine: SimEngine::Verilator,
        flags: &[],
        harness: b"",
    })
}

fn names(graph: &BuildGraph) -> Vec<String> {
    graph.sources.iter().map(|source| source.path.relative_to(&graph.root).unwrap()).collect()
}

fn incdirs(graph: &BuildGraph) -> Vec<String> {
    graph.incdirs.iter().map(|dir| dir.relative_to(&graph.root).unwrap()).collect()
}

const HEAD: &str = "[project]\nname = 'demo'\ntop = 'tb'\n";

fn manifest(rest: &str) -> String {
    format!("{HEAD}{rest}")
}

#[test]
fn lower_f_is_relative_to_the_root_and_upper_f_to_its_own_directory() {
    let ws = Workspace::new(&[
        ("ide.toml", &manifest("[sources]\nrtl = ['-F ip/core/core.f']\ntb = ['sim/tb.f']")),
        // Read with -F: relative to ip/core. The nested -f path is found from there as well, but
        // the content of shared.f is then relative to the workspace root again.
        ("ip/core/core.f", "+incdir+inc\ncore.sv\n-f ../shared/shared.f\n-F ../shared/local.f\n"),
        ("ip/core/core.sv", "module core; endmodule"),
        ("ip/core/inc/core.svh", ""),
        ("ip/shared/shared.f", "ip/shared/a.sv\n"),
        ("ip/shared/local.f", "b.sv\n"),
        ("ip/shared/a.sv", ""),
        ("ip/shared/b.sv", ""),
        ("sim/tb.f", "tb/tb.sv // relative to the root\n"),
        ("tb/tb.sv", ""),
    ]);
    let graph = ws.resolve();
    assert_eq!(names(&graph), ["ip/core/core.sv", "ip/shared/a.sv", "ip/shared/b.sv", "tb/tb.sv"]);
    assert_eq!(incdirs(&graph), ["ip/core/inc"]);
    let roles: Vec<_> = graph.sources.iter().map(|source| source.role).collect();
    assert_eq!(roles, [Role::Rtl, Role::Rtl, Role::Rtl, Role::Tb]);
    assert_eq!(graph.filelists.len(), 4);
}

#[test]
fn incdirs_keep_first_seen_order_without_repeats() {
    let ws = Workspace::new(&[
        ("ide.toml", &manifest("[sources]\nrtl = ['a.f']")),
        ("a.f", "+incdir+z+a\n+incdir+a/../z\n+incdir+\"with space\"\n+incdir+m\nt.sv\n"),
        ("t.sv", ""),
        ("z/x", ""),
        ("a/x", ""),
        ("m/x", ""),
        ("with space/x", ""),
    ]);
    assert_eq!(incdirs(&ws.resolve()), ["z", "a", "with space", "m"]);
}

#[test]
fn a_filelist_that_includes_itself_is_reported_with_its_location() {
    let ws = Workspace::new(&[
        ("ide.toml", &manifest("[sources]\nrtl = ['a.f']")),
        ("a.f", "t.sv\n-f b.f\n"),
        ("b.f", "\n\n-f a.f\n"),
        ("t.sv", ""),
    ]);
    let error = ws.try_resolve().unwrap_err();
    assert!(error.contains("b.f:3"), "{error}");
    assert!(error.contains("a.f -> b.f -> a.f"), "{error}");
}

#[test]
fn every_missing_file_is_reported_at_once() {
    let ws = Workspace::new(&[
        ("ide.toml", &manifest("[sources]\nrtl = ['a.f']")),
        ("a.f", "one.sv\ntwo.sv\n$EDA_TEST_UNSET/x.sv\n"),
    ]);
    let error = ws.try_resolve().unwrap_err();
    for expected in ["a.f:1", "`one.sv` not found", "a.f:2", "`two.sv`", "$EDA_TEST_UNSET"] {
        assert!(error.contains(expected), "missing {expected} in:\n{error}");
    }
}

#[test]
fn manifest_syntax_errors_carry_line_and_column() {
    let ws = Workspace::new(&[("ide.toml", &manifest("[sim]\nengine = 'vcs'\n"))]);
    let error = ws.try_resolve().unwrap_err();
    assert!(error.contains("ide.toml:5:10"), "{error}");
}

#[test]
fn manifest_entries_may_contain_spaces() {
    let entries = "['-F my lists/all.f', 'my rtl/a b.sv', '+incdir+\"my inc\"']";
    let ws = Workspace::new(&[
        ("ide.toml", &manifest(&format!("[sources]\nrtl = {entries}"))),
        ("my lists/all.f", "\"c d.sv\"\n\"+define+NAME=\\\"x y\\\"\"\n"),
        ("my lists/c d.sv", ""),
        ("my rtl/a b.sv", ""),
        ("my inc/x.svh", ""),
    ]);
    let graph = ws.resolve();
    assert_eq!(names(&graph), ["my lists/c d.sv", "my rtl/a b.sv"]);
    assert_eq!(incdirs(&graph), ["my inc"]);
    assert_eq!(graph.defines["NAME"].as_deref(), Some("\"x y\""));
}

#[test]
fn environment_and_globs() {
    let ws = Workspace::new(&[
        (
            "ide.toml",
            &manifest("[sources]\nrtl = ['rtl/pkg.sv', 'rtl/*.sv', 'x.f']\n[env]\nIP = 'ip'"),
        ),
        ("rtl/a.sv", ""),
        ("rtl/pkg.sv", ""),
        ("x.f", "$IP/one.sv ${IP}/two.sv $(IP)/three.sv\n"),
        ("ip/one.sv", ""),
        ("ip/two.sv", ""),
        ("ip/three.sv", ""),
    ]);
    assert_eq!(
        names(&ws.resolve()),
        ["rtl/pkg.sv", "rtl/a.sv", "ip/one.sv", "ip/two.sv", "ip/three.sv"]
    );
}

fn design() -> Workspace {
    Workspace::new(&[
        (
            "ide.toml",
            &manifest(
                "[sources]\nrtl = ['rtl.f']\ntb = ['tb.sv']\n[uvm]\ntest = 'one'\n\
                 [regression]\nseeds = '1..3'\n",
            ),
        ),
        ("rtl.f", "+incdir+inc\n+define+W=8\n+define+FAST\ndut.sv\n"),
        ("dut.sv", "`include \"top.svh\"\nmodule dut; endmodule"),
        ("inc/top.svh", "`include \"deep.svh\""),
        ("inc/deep.svh", "`define DEEP 1"),
        ("inc/unused.svh", ""),
        ("tb.sv", "module tb; endmodule"),
    ])
}

#[test]
fn run_time_settings_do_not_change_the_key() {
    let ws = design();
    let key = ws.key();
    ws.write(
        "ide.toml",
        &manifest(
            "[sources]\nrtl = ['rtl.f']\ntb = ['tb.sv']\n\
             [uvm]\ntest = 'another'\nverbosity = 'UVM_HIGH'\n\
             [regression]\nseeds = '5..50'\njobs = 2\n[sim]\nplusargs = ['+x=1']\n",
        ),
    );
    assert_eq!(ws.key(), key);
    ws.write(
        "rtl.f",
        "+incdir+inc\n+define+W=8\n+define+FAST\ndut.sv\n\
         +UVM_TESTNAME=t +UVM_VERBOSITY=UVM_DEBUG +ntb_random_seed=9 +anything\n",
    );
    assert_eq!(ws.key(), key);
    assert_eq!(ws.resolve().plusargs.len(), 4);
}

#[test]
fn every_compile_time_input_changes_the_key() {
    let ws = design();
    let original = ws.key();
    let list = "+incdir+inc\n+define+W=8\n+define+FAST\ndut.sv\n";
    let edits: &[(&str, &str, &str)] = &[
        ("rtl source", "dut.sv", "`include \"top.svh\"\nmodule dut; wire a; endmodule"),
        ("testbench", "tb.sv", "module tb; wire a; endmodule"),
        ("header", "inc/top.svh", "`include \"deep.svh\"\n`define X"),
        ("header of a header", "inc/deep.svh", "`define DEEP 2"),
        ("define value", "rtl.f", "+incdir+inc\n+define+W=9\n+define+FAST\ndut.sv\n"),
        ("define removed", "rtl.f", "+incdir+inc\n+define+W=8\ndut.sv\n"),
    ];
    for (what, path, text) in edits {
        let before = std::fs::read_to_string(ws.dir.path().join(path)).unwrap();
        ws.write(path, text);
        assert_ne!(ws.key(), original, "{what}");
        ws.write(path, &before);
        assert_eq!(ws.key(), original, "{what} restored");
    }
    ws.write("inc/unused.svh", "`define NOBODY_READS_THIS");
    assert_eq!(ws.key(), original, "a header nothing includes");
    ws.write("rtl.f", &list.replace("+define+W=8\n+define+FAST", "+define+FAST\n+define+W=8"));
    assert_eq!(ws.key(), original, "defines in another order");

    let graph = ws.resolve();
    let with = |engine, flags: &[String], toolchain: &[u8], harness: &[u8]| {
        graph.build_key(&KeyInputs { toolchain, engine, flags, harness })
    };
    let verilator = SimEngine::Verilator;
    assert_eq!(with(verilator, &[], b"toolchain", b""), original);
    assert_ne!(with(SimEngine::Icarus, &[], b"toolchain", b""), original);
    assert_ne!(with(verilator, &["--trace-fst".into()], b"toolchain", b""), original);
    assert_ne!(with(verilator, &[], b"other", b""), original);
    assert_ne!(with(verilator, &[], b"toolchain", b"harness"), original);
}

#[test]
fn conflicting_defines_keep_their_order() {
    let ws = design();
    let keys: Vec<_> = ["+define+A=1 +define+A=2", "+define+A=2 +define+A=1", "+define+A=2"]
        .iter()
        .map(|defines| {
            ws.write("rtl.f", &format!("+incdir+inc {defines} dut.sv"));
            ws.key()
        })
        .collect();
    assert_ne!(keys[0], keys[1]);
    assert_eq!(keys[0], keys[2]);
}

#[test]
fn a_testbench_edit_keeps_the_netlist() {
    let ws = design();
    let before = ws.resolve();
    ws.write("tb.sv", "module tb; wire changed; endmodule");
    let after = ws.resolve();
    assert_ne!(key_of(&before), key_of(&after));
    assert_eq!(before.netlist_key(b"t", &[]), after.netlist_key(b"t", &[]));
    ws.write("inc/deep.svh", "`define DEEP 3");
    assert_ne!(before.netlist_key(b"t", &[]), ws.resolve().netlist_key(b"t", &[]));
}

#[test]
fn an_include_named_by_an_unknown_macro_covers_all_headers() {
    let ws = design();
    ws.write("dut.sv", "`include `CONFIG_HEADER\nmodule dut; endmodule");
    let key = ws.key();
    ws.write("inc/unused.svh", "`define NOW_RELEVANT");
    assert_ne!(ws.key(), key);
    assert!(ws.resolve().warnings.iter().any(|w| w.message.contains("CONFIG_HEADER")));
}

#[test]
fn a_header_found_in_two_places_is_reported() {
    let ws = design();
    ws.write("top.svh", "");
    let graph = ws.resolve();
    assert!(
        graph.warnings.iter().any(|w| w.message.contains("exists beside")),
        "{:?}",
        graph.warnings
    );
    assert!(graph.includes.len() >= 3);
}

#[test]
fn language_server_files() {
    let ws = design();
    let graph = ws.resolve();
    let sync = sync_language_servers(&graph, None).unwrap();
    assert_eq!(sync.svls, ServerAction::Restart);
    assert_eq!(sync.verible, ServerAction::ReloadsByItself);
    let svls = std::fs::read_to_string(&sync.svls_config).unwrap();
    let parsed: toml::Table = svls.parse().unwrap();
    let verilog = parsed["verilog"].as_table().unwrap();
    assert_eq!(verilog["defines"].as_array().unwrap().len(), 2);
    let list = std::fs::read_to_string(&sync.verible_filelist).unwrap();
    assert!(list.contains("+define+FAST=1\n") && list.contains("+define+W=8\n"), "{list}");
    assert!(!list.contains('"') && !list.contains('\\'), "{list}");
    assert!(list.lines().last().unwrap().ends_with("/tb.sv"), "{list}");

    let again = sync_language_servers(&graph, None).unwrap();
    assert_eq!((again.svls, again.verible), (ServerAction::Nothing, ServerAction::Nothing));

    // The rules of a project replace ours.
    assert!(sync.verible_options()[2].ends_with("verible.rules"), "{:?}", sync.verible_options());
    assert!(sync.svlint_config.is_some());
    ws.write(".rules.verible_lint", "line-length=length:80\n");
    ws.write(".svlint.toml", "[syntaxrules]\n");
    let own = sync_language_servers(&graph, None).unwrap();
    assert_eq!((own.verible_rules.as_ref(), own.svlint_config.as_ref()), (None, None));
    assert_eq!(own.verible_options()[1..], ["--rules_config_search"]);
}

#[test]
fn precision_is_the_finest_in_the_design() {
    let ws = design();
    assert_eq!(ws.resolve().precision_fs, 1_000);
    ws.write("inc/deep.svh", "`timescale 1ns/10fs");
    assert_eq!(ws.resolve().precision_fs, 10);
}

#[test]
fn file_hashes_cover_the_configuration() {
    let ws = design();
    let hashes = ws.resolve().file_hashes().unwrap();
    let names: Vec<_> = hashes.keys().map(String::as_str).collect();
    assert_eq!(names, ["dut.sv", "ide.toml", "inc/deep.svh", "inc/top.svh", "rtl.f", "tb.sv"]);
    assert!(Path::new(&ws.dir.path().join("dut.sv")).exists());
}

#[test]
fn one_list_of_files_is_told_apart_by_the_hierarchy() {
    let ws = Workspace::new(&[
        (
            "ide.toml",
            &manifest(
                "[sources]\nfiles = ['pkg.sv', 'tb/tb.sv', 'rtl/*.sv']\ninclude_dirs = ['inc']",
            ),
        ),
        ("pkg.sv", "package p; endpackage"),
        ("rtl/dut.sv", "`include \"outer.svh\"\nmodule dut import p::*; (input clk); endmodule"),
        ("rtl/unused.sv", "module unused(input clk); endmodule"),
        (
            "tb/tb.sv",
            "`include \"inner.svh\"\n`include \"none.svh\"\nmodule tb; dut d(clk); endmodule",
        ),
        ("inc/outer.svh", "`include \"inner.svh\""),
        ("inc/inner.svh", ""),
    ]);
    let graph = ws.resolve();
    assert_eq!(names(&graph), ["pkg.sv", "tb/tb.sv", "rtl/dut.sv", "rtl/unused.sv"]);
    let rtl: Vec<_> =
        graph.rtl().map(|source| source.path.relative_to(&graph.root).unwrap()).collect();
    assert_eq!(rtl, ["pkg.sv", "rtl/dut.sv"]);
    assert!(graph.has_testbench);
    // The testbench reaches this header in one step, the design in two.
    assert!(graph.includes.iter().all(|include| include.role == Role::Rtl), "{:?}", graph.includes);
    assert_eq!(graph.missing_includes, ["none.svh"]);

    let listing = |name: &str| {
        let found = graph.listings.iter().find(|(path, _)| path.key_name(&graph.root) == name);
        let listing = found.unwrap().1;
        (listing.file == graph.manifest_path, listing.line, listing.text.as_str())
    };
    assert_eq!(listing("rtl/dut.sv"), (true, None, "rtl/*.sv"));
    assert_eq!(listing("pkg.sv"), (true, None, "pkg.sv"));
    assert_eq!(graph.defined_in("dut").unwrap().key_name(&graph.root), "rtl/dut.sv");

    let unused = graph.defined_in("unused").unwrap();
    assert_eq!(graph.sources[3].role, Role::Unused);
    let focused = graph.focused_on(unused).unwrap();
    assert_eq!(focused.manifest.project.top, "unused");
    let roles: Vec<_> = focused.sources.iter().map(|source| source.role).collect();
    assert_eq!(roles, [Role::Unused, Role::Unused, Role::Unused, Role::Rtl]);
    assert!(graph.focused_on(graph.defined_in("dut").unwrap()).is_none());
}

#[test]
fn another_testbench_brings_its_own_files() {
    let ws = Workspace::new(&[
        ("ide.toml", &manifest("[sources]\nfiles = ['*.sv']\n[schematic]\ntop = 'dut'")),
        ("dut.sv", "module dut(input clk); endmodule"),
        ("tb.sv", "module tb; dut d(clk); endmodule"),
        ("tb_2.sv", "`include \"tb_2.svh\"\nmodule tb_2; dut d(clk); endmodule"),
        ("tb_2.svh", ""),
    ]);
    let manifest = ws.dir.path().join("ide.toml");
    let resolve = |top| BuildGraph::resolve_for(&manifest, top, None, &ws.facts).unwrap();
    let (usual, other) = (resolve(None), resolve(Some("tb_2")));
    let roles = |graph: &BuildGraph| {
        let sources = graph.sources.iter().map(|source| source.role);
        sources.chain(graph.includes.iter().map(|include| include.role)).collect::<Vec<_>>()
    };
    use Role::{Rtl, Tb, Unused};
    assert_eq!(roles(&usual), [Rtl, Tb, Unused, Unused]);
    assert_eq!(roles(&other), [Rtl, Unused, Tb, Tb], "a header counts in the build key as well");
    assert_eq!(key_of(&resolve(Some("tb"))), key_of(&usual));
    assert_ne!(key_of(&other), key_of(&usual));

    // Each result is out of date once a file changes that it depends on.
    let still_has = |snapshot| resolve(None).still_has(snapshot);
    let (usual, other) = (usual.snapshot(), other.snapshot());
    assert!(still_has(&usual) && still_has(&other));
    ws.write("tb_2.svh", "// changed");
    assert!(still_has(&usual) && !still_has(&other));
    ws.write("dut.sv", "module dut(input clk); wire a; endmodule");
    assert!(!still_has(&usual));
}

#[test]
fn a_directed_testbench_in_a_uvm_project_is_not_a_uvm_test() {
    let ws = Workspace::new(&[
        (
            "ide.toml",
            &manifest("[sources]\nfiles = ['*.sv']\n[uvm]\nenabled = true\ntest = 'smoke'"),
        ),
        ("dut.sv", "module dut(input clk); endmodule"),
        ("tb.sv", "module tb; dut d(clk); initial uvm_pkg::run_test(); endmodule"),
        ("tb_2.sv", "module tb_2; dut d(clk); endmodule"),
        ("tests.sv", "package tests; import uvm_pkg::*; endpackage"),
    ]);
    let manifest = ws.dir.path().join("ide.toml");
    let resolve = |top| BuildGraph::resolve_for(&manifest, top, None, &ws.facts).unwrap();
    let used = |graph: &BuildGraph| {
        let used = graph.sources.iter().filter(|source| source.role != Role::Unused);
        used.map(|source| source.path.key_name(&graph.root)).collect::<Vec<_>>()
    };
    let uvm = resolve(None);
    assert!(uvm.manifest.uvm.enabled);
    assert_eq!(used(&uvm), ["dut.sv", "tb.sv", "tests.sv"]);
    let directed = resolve(Some("tb_2"));
    assert!(!directed.manifest.uvm.enabled);
    assert_eq!(used(&directed), ["dut.sv", "tb_2.sv"]);
    assert!(resolve(Some("not_there")).manifest.uvm.enabled);
}

#[test]
fn a_file_the_top_does_not_need_changes_nothing() {
    let ws = Workspace::new(&[
        ("ide.toml", &manifest("[sources]\nfiles = ['tb.sv', 'other.sv']")),
        ("tb.sv", "module tb; endmodule"),
        ("other.sv", "`include \"other.svh\"\nmodule other; initial $dumpvars; endmodule"),
        ("other.svh", ""),
    ]);
    let (key, graph) = (ws.key(), ws.resolve());
    assert!(!graph.dumps_waves, "or the waveform of tb would be missing");
    ws.write("other.sv", "module other; broken");
    ws.write("other.svh", "// changed");
    assert_eq!(ws.key(), key);
    ws.write(
        "ide.toml",
        &manifest("[sources]\nfiles = ['tb.sv', 'other.sv']").replace("'tb'", "'other'"),
    );
    assert_ne!(ws.key(), key);
}

#[test]
fn a_new_project_has_no_sources_and_no_errors() {
    let ws = Workspace::new(&[("ide.toml", &manifest("[sources]\nfiles = []"))]);
    let graph = ws.resolve();
    assert!(graph.sources.is_empty());
    assert_eq!(graph.warnings.len(), 1);
    assert_eq!(graph.warnings[0].severity, Severity::Info);

    let ws = Workspace::new(&[
        ("ide.toml", &manifest("[sources]\nfiles = ['a.sv']")),
        ("a.sv", "module a; endmodule"),
    ]);
    let warnings = ws.resolve().warnings;
    assert!(warnings[0].message.contains("top module `tb`"), "{warnings:?}");
}

#[test]
fn what_an_included_class_needs_is_needed_by_its_package() {
    let ws = Workspace::new(&[
        ("ide.toml", &manifest("[sources]\nfiles = ['other.sv', 'pkg.sv', 'tb.sv']")),
        ("other.sv", "package other; endpackage"),
        ("pkg.sv", "package pkg;\n`include \"class.svh\"\nendpackage"),
        ("class.svh", "`include \"nested.svh\""),
        ("nested.svh", "class c; other::t x; endclass"),
        ("tb.sv", "module tb; import pkg::*; endmodule"),
    ]);
    let roles: Vec<_> = ws.resolve().sources.iter().map(|source| source.role).collect();
    assert_eq!(roles, [Role::Tb; 3]);
}
