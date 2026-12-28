//! Everything that is wrong in the project, file by file: what the simulators, the linters and the
//! language servers said last.

use crate::dock::{EdaPanel, PanelContext, ToggleProblems};
use crate::lint;
use collections::{BTreeMap, HashSet};
use eda_core::Location;
use eda_panels::EdaWorkspaceState;
use eda_panels::actions::FastLint;
use gpui::{
    Action, Entity, FocusHandle, Focusable, ScrollStrategy, Subscription, Task,
    UniformListScrollHandle, WeakEntity, uniform_list,
};
use language::DiagnosticSeverity;
use lsp::NumberOrString;
use project::{Project, WorktreeId};
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;
use ui::prelude::*;
use ui::{Disclosure, Tooltip, WithScrollbar as _};
use util::rel_path::RelPath;
use workspace::Workspace;
use workspace::dock::DockPosition;

/// Servers report files one by one, and every report would sort the whole list again.
const SETTLE: Duration = Duration::from_millis(100);

/// From the worst to the most harmless.
const SEVERITIES: [(DiagnosticSeverity, &str, IconName, Color); 3] = [
    (DiagnosticSeverity::ERROR, "Errors", IconName::XCircle, Color::Error),
    (DiagnosticSeverity::WARNING, "Warnings", IconName::Warning, Color::Warning),
    (DiagnosticSeverity::INFORMATION, "Infos", IconName::Info, Color::Info),
];

pub struct ProblemsPanel {
    workspace: WeakEntity<Workspace>,
    project: Entity<Project>,
    state: Entity<EdaWorkspaceState>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    files: Vec<File>,
    rows: Vec<Row>,
    closed: HashSet<Key>,
    /// Indexed like [`SEVERITIES`].
    hidden: [bool; 3],
    selected: Option<usize>,
    updating: Option<Task<()>>,
    _subscription: Subscription,
}

type Key = (WorktreeId, Arc<RelPath>);

