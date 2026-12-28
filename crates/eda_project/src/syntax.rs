//! Reads declarations from SystemVerilog source with Tree-sitter.
//!
//! Tree-sitter recovers from errors, so a file somebody is typing in still gives its modules.

use std::collections::HashSet;
use tree_sitter::{Node, Parser, Tree};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnitKind {
    Module,
    Interface,
    Program,
    Package,
    Class,
}

/// A module, interface, program, package or class.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unit {
    pub kind: UnitKind,
    pub name: String,
    /// First and last line, from 1.
    pub lines: (u32, u32),
    /// Imports in the header, for example `bus_pkg::*`.
    pub imports: Vec<String>,
    pub parameters: Vec<Parameter>,
    pub ports: Vec<Port>,
    pub instances: Vec<Instance>,
    /// Base class.
    pub extends: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parameter {
    pub name: String,
    /// `int unsigned`, or `type` for a type parameter. Empty when none is given.
    pub data_type: String,
    pub default: Option<String>,
    /// Follows from other parameters and cannot be set by an instance.
    pub is_local: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Input,
    Output,
    InOut,
    Ref,
    /// An interface, or a generic `interface` port.
    Interface,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Port {
    pub name: String,
    pub direction: Direction,
    /// Without `var` and without a net type: `logic signed [W-1:0]`, `bus_pkg::req_t` or `[7:0]`.
    /// For an interface its name, with the modport if one is given.
    pub data_type: String,
    /// Dimensions after the name.
    pub unpacked: String,
    /// The type is a plain name without a direction in front, which can also mean an interface.
    pub may_be_interface: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Instance {
    pub module: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileSyntax {
    pub units: Vec<Unit>,
    /// Imports outside of any unit.
    pub imports: Vec<String>,
    /// File names in `` `include `` directives.
    pub includes: Vec<String>,
    /// Every identifier in the file.
    pub names: HashSet<String>,
    /// First literal argument of `run_test`.
    pub run_test: Option<String>,
}

impl FileSyntax {
    pub fn parse(text: &str) -> Self {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_systemverilog::LANGUAGE.into())
            .expect("the grammar was generated for this version of Tree-sitter");
        let tree = parser.parse(text, None).expect("parsing has no time limit");
        Self::from_tree(&tree, text)
    }

    pub fn from_tree(tree: &Tree, text: &str) -> Self {
        let source = Source(text);
        let mut syntax = Self::default();
        visit(tree.root_node(), &mut |node| {
            match node.kind() {
                "module_declaration" => syntax.add(source.unit(node, UnitKind::Module)),
                "interface_declaration" => syntax.add(source.unit(node, UnitKind::Interface)),
                "program_declaration" => syntax.add(source.unit(node, UnitKind::Program)),
                "package_declaration" => syntax.add(source.unit(node, UnitKind::Package)),
                "class_declaration" => syntax.add(source.unit(node, UnitKind::Class)),
                // The end is not written yet, so the header stands alone.
                "module_ansi_header" if node.parent().is_none_or(|parent| parent.is_error()) => {
                    syntax.add(source.unit(node, UnitKind::Module));
                }
                "package_import_declaration" if !is_inside_a_unit(node) => {
                    syntax.imports.extend(source.imports(node));
                }
                "include_compiler_directive" => syntax.includes.extend(source.include(node)),
                "simple_identifier" => {
                    let name = source.text(node);
                    if !syntax.names.contains(name) {
                        syntax.names.insert(name.to_owned());
                    }
                }
                "tf_call" | "subroutine_call" if syntax.run_test.is_none() => {
                    syntax.run_test = source.run_test(node);
                }
                _ => {}
            }
            true
        });
        syntax
    }

    fn add(&mut self, unit: Option<Unit>) {
        self.units.extend(unit);
    }

    /// The module around a line, or else the first one of the file.
    pub fn module_at(&self, line: u32) -> Option<&Unit> {
        let is_module = |unit: &&Unit| unit.kind == UnitKind::Module;
        let is_there = |unit: &&Unit| (unit.lines.0..=unit.lines.1).contains(&line);
        let mut modules = self.units.iter().filter(is_module);
        modules.clone().find(is_there).or_else(|| modules.next())
    }
}

/// Calls `on_node` for every node, parents first. It returns whether to look inside.
fn visit<'a>(root: Node<'a>, on_node: &mut dyn FnMut(Node<'a>) -> bool) {
    let mut cursor = root.walk();
    loop {
        if on_node(cursor.node()) && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}

fn is_inside_a_unit(node: Node) -> bool {
    let mut parent = node.parent();
    while let Some(node) = parent {
        if node.kind().ends_with("_declaration") || node.kind().ends_with("_header") {
            return true;
        }
        parent = node.parent();
    }
    false
}

fn children(node: Node<'_>) -> Vec<Node<'_>> {
    node.children(&mut node.walk()).collect()
}

fn child<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    children(node).into_iter().find(|child| child.kind() == kind)
}

/// The nearest nodes of a kind below `node`.
fn descendants<'a>(node: Node<'a>, kind: &str) -> Vec<Node<'a>> {
    let mut found = Vec::new();
    visit(node, &mut |inner| {
        let is_wanted = inner.kind() == kind && inner != node;
        if is_wanted {
            found.push(inner);
        }
        !is_wanted
    });
    found
}

struct Source<'a>(&'a str);

