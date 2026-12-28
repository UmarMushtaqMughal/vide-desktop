//! The messages of a simulation. A click on one goes to its time in the waveform and to the line of
//! code that printed it.

use crate::widgets::{FilterChanged, FilterField, button, placeholder, toggle, toolbar, tooltip};
use crate::{Content, EdaEvent, EdaTheme, EdaWorkspaceState, LogLine, View, time};
use eda_core::{RunState, UvmEvent, UvmSeverity};
use gpui::{
    App, AppContext, ClickEvent, Context, Div, Entity, FocusHandle, Focusable, Hsla,
    InteractiveElement, IntoElement, ParentElement, Pixels, Render, ScrollStrategy, Stateful,
    StatefulInteractiveElement, Styled, Subscription, UniformListScrollHandle, Window, div,
    prelude::FluentBuilder, px, uniform_list,
};
use std::ops::Range;

const ROW_HEIGHT: Pixels = px(20.);
const SEVERITIES: [(UvmSeverity, &str); 4] = [
    (UvmSeverity::Info, "Info"),
    (UvmSeverity::Warning, "Warning"),
    (UvmSeverity::Error, "Error"),
    (UvmSeverity::Fatal, "Fatal"),
];

pub struct UvmLogPanel {
    state: Entity<EdaWorkspaceState>,
    focus: FocusHandle,
    filter: Entity<FilterField>,
    /// Indexed like [`UvmSeverity`].
    hidden: [bool; 4],
    /// Whatever the simulation prints besides UVM messages.
    hide_output: bool,
    /// Numbers of the lines that pass the filters.
    shown: Vec<usize>,
    /// Lines before this one have been filtered.
    scanned: usize,
    generation: usize,
    /// The line that was scrolled to last, see [`EdaWorkspaceState::current_line`].
    current: Option<usize>,
    scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl UvmLogPanel {
    pub fn new(state: Entity<EdaWorkspaceState>, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| FilterField::new("Filter messages", cx));
        let subscriptions = vec![
            cx.observe(&state, |this, _, cx| this.follow_log(cx)),
            cx.subscribe(&filter, |this, _, _: &FilterChanged, cx| this.refilter(cx)),
            cx.observe_global::<EdaTheme>(|_, cx| cx.notify()),
        ];
        let mut this = Self {
            state,
            focus: cx.focus_handle(),
            filter,
            hidden: [false; 4],
            hide_output: false,
            shown: Vec::new(),
            scanned: 0,
            generation: 0,
            current: None,
            scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        this.follow_log(cx);
        this
    }

    /// Numbers of the log lines that pass the filters.
    pub fn shown_lines(&self) -> &[usize] {
        &self.shown
    }

    fn follow_log(&mut self, cx: &mut Context<Self>) {
        // As of the last frame, so before the new lines.
        let at_end = self.scroll.is_scrolled_to_end().unwrap_or(true);
        let wanted = self.filter.read(cx).text().to_lowercase();
        let log = self.state.read(cx).log();
        if log.generation() != self.generation {
            self.generation = log.generation();
            self.shown.clear();
            self.scanned = 0;
            self.current = None;
        }
        let numbers = log.numbers();
        let gone = self.shown.partition_point(|number| *number < numbers.start);
        self.shown.drain(..gone);
        let has_grown = self.scanned < numbers.end;
        for number in self.scanned.max(numbers.start)..numbers.end {
            if log.line(number).is_some_and(|line| self.passes(line, &wanted)) {
                self.shown.push(number);
            }
        }
        self.scanned = numbers.end;
        let current = self.state.read(cx).current_line();
        let is_new = self.current != current;
        self.current = current;
        match current.and_then(|number| self.shown.binary_search(&number).ok()) {
            Some(index) if is_new => self.scroll.scroll_to_item(index, ScrollStrategy::Center),
            _ if at_end && has_grown => self.scroll.scroll_to_bottom(),
            _ => {}
        }
        cx.notify();
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        self.shown.clear();
        self.scanned = 0;
        self.follow_log(cx);
    }

    fn passes(&self, line: &LogLine, wanted: &str) -> bool {
        let contains = |text: &str| wanted.is_empty() || text.to_lowercase().contains(wanted);
        match &line.content {
            Content::Uvm(event) => {
                !self.hidden[event.severity as usize]
                    && [&event.component, &event.id, &event.message]
                        .iter()
                        .any(|text| contains(text))
            }
            Content::Text(text) => !self.hide_output && contains(text),
            Content::Problem(_) => true,
        }
    }

    fn render_toolbar(&self, theme: &EdaTheme, cx: &mut Context<Self>) -> Div {
        let log = self.state.read(cx).log();
        let counts = SEVERITIES.map(|(severity, _)| log.count(severity));
        let severities = SEVERITIES.into_iter().map(|(severity, name)| {
            let index = severity as usize;
            let count = counts[index];
            toggle(name, format!("{name} {count}"), !self.hidden[index], theme)
                .when(count > 0 && !self.hidden[index], |button| {
                    button.text_color(severity_color(severity, theme))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.hidden[index] = !this.hidden[index];
                    this.refilter(cx);
                }))
        });
        let output = toggle("output", "Output", !self.hide_output, theme)
            .tooltip(tooltip("Lines that are not UVM messages"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.hide_output = !this.hide_output;
                this.refilter(cx);
            }));
        let has_wave = self.state.read(cx).wave().is_some();
        let to_waveform = self.current.filter(|_| has_wave).map(|number| {
            button("waveform", "Show in Waveform", theme)
                .tooltip(tooltip("Goes to the time of the marked message"))
                .on_click(cx.listener(move |this, _, _, cx| this.show_in_waveform(number, cx)))
        });
        toolbar(theme)
            .child(self.filter.clone())
            .children(severities)
            .child(output)
            .child(div().flex_1())
            .children(to_waveform)
    }

    fn show_in_waveform(&self, number: usize, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.show_line_in_waveform(number, cx));
    }

    /// Offers the other engine when Verilator does not support something in the design.
    fn render_fallback(&self, theme: &EdaTheme, cx: &mut Context<Self>) -> Option<Div> {
        let fallback = self.state.read(cx).fallback()?.clone();
        let bar = toolbar(theme)
            .bg(theme.warning.opacity(0.15))
            .child(div().text_color(theme.warning).child("Not supported by Verilator:"))
            .child(div().flex_1().min_w_0().truncate().child(fallback.reason))
            .child(button("fallback", format!("Run with {}", fallback.engine), theme).on_click(
                cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |state, cx| state.accept_fallback(cx));
                }),
            ));
        Some(bar)
    }

    fn render_line(&self, index: usize, theme: &EdaTheme, cx: &mut Context<Self>) -> Stateful<Div> {
        let number = self.shown[index];
        let hover = theme.hover;
        let row = div()
            .id(number)
            .flex()
            .items_center()
            .gap_2()
            .h(ROW_HEIGHT)
            .w_full()
            .px_2()
            .whitespace_nowrap()
            .hover(move |style| style.bg(hover))
            .when(self.current == Some(number), |row| row.bg(theme.selection));
        let Some(line) = self.state.read(cx).log().line(number) else {
            return row;
        };
        // A complete log needs no column that says the same in every line.
        let seed = line.seed.filter(|_| self.state.read(cx).log_seed().is_none());
        match &line.content {
            Content::Text(text) => {
                row.text_color(theme.muted).child(div().truncate().child(printable(text)))
            }
            Content::Problem(text) => {
                row.text_color(theme.error).child(div().truncate().child(printable(text)))
            }
            Content::Uvm(event) => {
                let time = time::format_time(u128::from(event.time_ps) * 1_000);
                let time = div().id("time").child(time);
                let time = if self.state.read(cx).wave().is_some() {
                    let accent = theme.accent;
                    time.hover(move |style| style.text_color(accent).underline())
                        .tooltip(tooltip("Show this time in the waveform"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.show_in_waveform(number, cx);
                        }))
                } else {
                    time
                };
                self.message(row, event, time, seed, theme).cursor_pointer().on_click(cx.listener(
                    move |this, event: &ClickEvent, _, cx| {
                        let is_double = event.click_count() == 2;
                        this.state.update(cx, |state, cx| {
                            state.visit_line(number, cx);
                            if is_double {
                                cx.emit(EdaEvent::Reveal(View::Waveform));
                            }
                        });
                    },
                ))
            }
        }
    }

    fn message(
        &self,
        row: Stateful<Div>,
        event: &UvmEvent,
        time: Stateful<Div>,
        seed: Option<u32>,
        theme: &EdaTheme,
    ) -> Stateful<Div> {
        let color = severity_color(event.severity, theme);
        let (_, severity) = SEVERITIES[event.severity as usize];
        let source = event.file.as_ref().zip(event.line).map(|(file, line)| {
            let name = file.rsplit(['/', '\\']).next().unwrap_or(file);
            format!("{name}:{line}")
        });
        let place = source.as_deref().unwrap_or("UVM itself");
        let everything = format!("{}\n{} [{}], {place}", event.message, event.component, event.id);
        // The message matters more than where it comes from. The width is that of the last frame.
        let width = self.scroll.0.borrow().base_handle.bounds().size.width;
        let scale = theme.text_size / px(12.);
        let has_room = |needed: f32| width == px(0.) || width > px(needed * scale);
        let column = |width: f32| div().flex_none().w(px(width * scale)).truncate();
        row.child(column(52.).text_color(color).child(severity))
            .child(column(76.).flex().justify_end().child(time))
            .when_some(seed, |row, seed| {
                row.child(column(26.).text_color(theme.muted).child(format!("#{seed}")))
            })
            .when(has_room(600.), |row| {
                // The end of a hierarchical name says more than its beginning.
                let component = column(130.).text_ellipsis_start().text_color(theme.muted);
                row.child(component.child(event.component.clone()))
            })
            .child(column(86.).text_color(theme.accent).child(event.id.clone()))
            .child(div().flex_1().min_w_0().truncate().child(printable(&event.message)))
            .when_some(source.filter(|_| width > px(900.)), |row, source| {
                row.child(div().flex_none().text_color(theme.muted).child(source))
            })
            .tooltip(tooltip(everything))
    }
}