struct File {
    key: Key,
    name: SharedString,
    directory: SharedString,
    absolute: String,
    /// The worst first, then by place.
    problems: Vec<Problem>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Problem {
    /// Index into [`SEVERITIES`].
    severity: usize,
    /// From 1.
    line: u32,
    column: u32,
    message: SharedString,
    /// The tool, and the name of the rule.
    source: SharedString,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Row {
    File(usize),
    Problem(usize, usize),
}

impl EdaPanel for ProblemsPanel {
    const NAME: &'static str = "Problems";
    const KEY: &'static str = "EdaProblems";
    const TITLE: &'static str = "Problems";
    const ICON: IconName = IconName::Warning;
    const POSITION: DockPosition = DockPosition::Bottom;
    const PRIORITY: u32 = 44;
    const NEEDS_PROJECT: bool = false;

    fn create(context: &PanelContext, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&context.project, |this, _, event, cx| match event {
            project::Event::DiagnosticsUpdated { .. }
            | project::Event::LanguageServerRemoved(_)
            | project::Event::WorktreeRemoved(_) => this.update_soon(cx),
            _ => {}
        });
        let mut this = Self {
            workspace: context.workspace.clone(),
            project: context.project.clone(),
            state: context.state.clone(),
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            files: Vec::new(),
            rows: Vec::new(),
            closed: HashSet::default(),
            hidden: [false; 3],
            selected: None,
            updating: None,
            _subscription: subscription,
        };
        this.update_soon(cx);
        this
    }

    fn toggle_action() -> Box<dyn Action> {
        Box::new(ToggleProblems)
    }
}

impl ProblemsPanel {
    fn update_soon(&mut self, cx: &mut Context<Self>) {
        if self.updating.is_some() {
            return;
        }
        self.updating = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            this.update(cx, |this, cx| {
                this.updating = None;
                this.files = this.collect(cx);
                this.arrange(cx);
            })
            .ok();
        }));
    }

    fn collect(&self, cx: &App) -> Vec<File> {
        let project = self.project.read(cx);
        let store = project.lsp_store().read(cx);
        let Some(store) = store.as_local() else {
            return Vec::new();
        };
        let mut files: BTreeMap<(String, WorktreeId), File> = BTreeMap::new();
        for (worktree, path, entries) in store.reported_diagnostics() {
            let Some(tree) = project.worktree_for_id(worktree, cx) else {
                continue;
            };
            let tree = tree.read(cx);
            // Headers of the UVM library and the like do not belong to the project.
            if !tree.is_visible() || entries.is_empty() {
                continue;
            }
            let shown = path.as_unix_str();
            let (directory, name) = shown.rsplit_once('/').unwrap_or(("", shown));
            let file = files.entry((shown.to_owned(), worktree)).or_insert_with(|| File {
                key: (worktree, path.clone()),
                name: SharedString::from(name.to_owned()),
                directory: SharedString::from(directory.to_owned()),
                absolute: tree.absolutize(path).to_string_lossy().into_owned(),
                problems: Vec::new(),
            });
            for entry in entries.iter().filter(|entry| entry.diagnostic.is_primary) {
                let problem = &entry.diagnostic;
                let severity = SEVERITIES
                    .iter()
                    .position(|(severity, ..)| *severity == problem.severity)
                    .unwrap_or(SEVERITIES.len() - 1);
                let code = problem.code.as_ref().map(|code| match code {
                    NumberOrString::Number(number) => number.to_string(),
                    NumberOrString::String(text) => text.clone(),
                });
                let source =
                    [problem.source.clone(), code].into_iter().flatten().collect::<Vec<_>>();
                let start = entry.range.start.0;
                file.problems.push(Problem {
                    severity,
                    line: start.row + 1,
                    column: start.column + 1,
                    message: SharedString::from(problem.message.to_string()),
                    source: SharedString::from(source.join(" ")),
                });
            }
        }
        let mut files: Vec<File> = files.into_values().collect();
        for file in &mut files {
            file.problems.sort();
            // The linter and the simulator repeat each other.
            file.problems.dedup();
        }
        files.retain(|file| !file.problems.is_empty());
        // Files with errors first.
        files.sort_by_key(|file| file.problems[0].severity);
        files
    }

    fn arrange(&mut self, cx: &mut Context<Self>) {
        self.rows.clear();
        for (at, file) in self.files.iter().enumerate() {
            let shown: Vec<Row> = file
                .problems
                .iter()
                .enumerate()
                .filter(|(_, problem)| !self.hidden[problem.severity])
                .map(|(problem, _)| Row::Problem(at, problem))
                .collect();
            if shown.is_empty() {
                continue;
            }
            self.rows.push(Row::File(at));
            if !self.closed.contains(&file.key) {
                self.rows.extend(shown);
            }
        }
        self.selected = self.selected.filter(|selected| *selected < self.rows.len());
        cx.notify();
    }

    /// Errors and warnings.
    pub fn counts(&self) -> (usize, usize) {
        (self.count(0), self.count(1))
    }

    fn count(&self, severity: usize) -> usize {
        let problems = self.files.iter().flat_map(|file| &file.problems);
        problems.filter(|problem| problem.severity == severity).count()
    }

    fn confirm(&mut self, at: usize, cx: &mut Context<Self>) {
        self.selected = Some(at);
        match self.rows.get(at) {
            Some(Row::File(file)) => {
                let key = self.files[*file].key.clone();
                if !self.closed.remove(&key) {
                    self.closed.insert(key);
                }
                self.arrange(cx);
            }
            Some(Row::Problem(file, problem)) => {
                let file = &self.files[*file];
                let problem = &file.problems[*problem];
                let place =
                    Location::new(file.absolute.clone(), problem.line, Some(problem.column));
                self.state.update(cx, |state, cx| state.open_source(place, cx));
            }
            None => {}
        }
        cx.notify();
    }

    fn select_by(&mut self, step: isize, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let last = self.rows.len() - 1;
        let next = self.selected.map_or(0, |at| at.saturating_add_signed(step).min(last));
        self.selected = Some(next);
        self.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn render_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let filters = SEVERITIES.into_iter().enumerate().map(|(at, (_, name, icon, color))| {
            let count = self.count(at);
            let is_shown = !self.hidden[at];
            let color = if count > 0 && is_shown { color } else { Color::Muted };
            Button::new(name, format!("{name} {count}"))
                .label_size(LabelSize::Small)
                .toggle_state(is_shown)
                .start_icon(Icon::new(icon).size(IconSize::Small).color(color))
                .tooltip(Tooltip::text(if is_shown {
                    "Click to hide these"
                } else {
                    "Click to show these"
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.hidden[at] = !this.hidden[at];
                    this.arrange(cx);
                }))
        });
        let filters: Vec<Button> = filters.collect();
        let workspace = self.workspace.clone();
        h_flex()
            .flex_none()
            .w_full()
            .h(rems_from_px(30_f32))
            .px_1()
            .gap_1()
            .children(filters)
            .child(div().flex_1())
            .child(
                Button::new("lint", "Lint Now")
                    .label_size(LabelSize::Small)
                    .start_icon(
                        Icon::new(IconName::Check).size(IconSize::Small).color(Color::Muted),
                    )
                    .tooltip(Tooltip::for_action_title("Check the design", &FastLint))
                    .on_click(move |_, window, cx| {
                        workspace.update(cx, |workspace, cx| lint(workspace, window, cx)).ok();
                    }),
            )
            .child(
                Button::new("source", "Show in Source")
                    .label_size(LabelSize::Small)
                    .start_icon(
                        Icon::new(IconName::FileCode).size(IconSize::Small).color(Color::Muted),
                    )
                    .tooltip(Tooltip::text(
                        "All problems with the lines around them, to edit in one place",
                    ))
                    .on_click(|_, window, cx| {
                        // The view belongs to another crate of Zed.
                        if let Ok(action) = cx.build_action("diagnostics::Deploy", None) {
                            window.dispatch_action(action, cx);
                        }
                    }),
            )
    }

    fn render_row(&self, at: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(at).copied() else {
            return div().into_any_element();
        };
        let colors = cx.theme().colors();
        let (hover, selected) = (colors.ghost_element_hover, colors.ghost_element_selected);
        let is_selected = self.selected == Some(at) && self.focus.contains_focused(window, cx);
        let base = h_flex()
            .id(at)
            .w_full()
            .h(rems_from_px(23_f32))
            .gap_1p5()
            .pr_3()
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .when(is_selected, |this| this.bg(selected))
            .on_click(cx.listener(move |this, _, _, cx| this.confirm(at, cx)));
        match row {
            Row::File(at) => {
                let file = &self.files[at];
                let is_open = !self.closed.contains(&file.key);
                base.pl_1()
                    .child(Disclosure::new("open", is_open))
                    .child(Label::new(file.name.clone()).size(LabelSize::Small).single_line())
                    .child(
                        Label::new(file.directory.clone())
                            .size(LabelSize::Small)
                            .color(Color::Muted)
                            .single_line(),
                    )
                    .child(
                        Label::new(file.problems.len().to_string())
                            .size(LabelSize::XSmall)
                            .color(Color::Muted),
                    )
                    .into_any_element()
            }
            Row::Problem(file, problem) => {
                let problem = &self.files[file].problems[problem];
                let (_, _, icon, color) = SEVERITIES[problem.severity];
                let message = problem.message.clone();
                // One line in the list, all of them in the tooltip.
                let first = message.lines().next().unwrap_or_default().to_owned();
                base.pl_7()
                    .child(Icon::new(icon).size(IconSize::Small).color(color))
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .child(Label::new(first).size(LabelSize::Small).truncate()),
                    )
                    .child(
                        Label::new(problem.source.clone())
                            .size(LabelSize::Small)
                            .color(Color::Muted)
                            .single_line(),
                    )
                    .child(
                        Label::new(format!("{}:{}", problem.line, problem.column))
                            .size(LabelSize::Small)
                            .color(Color::Muted)
                            .single_line(),
                    )
                    .tooltip(Tooltip::text(message))
                    .into_any_element()
            }
        }
    }
}