impl<'a> Source<'a> {
    fn text(&self, node: Node) -> &'a str {
        &self.0[node.byte_range()]
    }

    /// Text on one line, without comments.
    fn line(&self, nodes: &[Node]) -> String {
        let mut line = String::new();
        for node in nodes.iter().filter(|node| !node.kind().ends_with("comment")) {
            for word in self.text(*node).split_whitespace() {
                if !line.is_empty() {
                    line.push(' ');
                }
                line.push_str(word);
            }
        }
        line
    }

    fn unit(&self, node: Node, kind: UnitKind) -> Option<Unit> {
        let header = children(node).into_iter().find(|child| child.kind().ends_with("_header"));
        let holder = header.unwrap_or(node);
        let name = self.text(holder.child_by_field_name("name")?).to_owned();
        let mut unit = Unit {
            kind,
            name,
            lines: (node.start_position().row as u32 + 1, node.end_position().row as u32 + 1),
            imports: Vec::new(),
            parameters: Vec::new(),
            ports: Vec::new(),
            instances: Vec::new(),
            extends: None,
        };
        match kind {
            UnitKind::Package => {}
            UnitKind::Class => {
                let base = child(node, "class_type").and_then(|base| {
                    children(base).into_iter().rfind(|part| part.kind() == "simple_identifier")
                });
                unit.extends = base.map(|base| self.text(base).to_owned());
            }
            _ => {
                for part in children(holder) {
                    match part.kind() {
                        "package_import_declaration" => unit.imports.extend(self.imports(part)),
                        "parameter_port_list" => unit.parameters = self.parameters(part),
                        "list_of_port_declarations" => unit.ports = self.ansi_ports(part),
                        _ => {}
                    }
                }
                let has_parameter_list = child(holder, "parameter_port_list").is_some();
                self.read_body(node, holder, has_parameter_list, &mut unit);
            }
        }
        Some(unit)
    }

    /// Instances, and for a header in the old style also the parameters and ports.
    fn read_body(&self, node: Node, header: Node, has_parameter_list: bool, unit: &mut Unit) {
        let order: Vec<&str> = child(header, "list_of_ports")
            .map(|list| descendants(list, "simple_identifier"))
            .unwrap_or_default()
            .into_iter()
            .map(|name| self.text(name))
            .collect();
        visit(node, &mut |inner| {
            if inner == header {
                return false;
            }
            match inner.kind() {
                "module_instantiation" => unit.instances.extend(self.instances(inner)),
                "port_declaration" => unit.ports.extend(self.old_ports(inner)),
                "parameter_declaration" if !has_parameter_list => {
                    unit.parameters.extend(self.parameter(inner, false));
                }
                "module_declaration" | "class_declaration" if inner != node => return false,
                _ => return true,
            }
            false
        });
        if !order.is_empty() {
            let place = |port: &Port| order.iter().position(|name| *name == port.name);
            unit.ports.sort_by_key(|port| place(port).unwrap_or(usize::MAX));
        }
    }

    fn imports(&self, node: Node) -> Vec<String> {
        descendants(node, "package_import_item").iter().map(|item| self.line(&[*item])).collect()
    }

    fn include(&self, node: Node) -> Option<String> {
        let text = self.text(node);
        let start = text.find(['"', '<'])? + 1;
        let end = start + text[start..].find(['"', '>'])?;
        Some(text[start..end].to_owned())
    }

    fn run_test(&self, node: Node) -> Option<String> {
        let arguments = self.text(node).strip_prefix("run_test")?.trim_start();
        let name =
            arguments.strip_prefix('(')?.trim_start().strip_prefix('"')?.split('"').next()?;
        (!name.is_empty()).then(|| name.to_owned())
    }

    fn instances(&self, node: Node) -> Vec<Instance> {
        let Some(module) = node.child_by_field_name("instance_type") else {
            return Vec::new();
        };
        let module = self.text(module);
        descendants(node, "name_of_instance")
            .into_iter()
            .filter_map(|name| name.child_by_field_name("instance_name"))
            .map(|name| Instance { module: module.to_owned(), name: self.text(name).to_owned() })
            .collect()
    }

    fn parameters(&self, list: Node) -> Vec<Parameter> {
        let mut parameters: Vec<Parameter> = Vec::new();
        for item in children(list) {
            match item.kind() {
                "parameter_port_declaration" => {
                    let inner =
                        item.child(0).filter(|inner| inner.kind().ends_with("_declaration"));
                    let declaration = inner.unwrap_or(item);
                    let is_local = declaration.kind() == "local_parameter_declaration";
                    parameters.extend(self.parameter(declaration, is_local));
                }
                // `#(W = 8)`
                "list_of_param_assignments" => parameters.extend(self.parameter(list, false)),
                _ => {}
            }
        }
        parameters
    }

    /// The parameters of one declaration, which can have several names.
    fn parameter(&self, declaration: Node, is_local: bool) -> Vec<Parameter> {
        if let Some(types) = child(declaration, "type_parameter_declaration") {
            return self.type_parameters(types, is_local);
        }
        if declaration.kind() == "type_parameter_declaration" {
            return self.type_parameters(declaration, is_local);
        }
        let parts = children(declaration);
        let types: Vec<Node> =
            parts.iter().copied().filter(|part| part.kind().starts_with("data_type")).collect();
        let data_type = self.line(&types);
        let assignments = descendants(declaration, "param_assignment");
        assignments
            .into_iter()
            .filter_map(|assignment| {
                let name = child(assignment, "simple_identifier")?;
                let default = child(assignment, "constant_param_expression");
                Some(Parameter {
                    name: self.text(name).to_owned(),
                    data_type: data_type.clone(),
                    default: default.map(|default| self.line(&[default])),
                    is_local,
                })
            })
            .collect()
    }

    fn type_parameters(&self, declaration: Node, is_local: bool) -> Vec<Parameter> {
        let assignments = descendants(declaration, "type_assignment");
        assignments
            .into_iter()
            .filter_map(|assignment| {
                let name = assignment.child_by_field_name("name")?;
                let default = assignment.child_by_field_name("value");
                Some(Parameter {
                    name: self.text(name).to_owned(),
                    data_type: "type".into(),
                    default: default.map(|default| self.line(&[default])),
                    is_local,
                })
            })
            .collect()
    }

    fn ansi_ports(&self, list: Node) -> Vec<Port> {
        let mut ports: Vec<Port> = Vec::new();
        for declaration in children(list) {
            if declaration.kind() != "ansi_port_declaration" {
                continue;
            }
            let Some(name) = declaration.child_by_field_name("port_name") else {
                continue;
            };
            let previous = ports.last();
            let header = children(declaration)
                .into_iter()
                .find(|part| part.kind().ends_with("_port_header"));
            // `input logic a, b`: without any header, b is like a.
            let (direction, data_type, may_be_interface) = match header {
                Some(header) => self.port_header(header, previous.map(|port| port.direction)),
                None => match previous {
                    Some(port) => (port.direction, port.data_type.clone(), port.may_be_interface),
                    None => (Direction::InOut, String::new(), false),
                },
            };
            let unpacked: Vec<Node> = children(declaration)
                .into_iter()
                .filter(|part| part.kind().ends_with("_dimension"))
                .collect();
            ports.push(Port {
                name: self.text(name).to_owned(),
                direction,
                data_type,
                unpacked: self.line(&unpacked).replace("] [", "]["),
                may_be_interface,
            });
        }
        ports
    }

    fn port_header(&self, header: Node, inherited: Option<Direction>) -> (Direction, String, bool) {
        if header.kind() == "interface_port_header" {
            return (Direction::Interface, self.line(&[header]).replace(" . ", "."), false);
        }
        let written = child(header, "port_direction").and_then(|node| self.direction(node));
        // The standard makes a first port without direction an inout.
        let direction = written.or(inherited).filter(|d| *d != Direction::Interface);
        let types: Vec<Node> =
            children(header).into_iter().filter(|part| part.kind() != "port_direction").collect();
        let data_type = plain_type(&self.line(&types));
        let is_a_name = data_type.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        let is_built_in = BUILT_IN_TYPES.contains(&data_type.as_str());
        let may_be_interface =
            written.is_none() && is_a_name && !is_built_in && !data_type.is_empty();
        (direction.unwrap_or(Direction::InOut), data_type, may_be_interface)
    }

    fn direction(&self, node: Node) -> Option<Direction> {
        match self.text(node) {
            "input" => Some(Direction::Input),
            "output" => Some(Direction::Output),
            "inout" => Some(Direction::InOut),
            "ref" => Some(Direction::Ref),
            _ => None,
        }
    }

    /// `input [7:0] a, b;` in the body.
    fn old_ports(&self, declaration: Node) -> Vec<Port> {
        let Some(inner) = children(declaration).into_iter().find(|part| part.is_named()) else {
            return Vec::new();
        };
        let direction = match inner.kind() {
            "input_declaration" => Direction::Input,
            "output_declaration" => Direction::Output,
            "inout_declaration" => Direction::InOut,
            "ref_declaration" => Direction::Ref,
            _ => return Vec::new(),
        };
        let parts = children(inner);
        let is_list = |part: &Node| part.kind().starts_with("list_of_");
        let types: Vec<Node> =
            parts.iter().copied().skip(1).take_while(|part| !is_list(part)).collect();
        let data_type = plain_type(&self.line(&types));
        let Some(list) = parts.into_iter().find(is_list) else {
            return Vec::new();
        };
        let mut ports: Vec<Port> = Vec::new();
        for part in children(list) {
            if part.kind() == "simple_identifier" {
                ports.push(Port {
                    name: self.text(part).to_owned(),
                    direction,
                    data_type: data_type.clone(),
                    unpacked: String::new(),
                    may_be_interface: false,
                });
            } else if part.kind().ends_with("_dimension")
                && let Some(port) = ports.last_mut()
            {
                port.unpacked.push_str(&self.line(&[part]));
            }
        }
        ports
    }
}

