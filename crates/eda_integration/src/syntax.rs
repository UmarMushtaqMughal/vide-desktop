//! Syntax errors where they are.
//!
//! When Verible's server cannot parse a file, it tries again with the macros expanded, but it does
//! not read include files. In a UVM class that ends at the first macro, which "might not be defined
//! before", and nothing is said about the error itself. Verible's formatter expands nothing and
//! names the right place.

use crate::diagnostics::range;
use crate::lsp::{VERIBLE, report_kind};
use collections::HashMap;
use eda_panels::{error_output, verified_toolchain};
use eda_toolchain::Tool;
use gpui::{App, Context, Entity, Task};
use language::Buffer;
use lsp::{LanguageServerId, Uri};
use project::lsp_store::DocumentDiagnosticsUpdate;
use project::{Project, ProjectPath};
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use util::ResultExt as _;

#[derive(Default)]
pub struct SyntaxErrors {
    files: HashMap<ProjectPath, Search>,
}

/// The search for the errors of a file, and what the last one found.
struct Search {
    version: clock::Global,
    found: Vec<lsp::Diagnostic>,
    _task: Task<()>,
}

/// What the server says in place of a syntax error.
fn is_evasive(message: &str) -> bool {
    message.starts_with("preprocessing error at") && message.contains("might not be defined before")
}

impl SyntaxErrors {
    /// To be called when a language server has reported on files.
    pub fn follow(
        &mut self,
        project: &Entity<Project>,
        server: LanguageServerId,
        paths: &[ProjectPath],
        cx: &mut Context<Self>,
    ) {
        let store = project.read(cx).lsp_store();
        let mut servers = store.read(cx).language_server_statuses();
        if !servers.any(|(id, status)| id == server && status.name.0.as_ref() == VERIBLE.name) {
            return;
        }
        drop(servers);
        for path in paths {
            let Some(buffer) = project.read(cx).get_open_buffer(path, cx) else {
                self.files.remove(path);
                continue;
            };
            let text = buffer.read(cx);
            let mut reported = text.buffer_diagnostics(Some(server)).into_iter();
            if reported.any(|entry| is_evasive(entry.diagnostic.message.as_str())) {
                self.search(project, server, path, &buffer, cx);
            } else if self.files.get(path).is_some_and(|last| last.version != text.version()) {
                self.files.remove(path);
            }
        }
    }

    fn search(
        &mut self,
        project: &Entity<Project>,
        server: LanguageServerId,
        path: &ProjectPath,
        buffer: &Entity<Buffer>,
        cx: &mut Context<Self>,
    ) {
        let content = buffer.read(cx);
        let Some(file) = content.file().and_then(|file| file.as_local()) else {
            return;
        };
        let (file, text, version) = (file.abs_path(cx), content.text(), content.version());
        // Until the search ends, what the last one found is closer to the truth.
        let last = self.files.remove(path).map_or(Vec::new(), |search| search.found);
        replace(project, server, &file, last.clone(), cx);

        let toolchain = verified_toolchain(cx);
        let (project, buffer) = (project.downgrade(), buffer.downgrade());
        let (key, searched) = (path.clone(), version.clone());
        let task = cx.spawn(async move |this, cx| {
            let Ok(toolchain) = toolchain.await else {
                return;
            };
            let directory = file.parent().map_or_else(PathBuf::new, Path::to_path_buf);
            let command = toolchain.command(Tool::VeribleFormat, &directory);
            let output = error_output(command.arg("-").input(text.clone())).await.log_err();
            let found = errors_in(&output.unwrap_or_default(), &text);
            let is_current = |buffer: &Buffer, _: &App| buffer.version() == searched;
            if !buffer.read_with(cx, is_current).unwrap_or(false) {
                return;
            }
            let remember = this.update(cx, |this, _| {
                if let Some(search) = this.files.get_mut(&key) {
                    search.found = found.clone();
                }
            });
            if let (Ok(()), Some(project)) = (remember, project.upgrade()) {
                cx.update(|cx| replace(&project, server, &file, found, cx));
            }
        });
        self.files.insert(path.clone(), Search { version, found: last, _task: task });
    }
}

/// Puts errors in the place of what the server said instead, and of earlier ones.
fn replace(
    project: &Entity<Project>,
    server: LanguageServerId,
    file: &Path,
    errors: Vec<lsp::Diagnostic>,
    cx: &mut App,
) {
    let Ok(uri) = Uri::from_file_path(file) else {
        return;
    };
    let update = DocumentDiagnosticsUpdate {
        diagnostics: lsp::PublishDiagnosticsParams { uri, diagnostics: errors, version: None },
        result_id: None,
        registration_id: None,
        server_id: server,
        disk_based_sources: Cow::Borrowed(&[]),
    };
    let stays = |_: &Uri, old: &language::Diagnostic, _: &App| {
        let message = old.message.as_str();
        !is_evasive(message) && !message.starts_with("syntax error at")
    };
    let store = project.read(cx).lsp_store();
    let merged = store.update(cx, |store, cx| {
        store.merge_lsp_diagnostics(report_kind(), vec![update], stays, cx)
    });
    merged.log_err();
}

/// Reads lines like `-: <stdin>:8:29-32: syntax error at token "oops"`.
fn errors_in(output: &[String], text: &str) -> Vec<lsp::Diagnostic> {
    let lines: Vec<&str> = text.lines().collect();
    let error = |line: &String| {
        let (place, message) = line.split_once("<stdin>:")?.1.split_once(": ")?;
        let mut numbers = place.split([':', '-']).map(|number| number.parse().ok());
        Some(lsp::Diagnostic {
            range: range(numbers.next()??, numbers.next()?, &lines),
            severity: Some(lsp::DiagnosticSeverity::ERROR),
            source: Some("verible".to_owned()),
            message: message.trim_end().replace("at token ", "at ").into(),
            ..lsp::Diagnostic::default()
        })
    };
    output.iter().filter_map(error).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_of_the_formatter_have_a_place() {
        let text = "class c;\n  function new();\n    super.new() oops\n  endfunction\nendclass\n";
        let output = [
            "-: <stdin>:3:17-20: syntax error at token \"oops\"".to_owned(),
            String::new(),
            "<stdin>:9:1: syntax error at token \"\"".to_owned(),
            "something else".to_owned(),
        ];
        let found = errors_in(&output, text);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].message, "syntax error at \"oops\"".to_owned().into());
        let (start, end) = (found[0].range.start, found[0].range.end);
        assert_eq!((start.line, start.character, end.character), (2, 16, 20));
        assert_eq!(found[1].range.start.line, 8, "past the end");
    }

    #[test]
    fn only_the_evasive_message_is_replaced() {
        assert!(is_evasive(
            "preprocessing error at \"`uvm_component_utils\" Error expanding macro identifier, \
             might not be defined before."
        ));
        assert!(!is_evasive("syntax error at \"end\""));
        assert!(!is_evasive("Line length exceeds max: 100; is: 115 [Style: line-length]"));
    }
}
