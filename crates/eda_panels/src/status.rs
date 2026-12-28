//! One line for the status bar: engine, test, cache and result.

use crate::widgets::tooltip;
use crate::{EdaTheme, EdaWorkspaceState};
use eda_core::{CacheOutcome, RunState, Severity};
use eda_manifest::MANIFEST_NAME;
use gpui::{
    Context, Entity, Hsla, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};

pub struct StatusItem {
    state: Entity<EdaWorkspaceState>,
    _subscriptions: Vec<Subscription>,
}

impl StatusItem {
    pub fn new(state: Entity<EdaWorkspaceState>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe_global::<EdaTheme>(|_, cx| cx.notify()),
        ];
        Self { state, _subscriptions: subscriptions }
    }

    /// What the pill says, for example `PASS 20/20`.
    pub fn verdict(state: &EdaWorkspaceState) -> String {
        if let Some(problem) = state.manifest_error().filter(|_| !state.is_busy()) {
            let file = problem.location.as_ref().and_then(|place| place.file.rsplit('/').next());
            return format!("error in {}", file.unwrap_or(MANIFEST_NAME));
        }
        match state.run_state() {
            _ if state.is_linting() => "linting".into(),
            RunState::Idle => {
                let count = |severity| {
                    state.diagnostics().iter().filter(|d| d.severity == severity).count()
                };
                match (count(Severity::Error), count(Severity::Warning)) {
                    (0, 0) => "ready".into(),
                    (0, 1) => "1 warning".into(),
                    (0, warnings) => format!("{warnings} warnings"),
                    (1, _) => "1 error".into(),
                    (errors, _) => format!("{errors} errors"),
                }
            }
            RunState::Compiling { units: Some((done, total)) } => {
                format!("compiling {done}/{total}")
            }
            RunState::Compiling { units: None } => "compiling".into(),
            RunState::Running { progress } => format!("running {:.0} %", progress * 100.),
            RunState::Done(summary) if summary.failed() == 0 => {
                format!("PASS {}/{}", summary.passed(), summary.seeds.len())
            }
            RunState::Done(summary) => {
                format!("FAIL {}/{}", summary.failed(), summary.seeds.len())
            }
            RunState::Failed(_) => "build failed".into(),
        }
    }

    fn color(state: &EdaWorkspaceState, theme: &EdaTheme) -> Hsla {
        let has_errors = state.diagnostics().iter().any(|d| d.severity == Severity::Error);
        match state.run_state() {
            _ if state.manifest_error().is_some() && !state.is_busy() => theme.error,
            _ if state.is_linting() => theme.accent,
            RunState::Idle if has_errors => theme.error,
            RunState::Idle => theme.muted,
            RunState::Compiling { .. } | RunState::Running { .. } => theme.accent,
            RunState::Done(summary) if summary.failed() == 0 => theme.success,
            RunState::Done(_) | RunState::Failed(_) => theme.error,
        }
    }
}

impl Render for StatusItem {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = EdaTheme::get(cx);
        let state = self.state.read(cx);
        // An editor without an EDA project has nothing to say here.
        let is_open = state.graph().is_some() || state.manifest_path().is_some();
        let color = Self::color(state, theme);
        let is_building = matches!(state.run_state(), RunState::Compiling { .. });
        let cache = state.cache().map(|cache| match cache {
            CacheOutcome::Hit => "cached",
            CacheOutcome::Miss if is_building => "not cached",
            CacheOutcome::Miss => "built",
        });
        let details = match state.run_state() {
            RunState::Failed(error) => error.clone(),
            RunState::Done(summary) => format!(
                "{} passed, {} failed in {:.1} s ({:.1} s of it to build). Build {}",
                summary.passed(),
                summary.failed(),
                summary.total_time.as_secs_f64(),
                summary.build_time.as_secs_f64(),
                summary.key.short(),
            ),
            _ => "F5 runs the simulation, Shift+F5 all seeds".into(),
        };
        div()
            .id("eda-status")
            .flex()
            .items_center()
            .gap_2()
            .text_size(theme.text_size)
            .font_family(theme.ui_font.clone())
            .text_color(theme.muted)
            .when(is_open, |item| {
                item.child(state.backend_name())
                    .when_some(state.uvm_test(), |item, test| item.child(test.to_owned()))
                    .when_some(cache, |item, cache| item.child(cache))
                    .child(
                        div()
                            .px_1p5()
                            .h(px(16.))
                            .flex()
                            .items_center()
                            .rounded_sm()
                            .bg(color.opacity(0.2))
                            .text_color(color)
                            .child(Self::verdict(state)),
                    )
                    .tooltip(tooltip(details))
            })
    }
}
