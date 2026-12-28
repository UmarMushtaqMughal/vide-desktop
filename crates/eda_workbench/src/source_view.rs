//! Shows a source file at a line. Stands in for the editor.

use eda_core::Location;
use eda_panels::actions::ShowSchematic;
use eda_panels::{EdaEvent, EdaTheme, EdaWorkspaceState};
use gpui::{
    Context, Div, Entity, FocusHandle, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, Pixels, Render, ScrollStrategy, SharedString, Stateful, Styled,
    UniformListScrollHandle, Window, div, prelude::FluentBuilder, px, uniform_list,
};
use std::ops::Range;
use std::path::PathBuf;

const LINE_HEIGHT: Pixels = px(18.);
const GUTTER: Pixels = px(48.);

pub struct SourceView {
    state: Entity<EdaWorkspaceState>,
    focus: FocusHandle,
    path: Option<PathBuf>,
    lines: Vec<SharedString>,
    /// Index of the line that was asked for or clicked.
    line: Option<usize>,
    /// The name under the last click.
    symbol: Option<String>,
    scroll: UniformListScrollHandle,
}

impl SourceView {
    pub fn new(state: Entity<EdaWorkspaceState>, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&state, |this, _, event, cx| {
            if let EdaEvent::OpenSource(location) = event {
                this.open(location.clone(), cx);
            }
        })
        .detach();
        Self {
            state,
            focus: cx.focus_handle(),
            path: None,
            lines: Vec::new(),
            line: None,
            symbol: None,
            scroll: UniformListScrollHandle::new(),
        }
    }

    pub fn open(&mut self, location: Location, cx: &mut Context<Self>) {
        let path = PathBuf::from(&location.file);
        let text = match std::fs::read(&path) {
            Ok(text) => String::from_utf8_lossy(&text).replace('\t', "    "),
            Err(error) => format!("cannot open {}: {error}", path.display()),
        };
        self.lines = text.lines().map(|line| line.to_owned().into()).collect();
        self.path = Some(path);
        let line = (location.line as usize).saturating_sub(1);
        self.line = Some(line);
        self.symbol = None;
        self.scroll.scroll_to_item_strict(line, ScrollStrategy::Center);
        cx.notify();
    }

    fn click(&mut self, line: usize, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let char_width = EdaTheme::get(cx).char_width(cx);
        let left = self.scroll.0.borrow().base_handle.bounds().left() + GUTTER;
        let column = ((event.position.x - left) / char_width).max(0.) as usize;
        self.line = Some(line);
        self.symbol = word_at(&self.lines[line], column).map(str::to_owned);
        cx.notify();
    }

    fn show_schematic(&mut self, _: &ShowSchematic, _: &mut Window, cx: &mut Context<Self>) {
        if let (Some(path), Some(line), Some(symbol)) = (&self.path, self.line, &self.symbol) {
            let (path, symbol, line) = (path.clone(), symbol.clone(), line as u32 + 1);
            self.state.update(cx, |state, cx| state.inspect_symbol(&path, line, &symbol, cx));
        }
    }

    fn render_line(&self, index: usize, theme: &EdaTheme, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id(index)
            .flex()
            .h(LINE_HEIGHT)
            .w_full()
            .items_center()
            .whitespace_nowrap()
            .when(self.line == Some(index), |line| line.bg(theme.selection))
            .child(
                div()
                    .flex_none()
                    .w(GUTTER)
                    .pr_2()
                    .text_right()
                    .text_color(theme.muted)
                    .child((index + 1).to_string()),
            )
            .child(self.lines[index].clone())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event, _, cx| this.click(index, event, cx)),
            )
    }
}

fn word_at(line: &str, column: usize) -> Option<&str> {
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let (at, _) = line.char_indices().nth(column).filter(|(_, c)| is_word(*c))?;
    let start = line[..at].rfind(|c| !is_word(c)).map_or(0, |before| before + 1);
    let end = line[at..].find(|c| !is_word(c)).map_or(line.len(), |after| at + after);
    Some(&line[start..end])
}

impl Render for SourceView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = EdaTheme::get(cx).clone();
        let title = self.path.as_ref().map_or("Source".into(), |path| path.display().to_string());
        let hint =
            self.symbol.as_ref().map(|symbol| format!("Ctrl+Shift+G: logic around {symbol}"));
        let lines = uniform_list(
            "lines",
            self.lines.len(),
            cx.processor(|this, range: Range<usize>, _, cx| {
                let theme = EdaTheme::get(cx).clone();
                range.map(|index| this.render_line(index, &theme, cx)).collect()
            }),
        );
        div()
            .id("source")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::show_schematic))
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(28.))
                    .px_2()
                    .gap_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .bg(theme.surface)
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .child(div().flex_none().text_color(theme.accent).children(hint)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .font_family(theme.mono_font.clone())
                    .child(lines.track_scroll(&self.scroll).flex_1()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::word_at;

    #[test]
    fn the_word_under_a_click() {
        let line = "  assign full = (count == DEPTH);";
        assert_eq!(word_at(line, 9), Some("full"));
        assert_eq!(word_at(line, 12), Some("full"));
        assert_eq!(word_at(line, 13), None);
        assert_eq!(word_at(line, 27), Some("DEPTH"));
        assert_eq!(word_at(line, 99), None);
    }
}
