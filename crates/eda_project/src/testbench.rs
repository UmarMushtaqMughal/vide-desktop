//! Writes a testbench for a module: clock, reset, the instance and a waveform.

use crate::create::NewFile;
use crate::edit::relative_path;
use crate::syntax::{Direction, FileSyntax, Parameter, Port, Unit, UnitKind};
use eda_core::{clock_rank, is_active_low, reset_rank};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Where projects usually keep their testbenches.
const DIRECTORIES: &[&str] = &["tb", "testbench", "bench", "verif", "dv", "sim", "test", "tests"];

/// A testbench for the module around `line` of a file, or for the first one in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewTestbench {
    pub module: String,
    pub directory: PathBuf,
    pub file: NewFile,
}

/// Writes a testbench for a module of the project in `root`. `sources` are the files in which the
/// interfaces of its ports may be defined.
pub fn testbench_for<'a>(
    root: &Path,
    path: &Path,
    text: &str,
    line: u32,
    sources: impl IntoIterator<Item = &'a Path> + Clone,
) -> Result<NewTestbench, String> {
    let file = FileSyntax::parse(text);
    let module = file.module_at(line).ok_or("there is no module in this file")?;
    let name = testbench_name(&module.name);
    let find = |wanted: &str| {
        let is_wanted = |unit: &Unit| unit.name == wanted;
        file.units.iter().find(|unit| is_wanted(unit)).cloned().or_else(|| {
            sources.clone().into_iter().find_map(|source| {
                let text = std::fs::read_to_string(source).ok()?;
                // Parsing takes much longer than looking for a word.
                let may_define_it = text.contains(wanted) && text.contains("interface");
                let units = may_define_it.then(|| FileSyntax::parse(&text).units)?;
                units.into_iter().find(is_wanted)
            })
        })
    };
    let shown = relative_path(root, path);
    let text = testbench(module, &file, &shown, &find);
    let usual = DIRECTORIES.iter().map(|directory| root.join(directory));
    let directory = usual.into_iter().find(|directory| directory.is_dir());
    let beside = || path.parent().unwrap_or(root).to_path_buf();
    let place = text.lines().position(|line| line.trim_start().starts_with("// TODO: drive"));
    Ok(NewTestbench {
        module: module.name.clone(),
        directory: directory.unwrap_or_else(beside),
        file: NewFile {
            name: format!("{name}.sv"),
            text,
            cursor: (place.map_or(1, |line| line as u32 + 1), 5),
        },
    })
}

/// Name of the testbench for a module.
pub fn testbench_name(module: &str) -> String {
    format!("{module}_tb")
}

/// `file` is what the module was found in, `path` how to refer to it in a comment. `find` looks up
/// other units of the project, which is needed for ports that are interfaces.
fn testbench(
    module: &Unit,
    file: &FileSyntax,
    path: &str,
    find: &dyn Fn(&str) -> Option<Unit>,
) -> String {
    let taken: HashSet<&str> = module
        .ports
        .iter()
        .map(|port| port.name.as_str())
        .chain(module.parameters.iter().map(|parameter| parameter.name.as_str()))
        .collect();
    let free = |name: &str| {
        let mut name = name.to_owned();
        while taken.contains(name.as_str()) {
            name.insert_str(0, "tb_");
        }
        name
    };
    let ports: Vec<Port> = module.ports.iter().map(|port| resolved(port, find)).collect();
    let writer = Writer {
        module,
        name: testbench_name(&module.name),
        period: free("ClockPeriod"),
        instance: free("dut"),
        clocks: ports.iter().filter(|port| is_bit_input(port) && is_clock(&port.name)).collect(),
        resets: ports.iter().filter(|port| is_bit_input(port) && is_reset(&port.name)).collect(),
        ports: &ports,
        find,
    };
    writer.write(file, path)
}

/// Decides whether a port with a plain name as its type is an interface.
fn resolved(port: &Port, find: &dyn Fn(&str) -> Option<Unit>) -> Port {
    let mut port = port.clone();
    let looks_like_one = || port.data_type.ends_with("if") || port.data_type.ends_with("intf");
    let is_interface = port.may_be_interface
        && match find(&port.data_type) {
            Some(unit) => unit.kind == UnitKind::Interface,
            None => looks_like_one(),
        };
    if is_interface {
        port.direction = Direction::Interface;
    }
    port
}

