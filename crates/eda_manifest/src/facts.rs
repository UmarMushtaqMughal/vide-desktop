//! What the resolver needs to know about the content of a source file.

use crate::index::{Token, tokens};
use eda_core::CanonPath;
use regex::Regex;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::io;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Include {
    Name(String),
    /// `` `include `HEADER ``: the name comes from a macro.
    Macro(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UnitKind {
    Module { has_ports: bool },
    Interface,
    Package,
    Program,
}

/// A module, interface, package or program defined in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Unit {
    pub name: String,
    pub kind: UnitKind,
}

#[derive(Clone, Debug)]
pub(crate) struct FileFacts {
    pub hash: blake3::Hash,
    pub includes: Vec<Include>,
    /// `` `define NAME "text" ``, for resolving [`Include::Macro`].
    pub string_macros: Vec<(String, String)>,
    /// Finest precision this file asks for, in femtoseconds.
    pub precision_fs: Option<u64>,
    pub dumps_waves: bool,
    pub imports_uvm: bool,
    pub units: Vec<Unit>,
    /// Hash of every name in the file, sorted. Enough to see that a file mentions a package, at
    /// four bytes a name.
    names: Box<[u32]>,
    /// The same for names that stand where an instance has its module: `fifo #(` and `fifo u_fifo (`.
    instantiated: Box<[u32]>,
    /// There is something outside of all units, such as a type, a class or a `bind`. Nothing says
    /// who needs it.
    pub is_loose: bool,
}

/// Remembers facts by size and modification time so that saving one file does not re-read the
/// whole design.
#[derive(Default)]
pub struct FactsCache(Mutex<HashMap<CanonPath, Entry>>);

struct Entry {
    length: u64,
    modified: SystemTime,
    read_at: SystemTime,
    facts: Arc<FileFacts>,
}

/// A file changed this recently before it was read may change again within the resolution of its
/// timestamp, so it is read once more next time.
const RACY: Duration = Duration::from_secs(2);

impl FactsCache {
    pub(crate) fn get(&self, path: &CanonPath) -> io::Result<Arc<FileFacts>> {
        let metadata = std::fs::metadata(path)?;
        let modified = metadata.modified()?;
        if let Some(entry) = self.0.lock().unwrap().get(path)
            && entry.length == metadata.len()
            && entry.modified == modified
            && modified + RACY < entry.read_at
        {
            return Ok(entry.facts.clone());
        }
        let read_at = SystemTime::now();
        let bytes = std::fs::read(path)?;
        let facts = Arc::new(FileFacts::scan(&bytes));
        let length = bytes.len() as u64;
        let entry = Entry { length, modified, read_at, facts: facts.clone() };
        self.0.lock().unwrap().insert(path.clone(), entry);
        Ok(facts)
    }
}

static INCLUDE: LazyLock<Regex> =
    LazyLock::new(|| regex(r#"`include\s+(?:"([^"\n]+)"|<([^>\n]+)>|`(\w+))"#));
static STRING_MACRO: LazyLock<Regex> =
    LazyLock::new(|| regex(r#"(?m)`define\s+(\w+)\s+"([^"\n]+)"\s*$"#));
static PRECISION: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?:`timescale\s+\d+\s*\w+\s*/|\btimeunit\s+\d+\s*\w+\s*/|\btimeprecision\b)\s*(\d+)\s*([munpf]?s)\b",
    )
});
static DUMP: LazyLock<Regex> = LazyLock::new(|| regex(r"\$dumpvars\b"));
static UVM: LazyLock<Regex> = LazyLock::new(|| regex(r"\bimport\s+uvm_pkg\s*::"));

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("pattern is valid")
}

fn name_hash(name: &str) -> u32 {
    let mut hasher = DefaultHasher::new();
    name.hash(&mut hasher);
    hasher.finish() as u32
}

/// The units a file defines, in order.
fn units(tokens: &[(Token<'_>, u32)]) -> Vec<Unit> {
    let token = |at: usize| tokens.get(at).map(|token| token.0);
    let mut units = Vec::new();
    for at in 0..tokens.len() {
        // `virtual interface alu_if vif` is a type, not a definition.
        let is_type = at > 0 && token(at - 1) == Some(Token::Word("virtual"));
        let Token::Word(keyword) = tokens[at].0 else {
            continue;
        };
        let is_unit =
            matches!(keyword, "module" | "macromodule" | "interface" | "package" | "program");
        if !is_unit || is_type {
            continue;
        }
        let mut name_at = at + 1;
        while matches!(token(name_at), Some(Token::Word("automatic" | "static"))) {
            name_at += 1;
        }
        // `interface class` and the `interface` of a generic port have no name there.
        let Some(Token::Word(name)) = token(name_at).filter(|t| *t != Token::Word("class")) else {
            continue;
        };
        let kind = match keyword {
            "interface" => UnitKind::Interface,
            "package" => UnitKind::Package,
            "program" => UnitKind::Program,
            _ => UnitKind::Module { has_ports: has_ports(&tokens[name_at + 1..]) },
        };
        units.push(Unit { name: name.to_owned(), kind });
    }
    units
}

fn hashes<'a>(names: impl Iterator<Item = &'a str>) -> Box<[u32]> {
    let mut hashes: Vec<u32> = names.map(name_hash).collect();
    hashes.sort_unstable();
    hashes.dedup();
    hashes.into()
}

fn instantiated<'a>(tokens: &'a [(Token<'a>, u32)]) -> impl Iterator<Item = &'a str> {
    (0..tokens.len()).filter_map(|at| {
        let next = |offset: usize| tokens.get(at + offset).map(|token| token.0);
        let Token::Word(name) = tokens[at].0 else {
            return None;
        };
        let is_instance = match next(1)? {
            Token::Symbol('#') => next(2) == Some(Token::Symbol('(')),
            Token::Word(_) => matches!(next(2), Some(Token::Symbol('(' | '['))),
            Token::Symbol(_) => false,
        };
        is_instance.then_some(name)
    })
}

/// Whether anything but units, imports and directives is at the level of the file.
fn is_loose(tokens: &[(Token<'_>, u32)]) -> bool {
    let mut at = 0;
    while let Some(&(token, line)) = tokens.get(at) {
        let skip_to = |wanted: &[&str], from: usize| {
            let is_wanted = |(token, _): &(Token, u32)| {
                matches!(token, Token::Word(word) if wanted.contains(word))
                    || matches!(token, Token::Symbol(';') if wanted.contains(&";"))
            };
            tokens[from..].iter().position(is_wanted).map_or(tokens.len(), |end| from + end + 1)
        };
        at = match token {
            // A directive ends with its line, unless a backslash continues it.
            Token::Symbol('`') => {
                let mut line = line;
                let mut end = at;
                while let Some((token, its_line)) = tokens.get(end).filter(|t| t.1 <= line) {
                    let is_last = tokens.get(end + 1).is_none_or(|next| next.1 > *its_line);
                    if *token == Token::Symbol('\\') && is_last {
                        line = its_line + 1;
                    }
                    end += 1;
                }
                end
            }
            Token::Symbol(';') => at + 1,
            Token::Word("import" | "timeunit" | "timeprecision") => skip_to(&[";"], at),
            Token::Word("module" | "macromodule") => skip_to(&["endmodule"], at),
            Token::Word("package") => skip_to(&["endpackage"], at),
            Token::Word("program") => skip_to(&["endprogram"], at),
            Token::Word("interface")
                if tokens.get(at + 1).is_some_and(|next| next.0 != Token::Word("class")) =>
            {
                skip_to(&["endinterface"], at)
            }
            // `endmodule : fifo`
            Token::Symbol(':') => at + 2,
            _ => return true,
        };
    }
    false
}

/// Looks past imports and parameters at the port list. `header` begins after the name.
pub(crate) fn has_ports(header: &[(Token<'_>, u32)]) -> bool {
    let mut depth = 0;
    let mut in_parameters = false;
    let mut in_import = false;
    for (at, (token, _)) in header.iter().enumerate() {
        match token {
            Token::Word("import") if depth == 0 => in_import = true,
            Token::Symbol(';') if in_import => in_import = false,
            Token::Symbol('#') if depth == 0 => in_parameters = true,
            Token::Symbol('(') if depth == 0 && !in_parameters => {
                return !matches!(header.get(at + 1), Some((Token::Symbol(')'), _)));
            }
            Token::Symbol('(') => depth += 1,
            Token::Symbol(')') => {
                depth -= 1;
                in_parameters &= depth > 0;
            }
            Token::Symbol(';') if depth == 0 => return false,
            _ => {}
        }
    }
    false
}

impl FileFacts {
    /// The names this file mentions, as keys for [`FileFacts::key`].
    pub fn names(&self) -> &[u32] {
        &self.names
    }

    pub fn uses_uvm(&self) -> bool {
        self.imports_uvm || self.names.binary_search(&Self::key("uvm_pkg")).is_ok()
    }

    pub fn instantiates(&self, key: u32) -> bool {
        self.instantiated.binary_search(&key).is_ok()
    }

    pub fn key(name: &str) -> u32 {
        name_hash(name)
    }

    pub fn scan(bytes: &[u8]) -> Self {
        let text = strip_comments(&String::from_utf8_lossy(bytes));
        let tokens = tokens(&text);
        let words = tokens.iter().filter_map(|(token, _)| match token {
            Token::Word(word) => Some(*word),
            Token::Symbol(_) => None,
        });
        let capture = |captures: &regex::Captures, at| {
            captures.get(at).map(|group| group.as_str().to_owned())
        };
        Self {
            hash: blake3::hash(bytes),
            includes: INCLUDE
                .captures_iter(&text)
                .filter_map(|found| {
                    let name = capture(&found, 1).or_else(|| capture(&found, 2));
                    name.map(Include::Name).or_else(|| capture(&found, 3).map(Include::Macro))
                })
                .collect(),
            string_macros: STRING_MACRO
                .captures_iter(&text)
                .map(|found| (found[1].to_owned(), found[2].to_owned()))
                .collect(),
            precision_fs: PRECISION
                .captures_iter(&text)
                .filter_map(|found| femtoseconds(&found[1], &found[2]))
                .min(),
            dumps_waves: DUMP.is_match(&text),
            imports_uvm: UVM.is_match(&text),
            units: units(&tokens),
            names: hashes(words),
            instantiated: hashes(instantiated(&tokens)),
            is_loose: is_loose(&tokens),
        }
    }
}

/// `1ns/10ps` gives 10 000.
pub(crate) fn timescale_precision_fs(timescale: &str) -> Option<u64> {
    let precision = timescale.split_once('/')?.1.trim();
    let digits = precision.find(|c: char| !c.is_ascii_digit())?;
    let (magnitude, unit) = precision.split_at(digits);
    femtoseconds(magnitude, unit.trim())
}

fn femtoseconds(magnitude: &str, unit: &str) -> Option<u64> {
    let unit = match unit {
        "fs" => 1,
        "ps" => 1_000,
        "ns" => 1_000_000,
        "us" => 1_000_000_000,
        "ms" => 1_000_000_000_000,
        "s" => 1_000_000_000_000_000,
        _ => return None,
    };
    let magnitude: u64 = magnitude.parse().ok()?;
    matches!(magnitude, 1 | 10 | 100).then(|| magnitude * unit)
}

/// Blanks comments and keeps line breaks and string literals.
pub(crate) fn strip_comments(text: &str) -> String {
    #[derive(PartialEq)]
    enum State {
        Code,
        Text,
        Line,
        Block,
    }
    let mut out = String::with_capacity(text.len());
    let mut state = State::Code;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let next = chars.peek().copied();
        match state {
            State::Code => match (c, next) {
                ('/', Some('/')) => state = State::Line,
                ('/', Some('*')) => {
                    chars.next();
                    out.push(' ');
                    state = State::Block;
                }
                _ => {
                    if c == '"' {
                        state = State::Text;
                    }
                    out.push(c);
                }
            },
            State::Text => {
                out.push(c);
                if c == '\\' {
                    out.extend(chars.next());
                } else if c == '"' || c == '\n' {
                    state = State::Code;
                }
            }
            State::Line => {
                if c == '\n' {
                    out.push(c);
                    state = State::Code;
                }
            }
            State::Block => {
                if c == '\n' {
                    out.push(c);
                } else if c == '*' && next == Some('/') {
                    chars.next();
                    state = State::Code;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_includes_outside_comments() {
        let facts = FileFacts::scan(
            br#"
            // `include "commented.svh"
            /* `include "block.svh" */
            `include "real.svh"
              `include <angle.svh>
            `define HDR "from_macro.svh"
            `include `HDR
            initial $display("// not a comment `include");
            "#,
        );
        let name = |name: &str| Include::Name(name.into());
        assert_eq!(
            facts.includes,
            [name("real.svh"), name("angle.svh"), Include::Macro("HDR".into())]
        );
        assert_eq!(facts.string_macros, [("HDR".into(), "from_macro.svh".into())]);
    }

    #[test]
    fn finds_units_and_whether_a_module_has_ports() {
        let facts = FileFacts::scan(
            br#"
            package p; endpackage
            module dut import p::*; #(parameter W = (1 + 2), type T = logic) (input clk); endmodule
            module tb; virtual interface bus_if vif; endmodule
            module empty (); endmodule
            module automatic only_parameters #(parameter N = 1); endmodule
            interface bus_if (input clk); endinterface
            interface class shape; endclass
            "#,
        );
        let module = |has_ports| UnitKind::Module { has_ports };
        let units: Vec<_> = facts.units.iter().map(|u| (u.name.as_str(), u.kind)).collect();
        assert_eq!(
            units,
            [
                ("p", UnitKind::Package),
                ("dut", module(true)),
                ("tb", module(false)),
                ("empty", module(false)),
                ("only_parameters", module(false)),
                ("bus_if", UnitKind::Interface),
            ]
        );
        assert!(facts.names().binary_search(&FileFacts::key("vif")).is_ok());
        assert!(facts.names().binary_search(&FileFacts::key("missing")).is_err());
        assert!(facts.is_loose, "the interface class is outside of all units");
    }

    #[test]
    fn tells_instances_from_other_uses_of_a_name() {
        let facts = FileFacts::scan(
            b"module m; fifo #(.W(1)) a (); leaf b(clk); cell c [3:0] (clk); assign top = 1; endmodule",
        );
        let is_instance = |name| facts.instantiates(FileFacts::key(name));
        assert!(is_instance("fifo") && is_instance("leaf") && is_instance("cell"));
        assert!(!is_instance("top"));
    }

    #[test]
    fn only_declarations_outside_of_units_are_loose() {
        let is_loose = |text: &str| FileFacts::scan(text.as_bytes()).is_loose;
        assert!(!is_loose(
            "`timescale 1ns/1ps\n`define SUM(a, b) \\\n  (a + \\\n  b)\nimport p::*;\n\
             module m; typedef int t; endmodule : m\ninterface i; endinterface;"
        ));
        for text in [
            "typedef int t;",
            "bind m checker c(clk);",
            "class c; endclass",
            "module m; endmodule int x;",
        ] {
            assert!(is_loose(text), "{text}");
        }
    }

    #[test]
    fn finds_the_finest_precision() {
        let precision = |text: &str| FileFacts::scan(text.as_bytes()).precision_fs;
        assert_eq!(precision("`timescale 1ns/1ps\n`timescale 1 ns / 100 ps"), Some(1_000));
        assert_eq!(precision("timeunit 1ns/10ps;"), Some(10_000));
        assert_eq!(precision("timeprecision 1fs;"), Some(1));
        assert_eq!(precision("// `timescale 1ns/1fs"), None);
        assert_eq!(timescale_precision_fs("1ns/1ps"), Some(1_000));
        assert_eq!(timescale_precision_fs("1ns / 100ps"), Some(100_000));
        assert_eq!(timescale_precision_fs("1ns"), None);
    }
}