const BUILT_IN_TYPES: &[&str] = &[
    "logic",
    "bit",
    "reg",
    "byte",
    "shortint",
    "int",
    "longint",
    "integer",
    "time",
    "real",
    "realtime",
    "shortreal",
    "string",
    "signed",
    "unsigned",
];

const NET_TYPES: &[&str] = &[
    "wire", "tri", "tri0", "tri1", "triand", "trior", "trireg", "wand", "wor", "uwire", "supply0",
    "supply1", "var",
];

/// Leaves out what says how a port is driven, and writes `logic` for the older `reg`.
fn plain_type(text: &str) -> String {
    let mut words = text;
    while let Some((first, rest)) = words.split_once([' ', '[']).or(Some((words, "")))
        && NET_TYPES.contains(&first)
    {
        words = if rest.is_empty() { "" } else { words[first.len()..].trim_start() };
    }
    match words.strip_prefix("reg") {
        Some(rest) if rest.is_empty() || rest.starts_with([' ', '[']) => format!("logic{rest}"),
        _ => words.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HARD: &str = r#"
import global_pkg::*;
module fancy
  import bus_pkg::*, other_pkg::word_t;
#(
  parameter int unsigned WIDTH = 32, DEPTH = 16,  // sizes
  parameter type T = logic [7:0],
  localparam int AW = $clog2(DEPTH)
) (
  input  logic                clk_i, rst_ni,
  input  logic [WIDTH-1:0]    a, b,
  output logic signed [AW:0]  level [3:0][1:0],
  input  bus_pkg::req_t       req,
  inout  wire  [1:0]          pad,
  input                       en,
  output reg [3:0]            nibble = 4'h0,
  bus_if.master               bus,
  bus_if                      plain,
  input  T                    data,
  output var logic            done
);
  fifo #(.W(WIDTH)) u_fifo (.clk(clk_i), .*);
  for (genvar i = 0; i < 2; i++) begin : lanes
    lane u_lane (.clk(clk_i));
  end
endmodule
"#;

    #[test]
    fn an_ansi_header_with_everything() {
        let syntax = FileSyntax::parse(HARD);
        assert_eq!(syntax.imports, ["global_pkg::*"]);
        let module = &syntax.units[0];
        assert_eq!(module.name, "fancy");
        assert_eq!(module.lines, (3, 26));
        assert_eq!(module.imports, ["bus_pkg::*", "other_pkg::word_t"]);
        let parameters: Vec<_> = module
            .parameters
            .iter()
            .map(|p| {
                let default = p.default.as_deref().unwrap_or("-");
                format!("{}|{}|{default}|{}", p.data_type, p.name, p.is_local)
            })
            .collect();
        assert_eq!(
            parameters,
            [
                "int unsigned|WIDTH|32|false",
                "int unsigned|DEPTH|16|false",
                "type|T|logic [7:0]|false",
                "int|AW|$clog2(DEPTH)|true",
            ]
        );
        let ports: Vec<_> = module
            .ports
            .iter()
            .map(|p| format!("{:?}|{}|{}|{}", p.direction, p.data_type, p.name, p.unpacked))
            .collect();
        assert_eq!(
            ports,
            [
                "Input|logic|clk_i|",
                "Input|logic|rst_ni|",
                "Input|logic [WIDTH-1:0]|a|",
                "Input|logic [WIDTH-1:0]|b|",
                "Output|logic signed [AW:0]|level|[3:0][1:0]",
                "Input|bus_pkg::req_t|req|",
                "InOut|[1:0]|pad|",
                "Input||en|",
                "Output|logic [3:0]|nibble|",
                "Interface|bus_if.master|bus|",
                "InOut|bus_if|plain|",
                "Input|T|data|",
                "Output|logic|done|",
            ]
        );
        assert!(module.ports[10].may_be_interface);
        assert!(!module.ports[11].may_be_interface, "a direction rules an interface out");
        let instances: Vec<_> = module.instances.iter().map(|i| i.module.as_str()).collect();
        assert_eq!(instances, ["fifo", "lane"]);
    }

    #[test]
    fn a_header_in_the_old_style() {
        let syntax = FileSyntax::parse(
            "module old (q, clk, a);\n  parameter N = 4, M = 2;\n  input clk;\n  \
             input [N-1:0] a;\n  output reg [N-1:0] q;\nendmodule\n",
        );
        let module = &syntax.units[0];
        let parameters: Vec<_> = module.parameters.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(parameters, ["N", "M"]);
        let ports: Vec<_> = module
            .ports
            .iter()
            .map(|p| format!("{:?}|{}|{}", p.direction, p.data_type, p.name))
            .collect();
        assert_eq!(ports, ["Output|logic [N-1:0]|q", "Input||clk", "Input|[N-1:0]|a"]);
    }

    #[test]
    fn classes_packages_and_the_uvm_test() {
        let syntax = FileSyntax::parse(
            r#"
`include "uvm_macros.svh"
package tb_pkg;
  import uvm_pkg::*;
  class base extends uvm_test; endclass
  class smoke extends base; endclass
endpackage
interface bus_if (input logic clk); endinterface
module tb;
  initial run_test("smoke");
endmodule
"#,
        );
        let units: Vec<_> = syntax
            .units
            .iter()
            .map(|unit| (unit.name.as_str(), unit.kind, unit.extends.as_deref()))
            .collect();
        assert_eq!(
            units,
            [
                ("tb_pkg", UnitKind::Package, None),
                ("base", UnitKind::Class, Some("uvm_test")),
                ("smoke", UnitKind::Class, Some("base")),
                ("bus_if", UnitKind::Interface, None),
                ("tb", UnitKind::Module, None),
            ]
        );
        assert_eq!(syntax.includes, ["uvm_macros.svh"]);
        assert_eq!(syntax.run_test.as_deref(), Some("smoke"));
        assert!(syntax.imports.is_empty(), "the import is inside the package");
        assert!(syntax.names.contains("uvm_pkg"));
    }

    #[test]
    fn a_file_with_errors_still_gives_its_modules() {
        let syntax = FileSyntax::parse("module a (input clk, output [3:0] q);\n  assign q = ;\n");
        assert_eq!(syntax.units.len(), 1);
        assert_eq!(syntax.units[0].ports.len(), 2);
    }
}