fn severity_color(severity: UvmSeverity, theme: &EdaTheme) -> Hsla {
    match severity {
        UvmSeverity::Info => theme.accent,
        UvmSeverity::Warning => theme.warning,
        UvmSeverity::Error | UvmSeverity::Fatal => theme.error,
    }
}

/// Tabs and other control characters have no width of their own in a single line.
fn printable(text: &str) -> String {
    text.replace(char::is_control, " ")
}

impl Focusable for UvmLogPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for UvmLogPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = EdaTheme::get(cx).clone();
        let is_empty = self.state.read(cx).log().numbers().is_empty();
        let explanation = match self.state.read(cx).run_state() {
            RunState::Compiling { units } => {
                let progress =
                    units.map_or(String::new(), |(done, total)| format!(" {done} of {total}"));
                format!("Building the simulation…{progress}\nThe next run takes it from the cache.")
            }
            RunState::Running { .. } => "Waiting for the first message…".to_owned(),
            _ => "Run a simulation to see its messages.".to_owned(),
        };
        let list = uniform_list(
            "messages",
            self.shown.len(),
            cx.processor(|this, range: Range<usize>, _, cx| {
                let theme = EdaTheme::get(cx).clone();
                range.map(|index| this.render_line(index, &theme, cx)).collect()
            }),
        );
        div()
            .id("uvm-log")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.background)
            .text_color(theme.text)
            .text_size(theme.text_size)
            .font_family(theme.ui_font.clone())
            .child(self.render_toolbar(&theme, cx))
            .children(self.render_fallback(&theme, cx))
            .child(if is_empty {
                placeholder(explanation, &theme)
            } else {
                let list = list.track_scroll(&self.scroll).flex_1();
                div().flex().flex_col().flex_1().min_h_0().font(theme.mono()).child(list)
            })
    }
}
