//! `.f` filelist syntax and recursive expansion.

use eda_core::{CanonPath, Diagnostic, Location, Severity, ToolKind};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Token {
    pub text: String,
    pub line: u32,
}

/// Splits a filelist into words.
///
/// * `//`, `#` and `/* */` start a comment only at the beginning of a word, so `rtl/*.sv` and
///   `a//b.sv` survive.
/// * Double quotes group words and may open in the middle of one: `+incdir+"my dir"`.
/// * A backslash is a path separator, not an escape. The exceptions are `\"`, used to define
///   string macros, and a backslash at the end of a line.
/// * Single quotes are literal because of values such as `8'hFF`.
pub(crate) fn tokenize(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut word: Option<Token> = None;
    let mut quoted = false;
    let mut line = 1;
    let mut chars = text.chars().peekable();

    while let Some(c) = chars.next() {
        let next = chars.peek().copied();
        if c == '\n' {
            line += 1;
        }
        if c == '\\' && matches!(next, Some('\n' | '\r')) && !quoted {
            if chars.next() == Some('\r') && chars.peek() == Some(&'\n') {
                chars.next();
            }
            line += 1;
            continue;
        }
        if c == '\\' && next == Some('"') {
            let mut ahead = chars.clone();
            ahead.next();
            // `"C:\dir\"` closes the quote; the backslash belongs to the path.
            let closes = quoted && ahead.peek().is_none_or(|after| after.is_whitespace());
            if !closes {
                chars.next();
                word.get_or_insert_with(|| Token { text: String::new(), line }).text.push('"');
                continue;
            }
        }
        if c == '"' {
            quoted = !quoted;
            word.get_or_insert_with(|| Token { text: String::new(), line });
            continue;
        }
        if quoted {
            if c == '\n' {
                // An unterminated quote must not swallow the rest of the file.
                quoted = false;
                tokens.extend(word.take());
            } else if let Some(token) = &mut word {
                token.text.push(c);
            }
            continue;
        }
        if c.is_whitespace() {
            tokens.extend(word.take());
            continue;
        }
        if word.is_none() {
            if c == '#' || (c == '/' && next == Some('/')) {
                while chars.peek().is_some_and(|&c| c != '\n') {
                    chars.next();
                }
                continue;
            }
            if c == '/' && next == Some('*') {
                chars.next();
                let mut previous = ' ';
                for c in chars.by_ref() {
                    if c == '\n' {
                        line += 1;
                    }
                    if previous == '*' && c == '/' {
                        break;
                    }
                    previous = c;
                }
                continue;
            }
        }
        word.get_or_insert_with(|| Token { text: String::new(), line }).text.push(c);
    }
    tokens.extend(word);
    tokens
}

/// The place in a manifest or filelist that makes a file a source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing {
    pub file: CanonPath,
    /// From 1. The manifest has no line numbers here.
    pub line: Option<u32>,
    /// As written there. For a pattern, the pattern.
    pub text: String,
    /// Relative paths in `file` start here.
    pub base: PathBuf,
}

/// Everything found in a set of filelists, in order.
#[derive(Clone, Debug, Default)]
pub(crate) struct Expanded {
    pub sources: Vec<CanonPath>,
    pub c_sources: Vec<CanonPath>,
    pub verilator_configs: Vec<CanonPath>,
    pub incdirs: Vec<CanonPath>,
    /// Name and value in the order given; later entries override earlier ones.
    pub defines: Vec<(String, Option<String>)>,
    pub lib_dirs: Vec<CanonPath>,
    pub lib_files: Vec<CanonPath>,
    pub lib_exts: Vec<String>,
    pub parameters: Vec<(String, String)>,
    pub verilator_flags: Vec<String>,
    pub timescale: Option<String>,
    pub plusargs: Vec<String>,
    pub filelists: Vec<CanonPath>,
    pub listings: HashMap<CanonPath, Listing>,
    pub diagnostics: Vec<Diagnostic>,
}

