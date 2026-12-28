//! The EDA panels in a window of their own. This is what the panels look like without Zed around
//! them, and a place to try them in seconds rather than after a build of the editor.

mod source_view;

pub use source_view::SourceView;

use eda_core::{Diagnostic, Severity};
use eda_panels::actions::{
    FastLint, RunSeedSweep, RunSim, ShowSchematic, StopJob, panel_key_bindings,
};
use eda_panels::{
    EdaTheme, EdaWorkspaceState, SchematicPanel, SeedMatrixPanel, StatusItem, UvmLogPanel,
    WaveformPanel,
};
use gpui::{
    Action, AnyElement, App, AppContext, Context, Div, Entity, InteractiveElement, IntoElement,
    KeyBinding, ParentElement, Render, Stateful, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px, relative,
};

/// Call after `eda_panels::init`.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys(panel_key_bindings());
    cx.bind_keys([
        KeyBinding::new("f5", RunSim, None),
        KeyBinding::new("shift-f5", RunSeedSweep, None),
        KeyBinding::new("ctrl-shift-l", FastLint, None),
        KeyBinding::new("ctrl-shift-g", ShowSchematic, None),
        KeyBinding::new("ctrl-f5", StopJob, None),
    ]);
}

pub struct Workbench {
    pub state: Entity<EdaWorkspaceState>,
    pub source: Entity<SourceView>,
    pub schematic: Entity<SchematicPanel>,
    pub seeds: Entity<SeedMatrixPanel>,
    pub waveform: Entity<WaveformPanel>,
    pub log: Entity<UvmLogPanel>,
    status: Entity<StatusItem>,
}

impl Workbench {
    pub fn new(state: Entity<EdaWorkspaceState>, cx: &mut Context<Self>) -> Self {
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        Self {
            source: cx.new(|cx| SourceView::new(state.clone(), cx)),
            schematic: cx.new(|cx| SchematicPanel::new(state.clone(), cx)),
            seeds: cx.new(|cx| SeedMatrixPanel::new(state.clone(), cx)),
            waveform: cx.new(|cx| WaveformPanel::new(state.clone(), cx)),
            log: cx.new(|cx| UvmLogPanel::new(state.clone(), cx)),
            status: cx.new(|cx| StatusItem::new(state.clone(), cx)),
            state,
        }
    }

    fn render_menu(&self, theme: &EdaTheme, cx: &mut Context<Self>) -> Div {
        let state = self.state.read(cx);
        let project = state.graph().map(|graph| graph.manifest.project.name.clone());
        let path = state.manifest_path().map(|path| path.display().to_string());
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(34.))
            .px_2()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .child(command("run", "Run  F5", RunSim, theme))
            .child(command("sweep", "All seeds  Shift+F5", RunSeedSweep, theme))
            .child(command("lint", "Lint  Ctrl+Shift+L", FastLint, theme))
            .when(state.is_busy(), |menu| {
                menu.child(command("stop", "Stop  Ctrl+F5", StopJob, theme))
            })
            .child(div().flex_1())
            .children(project)
            .child(div().text_color(theme.muted).children(path))
    }

    /// What the Problems pane of the editor would show.
    fn render_problems(&self, theme: &EdaTheme, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let problems = self.state.read(cx).diagnostics().to_vec();
        let lines: Vec<_> = problems
            .into_iter()
            .enumerate()
            .map(|(index, problem)| self.render_problem(index, problem, theme, cx))
            .collect();
        (!lines.is_empty()).then(|| {
            div()
                .id("problems")
                .flex_none()
                .max_h(px(120.))
                .overflow_y_scroll()
                .border_t_1()
                .border_color(theme.border)
                .children(lines)
        })
    }

    fn render_problem(
        &self,
        index: usize,
        problem: Diagnostic,
        theme: &EdaTheme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let color = match problem.severity {
            Severity::Error => theme.error,
            Severity::Warning => theme.warning,
            Severity::Info => theme.muted,
        };
        let place = problem.location.as_ref().map(|location| {
            let name = location.file.rsplit('/').next().unwrap_or(&location.file);
            format!("{name}:{}", location.line)
        });
        div()
            .id(index)
            .flex()
            .gap_2()
            .px_2()
            .py_0p5()
            .cursor_pointer()
            .child(div().flex_none().text_color(color).child(problem.code.unwrap_or_default()))
            .child(div().flex_1().min_w_0().truncate().child(problem.message))
            .child(div().flex_none().text_color(theme.muted).children(place))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(location) = problem.location.clone() {
                    this.state.update(cx, |state, cx| state.open_source(location, cx));
                }
            }))
    }
}

fn command(
    id: &'static str,
    label: &'static str,
    action: impl Action,
    theme: &EdaTheme,
) -> impl IntoElement {
    let hover = theme.hover;
    div()
        .id(id)
        .px_2()
        .py_0p5()
        .rounded_sm()
        .border_1()
        .border_color(theme.border)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .child(label)
        .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
}

impl Render for Workbench {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = EdaTheme::get(cx).clone();
        let pane = |width: f32, content: Vec<AnyElement>| {
            div()
                .flex()
                .flex_col()
                .h_full()
                .w(relative(width))
                .min_w_0()
                .overflow_hidden()
                .border_r_1()
                .border_color(theme.border)
                .children(content)
        };
        let source = div().flex_1().min_h_0().child(self.source.clone()).into_any_element();
        let problems = self.render_problems(&theme, cx).map(IntoElement::into_any_element);
        let source = [source].into_iter().chain(problems).collect();
        let view = |view: AnyElement| vec![view];
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.background)
            .text_color(theme.text)
            .text_size(theme.text_size)
            .font_family(theme.ui_font.clone())
            .child(self.render_menu(&theme, cx))
            .child(
                div()
                    .flex()
                    .h(relative(0.46))
                    .child(pane(0.34, source))
                    .child(pane(0.46, view(self.schematic.clone().into_any_element())))
                    .child(pane(0.20, view(self.seeds.clone().into_any_element()))),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(pane(0.58, view(self.waveform.clone().into_any_element())))
                    .child(pane(0.42, view(self.log.clone().into_any_element()))),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(24.))
                    .px_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .bg(theme.surface)
                    .child(self.status.clone()),
            )
    }
}
