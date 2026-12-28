//! New projects and new files.

use crate::syntax::{FileSyntax, UnitKind};
use std::io;
use std::path::{Path, PathBuf};

/// What a new project starts with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Template {
    /// `ide.toml` and empty directories.
    Blank,
    /// A small design and a testbench that checks it, for Verilator and Icarus.
    #[default]
    Directed,
    /// Verilog-2001 RTL and a self-checking .v testbench.
    Verilog,
    /// A small design and a complete UVM environment around it.
    Uvm,
}

impl Template {
    pub const ALL: [Self; 4] = [Self::Verilog, Self::Blank, Self::Directed, Self::Uvm];

    pub fn title(self) -> &'static str {
        match self {
            Self::Verilog => "Verilog-2001 · RTL + Testbench",
            Self::Blank => "Blank RTL",
            Self::Directed => "RTL + Directed Testbench",
            Self::Uvm => "UVM Verification Bench",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Verilog => {
                "Plain .v counter and self-checking testbench, using Icarus by default"
            }
            Self::Blank => "ide.toml with empty rtl and tb folders",
            Self::Directed => "A counter and a testbench that checks it, for Verilator and Icarus",
            Self::Uvm => "An adder with test, environment, agent, scoreboard and tb_top",
        }
    }

    /// Path and content of every file.
    fn files(self) -> &'static [(&'static str, &'static str)] {
        macro_rules! files {
            ($($path:literal: $source:literal),* $(,)?) => {
                &[$(($path, include_str!(concat!("../templates/", $source)))),*]
            };
        }
        match self {
            Self::Verilog => files![
                "ide.toml": "verilog/ide.toml",
                "rtl/{{name}}.v": "verilog/design.v",
                "tb/{{name}}_tb.v": "verilog/testbench.v",
            ],
            Self::Blank => files!["ide.toml": "blank/ide.toml"],
            Self::Directed => files![
                "ide.toml": "directed/ide.toml",
                "rtl/{{name}}.sv": "directed/design.sv",
                "tb/{{name}}_tb.sv": "directed/testbench.sv",
            ],
            Self::Uvm => files![
                "ide.toml": "uvm/ide.toml",
                "rtl/{{name}}.sv": "uvm/design.sv",
                "tb/{{name}}_if.sv": "uvm/interface.sv",
                "tb/{{name}}_tb_pkg.sv": "uvm/package.sv",
                "tb/{{name}}_item.svh": "uvm/item.svh",
                "tb/{{name}}_sequence.svh": "uvm/sequence.svh",
                "tb/{{name}}_driver.svh": "uvm/driver.svh",
                "tb/{{name}}_monitor.svh": "uvm/monitor.svh",
                "tb/{{name}}_agent.svh": "uvm/agent.svh",
                "tb/{{name}}_scoreboard.svh": "uvm/scoreboard.svh",
                "tb/{{name}}_env.svh": "uvm/env.svh",
                "tb/{{name}}_test.svh": "uvm/test.svh",
                "tb/tb_top.sv": "uvm/top.sv",
            ],
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CreateError {
    #[error("{0}")]
    Name(String),
    #[error("{0} already exists and is not empty")]
    NotEmpty(PathBuf),
    #[error("cannot create {path}: {error}")]
    Io { path: PathBuf, error: io::Error },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewProject {
    pub root: PathBuf,
    /// The file to show first.
    pub start: PathBuf,
}

/// Creates `parent/name` completely or not at all. An empty directory of that name is used.
pub fn create_project(
    parent: &Path,
    name: &str,
    template: Template,
) -> Result<NewProject, CreateError> {
    let name = name.trim();
    let identifier = project_identifier(name, template).map_err(CreateError::Name)?;
    let root = parent.join(name);
    let failed = |path: &Path| {
        let path = path.to_path_buf();
        move |error| CreateError::Io { path, error }
    };
    let is_occupied = match std::fs::read_dir(&root) {
        Ok(mut entries) => entries.next().is_some(),
        Err(_) => root.exists(),
    };
    if is_occupied {
        return Err(CreateError::NotEmpty(root));
    }

    std::fs::create_dir_all(parent).map_err(failed(parent))?;
    // Beside the target, so that moving it there is one step of the file system.
    let staging = tempfile::Builder::new()
        .prefix(".new-project-")
        .tempdir_in(parent)
        .map_err(failed(parent))?;
    for directory in ["rtl", "tb"] {
        let directory = staging.path().join(directory);
        std::fs::create_dir(&directory).map_err(failed(&directory))?;
    }
    let mut start = root.join("ide.toml");
    for (path, content) in template.files() {
        let path = path.replace("{{name}}", &identifier);
        let file = staging.path().join(&path);
        std::fs::write(&file, content.replace("{{name}}", &identifier)).map_err(failed(&file))?;
        if path.starts_with("rtl/") {
            start = root.join(path);
        }
    }
    if root.is_dir() {
        std::fs::remove_dir(&root).map_err(failed(&root))?;
    }
    let staged = staging.keep();
    if let Err(error) = move_directory(&staged, &root) {
        std::fs::remove_dir_all(&staged).ok();
        return Err(failed(&root)(error));
    }
    Ok(NewProject { root, start })
}

/// Windows refuses while a virus scanner still looks at one of the new files.
fn move_directory(from: &Path, to: &Path) -> io::Result<()> {
    let mut attempts = 0;
    loop {
        match std::fs::rename(from, to) {
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied && attempts < 20 => {
                attempts += 1;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            result => return result,
        }
    }
}

/// The name modules and classes get: `My Chip-2` becomes `my_chip_2`.
pub fn project_identifier(name: &str, template: Template) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("enter a name".into());
    }
    let forbidden = |c: char| c.is_control() || r#"\/:*?"<>|"#.contains(c);
    if name.contains(forbidden) || name.starts_with('.') || name.ends_with('.') {
        return Err("this cannot be the name of a folder".into());
    }
    let letter = |c: char| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' };
    let mut identifier: String = name.chars().map(letter).collect();
    if identifier.starts_with(|c: char| c.is_ascii_digit()) {
        identifier.insert_str(0, "p_");
    }
    if !identifier.contains(|c: char| c.is_ascii_alphanumeric()) {
        return Err("use at least one Latin letter or digit".into());
    }
    check_identifier(&identifier)?;
    // The classes of the bench would have the names of their base classes.
    if template == Template::Uvm && ["uvm", "tb_top"].contains(&identifier.as_str()) {
        return Err(format!("`{identifier}` is a name of UVM itself"));
    }
    Ok(identifier)
}

/// Why something cannot be the name of a module or class.
pub fn check_identifier(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("enter a name".into());
    }
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '$';
    if name.starts_with(|c: char| !c.is_ascii_alphabetic() && c != '_') {
        return Err("a name begins with a letter".into());
    }
    if let Some(wrong) = name.chars().find(|c| !is_word(*c)) {
        return Err(format!("`{wrong}` cannot be part of a name"));
    }
    if KEYWORDS.binary_search(&name).is_ok() {
        return Err(format!("`{name}` is a keyword"));
    }
    Ok(())
}