pub(crate) struct Expander<'a> {
    root: &'a CanonPath,
    env: &'a BTreeMap<String, String>,
    stack: Vec<CanonPath>,
    seen_sources: HashSet<CanonPath>,
    pub out: Expanded,
}

/// What one filelist stands for.
#[derive(Clone, Debug)]
pub struct Filelist {
    pub sources: Vec<CanonPath>,
    pub incdirs: Vec<CanonPath>,
    /// Itself and the filelists it includes.
    pub filelists: Vec<CanonPath>,
    pub diagnostics: Vec<Diagnostic>,
}

impl Filelist {
    /// Reads it like `-f` with paths relative to `root`, or like `-F` with paths relative to its
    /// own directory.
    pub fn read(root: &CanonPath, path: &CanonPath, is_relative: bool) -> Self {
        let env = BTreeMap::new();
        let mut expander = Expander::new(root, &env);
        let origin = Origin { file: path.clone(), line: None };
        expander.filelist(&path.to_tool(), root.as_path(), is_relative, &origin);
        let Expanded { sources, incdirs, filelists, diagnostics, .. } = expander.out;
        Self { sources, incdirs, filelists, diagnostics }
    }
}

/// Where a token came from, for error messages.
#[derive(Clone)]
struct Origin {
    file: CanonPath,
    line: Option<u32>,
}

/// Options that only switch on what is always on here.
const NO_OPS: &[&str] = &["-sv", "-sverilog", "+v2k", "-full64", "-64", "-64bit", "-q", "-quiet"];

impl<'a> Expander<'a> {
    pub fn new(root: &'a CanonPath, env: &'a BTreeMap<String, String>) -> Self {
        Self {
            root,
            env,
            stack: Vec::new(),
            seen_sources: HashSet::new(),
            out: Expanded::default(),
        }
    }

    /// Expands one `ide.toml` entry. Paths are relative to the workspace root and may be globs.
    ///
    /// An entry is already a string of its own, so a path in it needs no further quoting even when
    /// it contains spaces.
    pub fn entry(&mut self, entry: &str, manifest: &CanonPath) {
        let origin = Origin { file: manifest.clone(), line: None };
        let entry = entry.trim();
        let base = self.root.as_path().to_path_buf();
        let list = ["-f ", "-F "].iter().find_map(|flag| Some((*flag, entry.strip_prefix(flag)?)));
        if let Some((flag, path)) = list {
            self.filelist(path.trim().trim_matches('"'), &base, flag == "-F ", &origin);
        } else if entry.starts_with(['+', '-']) {
            self.tokens(tokenize(entry), &base, |_| origin.clone());
        } else if entry.to_ascii_lowercase().ends_with(".f") {
            self.filelist(entry, &base, false, &origin);
        } else if entry.contains(['*', '?', '[']) {
            self.glob(entry, &origin);
        } else {
            self.source(entry, entry, &base, &origin);
        }
    }

    fn glob(&mut self, pattern: &str, origin: &Origin) {
        let absolute = self.root.as_path().join(pattern);
        let matches = match glob::glob(&absolute.to_string_lossy()) {
            Ok(paths) => paths.flatten().filter(|path| path.is_file()).collect::<Vec<_>>(),
            Err(error) => return self.error(origin, format!("bad pattern `{pattern}`: {error}")),
        };
        if matches.is_empty() {
            return self.error(origin, format!("`{pattern}` matches no files"));
        }
        for path in matches {
            // Files already listed keep their place: `["rtl/pkg.sv", "rtl/*.sv"]` is the usual
            // way to put a package first.
            if CanonPath::new(&path).is_ok_and(|canon| !self.seen_sources.contains(&canon)) {
                self.source(&path.to_string_lossy(), pattern, self.root.as_path(), origin);
            }
        }
    }

