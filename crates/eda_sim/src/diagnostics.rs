//! Turns tool output into diagnostics, one line at a time.

use eda_core::{Diagnostic, Location, Severity, ToolKind};
use regex::Regex;
use std::sync::LazyLock;

/// A tool may add detail on the lines after a message, so a diagnostic is only handed out when the
/// next one begins or the output ends.
pub trait DiagnosticParser {
    fn line(&mut self, line: &str) -> Option<Diagnostic>;
    fn finish(&mut self) -> Option<Diagnostic>;
}

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("pattern is valid")
}

fn location(file: &str, line: &str, column: Option<&str>) -> Location {
    Location::new(file, line.parse().unwrap_or(1), column.and_then(|column| column.parse().ok()))
}

#[derive(Default)]
pub struct VerilatorParser {
    pending: Option<Diagnostic>,
}

static VERILATOR: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^%(Error|Warning)(?:-(\w+))?: (?:(\S.*?):(\d+):(?:(\d+):)? )?(.*)$"));
static VERILATOR_RELATED: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^\s+(\S.*?):(\d+):(\d+): \.\.\. (.*)$"));
static VERILATOR_NOTE: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s+: \.\.\. (?:note: )?(.*)$"));

impl DiagnosticParser for VerilatorParser {
    fn line(&mut self, line: &str) -> Option<Diagnostic> {
        if let Some(found) = VERILATOR.captures(line) {
            let message = &found[6];
            // Summaries of what was already reported, and make's own failure. And the usual
            // `if (!item.randomize())`: it returns an int, but the standard only allows 0 and 1.
            if message.starts_with("Exiting due to")
                || message.contains("exited with")
                || message.contains("'randomize' generates 32 bits")
            {
                return self.pending.take();
            }
            let severity = if &found[1] == "Error" { Severity::Error } else { Severity::Warning };
            let mut diagnostic = Diagnostic::new(severity, ToolKind::Verilator, message);
            diagnostic.code = found.get(2).map(|code| code.as_str().to_owned());
            diagnostic.location = found
                .get(3)
                .map(|file| location(file.as_str(), &found[4], found.get(5).map(|c| c.as_str())));
            return self.pending.replace(diagnostic);
        }
        if let Some(pending) = &mut self.pending {
            if let Some(found) = VERILATOR_RELATED.captures(line) {
                let place = location(&found[1], &found[2], Some(&found[3]));
                pending.related.push((place, found[4].to_owned()));
            } else if let Some(found) = VERILATOR_NOTE.captures(line) {
                pending.message += &format!(" ({})", &found[1]);
            }
        }
        None
    }

    fn finish(&mut self) -> Option<Diagnostic> {
        self.pending.take()
    }
}

/// Clang's output for the generated C++. Only errors matter: its warnings concern Verilator's own
/// runtime.
#[derive(Default)]
pub struct ClangParser;

static CLANG: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^(\S.*?):(\d+):(\d+): (?:fatal )?error: (.*)$"));
static LINKER: LazyLock<Regex> = LazyLock::new(|| regex(r"^(?:ld\.)?lld(?:-link)?: error: (.*)$"));

impl DiagnosticParser for ClangParser {
    fn line(&mut self, line: &str) -> Option<Diagnostic> {
        if let Some(found) = CLANG.captures(line) {
            let place = location(&found[1], &found[2], Some(&found[3]));
            return Some(Diagnostic::new(Severity::Error, ToolKind::Clang, &found[4]).at(place));
        }
        let found = LINKER.captures(line)?;
        Some(Diagnostic::new(Severity::Error, ToolKind::Clang, &found[1]))
    }

    fn finish(&mut self) -> Option<Diagnostic> {
        None
    }
}

#[derive(Default)]
pub struct IcarusParser;

static ICARUS: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"^(\S.*?):(\d+): (?:(error|warning|sorry|internal error|assert): ?)?(.*)$")
});

