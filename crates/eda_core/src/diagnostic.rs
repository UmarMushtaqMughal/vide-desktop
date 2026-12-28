use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolKind {
    Manifest,
    Verilator,
    Icarus,
    Yosys,
    Clang,
    Simulation,
}

impl fmt::Display for ToolKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Manifest => "ide.toml",
            Self::Verilator => "verilator",
            Self::Icarus => "icarus",
            Self::Yosys => "yosys",
            Self::Clang => "clang++",
            Self::Simulation => "simulation",
        })
    }
}

/// `file` always uses forward slashes: Verilator on Windows reports `C:/proj/rtl\fifo.sv`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Location {
    pub file: String,
    /// 1-based.
    pub line: u32,
    /// 1-based, when the tool reports one.
    pub column: Option<u32>,
}

impl Location {
    pub fn new(file: impl Into<String>, line: u32, column: Option<u32>) -> Self {
        let file = file.into();
        let file = if cfg!(windows) { file.replace('\\', "/") } else { file };
        Self { file, line, column }
    }
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.file, self.line)?;
        match self.column {
            Some(column) => write!(f, ":{column}"),
            None => Ok(()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub severity: Severity,
    pub tool: ToolKind,
    /// The tool's own code, for example `WIDTHTRUNC`.
    pub code: Option<String>,
    pub message: String,
    pub location: Option<Location>,
    /// Further places the tool pointed at ("... Location of previous definition").
    pub related: Vec<(Location, String)>,
}

impl Diagnostic {
    pub fn new(severity: Severity, tool: ToolKind, message: impl Into<String>) -> Self {
        Self {
            severity,
            tool,
            code: None,
            message: message.into(),
            location: None,
            related: Vec::new(),
        }
    }

    pub fn at(mut self, location: Location) -> Self {
        self.location = Some(location);
        self
    }

    pub fn with_code(mut self, code: impl Into<String>) -> Self {
        self.code = Some(code.into());
        self
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(location) = &self.location {
            write!(f, "{location}: ")?;
        }
        let severity = match self.severity {
            Severity::Info => "info",
            Severity::Warning => "warning",
            Severity::Error => "error",
        };
        match &self.code {
            Some(code) => write!(f, "{severity}[{code}]: {}", self.message),
            None => write!(f, "{severity}: {}", self.message),
        }
    }
}
