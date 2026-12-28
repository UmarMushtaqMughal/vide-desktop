//! Recognises UVM report lines in simulator output.

use eda_core::{UvmEvent, UvmSeverity};
use regex::Regex;
use std::sync::LazyLock;

/// Everything up to the component. The rest has nested brackets and is read by hand.
///
/// `file(line)` is optional because UVM omits it from its own messages, for example
/// `UVM_INFO @ 0: reporter [RNTST] ...`. The file part is greedy, so a directory such as
/// `Program Files (x86)` does not end it early.
static HEAD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^UVM_(INFO|WARNING|ERROR|FATAL)(?:\(\w+\))?\s+(?:(\S.*)\((\d+)\)\s+)?@\s*(\d+)(?:\.(\d+))?\s*([munpf]?s)?\s*:\s*(\S+)\s+\[",
    )
    .expect("pattern is valid")
});

static COUNT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^UVM_(INFO|WARNING|ERROR|FATAL)\s*:\s*(\d+)\s*$").expect("pattern is valid")
});

/// Per severity, indexed like [`UvmSeverity`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReportCounts(pub [u32; 4]);

impl ReportCounts {
    pub fn get(&self, severity: UvmSeverity) -> u32 {
        self.0[severity as usize]
    }
}

pub struct UvmLogParser {
    precision_fs: u64,
    seen: ReportCounts,
    reported: ReportCounts,
    summary_seen: bool,
}

impl UvmLogParser {
    /// `precision_fs` is the unit of a time printed without a suffix, which is UVM's default.
    pub fn new(precision_fs: u64) -> Self {
        Self {
            precision_fs,
            seen: ReportCounts::default(),
            reported: ReportCounts::default(),
            summary_seen: false,
        }
    }

    /// The report server printed its summary, so UVM reached the end of the test.
    pub fn summary_seen(&self) -> bool {
        self.summary_seen
    }

    /// The higher of the printed messages and the summary's own numbers. They differ when a
    /// message is counted without being displayed, or displayed after the summary.
    pub fn counts(&self) -> ReportCounts {
        let mut counts = self.seen;
        for (count, reported) in counts.0.iter_mut().zip(self.reported.0) {
            *count = (*count).max(reported);
        }
        counts
    }

    pub fn line(&mut self, line: &str) -> Option<UvmEvent> {
        let line = line.trim_end();
        if !line.starts_with("UVM_") {
            // The catcher prints a different summary; only this one marks the end of a test.
            self.summary_seen |= line.trim() == "--- UVM Report Summary ---";
            return None;
        }
        if let Some(event) = self.event(line) {
            self.seen.0[event.severity as usize] += 1;
            return Some(event);
        }
        if self.summary_seen
            && let Some(count) = COUNT.captures(line)
        {
            self.reported.0[severity(&count[1]) as usize] = count[2].parse().unwrap_or(u32::MAX);
        }
        None
    }

    fn event(&self, line: &str) -> Option<UvmEvent> {
        let head = HEAD.captures(line)?;
        let after_bracket = &line[head.get(0)?.end()..];
        let (id, message) = split_id(after_bracket)?;
        let (component, context) = match head[7].split_once("@@") {
            Some((component, context)) => (component, Some(context.to_owned())),
            None => (&head[7], None),
        };
        let file = head.get(2).map(|file| {
            let file = file.as_str();
            if cfg!(windows) { file.replace('\\', "/") } else { file.to_owned() }
        });
        Some(UvmEvent {
            severity: severity(&head[1]),
            file,
            line: head.get(3).and_then(|line| line.as_str().parse().ok()),
            time_ps: self.picoseconds(
                &head[4],
                head.get(5).map_or("", |fraction| fraction.as_str()),
                head.get(6).map(|unit| unit.as_str()),
            )?,
            component: component.to_owned(),
            context,
            id: id.to_owned(),
            message: message.trim_start().to_owned(),
        })
    }

    /// `$timeformat` can add a unit and decimals: `@ 10.500 ns`.
    fn picoseconds(&self, whole: &str, fraction: &str, unit: Option<&str>) -> Option<u64> {
        let unit_fs: u128 = match unit {
            None => self.precision_fs.into(),
            Some("fs") => 1,
            Some("ps") => 1_000,
            Some("ns") => 1_000_000,
            Some("us") => 1_000_000_000,
            Some("ms") => 1_000_000_000_000,
            Some(_) => 1_000_000_000_000_000,
        };
        let mut femtoseconds = whole.parse::<u128>().ok()?.checked_mul(unit_fs)?;
        let mut digit_fs = unit_fs;
        for digit in fraction.bytes() {
            digit_fs /= 10;
            femtoseconds += u128::from(digit - b'0') * digit_fs;
        }
        u64::try_from(femtoseconds / 1_000).ok()
    }
}