impl DiagnosticParser for IcarusParser {
    fn line(&mut self, line: &str) -> Option<Diagnostic> {
        let found = ICARUS.captures(line)?;
        let message = found[4].trim();
        // Continuation lines repeat the position and start with a colon.
        if message.is_empty() || message.starts_with(':') {
            return None;
        }
        let severity = match found.get(3).map(|kind| kind.as_str()) {
            Some("warning") => Severity::Warning,
            _ => Severity::Error,
        };
        let mut diagnostic = Diagnostic::new(severity, ToolKind::Icarus, message)
            .at(location(&found[1], &found[2], None));
        if found.get(3).is_some_and(|kind| kind.as_str() == "sorry") {
            diagnostic.code = Some("UNSUPPORTED".into());
        }
        Some(diagnostic)
    }

    fn finish(&mut self) -> Option<Diagnostic> {
        None
    }
}

/// `$error`, `$fatal`, `$warning` and assertion failures printed by a running simulation.
pub(crate) struct RuntimeParser {
    /// Verilator prints only the base name in these messages: base name to full path, for the
    /// names that occur once in the design.
    files: std::collections::HashMap<String, String>,
    pub errors: u32,
}

static VERILATOR_RUNTIME: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^\[(\d+)\] %(Error|Fatal|Warning): (\S.*?):(\d+): (.*)$"));
static VERILATOR_STOP: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^%Error: (\S.*?):(\d+): Verilog \$stop$"));
static ICARUS_RUNTIME: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^(ERROR|FATAL|WARNING): (\S.*?):(\d+): (.*)$"));

