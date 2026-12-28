//! What the sources define: the module hierarchy, the UVM tests, and where a signal is declared,
//! given the hierarchical name a waveform or a log shows.
//!
//! `wellen` can report source locations, but only per scope and only if the simulator wrote them.
//! Icarus does, Verilator does not. This index works from the source text instead and therefore
//! covers both engines and testbench code that no synthesis tool accepts.

use crate::facts::{UnitKind, has_ports, strip_comments};
use crate::{BuildGraph, Role};
use eda_core::{CanonPath, Location};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Clone, Debug, Default)]
pub struct SourceIndex {
    modules: HashMap<String, Module>,
    /// Sorted by name.
    classes: BTreeMap<String, Class>,
    top: String,
}

#[derive(Clone, Debug)]
struct Module {
    kind: UnitKind,
    file: CanonPath,
    /// First and last line.
    lines: (u32, u32),
    /// By the name of the instance.
    instances: HashMap<String, Part>,
    /// First mention of each identifier. SystemVerilog requires a declaration before use, so that
    /// is the declaration.
    names: HashMap<String, u32>,
}

#[derive(Clone, Debug)]
struct Part {
    module: String,
    line: u32,
}

#[derive(Clone, Debug)]
struct Class {
    file: CanonPath,
    line: u32,
    extends: Option<String>,
    is_abstract: bool,
    is_compiled: bool,
}

/// An instance inside a module.
#[derive(Clone, Debug, PartialEq)]
pub struct Instance<'a> {
    pub name: &'a str,
    pub module: &'a str,
    pub location: Location,
}

/// A class that `run_test` can start.
#[derive(Clone, Debug, PartialEq)]
pub struct UvmTest<'a> {
    pub name: &'a str,
    pub location: Location,
}

/// Longer chains of instances or base classes are circles in broken code.
const MAX_DEPTH: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Token<'a> {
    Word(&'a str),
    Symbol(char),
}

impl SourceIndex {
    pub fn build(graph: &BuildGraph) -> std::io::Result<Self> {
        let mut index = Self { top: graph.manifest.project.top.clone(), ..Self::default() };
        let sources = graph.sources.iter().map(|source| (&source.path, source.role));
        let headers = graph.includes.iter().map(|include| (&include.path, include.role));
        for (file, role) in sources.chain(headers) {
            let text = strip_comments(&String::from_utf8_lossy(&std::fs::read(file)?));
            let tokens = tokens(&text);
            index.add(file, &tokens);
            index.add_classes(file, &tokens, role != Role::Unused);
        }
        // An instance is `type name (`, which only the full list of modules can tell from other
        // uses of two words in a row.
        let is_design = |module: &Module| module.kind != UnitKind::Package;
        let known: HashSet<String> = index
            .modules
            .iter()
            .filter(|(_, module)| is_design(module))
            .map(|(name, _)| name.clone())
            .collect();
        for module in index.modules.values_mut() {
            module.instances.retain(|_, part| known.contains(&part.module));
        }
        Ok(index)
    }