fn is_clock(name: &str) -> bool {
    clock_rank(name).is_some()
}

fn is_reset(name: &str) -> bool {
    reset_rank(name).is_some()
}

fn is_bit_input(port: &Port) -> bool {
    port.direction == Direction::Input
        && port.unpacked.is_empty()
        && ["", "logic", "bit"].contains(&port.data_type.as_str())
}

/// The type of a variable connected to a port. The standard makes `input [7:0] a` a `logic [7:0]`.
fn variable_type(port: &Port) -> String {
    let is_implicit = port.data_type.is_empty()
        || port.data_type.starts_with('[')
        || port.data_type.starts_with("signed")
        || port.data_type.starts_with("unsigned");
    if is_implicit {
        format!("logic {}", port.data_type).trim_end().to_owned()
    } else {
        port.data_type.clone()
    }
}

fn declaration(kind: &str, port: &Port) -> String {
    let space = if port.unpacked.is_empty() { "" } else { " " };
    format!("{kind} {}{space}{}", port.name, port.unpacked)
}

/// A value of the port's type to begin with.
fn idle_value(port: &Port) -> String {
    let data_type = variable_type(port);
    let first = data_type.split([' ', '[']).next().unwrap_or_default();
    let is_built_in = ["logic", "bit"].contains(&first);
    let value = match first {
        _ if is_built_in && !data_type.contains('[') => "1'b0".to_owned(),
        "byte" | "shortint" | "int" | "longint" | "integer" | "time" => "0".to_owned(),
        "real" | "realtime" | "shortreal" => "0.0".to_owned(),
        "string" => "\"\"".to_owned(),
        _ if is_built_in || data_type.contains('[') => "'0".to_owned(),
        // An enumeration does not take a plain number.
        _ => format!("{data_type}'('0)"),
    };
    if port.unpacked.is_empty() { value } else { format!("'{{default: {value}}}") }
}

struct Writer<'a> {
    module: &'a Unit,
    name: String,
    period: String,
    instance: String,
    clocks: Vec<&'a Port>,
    resets: Vec<&'a Port>,
    ports: &'a [Port],
    find: &'a dyn Fn(&str) -> Option<Unit>,
}

