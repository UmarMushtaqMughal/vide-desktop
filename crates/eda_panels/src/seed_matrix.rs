//! One cell per seed of the regression.

use crate::widgets::{button, placeholder, toolbar, tooltip};
use crate::{EdaTheme, EdaWorkspaceState, SeedState};
use eda_core::{SeedResult, Verdict};
use gpui::{
    App, Context, Div, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    ParentElement, Render, Stateful, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder, px,
};
use std::collections::BTreeMap;

pub struct SeedMatrixPanel {
    state: Entity<EdaWorkspaceState>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl SeedMatrixPanel {
    pub fn new(state: Entity<EdaWorkspaceState>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe_global::<EdaTheme>(|_, cx| cx.notify()),
        ];
        Self { state, focus: cx.focus_handle(), _subscriptions: subscriptions }
    }

    fn render_counts(&self, theme: &EdaTheme, cx: &Context<Self>) -> Div {
        let state = self.state.read(cx);
        let count = |wanted: fn(&SeedState) -> bool| {
            state.seeds().values().filter(|seed| wanted(seed)).count()
        };
        let passed = count(|seed| seed.verdict().is_some_and(Verdict::passed));
        let failed = count(|seed| seed.verdict().is_some_and(|verdict| !verdict.passed()));
        let open = count(|seed| seed.verdict().is_none());
        let part = |number: usize, name: &str, color| {
            (number > 0).then(|| div().text_color(color).child(format!("{number} {name}")))
        };
        div()
            .flex()
            .gap_3()
            .px_2()
            .pt_2()
            .children(part(passed, "passed", theme.success))
            .children(part(failed, "failed", theme.error))
            .children(part(open, "to go", theme.muted))
    }

    fn render_toolbar(&self, failed: Vec<u32>, theme: &EdaTheme, cx: &mut Context<Self>) -> Div {
        let state = self.state.read(cx);
        let start = if state.is_busy() {
            button("stop", "Stop", theme).on_click(cx.listener(|this, _, _, cx| {
                this.state.update(cx, |state, cx| state.cancel(cx));
            }))
        } else {
            button("sweep", "Run all seeds", theme).on_click(cx.listener(|this, _, _, cx| {
                this.state.update(cx, |state, cx| state.run_sweep(cx));
            }))
        };
        let again = !failed.is_empty() && !state.is_busy();
        toolbar(theme).child(start).when(again, |bar| {
            bar.child(button("again", "Run failed again", theme).on_click(cx.listener(
                move |this, _, _, cx| {
                    let seeds = failed.clone();
                    this.state.update(cx, |state, cx| state.run_seeds(seeds, cx));
                },
            )))
        })
    }

    fn render_cell(
        &self,
        seed: u32,
        seed_state: Option<&SeedState>,
        selected: bool,
        theme: &EdaTheme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (color, hint) = match seed_state {
            None => (theme.muted, "Not run with this build. Click to run it.".to_owned()),
            Some(SeedState::Queued) => (theme.muted, "Waiting".to_owned()),
            Some(SeedState::Running) => (theme.accent, "Running".to_owned()),
            Some(SeedState::Finished(result)) if result.verdict.passed() => {
                (theme.success, describe(result))
            }
            Some(SeedState::Finished(result)) => (theme.error, describe(result)),
        };
        let filled = !matches!(seed_state, None | Some(SeedState::Queued));
        div()
            .id(("seed", seed))
            .flex()
            .items_center()
            .justify_center()
            .w(px(40.))
            .h(px(26.))
            .rounded_sm()
            .border_1()
            .border_color(if selected { theme.text } else { color.opacity(0.5) })
            .when(filled, |cell| cell.bg(color.opacity(0.2)))
            .text_color(color)
            .cursor_pointer()
            .child(seed.to_string())
            .tooltip(tooltip(format!("Seed {seed}. {hint}")))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.state.update(cx, |state, cx| match state.seeds().get(&seed) {
                    Some(_) => state.show_seed(seed, cx),
                    None => state.run_seeds(vec![seed], cx),
                });
            }))
    }

    fn render_failure(
        &self,
        result: &SeedResult,
        theme: &EdaTheme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let seed = result.seed;
        let hover = theme.hover;
        div()
            .id(("failure", seed))
            .flex()
            .gap_2()
            .px_2()
            .py_0p5()
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .child(div().w(px(52.)).text_color(theme.error).child(format!("seed {seed}")))
            .child(div().flex_1().min_w_0().truncate().child(describe(result)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.state.update(cx, |state, cx| state.show_seed(seed, cx));
            }))
    }
}

fn describe(result: &SeedResult) -> String {
    let seconds = result.duration.as_secs_f64();
    match &result.verdict {
        Verdict::Pass => format!("Passed in {seconds:.2} s"),
        Verdict::Fail(reasons) => {
            let reasons: Vec<_> = reasons.iter().map(ToString::to_string).collect();
            format!("{} after {seconds:.2} s", reasons.join(", "))
        }
    }
}

impl Focusable for SeedMatrixPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SeedMatrixPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = EdaTheme::get(cx).clone();
        let state = self.state.read(cx);
        // Seeds of the regression that have not run yet, and those that ran without being in it.
        let regression = state.graph().map(|graph| graph.manifest.regression.seeds.0.clone());
        let mut seeds: BTreeMap<u32, Option<SeedState>> =
            regression.unwrap_or_default().into_iter().map(|seed| (seed, None)).collect();
        for (seed, result) in state.seeds() {
            seeds.insert(*seed, Some(result.clone()));
        }
        let selected = state.selected_seed();
        let failures: Vec<SeedResult> = seeds
            .values()
            .filter_map(|seed| match seed {
                Some(SeedState::Finished(result)) if !result.verdict.passed() => {
                    Some(result.clone())
                }
                _ => None,
            })
            .collect();
        let failed = failures.iter().map(|result| result.seed).collect();

        let body = if seeds.is_empty() {
            placeholder("Open a project with an ide.toml.", &theme).id("empty")
        } else {
            let cells: Vec<_> = seeds
                .iter()
                .map(|(seed, result)| {
                    self.render_cell(*seed, result.as_ref(), selected == Some(*seed), &theme, cx)
                })
                .collect();
            let failures: Vec<_> =
                failures.iter().map(|result| self.render_failure(result, &theme, cx)).collect();
            div()
                .id("seeds")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(self.render_counts(&theme, cx))
                .child(div().flex().flex_wrap().gap_1().p_2().children(cells))
                .children(failures)
        };
        div()
            .id("seed-matrix")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.background)
            .text_color(theme.text)
            .text_size(theme.text_size)
            .font_family(theme.ui_font.clone())
            .child(self.render_toolbar(failed, &theme, cx))
            .child(body)
    }
}