    /// `relative` selects `-F`: the content is relative to the filelist's own directory rather
    /// than to the workspace root.
    fn filelist(&mut self, path: &str, base: &Path, relative: bool, origin: &Origin) {
        let Some(file) = self.existing(path, base, "filelist", origin) else {
            return;
        };
        if let Some(at) = self.stack.iter().position(|open| *open == file) {
            let chain = self.stack[at..].iter().chain([&file]).map(|file| file.key_name(self.root));
            let chain = chain.collect::<Vec<_>>().join(" -> ");
            return self.error(origin, format!("filelist includes itself: {chain}"));
        }
        let text = match std::fs::read(file.as_path()) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(error) => return self.error(origin, format!("cannot read {file}: {error}")),
        };
        let inner_base = if relative {
            file.as_path().parent().unwrap_or(Path::new("")).to_path_buf()
        } else {
            self.root.as_path().to_path_buf()
        };
        if !self.out.filelists.contains(&file) {
            self.out.filelists.push(file.clone());
        }
        self.stack.push(file.clone());
        let text = text.trim_start_matches('\u{feff}');
        let origin = |line| Origin { file: file.clone(), line: Some(line) };
        self.tokens(tokenize(text), &inner_base, origin);
        self.stack.pop();
    }

    fn tokens(&mut self, tokens: Vec<Token>, base: &Path, origin: impl Fn(u32) -> Origin) {
        let mut tokens = tokens.into_iter();
        while let Some(Token { text, line }) = tokens.next() {
            let origin = origin(line);
            let mut argument = |this: &mut Self| {
                let next = tokens.next().map(|token| token.text);
                if next.is_none() {
                    this.error(&origin, format!("`{text}` needs an argument"));
                }
                next
            };
            match text.as_str() {
                "-f" | "-file" => {
                    if let Some(path) = argument(self) {
                        self.filelist(&path, base, false, &origin);
                    }
                }
                "-F" => {
                    if let Some(path) = argument(self) {
                        self.filelist(&path, base, true, &origin);
                    }
                }
                "-y" => {
                    if let Some(path) = argument(self)
                        && let Some(dir) = self.existing(&path, base, "library directory", &origin)
                    {
                        push_unique(&mut self.out.lib_dirs, dir);
                    }
                }
                "-v" => {
                    if let Some(path) = argument(self)
                        && let Some(file) = self.existing(&path, base, "library file", &origin)
                    {
                        push_unique(&mut self.out.lib_files, file);
                    }
                }
                "-incdir" | "-I" => {
                    if let Some(path) = argument(self) {
                        self.incdir(&path, base, &origin);
                    }
                }
                "-define" | "-D" => {
                    if let Some(define) = argument(self) {
                        self.define(&define);
                    }
                }
                "-timescale" | "--timescale" => self.out.timescale = argument(self),
                // The top module comes from ide.toml.
                "-top" | "--top" | "--top-module" | "-s" => {
                    argument(self);
                }
                other if NO_OPS.contains(&other) => {}
                other => self.word(other, base, &origin),
            }
        }
    }

    fn word(&mut self, word: &str, base: &Path, origin: &Origin) {
        if let Some(dirs) = word.strip_prefix("+incdir+") {
            for dir in dirs.split('+').filter(|dir| !dir.is_empty()) {
                self.incdir(dir, base, origin);
            }
        } else if let Some(defines) = word.strip_prefix("+define+") {
            for define in split_defines(defines) {
                self.define(define);
            }
        } else if let Some(exts) = word.strip_prefix("+libext+") {
            for ext in exts.split('+').filter(|ext| !ext.is_empty()) {
                push_unique(&mut self.out.lib_exts, ext.to_owned());
            }
        } else if let Some(value) = word.strip_prefix("+timescale+") {
            self.out.timescale = Some(value.to_owned());
        } else if let Some(value) = word.strip_prefix("-timescale=") {
            self.out.timescale = Some(value.to_owned());
        } else if word.starts_with('+') {
            // +UVM_TESTNAME=..., +ntb_random_seed=... and every other plusarg is read by the
            // running simulation, so it never reaches the compiler or the build key.
            push_unique(&mut self.out.plusargs, word.to_owned());
        } else if let Some(dir) = word.strip_prefix("-I") {
            self.incdir(dir, base, origin);
        } else if let Some(define) = word.strip_prefix("-D") {
            self.define(define);
        } else if let Some((name, value)) =
            word.strip_prefix("-G").and_then(|parameter| parameter.split_once('='))
        {
            self.out.parameters.push((name.to_owned(), value.to_owned()));
        } else if word.starts_with("-W") {
            push_unique(&mut self.out.verilator_flags, word.to_owned());
        } else if word.starts_with('-') {
            self.warn(origin, format!("option `{word}` is not supported and was ignored"));
        } else {
            self.source(word, word, base, origin);
        }
    }

    fn incdir(&mut self, dir: &str, base: &Path, origin: &Origin) {
        // Missing include directories are common in shared filelists and no tool rejects them.
        match self.locate(dir, base) {
            Ok(path) if path.as_path().is_dir() => push_unique(&mut self.out.incdirs, path),
            Ok(path) => self.warn(origin, format!("+incdir+ {path} is not a directory")),
            Err(problem) => self.warn(origin, format!("+incdir+ {problem}")),
        }
    }

    fn define(&mut self, define: &str) {
        let (name, value) = match define.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (define, None),
        };
        if name.is_empty() {
            return;
        }
        // Only the bracketed forms: `$clog2(W)` is a legitimate macro body.
        let value =
            value.map(|value| self.expand_env(value, true).unwrap_or_else(|_| value.to_owned()));
        self.out.defines.push((name.to_owned(), value));
    }

    /// `written` is what the list says, `path` the file meant by it.
    fn source(&mut self, path: &str, written: &str, base: &Path, origin: &Origin) {
        let Some(file) = self.existing(path, base, "source file", origin) else {
            return;
        };
        let extension = file.as_path().extension().unwrap_or_default().to_string_lossy();
        match extension.to_ascii_lowercase().as_str() {
            "c" | "cc" | "cpp" | "cxx" | "o" | "a" => push_unique(&mut self.out.c_sources, file),
            "vlt" => push_unique(&mut self.out.verilator_configs, file),
            "vhd" | "vhdl" => {
                self.error(origin, format!("{file}: VHDL is not supported by these engines"));
            }
            _ if self.seen_sources.insert(file.clone()) => {
                let listing = Listing {
                    file: origin.file.clone(),
                    line: origin.line,
                    text: written.to_owned(),
                    base: base.to_path_buf(),
                };
                self.out.listings.insert(file.clone(), listing);
                self.out.sources.push(file);
            }
            _ => self.warn(origin, format!("{file} is listed twice; the first position is used")),
        }
    }

    fn existing(
        &mut self,
        path: &str,
        base: &Path,
        what: &str,
        origin: &Origin,
    ) -> Option<CanonPath> {
        match self.locate(path, base) {
            Ok(path) => Some(path),
            Err(problem) => {
                self.error(origin, format!("{what} {problem}"));
                None
            }
        }
    }

    fn locate(&self, path: &str, base: &Path) -> Result<CanonPath, String> {
        let expanded = self.expand_env(path, false)?;
        // Filelists written on Windows use backslashes; accept them on every platform.
        let native: PathBuf = expanded.replace('\\', "/").into();
        let full = if native.is_absolute() { native } else { base.join(native) };
        CanonPath::new(&full).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => {
                format!("`{path}` not found (looked for {})", eda_core::to_tool_string(&full))
            }
            _ => format!("`{path}`: {error}"),
        })
    }

    fn expand_env(&self, text: &str, bracketed_only: bool) -> Result<String, String> {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(at) = rest.find('$') {
            out.push_str(&rest[..at]);
            let after = &rest[at + 1..];
            let close = match after.chars().next() {
                Some('{') => Some('}'),
                Some('(') => Some(')'),
                _ => None,
            };
            let (name, remaining) = if let Some(close) = close {
                let Some(end) = after.find(close) else {
                    return Err(format!("`{text}` has an unterminated variable"));
                };
                (&after[1..end], &after[end + 1..])
            } else if bracketed_only {
                ("", after)
            } else {
                let end = after
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .unwrap_or(after.len());
                after.split_at(end)
            };
            if name.is_empty() {
                out.push('$');
            } else if let Some(value) = self.env.get(name) {
                out.push_str(value);
            } else if let Ok(value) = std::env::var(name) {
                out.push_str(&value);
            } else {
                return Err(format!("`{text}` uses ${name}, which is not set"));
            }
            rest = remaining;
        }
        out.push_str(rest);
        Ok(out)
    }

    fn error(&mut self, origin: &Origin, message: String) {
        self.report(Severity::Error, origin, message);
    }

    fn warn(&mut self, origin: &Origin, message: String) {
        self.report(Severity::Warning, origin, message);
    }

    fn report(&mut self, severity: Severity, origin: &Origin, message: String) {
        let location = Location::new(origin.file.to_tool(), origin.line.unwrap_or(1), None);
        self.out
            .diagnostics
            .push(Diagnostic::new(severity, ToolKind::Manifest, message).at(location));
    }
}