/// A file to be created, and where its author goes on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewFile {
    pub name: String,
    pub text: String,
    /// Line and column, from 1.
    pub cursor: (u32, u32),
}

fn new_file(name: String, template: &str, identifier: &str) -> NewFile {
    let text = template.replace("{{name}}", identifier);
    let at = text.find("{{cursor}}").unwrap_or(0);
    let line = text[..at].matches('\n').count() as u32 + 1;
    let column = (at - text[..at].rfind('\n').map_or(0, |start| start + 1)) as u32 + 1;
    NewFile { name, text: text.replace("{{cursor}}", ""), cursor: (line, column) }
}

/// An empty module with a clock and a reset.
pub fn new_module(name: &str) -> NewFile {
    new_file(format!("{name}.sv"), include_str!("../templates/module.sv"), name)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UvmComponent {
    Test,
    Env,
    Agent,
    Driver,
    Monitor,
    Scoreboard,
    SequenceItem,
}

impl UvmComponent {
    pub const ALL: [Self; 7] = [
        Self::Test,
        Self::Env,
        Self::Agent,
        Self::Driver,
        Self::Monitor,
        Self::Scoreboard,
        Self::SequenceItem,
    ];

    /// `uvm_driver` and so on.
    pub fn base_class(self) -> &'static str {
        match self {
            Self::Test => "uvm_test",
            Self::Env => "uvm_env",
            Self::Agent => "uvm_agent",
            Self::Driver => "uvm_driver",
            Self::Monitor => "uvm_monitor",
            Self::Scoreboard => "uvm_scoreboard",
            Self::SequenceItem => "uvm_sequence_item",
        }
    }

    fn template(self) -> &'static str {
        match self {
            Self::Test => include_str!("../templates/component/uvm_test.svh"),
            Self::Env => include_str!("../templates/component/uvm_env.svh"),
            Self::Agent => include_str!("../templates/component/uvm_agent.svh"),
            Self::Driver => include_str!("../templates/component/uvm_driver.svh"),
            Self::Monitor => include_str!("../templates/component/uvm_monitor.svh"),
            Self::Scoreboard => include_str!("../templates/component/uvm_scoreboard.svh"),
            Self::SequenceItem => include_str!("../templates/component/uvm_sequence_item.svh"),
        }
    }
}

