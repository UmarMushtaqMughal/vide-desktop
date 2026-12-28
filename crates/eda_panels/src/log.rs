//! What a simulation printed, newest last.

use eda_core::{UvmEvent, UvmSeverity};
use eda_sim::UvmLogParser;
use std::collections::VecDeque;
use std::io::{self, BufRead};
use std::path::Path;

/// Older lines are only in the log file. A test that prints in an endless loop must not fill the
/// memory of the editor.
const LIMIT: usize = 200_000;

#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Uvm(UvmEvent),
    Text(String),
    /// From the IDE itself, for example a tool that could not be started.
    Problem(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct LogLine {
    pub seed: Option<u32>,
    pub content: Content,
}

/// Lines keep their number when older ones are dropped, so a reader can remember positions.
#[derive(Debug, Default)]
pub struct Log {
    lines: VecDeque<LogLine>,
    dropped: usize,
    counts: [usize; 4],
    generation: usize,
}

impl Log {
    /// Reads the log file of a finished run. Blocks.
    pub fn read(path: &Path, seed: u32, precision_fs: u64) -> io::Result<Self> {
        let mut parser = UvmLogParser::new(precision_fs);
        let mut log = Self::default();
        let mut file = io::BufReader::new(std::fs::File::open(path)?);
        let mut bytes = Vec::new();
        while file.read_until(b'\n', &mut bytes)? > 0 {
            let line = String::from_utf8_lossy(&bytes);
            let line = line.trim_end();
            let content = match parser.line(line) {
                Some(event) => Content::Uvm(event),
                None => Content::Text(line.to_owned()),
            };
            log.push(LogLine { seed: Some(seed), content });
            bytes.clear();
        }
        Ok(log)
    }

    pub(crate) fn push(&mut self, line: LogLine) {
        if let Content::Uvm(event) = &line.content {
            self.counts[event.severity as usize] += 1;
        }
        self.lines.push_back(line);
        if self.lines.len() > LIMIT {
            self.lines.pop_front();
            self.dropped += 1;
        }
    }

    /// Backends report a UVM message twice, first as a plain line and then taken apart.
    pub(crate) fn push_event(&mut self, seed: u32, event: UvmEvent) {
        let is_plain_copy = self.lines.back().is_some_and(|last| {
            last.seed == Some(seed)
                && matches!(&last.content, Content::Text(text) if text.starts_with("UVM_"))
        });
        if is_plain_copy {
            self.lines.pop_back();
        }
        self.push(LogLine { seed: Some(seed), content: Content::Uvm(event) });
    }

    pub(crate) fn replace(&mut self, other: Self) {
        let generation = self.generation + 1;
        *self = Self { generation, ..other };
    }

    pub fn line(&self, number: usize) -> Option<&LogLine> {
        self.lines.get(number.checked_sub(self.dropped)?)
    }

    /// Numbers of the lines that are still present.
    pub fn numbers(&self) -> std::ops::Range<usize> {
        self.dropped..self.dropped + self.lines.len()
    }

    /// Changes when the log was replaced rather than extended.
    pub fn generation(&self) -> usize {
        self.generation
    }

    /// UVM messages of one severity, including dropped ones.
    pub fn count(&self, severity: UvmSeverity) -> usize {
        self.counts[severity as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(number: usize) -> LogLine {
        LogLine { seed: None, content: Content::Text(number.to_string()) }
    }

    #[test]
    fn numbers_stay_valid_when_old_lines_are_dropped() {
        let mut log = Log::default();
        for number in 0..LIMIT + 10 {
            log.push(text(number));
        }
        assert_eq!(log.numbers(), 10..LIMIT + 10);
        assert_eq!(log.line(9), None);
        assert_eq!(log.line(10), Some(&text(10)));
        assert_eq!(log.line(LIMIT + 9), Some(&text(LIMIT + 9)));
    }

    #[test]
    fn a_log_file_is_taken_apart_like_live_output() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sim.log");
        let lines = [
            "$ Vtop.exe +UVM_TESTNAME=t",
            "UVM_INFO @ 0: reporter [RNTST] Running test t...",
            "UVM_ERROR C:/p/sb.sv(41) @ 125000: uvm_test_top.env.sb [MISMATCH] got 3",
        ];
        std::fs::write(&path, lines.join("\r\n")).unwrap();
        let log = Log::read(&path, 7, 1_000).unwrap();
        assert_eq!(log.numbers().len(), 3);
        assert_eq!((log.count(UvmSeverity::Info), log.count(UvmSeverity::Error)), (1, 1));
        let Some(LogLine { seed: Some(7), content: Content::Uvm(event) }) = log.line(2) else {
            panic!("{:?}", log.line(2));
        };
        assert_eq!((event.line, event.time_ps, event.id.as_str()), (Some(41), 125_000, "MISMATCH"));
    }

    #[test]
    fn an_event_replaces_the_plain_line_it_came_from() {
        let line = "UVM_INFO @ 0: reporter [RNTST] Running test t...";
        let event = UvmLogParser::new(1_000).line(line).unwrap();
        let mut log = Log::default();
        log.push(LogLine { seed: Some(1), content: Content::Text("hello".into()) });
        log.push(LogLine { seed: Some(1), content: Content::Text(line.into()) });
        log.push_event(1, event.clone());
        log.push_event(2, event);
        assert_eq!(log.numbers().len(), 3);
        assert_eq!(log.count(UvmSeverity::Info), 2);
    }
}