fn push_unique<T: PartialEq>(list: &mut Vec<T>, item: T) {
    if !list.contains(&item) {
        list.push(item);
    }
}

/// `A=1+B` holds two defines, but `A="x+y"` and `A=(1+2)` hold one.
fn split_defines(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut depth, mut quoted) = (0, 0i32, false);
    for (at, c) in text.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '(' | '{' if !quoted => depth += 1,
            ')' | '}' if !quoted => depth -= 1,
            '+' if !quoted && depth <= 0 => {
                parts.push(&text[start..at]);
                start = at + 1;
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        tokenize(text).into_iter().map(|token| token.text).collect()
    }

    #[test]
    fn comments_only_start_at_a_word() {
        let text = "a.sv // note\n# whole line\n/* b.sv\n c.sv */ d.sv\nrtl/*.sv e//f.sv x#1.sv";
        assert_eq!(words(text), ["a.sv", "d.sv", "rtl/*.sv", "e//f.sv", "x#1.sv"]);
    }

    #[test]
    fn quotes_group_and_backslashes_separate() {
        assert_eq!(words(r#""my dir/a.sv" +incdir+"my inc""#), ["my dir/a.sv", "+incdir+my inc"]);
        assert_eq!(words(r"rtl\core\alu.sv"), [r"rtl\core\alu.sv"]);
        assert_eq!(words(r#"+incdir+"C:\my dir\" b.sv"#), [r"+incdir+C:\my dir\", "b.sv"]);
        assert_eq!(words(r#"+define+ROM=\"a.hex\""#), [r#"+define+ROM="a.hex""#]);
        assert_eq!(words("+define+X=8'hFF b.sv"), ["+define+X=8'hFF", "b.sv"]);
        assert_eq!(words("+define+A \\\n+define+B \\\r\nc.sv"), ["+define+A", "+define+B", "c.sv"]);
    }

    #[test]
    fn an_unterminated_quote_ends_with_the_line() {
        assert_eq!(words("\"a b.sv\nc.sv"), ["a b.sv", "c.sv"]);
    }

    #[test]
    fn token_lines_are_tracked_through_comments_and_continuations() {
        let lines: Vec<_> = tokenize("a\n/* x\n y */\nb \\\n c")
            .into_iter()
            .map(|token| (token.text, token.line))
            .collect();
        assert_eq!(lines, [("a".into(), 1), ("b".into(), 4), ("c".into(), 5)]);
    }

    #[test]
    fn plus_inside_a_value_does_not_split_a_define() {
        assert_eq!(split_defines("A=1+B+C=(1+2)"), ["A=1", "B", "C=(1+2)"]);
        assert_eq!(split_defines(r#"S="x+y"+T"#), [r#"S="x+y""#, "T"]);
    }
}