    fn add(&mut self, file: &CanonPath, tokens: &[(Token<'_>, u32)]) {
        let mut at = 0;
        while at < tokens.len() {
            let opens = matches!(
                tokens[at].0,
                Token::Word("module" | "macromodule" | "interface" | "package" | "program")
            );
            // `virtual interface alu_if vif` is a type, not a definition.
            let is_type = at > 0 && tokens[at - 1].0 == Token::Word("virtual");
            if !opens || is_type {
                at += 1;
                continue;
            }
            let mut name_at = at + 1;
            while matches!(tokens.get(name_at), Some((Token::Word("automatic" | "static"), _))) {
                name_at += 1;
            }
            let Some(&(Token::Word(name), _)) = tokens.get(name_at) else {
                at += 1;
                continue;
            };
            let end = (name_at..tokens.len())
                .find(|&end| {
                    matches!(
                        tokens[end].0,
                        Token::Word("endmodule" | "endinterface" | "endpackage" | "endprogram")
                    )
                })
                .unwrap_or(tokens.len());
            let body = &tokens[name_at + 1..end];
            let last_line = tokens.get(end).or(tokens.last()).map_or(1, |token| token.1);
            let kind = match tokens[at].0 {
                Token::Word("interface") => UnitKind::Interface,
                Token::Word("package") => UnitKind::Package,
                Token::Word("program") => UnitKind::Program,
                _ => UnitKind::Module { has_ports: has_ports(body) },
            };
            let module = Module {
                kind,
                file: file.clone(),
                lines: (tokens[at].1, last_line),
                instances: instances(body),
                names: first_mentions(body),
            };
            self.modules.entry(name.to_owned()).or_insert(module);
            at = end + 1;
        }
    }

    /// Every `class name extends base`, inside a package or not.
    fn add_classes(&mut self, file: &CanonPath, tokens: &[(Token<'_>, u32)], is_compiled: bool) {
        let word = |at: usize| match tokens.get(at) {
            Some((Token::Word(word), _)) => Some(*word),
            _ => None,
        };
        for at in 0..tokens.len() {
            // `typedef class name;` only announces one.
            let before = at.checked_sub(1).and_then(word);
            if word(at) != Some("class") || before == Some("typedef") {
                continue;
            }
            let mut name_at = at + 1;
            while matches!(word(name_at), Some("automatic" | "static")) {
                name_at += 1;
            }
            let Some(name) = word(name_at) else {
                continue;
            };
            let end = (name_at..tokens.len())
                .find(|at| tokens[*at].0 == Token::Symbol(';'))
                .unwrap_or(tokens.len());
            let extends = (name_at..end).find(|at| word(*at) == Some("extends")).and_then(|at| {
                // `my_pkg::base #(item)`: the last name before the parameters.
                let base = tokens[at + 1..end].iter().map(|token| token.0);
                let base = base.take_while(|token| *token != Token::Symbol('#'));
                base.filter_map(|token| match token {
                    Token::Word(word) => Some(word.to_owned()),
                    Token::Symbol(_) => None,
                })
                .last()
            });
            let class = Class {
                file: file.clone(),
                line: tokens[name_at].1,
                extends,
                is_abstract: before == Some("virtual"),
                is_compiled,
            };
            self.classes.entry(name.to_owned()).or_insert(class);
        }
    }

    /// The simulation top.
    pub fn top(&self) -> &str {
        &self.top
    }

    /// Whether a source defines this module, interface or program.
    pub fn defines(&self, module: &str) -> bool {
        self.modules.contains_key(module)
    }

    /// Where a module, interface, package or program is defined.
    pub fn definition(&self, module: &str) -> Option<Location> {
        let module = self.modules.get(module)?;
        Some(Location::new(module.file.to_tool(), module.lines.0, None))
    }

    pub fn is_interface(&self, module: &str) -> bool {
        self.modules.get(module).is_some_and(|module| module.kind == UnitKind::Interface)
    }

    /// The instances in a module, in the order they are written.
    pub fn instances(&self, module: &str) -> Vec<Instance<'_>> {
        let Some(module) = self.modules.get(module) else {
            return Vec::new();
        };
        let file = module.file.to_tool();
        let mut instances: Vec<_> = module
            .instances
            .iter()
            .map(|(name, part)| Instance {
                name,
                module: &part.module,
                location: Location::new(file.clone(), part.line, None),
            })
            .collect();
        instances.sort_by_key(|instance| (instance.location.line, instance.name));
        instances
    }

    /// Modules no other module contains. Those without ports, the testbenches, come first.
    pub fn tops(&self) -> Vec<&str> {
        let used: HashSet<&str> = self
            .modules
            .values()
            .flat_map(|module| module.instances.values())
            .map(|part| part.module.as_str())
            .collect();
        let is_driven = |kind: UnitKind| kind == UnitKind::Module { has_ports: true };
        let mut tops: Vec<(bool, &str)> = self
            .modules
            .iter()
            .filter(|(name, module)| {
                let can_be_top = matches!(module.kind, UnitKind::Module { .. } | UnitKind::Program);
                can_be_top && !used.contains(name.as_str())
            })
            .map(|(name, module)| (is_driven(module.kind), name.as_str()))
            .collect();
        tops.sort_unstable();
        tops.into_iter().map(|(_, name)| name).collect()
    }

    /// The modules and interfaces of a file, in the order they are written.
    pub fn modules_in(&self, file: &CanonPath) -> Vec<&str> {
        let is_design = |module: &Module| module.kind != UnitKind::Package;
        let mut found: Vec<(u32, &str)> = self
            .modules
            .iter()
            .filter(|(_, module)| module.file == *file && is_design(module))
            .map(|(name, module)| (module.lines.0, name.as_str()))
            .collect();
        found.sort_unstable();
        found.into_iter().map(|(_, name)| name).collect()
    }

    /// Whether a module drives itself, as a testbench does.
    pub fn is_testbench(&self, module: &str) -> bool {
        let kind = self.modules.get(module).map(|module| module.kind);
        matches!(kind, Some(UnitKind::Module { has_ports: false } | UnitKind::Program))
    }

    /// The UVM tests that are compiled, by name.
    pub fn uvm_tests(&self) -> Vec<UvmTest<'_>> {
        let is_test = |name: &str| {
            let mut name = name;
            for _ in 0..MAX_DEPTH {
                match self.classes.get(name).and_then(|class| class.extends.as_deref()) {
                    Some("uvm_test") => return true,
                    Some(base) => name = base,
                    None => return false,
                }
            }
            false
        };
        self.classes
            .iter()
            .filter(|(name, class)| class.is_compiled && !class.is_abstract && is_test(name))
            .map(|(name, class)| UvmTest {
                name,
                location: Location::new(class.file.to_tool(), class.line, None),
            })
            .collect()
    }

    /// `path` is a dotted name from the simulation top, such as `tb_fifo.dut.u_wr_ptr.ptr[3]`.
    pub fn declaration(&self, path: &str) -> Option<Location> {
        let mut parts =
            path.split('.').map(|part| part.split('[').next().unwrap_or(part)).peekable();
        // Verilator puts a scope of its own around a design without a testbench.
        if parts.peek() == Some(&"TOP") {
            parts.next();
        }
        let mut module = match parts.peek().and_then(|first| self.modules.get(*first)) {
            Some(module) => {
                parts.next();
                module
            }
            None => self.modules.get(&self.top)?,
        };
        let mut wanted = None;
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                wanted = Some(part);
            } else if let Some(part) = module.instances.get(part) {
                module = &self.modules[&part.module];
            }
            // Anything else is a generate block or a structure; stay in this module. For a
            // structure member the last known name is the best answer.
            else if module.names.contains_key(part) {
                wanted = Some(part);
            }
        }
        let line = match wanted {
            Some(name) => *module.names.get(name)?,
            None => module.lines.0,
        };
        Some(Location::new(module.file.to_tool(), line, None))
    }

