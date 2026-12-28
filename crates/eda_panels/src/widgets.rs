//! The few controls the panels are made of.

use crate::EdaTheme;
use gpui::{
    AnyView, App, AppContext, Context, Div, ElementId, EventEmitter, FocusHandle, Focusable, Hsla,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, PathBuilder, Render,
    SharedString, Stateful, Styled, Window, canvas, div, point, prelude::FluentBuilder, px,
};

pub(crate) fn toolbar(theme: &EdaTheme) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1p5()
        .h(px(28.))
        .px_2()
        .border_b_1()
        .border_color(theme.border)
        .bg(theme.surface)
}

pub(crate) fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    theme: &EdaTheme,
) -> Stateful<Div> {
    let hover = theme.hover;
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .h(px(20.))
        .px_1p5()
        .rounded_sm()
        .border_1()
        .border_color(theme.border)
        .text_color(theme.text)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .child(label.into())
}

pub(crate) fn toggle(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    theme: &EdaTheme,
) -> Stateful<Div> {
    button(id, label, theme)
        .when(active, |button| button.bg(theme.selection).border_color(theme.accent))
        .when(!active, |button| button.text_color(theme.muted))
}

/// The triangle in front of a scope.
pub(crate) fn chevron(open: bool, color: Hsla) -> impl IntoElement {
    let paint = move |bounds: gpui::Bounds<gpui::Pixels>, (), window: &mut Window, _: &mut App| {
        let at = |x: f32, y: f32| bounds.origin + point(px(x), px(y));
        let corners = if open {
            [at(1., 3.), at(9., 3.), at(5., 8.)]
        } else {
            [at(3., 1.), at(8., 5.), at(3., 9.)]
        };
        let mut path = PathBuilder::fill();
        path.add_polygon(&corners, true);
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    };
    canvas(|_, _, _| (), paint).flex_none().size(px(10.))
}

/// What a panel says when it has nothing to show.
pub(crate) fn placeholder(message: impl Into<SharedString>, theme: &EdaTheme) -> Div {
    div()
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .p_4()
        .text_color(theme.muted)
        .child(div().max_w_full().w(px(420.)).text_center().child(message.into()))
}

struct Tooltip(SharedString);

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = EdaTheme::get(cx);
        // Leaves room for the mouse pointer.
        div().pt_4().pl_2().child(
            div()
                .px_2()
                .py_1()
                .max_w(px(480.))
                .rounded_sm()
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface)
                .text_color(theme.text)
                .text_size(theme.text_size)
                .font_family(theme.ui_font.clone())
                .child(self.0.clone()),
        )
    }
}

pub(crate) fn tooltip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| Tooltip(text.clone())).into()
}

/// A one-line text field for narrowing a list. Emits [`FilterChanged`] on every change.
pub(crate) struct FilterField {
    text: String,
    placeholder: SharedString,
    focus: FocusHandle,
}

pub(crate) struct FilterChanged;

impl EventEmitter<FilterChanged> for FilterField {}

impl Focusable for FilterField {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl FilterField {
    pub(crate) fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self { text: String::new(), placeholder: placeholder.into(), focus: cx.focus_handle() }
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.text = text.to_owned();
        cx.emit(FilterChanged);
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        match keystroke.key.as_str() {
            "backspace" if modifiers.control => self.text.clear(),
            "backspace" if self.text.pop().is_some() => {}
            "escape" if !self.text.is_empty() => self.text.clear(),
            _ => {
                // AltGr counts as Ctrl+Alt on Windows and does produce characters.
                let command = modifiers.platform || (modifiers.control != modifiers.alt);
                let typed = keystroke.key_char.as_deref().filter(|_| !command);
                let Some(typed) = typed.filter(|typed| !typed.contains(char::is_control)) else {
                    return;
                };
                self.text.push_str(typed);
            }
        }
        cx.stop_propagation();
        cx.emit(FilterChanged);
        cx.notify();
    }
}

impl Render for FilterField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = EdaTheme::get(cx);
        let focused = self.focus.is_focused(window);
        let empty = self.text.is_empty();
        let shown =
            if empty && !focused { self.placeholder.clone() } else { self.text.clone().into() };
        div()
            .id("filter")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .flex()
            .items_center()
            .w(px(150.))
            .h(px(20.))
            .px_1p5()
            .rounded_sm()
            .border_1()
            .border_color(if focused { theme.accent } else { theme.border })
            .bg(theme.background)
            .overflow_hidden()
            .whitespace_nowrap()
            .cursor_text()
            .text_color(if empty { theme.muted } else { theme.text })
            .child(shown)
            .when(focused, |field| field.child(div().w(px(1.)).h(px(12.)).bg(theme.text)))
    }
}