fn severity(name: &str) -> UvmSeverity {
    match name {
        "INFO" => UvmSeverity::Info,
        "WARNING" => UvmSeverity::Warning,
        "ERROR" => UvmSeverity::Error,
        _ => UvmSeverity::Fatal,
    }
}

/// Splits `ID] message` at the bracket that closes the id. `get_full_name()` is a common id, so an
/// id can itself contain `agents[0]`.
fn split_id(text: &str) -> Option<(&str, &str)> {
    let mut depth = 0;
    for (at, byte) in text.bytes().enumerate() {
        match byte {
            b'[' => depth += 1,
            b']' if depth == 0 => return Some((&text[..at], &text[at + 1..])),
            b']' => depth -= 1,
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> UvmEvent {
        UvmLogParser::new(1_000).line(line).unwrap_or_else(|| panic!("not recognised: {line}"))
    }

    #[test]
    fn a_complete_line() {
        let event = parse(
            r"UVM_ERROR C:/w/tb\alu_scoreboard.svh(26) @ 2590000: uvm_test_top.env.scoreboard [MISMATCH] OP_SUB a=13 [x] (y)",
        );
        assert_eq!(event.severity, UvmSeverity::Error);
        assert_eq!(event.file.as_deref(), Some("C:/w/tb/alu_scoreboard.svh"));
        assert_eq!(event.line, Some(26));
        assert_eq!(event.time_ps, 2_590_000);
        assert_eq!(event.component, "uvm_test_top.env.scoreboard");
        assert_eq!(event.id, "MISMATCH");
        assert_eq!(event.message, "OP_SUB a=13 [x] (y)");
    }

    #[test]
    fn messages_without_a_file() {
        let event = parse("UVM_FATAL @ 0: reporter [INVTST] Requested test not found.");
        assert_eq!((event.severity, event.file, event.line), (UvmSeverity::Fatal, None, None));
        assert_eq!(event.id, "INVTST");
    }

    #[test]
    fn arrayed_components_sequences_and_bracketed_ids() {
        let event = parse(
            "UVM_INFO a.sv(3) @ 5: uvm_test_top.env.agents[0].sequencer@@main.sub[1] [env.agents[0].drv] go",
        );
        assert_eq!(event.component, "uvm_test_top.env.agents[0].sequencer");
        assert_eq!(event.context.as_deref(), Some("main.sub[1]"));
        assert_eq!(event.id, "env.agents[0].drv");
        assert_eq!(event.message, "go");
    }

    #[test]
    fn verbosity_parentheses_and_empty_messages() {
        let event = parse("UVM_INFO(UVM_LOW) C:/Program Files (x86)/a.sv(7) @ 1: top [ID] m");
        assert_eq!(event.file.as_deref(), Some("C:/Program Files (x86)/a.sv"));
        assert_eq!(event.line, Some(7));
        assert_eq!(parse("UVM_INFO @ 0: reporter [UVM/RELNOTES] ").message, "");
        assert_eq!(parse("UVM_INFO @ 0: reporter [X]\r").id, "X");
    }

    #[test]
    fn times_are_converted_to_picoseconds() {
        let time = |precision, text: &str| {
            let line = format!("UVM_INFO @ {text}: r [I] m");
            UvmLogParser::new(precision).line(&line).unwrap().time_ps
        };
        assert_eq!(time(1_000, "50000"), 50_000);
        assert_eq!(time(1_000_000, "50"), 50_000);
        assert_eq!(time(10, "1000"), 10);
        assert_eq!(time(1_000, "10.500 ns"), 10_500);
        assert_eq!(time(1_000, "3us"), 3_000_000);
        assert_eq!(time(1_000, "1.0005ns"), 1_000);
    }

    #[test]
    fn summary_counts_are_not_events() {
        let mut parser = UvmLogParser::new(1_000);
        assert!(parser.line("UVM_ERROR a.sv(1) @ 0: t [E] first").is_some());
        assert!(!parser.summary_seen());
        assert!(parser.line("--- UVM Report catcher Summary ---").is_none());
        assert!(!parser.summary_seen());
        for line in [
            "--- UVM Report Summary ---",
            "UVM_INFO :   16",
            "UVM_ERROR :    3",
            "UVM_FATAL :    0",
        ] {
            assert!(parser.line(line).is_none(), "{line}");
        }
        assert!(parser.summary_seen());
        assert_eq!(parser.counts(), ReportCounts([16, 0, 3, 0]));
    }
}