impl Focusable for ProblemsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ProblemsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = if self.rows.is_empty() {
            let text = if self.files.is_empty() {
                "No problems found."
            } else {
                "All problems are hidden."
            };
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .child(Label::new(text).color(Color::Muted))
                .into_any_element()
        } else {
            let list = uniform_list(
                "problems",
                self.rows.len(),
                cx.processor(|this, range: Range<usize>, window, cx| {
                    range.map(|at| this.render_row(at, window, cx)).collect()
                }),
            );
            div()
                .flex_1()
                .min_h_0()
                .child(list.size_full().track_scroll(&self.scroll))
                .vertical_scrollbar_for(&self.scroll, window, cx)
                .into_any_element()
        };
        v_flex()
            .id("problems-panel")
            .key_context("ProblemsPanel menu")
            .track_focus(&self.focus)
            .size_full()
            .bg(cx.theme().colors().panel_background)
            .on_action(cx.listener(|this, _: &menu::SelectNext, _, cx| this.select_by(1, cx)))
            .on_action(cx.listener(|this, _: &menu::SelectPrevious, _, cx| this.select_by(-1, cx)))
            .on_action(cx.listener(|this, _: &menu::Confirm, _, cx| {
                if let Some(at) = this.selected {
                    this.confirm(at, cx);
                }
            }))
            .child(self.render_bar(cx))
            .child(body)
    }
}