/// A class with its factory registration, constructor and phases. It belongs into a package, so
/// it is a header.
pub fn new_uvm_component(kind: UvmComponent, name: &str) -> NewFile {
    new_file(format!("{name}.svh"), kind.template(), name)
}

/// A package to include such classes in.
pub fn new_uvm_package(name: &str) -> NewFile {
    new_file(format!("{name}.sv"), include_str!("../templates/component/package.sv"), name)
}

/// The package that a new class in `directory` belongs into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UvmPackage {
    Present(PathBuf),
    /// There is none yet. This one still has to be created in the directory.
    New(NewFile),
}

/// `sources` are the files of the project, `project` its name.
pub fn uvm_package_for<'a>(
    directory: &Path,
    project: &str,
    sources: impl IntoIterator<Item = &'a Path>,
) -> UvmPackage {
    let in_directory = sources.into_iter().filter(|source| source.parent() == Some(directory));
    let packages = in_directory.filter_map(|source| {
        let syntax = FileSyntax::parse(&std::fs::read_to_string(source).ok()?);
        let is_package = syntax.units.iter().any(|unit| unit.kind == UnitKind::Package);
        (is_package && syntax.names.contains("uvm_pkg")).then_some((syntax.includes.len(), source))
    });
    // The one that already includes the most is the collection.
    match packages.max_by_key(|(includes, _)| *includes) {
        Some((_, source)) => UvmPackage::Present(source.to_path_buf()),
        None => {
            let name = project_identifier(project, Template::Blank).unwrap_or("project".into());
            UvmPackage::New(new_uvm_package(&format!("{name}_tb_pkg")))
        }
    }
}

/// The order in which classes of a testbench use each other: an environment contains agents,
/// which contain drivers, which take items.
fn rank(base_class: &str) -> Option<u8> {
    let order = [
        "uvm_sequence_item",
        "uvm_sequence",
        "uvm_sequencer",
        "uvm_driver",
        "uvm_monitor",
        "uvm_agent",
        "uvm_scoreboard",
        "uvm_env",
        "uvm_test",
    ];
    order.iter().position(|name| *name == base_class).map(|at| at as u8)
}

