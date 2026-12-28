//! Puts what the EDA tools report into Zed's Problems pane.

use anyhow::Result;
use collections::{HashMap, HashSet};
use eda_core::{Diagnostic, Severity};
use gpui::{App, AppContext as _, Entity, Task};
use language::DiagnosticSourceKind;
use lsp::{LanguageServerId, Uri};
use project::Project;
use project::lsp_store::DocumentDiagnosticsUpdate;
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use util::ResultExt as _;

/// Zed files diagnostics under the server they come from. No real server gets this number.
const SOURCE: LanguageServerId = LanguageServerId(usize::MAX - 0xEDA);

type Documents = HashMap<PathBuf, Vec<lsp::Diagnostic>>;

#[derive(Default)]
pub struct Publisher {
    /// Files that have problems on display, which have to be taken back one day.
    published: HashSet<PathBuf>,
    task: Option<Task<()>>,
}

impl Publisher {
    /// Replaces all problems of this project.
    pub fn publish(
        &mut self,
        project: &Entity<Project>,
        manifest: Option<PathBuf>,
        problems: Vec<Diagnostic>,
        cx: &mut App,
    ) {
        let previous = std::mem::take(&mut self.published);
        for problem in &problems {
            self.published.extend(file_of(problem, manifest.as_deref()));
        }
        // Reading the sources gives the length of the names to underline.
        let converted = cx.background_spawn(async move {
            let mut documents: Documents =
                previous.into_iter().map(|file| (file, Vec::new())).collect();
            for problem in &problems {
                if let Some(file) = file_of(problem, manifest.as_deref()) {
                    documents.entry(file).or_default();
                }
            }
            for (file, diagnostics) in &mut documents {
                let text = std::fs::read(file).unwrap_or_default();
                let text = String::from_utf8_lossy(&text);
                let lines: Vec<&str> = text.lines().collect();
                let own = problems
                    .iter()
                    .filter(|p| file_of(p, manifest.as_deref()).as_ref() == Some(file));
                diagnostics.extend(own.map(|problem| convert(problem, &lines)));
            }
            documents
        });
        let project = project.downgrade();
        self.task = Some(cx.spawn(async move |cx| {
            let documents = converted.await;
            project.update(cx, |project, cx| show(project, documents, cx)).log_err();
        }));
    }
}

/// Problems without a place, such as a missing top module, belong to the manifest.
fn file_of(problem: &Diagnostic, manifest: Option<&Path>) -> Option<PathBuf> {
    match &problem.location {
        Some(location) => Some(PathBuf::from(&location.file)),
        None => manifest.map(Path::to_path_buf),
    }
}

fn show(project: &mut Project, documents: Documents, cx: &mut gpui::Context<Project>) {
    let update = |(file, diagnostics): (PathBuf, Vec<lsp::Diagnostic>)| {
        let uri = Uri::from_file_path(&file).ok()?;
        Some(DocumentDiagnosticsUpdate {
            diagnostics: lsp::PublishDiagnosticsParams { uri, diagnostics, version: None },
            result_id: None,
            registration_id: None,
            server_id: SOURCE,
            disk_based_sources: Cow::Borrowed(&[]),
        })
    };
    let updates = documents.into_iter().filter_map(update).collect();
    let result: Result<()> = project.lsp_store().update(cx, |store, cx| {
        store.merge_lsp_diagnostics(DiagnosticSourceKind::Other, updates, |_, _, _| false, cx)
    });
    result.log_err();
}

fn convert(problem: &Diagnostic, lines: &[&str]) -> lsp::Diagnostic {
    let severity = match problem.severity {
        Severity::Error => lsp::DiagnosticSeverity::ERROR,
        Severity::Warning => lsp::DiagnosticSeverity::WARNING,
        Severity::Info => lsp::DiagnosticSeverity::INFORMATION,
    };
    let related = problem.related.iter().filter_map(|(location, message)| {
        let uri = Uri::from_file_path(&location.file).ok()?;
        let line = location.line.saturating_sub(1);
        let range = lsp::Range::new(lsp::Position::new(line, 0), lsp::Position::new(line, 0));
        let location = lsp::Location { uri, range };
        Some(lsp::DiagnosticRelatedInformation { location, message: message.clone() })
    });
    let related: Vec<_> = related.collect();
    let place = problem.location.as_ref();
    lsp::Diagnostic {
        range: range(place.map_or(1, |p| p.line), place.and_then(|p| p.column), lines),
        severity: Some(severity),
        code: problem.code.clone().map(lsp::NumberOrString::String),
        source: Some(problem.tool.to_string()),
        message: problem.message.clone().into(),
        related_information: (!related.is_empty()).then_some(related),
        ..lsp::Diagnostic::default()
    }
}

/// From the reported column to the end of the name there, or the whole line without a column.
/// Tools count from 1, LSP counts UTF-16 units from 0.
pub fn range(line: u32, column: Option<u32>, lines: &[&str]) -> lsp::Range {
    let row = line.saturating_sub(1);
    let text = lines.get(row as usize).copied().unwrap_or_default();
    let units = |bytes: usize| text[..bytes].encode_utf16().count() as u32;
    let start = match column {
        Some(column) => {
            text.char_indices().nth(column.saturating_sub(1) as usize).map_or(text.len(), |c| c.0)
        }
        None => text.len() - text.trim_start().len(),
    };
    let is_name = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '$';
    let rest = &text[start..];
    let length = match column {
        Some(_) => rest.find(|c| !is_name(c)).unwrap_or(rest.len()),
        None => rest.trim_end().len(),
    };
    lsp::Range::new(
        lsp::Position::new(row, units(start)),
        lsp::Position::new(row, units(start + length)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_problem_underlines_a_name_or_the_line() {
        let lines = ["  assign größe = count + 1;"];
        let columns = |column| {
            let range = range(1, column, &lines);
            (range.start.character, range.end.character)
        };
        assert_eq!(columns(Some(18)), (17, 22), "count");
        assert_eq!(columns(None), (2, 27));
        assert_eq!(columns(Some(99)), (27, 27));
        assert_eq!(range(7, Some(3), &lines).start, lsp::Position::new(6, 0), "past the end");
    }
}