impl Writer<'_> {
    fn write(&self, file: &FileSyntax, path: &str) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "`timescale 1ns/1ps\n");
        let _ = writeln!(out, "// Testbench for {} in {path}.", self.module.name);
        let _ = writeln!(out, "module {};\n", self.name);
        let imports: Vec<_> = file.imports.iter().chain(&self.module.imports).collect();
        for import in &imports {
            let _ = writeln!(out, "  import {import};");
        }
        if !imports.is_empty() {
            out.push('\n');
        }
        let _ = writeln!(out, "  localparam int {} = 10;  // ns\n", self.period);
        self.parameters(&mut out);
        self.signals(&mut out);
        self.instance(&mut out);
        self.clocks(&mut out);
        self.waves(&mut out);
        self.stimulus(&mut out);
        out.push_str("endmodule\n");
        out
    }

    fn parameters(&self, out: &mut String) {
        for Parameter { name, data_type, default, .. } in &self.module.parameters {
            let data_type =
                if data_type.is_empty() { String::new() } else { format!("{data_type} ") };
            let (value, note) = match default {
                Some(value) => (value.as_str(), ""),
                None if data_type == "type " => ("logic", "  // TODO: it has no default"),
                None => ("1", "  // TODO: it has no default"),
            };
            let _ = writeln!(out, "  localparam {data_type}{name} = {value};{note}");
        }
        if !self.module.parameters.is_empty() {
            out.push('\n');
        }
    }

    fn signals(&self, out: &mut String) {
        let is_interface = |port: &&Port| port.direction == Direction::Interface;
        for port in self.ports.iter().filter(|port| !is_interface(port)) {
            let declared = match port.direction {
                // A variable cannot be driven from both sides.
                Direction::InOut => {
                    let data_type = variable_type(port);
                    let plain = data_type.strip_prefix("logic").unwrap_or(&data_type).trim();
                    declaration(format!("wire {plain}").trim_end(), port)
                }
                _ => declaration(&variable_type(port), port),
            };
            let _ = writeln!(out, "  {declared};");
        }
        out.push('\n');
        let interfaces: Vec<&Port> = self.ports.iter().filter(is_interface).collect();
        for port in &interfaces {
            self.interface(out, port);
        }
        if !interfaces.is_empty() {
            out.push('\n');
        }
    }

    /// An instance of the interface a port refers to, connected to the clock and reset.
    fn interface(&self, out: &mut String, port: &Port) {
        let name = port.data_type.split('.').next().unwrap_or_default().trim();
        if name == "interface" {
            let _ = writeln!(out, "  // TODO: `{}` accepts any interface; choose one.", port.name);
            return;
        }
        let Some(interface) = (self.find)(name) else {
            let _ = writeln!(out, "  {name} {} ();  // TODO: check its connections", port.name);
            return;
        };
        let connections: Vec<String> = interface
            .ports
            .iter()
            .map(|inner| {
                let same = self.ports.iter().find(|port| port.name == inner.name);
                let clock = self.clocks.first().filter(|_| is_clock(&inner.name));
                let reset = self.resets.first().filter(|_| is_reset(&inner.name));
                let signal = same.or(clock.or(reset).copied());
                format!(".{}({})", inner.name, signal.map_or("", |signal| &signal.name))
            })
            .collect();
        let dimensions =
            if port.unpacked.is_empty() { String::new() } else { format!(" {}", port.unpacked) };
        let _ = writeln!(out, "  {name} {}{dimensions} ({});", port.name, connections.join(", "));
    }

    fn instance(&self, out: &mut String) {
        let list = |names: Vec<&str>| {
            let connections = names.iter().map(|name| format!("    .{name}({name})"));
            connections.collect::<Vec<_>>().join(",\n")
        };
        let settable = self.module.parameters.iter().filter(|parameter| !parameter.is_local);
        let parameters = list(settable.map(|parameter| parameter.name.as_str()).collect());
        let ports = list(self.ports.iter().map(|port| port.name.as_str()).collect());
        let _ = write!(out, "  {} ", self.module.name);
        if !parameters.is_empty() {
            let _ = write!(out, "#(\n{parameters}\n  ) ");
        }
        if ports.is_empty() {
            let _ = writeln!(out, "{} ();\n", self.instance);
        } else {
            let _ = writeln!(out, "{} (\n{ports}\n  );\n", self.instance);
        }
    }

    fn clocks(&self, out: &mut String) {
        for Port { name, .. } in &self.clocks {
            let _ = writeln!(out, "  initial begin : drive_{name}\n    {name} = 1'b0;");
            let _ = writeln!(out, "    forever #({} / 2) {name} = ~{name};\n  end\n", self.period);
        }
    }

    fn waves(&self, out: &mut String) {
        let _ = writeln!(
            out,
            "  initial begin : waves\n    $dumpfile(\"{name}.fst\");\n    $dumpvars(0, {name});\n  end\n",
            name = self.name
        );
    }

    fn stimulus(&self, out: &mut String) {
        // Inputs change at the falling edge, half a period away from the edge that samples them.
        let wait = |cycles: u32| match self.clocks.first() {
            Some(clock) => format!("repeat ({cycles}) @(negedge {});", clock.name),
            None => format!("#({cycles} * {});", self.period),
        };
        let level = |reset: &Port, asserted: bool| {
            if is_active_low(&reset.name) != asserted { "1'b1" } else { "1'b0" }
        };
        out.push_str("  initial begin : stimulus\n");
        for reset in &self.resets {
            let _ = writeln!(out, "    {} = {};", reset.name, level(reset, true));
        }
        let is_special = |port: &Port| {
            self.clocks.iter().chain(&self.resets).any(|special| special.name == port.name)
        };
        for port in self.ports.iter().filter(|port| port.direction == Direction::Input) {
            if !is_special(port) {
                let _ = writeln!(out, "    {} = {};", port.name, idle_value(port));
            }
        }
        if !self.resets.is_empty() {
            let _ = writeln!(out, "    {}", wait(5));
            for reset in &self.resets {
                let _ = writeln!(out, "    {} = {};", reset.name, level(reset, false));
            }
        }
        let _ = writeln!(
            out,
            "\n    // TODO: drive the inputs and check the outputs.\n    {}\n",
            wait(20)
        );
        let _ = writeln!(out, "    $display(\"{}: done\");\n    $finish;\n  end\n", self.name);
        if let Some(clock) = self.clocks.first() {
            let _ = writeln!(
                out,
                "  initial begin : watchdog\n    repeat (100_000) @(posedge {});\n    \
                 $fatal(1, \"{}: still running after 100000 cycles\");\n  end\n",
                clock.name, self.name
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn generated(text: &str) -> String {
        let file = FileSyntax::parse(text);
        let module = file.module_at(1).unwrap().clone();
        let find = |name: &str| file.units.iter().find(|unit| unit.name == name).cloned();
        testbench(&module, &file, "rtl/x.sv", &find)
    }

    #[test]
    fn every_kind_of_port_is_connected() {
        let text = generated(
            "import p::*;\nmodule x import q::word_t; #(parameter int W = 8, D = 2, localparam int A = $clog2(D), \
             parameter type T = logic [W-1:0], parameter N) (input logic clk_i, rst_ni, \
             input [W-1:0] a, b, input op_e op, input T t, input logic en, input word_t m [D], \
             inout wire [1:0] pad, output logic signed [A:0] q [1:0], bus_if.master bus, side_if side);\n\
             endmodule\ninterface bus_if #(parameter int W = 8) (input clk, input rst_n, output logic x); endinterface\n",
        );
        let lines: Vec<&str> = text.lines().map(str::trim).collect();
        for expected in [
            "module x_tb;",
            "import p::*;",
            "import q::word_t;",
            "localparam int W = 8;",
            "localparam int A = $clog2(D);",
            "localparam type T = logic [W-1:0];",
            "localparam N = 1;  // TODO: it has no default",
            "logic clk_i;",
            "logic rst_ni;",
            "logic [W-1:0] b;",
            "word_t m [D];",
            "wire [1:0] pad;",
            "logic signed [A:0] q [1:0];",
            "bus_if bus (.clk(clk_i), .rst_n(rst_ni), .x());",
            "side_if side ();  // TODO: check its connections",
            ".N(N)",
            ".q(q),",
            ".side(side)",
            "forever #(ClockPeriod / 2) clk_i = ~clk_i;",
            "$dumpvars(0, x_tb);",
            "rst_ni = 1'b0;",
            "rst_ni = 1'b1;",
            "a = '0;",
            "op = op_e'('0);",
            "t = T'('0);",
            "en = 1'b0;",
            "m = '{default: word_t'('0)};",
        ] {
            assert!(lines.contains(&expected), "`{expected}` is missing in\n{text}");
        }
        assert!(!lines.contains(&".A(A),"), "a localparam cannot be set:\n{text}");
        let parsed = FileSyntax::parse(&text);
        assert_eq!(parsed.units[0].instances.last().unwrap().module, "x");
    }

    #[test]
    fn a_combinational_module_gets_delays_and_names_stay_free() {
        let text = generated("module mux(input dut, input [3:0] ClockPeriod, output y); endmodule");
        assert!(text.contains("  mux tb_dut ("), "{text}");
        assert!(text.contains("localparam int tb_ClockPeriod = 10;"), "{text}");
        assert!(text.contains("#(20 * tb_ClockPeriod);"), "{text}");
        assert!(!text.contains("forever"), "{text}");
        assert!(!text.contains("watchdog"), "{text}");
    }

    #[test]
    fn an_active_high_reset_is_asserted_first() {
        let text = generated("module m(input clk, input rst, input [1:0] d); endmodule");
        let asserted = text.find("rst = 1'b1;").unwrap();
        assert!(asserted < text.find("rst = 1'b0;").unwrap(), "{text}");
    }
}