/// Includes the header of a new class in a package, before the classes that may want to use it.
/// `read` gives the content of the headers that are there already.
pub fn include_in_package(
    package: &str,
    header: &str,
    kind: UvmComponent,
    read: &dyn Fn(&str) -> Option<String>,
) -> String {
    let included = |line: &str| {
        let name = line.trim().strip_prefix("`include")?.trim().strip_prefix('"')?;
        Some(name.split('"').next()?.to_owned())
    };
    let lines: Vec<&str> = package.split_inclusive('\n').collect();
    let mine = rank(kind.base_class());
    let mut before = None;
    let mut after_last = None;
    let mut after_macros = None;
    for (at, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        match included(line) {
            Some(name) if name == header => return package.to_owned(),
            Some(name) if name.ends_with("_macros.svh") => after_macros = Some(at + 1),
            Some(name) => {
                after_last = Some(at + 1);
                let text = read(&name).unwrap_or_default();
                let bases = FileSyntax::parse(&text).units.into_iter().filter_map(|u| u.extends);
                let lowest = bases.filter_map(|base| rank(&base)).min();
                if before.is_none() && lowest > mine {
                    before = Some(at);
                }
            }
            None if trimmed.starts_with("package ") || trimmed.starts_with("import ") => {
                after_macros = after_macros.max(Some(at + 1));
            }
            None => {}
        }
    }
    let is_first = after_last.is_none();
    let at = before.or(after_last).or(after_macros).unwrap_or(lines.len());
    let line_break = if package.contains("\r\n") { "\r\n" } else { "\n" };
    let gap = if is_first { line_break } else { "" };
    let line = format!("{gap}  `include \"{header}\"{line_break}");
    let mut lines: Vec<&str> = lines;
    lines.insert(at, &line);
    lines.concat()
}