impl RuntimeParser {
    pub fn new<'a>(files: impl Iterator<Item = &'a eda_core::CanonPath>) -> Self {
        let mut by_name = std::collections::HashMap::<String, Option<String>>::new();
        for file in files {
            let name = file.as_path().file_name().unwrap_or_default().to_string_lossy();
            by_name
                .entry(name.into_owned())
                .and_modify(|path| *path = None)
                .or_insert_with(|| Some(file.to_tool()));
        }
        let files = by_name.into_iter().filter_map(|(name, path)| Some((name, path?))).collect();
        Self { files, errors: 0 }
    }

    pub fn line(&mut self, line: &str) -> Option<Diagnostic> {
        let (kind, file, at, message) = if let Some(found) = VERILATOR_RUNTIME.captures(line) {
            let kind = found.get(2)?.as_str().to_ascii_uppercase();
            (kind, found.get(3)?.as_str(), found.get(4)?.as_str(), found.get(5)?.as_str())
        } else if let Some(found) = ICARUS_RUNTIME.captures(line) {
            let kind = found[1].to_owned();
            (kind, found.get(2)?.as_str(), found.get(3)?.as_str(), found.get(4)?.as_str())
        } else {
            // Verilator follows every error with this line. It only counts on its own, after a
            // `$stop` in the source.
            if self.errors == 0 && VERILATOR_STOP.is_match(line) {
                self.errors += 1;
            }
            return None;
        };
        let severity = if kind == "WARNING" { Severity::Warning } else { Severity::Error };
        if severity == Severity::Error {
            self.errors += 1;
        }
        let file = self.files.get(file).map_or(file, String::as_str);
        Some(Diagnostic::new(severity, ToolKind::Simulation, message).at(location(file, at, None)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(mut parser: impl DiagnosticParser, text: &str) -> Vec<Diagnostic> {
        let mut found: Vec<_> = text.lines().filter_map(|line| parser.line(line)).collect();
        found.extend(parser.finish());
        found
    }

    #[test]
    fn verilator_messages() {
        let text = "\
%Warning-TIMESCALEMOD: C:/w/rtl\\fifo_ptr.sv:2:8: Timescale missing on this module
    2 | module fifo_ptr #(
      |        ^~~~~~~~
                       C:/w/tb\\tb_fifo.sv:3:8: ... Location of module with timescale
                       ... For warning description see https://verilator.org/warn/TIMESCALEMOD?v=5.054
%Warning-WIDTHTRUNC: a b/x.sv:10:5: Operator ASSIGNW expects 4 bits
                                  : ... note: In instance 'tb.dut'
%Warning-WIDTHTRUNC: C:/w/seq.svh:16:11: Logical operator LOGNOT expects 1 bit on the LHS, but LHS's METHODCALL 'randomize' generates 32 bits.
                                       : ... note: In instance 'tb'
%Error-UNSUPPORTED: C:/w/u.sv:1:50: Unsupported: Verilog 1995 gate primitive: tran
%Error: Cannot find file containing module: 'with'
%Error: Exiting due to 2 error(s)
%Error: 'make -C C:/x -f Vtop.mk' exited with 2
";
        let found = all(VerilatorParser::default(), text);
        assert_eq!(found.len(), 4, "{found:#?}");
        assert_eq!(found[0].code.as_deref(), Some("TIMESCALEMOD"));
        assert_eq!(found[0].location, Some(Location::new("C:/w/rtl/fifo_ptr.sv", 2, Some(8))));
        assert_eq!(found[0].related.len(), 1);
        assert_eq!(found[1].location.as_ref().unwrap().file, "a b/x.sv");
        assert!(found[1].message.ends_with("(In instance 'tb.dut')"), "{}", found[1].message);
        assert_eq!(found[2].severity, Severity::Error);
        assert_eq!(found[2].code.as_deref(), Some("UNSUPPORTED"));
        assert_eq!(found[3].location, None);
    }

    #[test]
    fn icarus_messages() {
        let text = "\
C:/w/a.sv:1: error: Unknown module type: nothere
2 error(s) during elaboration.
C:/w/b.sv:1: syntax error
C:/w/c.sv:4: sorry: Constraint declarations not supported.
C:/w/c.sv:9: warning: implicit definition of wire
C:/w/c.sv:9:        : continued
C:/w/d.sv:2: Include file zzz.svh not found
";
        let found = all(IcarusParser, text);
        let kinds: Vec<_> =
            found.iter().map(|d| (d.severity, d.location.as_ref().unwrap().line)).collect();
        use Severity::{Error, Warning};
        assert_eq!(kinds, [(Error, 1), (Error, 1), (Error, 4), (Warning, 9), (Error, 2)]);
        assert_eq!(found[2].code.as_deref(), Some("UNSUPPORTED"));
    }

    #[test]
    fn clang_messages() {
        let text = "C:/v/a.cpp:78:10: warning: 'X' redefined\nC:/v/b.cpp:5:1: error: no member\nld.lld: error: undefined symbol: f";
        assert_eq!(all(ClangParser, text).len(), 2);
    }

    #[test]
    fn run_time_messages_get_their_full_path_back() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["one/rt.sv", "one/same.sv", "two/same.sv"] {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        let files = ["one/rt.sv", "one/same.sv", "two/same.sv"]
            .map(|name| eda_core::CanonPath::new(dir.path().join(name)).unwrap());
        let mut parser = RuntimeParser::new(files.iter());
        let warning = parser.line("[12000] %Warning: rt.sv:10: tb_rt: careful").unwrap();
        assert_eq!(warning.severity, Severity::Warning);
        let error =
            parser.line("[35000] %Error: rt.sv:7: Assertion failed in tb.a: n is 3").unwrap();
        assert!(error.location.unwrap().file.ends_with("/one/rt.sv"));
        assert!(parser.line(r"%Error: C:/w\rt.sv:7: Verilog $stop").is_none());
        assert_eq!(parser.errors, 1, "the $stop line repeats the assertion");
        let ambiguous = parser.line("[1] %Error: same.sv:7: x").unwrap();
        assert_eq!(ambiguous.location.unwrap().file, "same.sv");
        assert!(parser.line("ERROR: C:/w/tb.sv:6: bad").is_some());
        assert!(parser.line("FATAL: C:/w/tb.sv:5: boom").is_some());
        assert_eq!(parser.errors, 4);

        let mut stopped = RuntimeParser::new([].iter());
        stopped.line("%Error: C:/w/rt.sv:13: Verilog $stop");
        assert_eq!(stopped.errors, 1);
    }
}