    /// The module around a line, for "show the schematic of the word under the cursor".
    pub fn module_at(&self, file: &CanonPath, line: u32) -> Option<&str> {
        self.modules
            .iter()
            .find(|(_, module)| {
                module.file == *file && (module.lines.0..=module.lines.1).contains(&line)
            })
            .map(|(name, _)| name.as_str())
    }

    /// Hierarchical path of the first instance of `module` below the simulation top, or below
    /// `root` when given.
    pub fn path_to(&self, module: &str, root: Option<&str>) -> Option<String> {
        let root = root.unwrap_or(&self.top);
        let mut queue = std::collections::VecDeque::from([(root.to_owned(), String::new(), 0)]);
        while let Some((kind, path, depth)) = queue.pop_front() {
            if kind == module {
                return Some(path);
            }
            let Some(instances) = self.modules.get(&kind).map(|module| &module.instances) else {
                continue;
            };
            // A module cannot contain itself without generate conditions, but broken code can.
            if depth < MAX_DEPTH {
                let mut children: Vec<_> =
                    instances.iter().map(|(name, part)| (name, &part.module)).collect();
                children.sort();
                for (name, kind) in children {
                    let path =
                        if path.is_empty() { name.clone() } else { format!("{path}.{name}") };
                    queue.push_back((kind.clone(), path, depth + 1));
                }
            }
        }
        None
    }
}

pub(crate) fn tokens(text: &str) -> Vec<(Token<'_>, u32)> {
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '$';
    let mut tokens = Vec::new();
    let mut line = 1;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let length = if c == '"' {
            // Skip the literal; `\"` does not end it.
            let mut escaped = false;
            let end = rest[1..].find(|c| {
                let ends = c == '"' && !escaped;
                escaped = c == '\\' && !escaped;
                ends
            });
            end.map_or(rest.len(), |end| end + 2)
        } else if is_word(c) {
            rest.find(|c| !is_word(c)).unwrap_or(rest.len())
        } else {
            c.len_utf8()
        };
        let (token, after) = rest.split_at(length);
        if is_word(c) {
            tokens.push((Token::Word(token), line));
        } else if c != '"' && !c.is_whitespace() {
            tokens.push((Token::Symbol(c), line));
        }
        line += token.matches('\n').count() as u32;
        rest = after;
    }
    tokens
}

fn first_mentions(body: &[(Token<'_>, u32)]) -> HashMap<String, u32> {
    let mut names = HashMap::new();
    for (at, (token, line)) in body.iter().enumerate() {
        let Token::Word(word) = token else {
            continue;
        };
        // `.name(...)` and `item.name` belong to something else, `` `NAME`` is a macro.
        let foreign = at > 0 && matches!(body[at - 1].0, Token::Symbol('.' | '`'));
        // `.clk,` connects the signal of the same name and is a use like any other.
        if !foreign && !word.starts_with(|c: char| c.is_ascii_digit() || c == '$') {
            names.entry((*word).to_owned()).or_insert(*line);
        }
    }
    names
}

/// Every `type [#(...)] name [range] (`. Uses of functions look the same to this point and are
/// removed once all modules are known.
fn instances(body: &[(Token<'_>, u32)]) -> HashMap<String, Part> {
    let symbol =
        |at: usize, wanted| matches!(body.get(at), Some((Token::Symbol(c), _)) if *c == wanted);
    // Index after the bracket that closes the one at `at`.
    let skip = |mut at: usize, open, close| {
        let mut depth = 0;
        while at < body.len() {
            depth += i32::from(symbol(at, open)) - i32::from(symbol(at, close));
            at += 1;
            if depth == 0 {
                break;
            }
        }
        at
    };
    let mut found = HashMap::new();
    for (start, (token, line)) in body.iter().enumerate() {
        let Token::Word(kind) = token else {
            continue;
        };
        let mut at = start + 1;
        if symbol(at, '#') && symbol(at + 1, '(') {
            at = skip(at + 1, '(', ')');
        }
        let Some((Token::Word(name), _)) = body.get(at) else {
            continue;
        };
        at += 1;
        while symbol(at, '[') {
            at = skip(at, '[', ']');
        }
        if symbol(at, '(') {
            let part = || Part { module: (*kind).to_owned(), line: *line };
            found.entry((*name).to_owned()).or_insert_with(part);
        }
    }
    found
}