/// IEEE 1800-2017, table B.1.
const KEYWORDS: &[&str] = &[
    "accept_on",
    "alias",
    "always",
    "always_comb",
    "always_ff",
    "always_latch",
    "and",
    "assert",
    "assign",
    "assume",
    "automatic",
    "before",
    "begin",
    "bind",
    "bins",
    "binsof",
    "bit",
    "break",
    "buf",
    "bufif0",
    "bufif1",
    "byte",
    "case",
    "casex",
    "casez",
    "cell",
    "chandle",
    "checker",
    "class",
    "clocking",
    "cmos",
    "config",
    "const",
    "constraint",
    "context",
    "continue",
    "cover",
    "covergroup",
    "coverpoint",
    "cross",
    "deassign",
    "default",
    "defparam",
    "design",
    "disable",
    "dist",
    "do",
    "edge",
    "else",
    "end",
    "endcase",
    "endchecker",
    "endclass",
    "endclocking",
    "endconfig",
    "endfunction",
    "endgenerate",
    "endgroup",
    "endinterface",
    "endmodule",
    "endpackage",
    "endprimitive",
    "endprogram",
    "endproperty",
    "endsequence",
    "endspecify",
    "endtable",
    "endtask",
    "enum",
    "event",
    "eventually",
    "expect",
    "export",
    "extends",
    "extern",
    "final",
    "first_match",
    "for",
    "force",
    "foreach",
    "forever",
    "fork",
    "forkjoin",
    "function",
    "generate",
    "genvar",
    "global",
    "highz0",
    "highz1",
    "if",
    "iff",
    "ifnone",
    "ignore_bins",
    "illegal_bins",
    "implements",
    "implies",
    "import",
    "incdir",
    "include",
    "initial",
    "inout",
    "input",
    "inside",
    "instance",
    "int",
    "integer",
    "interconnect",
    "interface",
    "intersect",
    "join",
    "join_any",
    "join_none",
    "large",
    "let",
    "liblist",
    "library",
    "local",
    "localparam",
    "logic",
    "longint",
    "macromodule",
    "matches",
    "medium",
    "modport",
    "module",
    "nand",
    "negedge",
    "nettype",
    "new",
    "nexttime",
    "nmos",
    "nor",
    "noshowcancelled",
    "not",
    "notif0",
    "notif1",
    "null",
    "or",
    "output",
    "package",
    "packed",
    "parameter",
    "pmos",
    "posedge",
    "primitive",
    "priority",
    "program",
    "property",
    "protected",
    "pull0",
    "pull1",
    "pulldown",
    "pullup",
    "pulsestyle_ondetect",
    "pulsestyle_onevent",
    "pure",
    "rand",
    "randc",
    "randcase",
    "randsequence",
    "rcmos",
    "real",
    "realtime",
    "ref",
    "reg",
    "reject_on",
    "release",
    "repeat",
    "restrict",
    "return",
    "rnmos",
    "rpmos",
    "rtran",
    "rtranif0",
    "rtranif1",
    "s_always",
    "s_eventually",
    "s_nexttime",
    "s_until",
    "s_until_with",
    "scalared",
    "sequence",
    "shortint",
    "shortreal",
    "showcancelled",
    "signed",
    "small",
    "soft",
    "solve",
    "specify",
    "specparam",
    "static",
    "string",
    "strong",
    "strong0",
    "strong1",
    "struct",
    "super",
    "supply0",
    "supply1",
    "sync_accept_on",
    "sync_reject_on",
    "table",
    "tagged",
    "task",
    "this",
    "throughout",
    "time",
    "timeprecision",
    "timeunit",
    "tran",
    "tranif0",
    "tranif1",
    "tri",
    "tri0",
    "tri1",
    "triand",
    "trior",
    "trireg",
    "type",
    "typedef",
    "union",
    "unique",
    "unique0",
    "unsigned",
    "until",
    "until_with",
    "untyped",
    "use",
    "uwire",
    "var",
    "vectored",
    "virtual",
    "void",
    "wait",
    "wait_order",
    "wand",
    "weak",
    "weak0",
    "weak1",
    "while",
    "wildcard",
    "wire",
    "with",
    "within",
    "wor",
    "xnor",
    "xor",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_appears_completely_or_not_at_all() {
        let parent = tempfile::tempdir().unwrap();
        let project = create_project(parent.path(), "My Chip-2", Template::Uvm).unwrap();
        assert_eq!(project.root, parent.path().join("My Chip-2"));
        assert_eq!(project.start, project.root.join("rtl/my_chip_2.sv"));
        let manifest = std::fs::read_to_string(project.root.join("ide.toml")).unwrap();
        assert!(manifest.contains("\"tb/my_chip_2_tb_pkg.sv\"") && !manifest.contains("{{"));

        let again = create_project(parent.path(), "My Chip-2", Template::Blank).unwrap_err();
        assert!(again.to_string().contains("not empty"), "{again}");
        std::fs::create_dir(parent.path().join("empty")).unwrap();
        let blank = create_project(parent.path(), "empty", Template::Blank).unwrap();
        assert!(blank.root.join("rtl").is_dir() && blank.root.join("tb").is_dir());
        let names: Vec<_> = std::fs::read_dir(parent.path()).unwrap().flatten().collect();
        assert_eq!(names.len(), 2, "nothing is left of the preparation: {names:?}");
    }

    #[test]
    fn names_are_checked() {
        assert!(KEYWORDS.is_sorted());
        let identifier = |name| project_identifier(name, Template::Uvm);
        assert_eq!(identifier("8b10b").unwrap(), "p_8b10b");
        for (name, reason) in [
            ("", "enter"),
            ("a/b", "folder"),
            ("wire", "keyword"),
            ("uvm", "UVM"),
            ("\u{447}\u{438}\u{43f}", "Latin"),
        ] {
            assert!(identifier(name).unwrap_err().contains(reason), "{name}");
        }
        assert!(check_identifier("alu_2").is_ok());
        assert!(check_identifier("2alu").unwrap_err().contains("letter"));
        assert!(check_identifier("a-b").unwrap_err().contains("`-`"));
    }

    #[test]
    fn templates_parse_without_errors() {
        for template in Template::ALL {
            for (path, content) in template.files() {
                if path.ends_with(".toml") {
                    let content = content.replace("{{name}}", "x");
                    toml_edit::DocumentMut::from_str(&content).unwrap();
                } else {
                    assert_parses(path, &content.replace("{{name}}", "x"));
                }
            }
        }
        for kind in UvmComponent::ALL {
            let file = new_uvm_component(kind, "my_class");
            assert_parses(&file.name, &file.text);
            let class = &FileSyntax::parse(&file.text).units[0];
            assert_eq!((class.kind, class.name.as_str()), (UnitKind::Class, "my_class"));
            assert_eq!(class.extends.as_deref(), Some(kind.base_class()));
            let line = file.text.lines().nth(file.cursor.0 as usize - 1).unwrap();
            assert!(line[file.cursor.1 as usize - 1..].starts_with("// TODO"), "{kind:?}: {line}");
        }
        let module = new_module("alu");
        assert_parses(&module.name, &module.text);
        assert_eq!(module.cursor, (5, 20));
    }

    #[test]
    fn a_class_goes_into_the_package_of_its_directory() {
        let parent = tempfile::tempdir().unwrap();
        let project = create_project(parent.path(), "bench", Template::Uvm).unwrap();
        let tb = project.root.join("tb");
        let sources = ["bench_if.sv", "bench_tb_pkg.sv", "tb_top.sv"].map(|name| tb.join(name));
        let paths = || sources.iter().map(PathBuf::as_path);
        assert_eq!(uvm_package_for(&tb, "bench", paths()), UvmPackage::Present(sources[1].clone()));
        let UvmPackage::New(package) = uvm_package_for(&project.root, "My Bench", paths()) else {
            panic!("the package of another directory was used");
        };
        assert_eq!(package.name, "my_bench_tb_pkg.sv");
    }

    use std::str::FromStr as _;

    fn assert_parses(name: &str, text: &str) {
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&tree_sitter_systemverilog::LANGUAGE.into()).unwrap();
        let tree = parser.parse(text, None).unwrap();
        assert!(!tree.root_node().has_error(), "{name}: {}", tree.root_node().to_sexp());
    }

    #[test]
    fn classes_are_included_before_those_that_use_them() {
        let read = |name: &str| {
            let base = match name {
                "item.svh" => "uvm_sequence_item",
                "agent.svh" => "uvm_agent",
                "env.svh" => "uvm_env",
                _ => return None,
            };
            Some(format!("class x extends {base}; endclass"))
        };
        let package = "package p;\n\n  import uvm_pkg::*;\n  `include \"uvm_macros.svh\"\n\n  \
                       `include \"item.svh\"\n  `include \"agent.svh\"\n  `include \"env.svh\"\n\nendpackage\n";
        let order = |package: &str| -> Vec<String> {
            FileSyntax::parse(package).includes.into_iter().skip(1).collect()
        };
        let with = |header: &str, kind| order(&include_in_package(package, header, kind, &read));
        let driver = with("driver.svh", UvmComponent::Driver);
        assert_eq!(driver, ["item.svh", "driver.svh", "agent.svh", "env.svh"]);
        let test = with("test.svh", UvmComponent::Test);
        assert_eq!(test, ["item.svh", "agent.svh", "env.svh", "test.svh"]);
        assert_eq!(include_in_package(package, "env.svh", UvmComponent::Env, &read), package);

        let empty = new_uvm_package("tb_pkg").text;
        let filled = include_in_package(&empty, "test.svh", UvmComponent::Test, &read);
        assert_eq!(
            filled,
            empty.replace("macros.svh\"\n", "macros.svh\"\n\n  `include \"test.svh\"\n")
        );
    }
}
