//! The waveform viewer.

mod paint;
mod rows;

use crate::actions::{
    COMMAND_MODE, CloseSignalMenu, CollapseRow, CycleRadix, ExpandRow, NextTransition,
    OpenDeclaration, OpenSignalMenu, PreviousTransition, SelectNextRow, SelectPreviousRow,
    ShowSchematic, TogglePin, WAVEFORM, ZoomIn, ZoomOut, ZoomToFit,
};
use crate::theme::SIGNAL_COLORS;
use crate::widgets::{
    FilterChanged, FilterField, button, chevron, placeholder, toggle, toolbar, tooltip,
};
use crate::{EdaEvent, EdaTheme, EdaWorkspaceState, time};
use eda_wave::{Columns, Lane, Radix, SignalRef, View, WaveSource, sample};
use gpui::{
    AnyElement, App, AppContext, Bounds, ClickEvent, ClipboardItem, Context, Div, Entity,
    FocusHandle, Focusable, Hsla, InteractiveElement, IntoElement, KeyContext, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render,
    ScrollEvent, ScrollStrategy, SharedString, Stateful, StatefulInteractiveElement, Styled,
    Subscription, Task, UniformListScrollHandle, Window, anchored, canvas, deferred, div, fill,
    point, prelude::FluentBuilder, px, relative, size, uniform_list,
};
use paint::{Painter, ROW_HEIGHT};
use rows::{Row, Selection, SignalRow};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

const RULER_HEIGHT: Pixels = px(24.);
const VALUE_WIDTH: Pixels = px(120.);
/// Part of a narrow panel that names and values may take. The rest is for the waves.
const COLUMNS_SHARE: f32 = 0.55;
/// Part of these columns that the values may take.
const VALUE_SHARE: f32 = 0.4;
const INDENT: Pixels = px(12.);
/// Time units in the narrowest view.
const SMALLEST_SPAN: f64 = 10.;
/// Times at which something changes that fit into a view with room for values.
const READABLE_STEPS: usize = 48;
/// A click this close to an edge means the edge.
const SNAP: f64 = 6.;
/// Signals to read before showing them, in a file so large that reading takes a while.
const READ_AT_ONCE: usize = 4;
const READ_PATIENCE: Duration = Duration::from_millis(100);

pub struct WaveformPanel {
    state: Entity<EdaWorkspaceState>,
    focus: FocusHandle,
    filter: Entity<FilterField>,
    wave: Option<Arc<WaveSource>>,
    selection: Selection,
    rows: Vec<Row>,
    /// Index into `rows`.
    selected: Option<usize>,
    radix: HashMap<String, Radix>,
    /// Chosen colours, as indices into [`SIGNAL_COLORS`]. Others have the colour of the theme.
    colors: HashMap<String, usize>,
    /// The menu of a right click, while it is open.
    menu: Option<Menu>,
    /// The visible time, in file units.
    start: f64,
    end: f64,
    cursor: Option<u64>,
    /// The other end of a measurement.
    marker: Option<u64>,
    drag: Option<Drag>,
    scroll: UniformListScrollHandle,
    names_width: Pixels,
    /// Where the lanes were drawn last, below the ruler.
    area: Bounds<Pixels>,
    sampled: Rc<Sampled>,
    /// Counts what changes the lanes without changing the view.
    generation: usize,
    reading: Option<Task<()>>,
    /// Signals the file lists but does not contain.
    unreadable: HashSet<SignalRef>,
    last_frame: Duration,
    _subscriptions: Vec<Subscription>,
}

#[derive(Clone, Copy, Debug)]
enum Drag {
    /// Keeps this time under the mouse.
    Pan(f64),
    Cursor,
    Names,
}

/// The menu of a right click.
#[derive(Clone, Copy, Debug)]
struct Menu {
    /// Its top left corner, in window coordinates.
    position: Point<Pixels>,
    /// The row it is about. `None` over empty space and the ruler.
    row: Option<usize>,
    /// The time under the mouse, when it was opened over the lanes.
    time: Option<u64>,
}

/// What an entry of the menu does.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Command {
    Radix(Radix),
    Color(Option<usize>),
    ResetFormat,
    TogglePin,
    CopyName,
    CopyValue,
    Declaration,
    Schematic,
    NextEdge,
    PreviousEdge,
    CursorAt(u64),
    MarkerAt(u64),
    ClearMarker,
    Open(bool),
    Fit,
}

/// The formats of the radix entries, in the order of the menu.
const RADIX_CHOICES: [(Radix, &str); 5] = [
    (Radix::Hex, "Hex"),
    (Radix::Binary, "Binary"),
    (Radix::Unsigned, "Decimal"),
    (Radix::Signed, "Signed"),
    (Radix::Ascii, "ASCII"),
];

/// Lanes as of the last frame. They stay valid while only the cursor moves.
struct Sampled {
    view: View,
    rows: Range<usize>,
    generation: usize,
    /// Row and lane, or `None` while the signal is being read.
    lanes: Vec<(usize, Option<Lane>)>,
}

impl WaveformPanel {
    pub fn new(state: Entity<EdaWorkspaceState>, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| FilterField::new("Find signals", cx));
        let subscriptions = vec![
            cx.observe(&state, |this, _, cx| this.follow_state(cx)),
            cx.subscribe(&state, |this, _, event, cx| {
                if let EdaEvent::JumpToTime(picoseconds) = event {
                    this.jump_to(*picoseconds, cx);
                }
            }),
            cx.subscribe(&filter, |this, filter, _: &FilterChanged, cx| {
                this.selection.filter = filter.read(cx).text().to_owned();
                this.rebuild_rows(cx);
            }),
            cx.observe_global::<EdaTheme>(|_, cx| cx.notify()),
        ];
        let mut this = Self {
            state,
            focus: cx.focus_handle(),
            filter,
            wave: None,
            selection: Selection::default(),
            rows: Vec::new(),
            selected: None,
            radix: HashMap::new(),
            colors: HashMap::new(),
            menu: None,
            start: 0.,
            end: 1.,
            cursor: None,
            marker: None,
            drag: None,
            scroll: UniformListScrollHandle::new(),
            names_width: px(220.),
            area: Bounds::default(),
            sampled: Rc::new(Sampled {
                view: View::new(0, 1, 0),
                rows: 0..0,
                generation: 0,
                lanes: Vec::new(),
            }),
            generation: 0,
            reading: None,
            unreadable: HashSet::new(),
            last_frame: Duration::ZERO,
            _subscriptions: subscriptions,
        };
        this.follow_state(cx);
        this
    }

    /// Time spent on sampling and drawing the lanes of the last frame.
    pub fn last_frame(&self) -> Duration {
        self.last_frame
    }

    /// Start and end of the visible time, in file units.
    pub fn visible_time(&self) -> (f64, f64) {
        (self.start, self.end)
    }

    pub fn show_time(&mut self, start: f64, end: f64, cx: &mut Context<Self>) {
        self.show(start, end - start, cx);
    }

    /// Lists the signals whose hierarchical name contains `text`, or all scopes if it is empty.
    pub fn find(&mut self, text: &str, cx: &mut Context<Self>) {
        self.filter.update(cx, |filter, cx| filter.set_text(text, cx));
    }

    /// In file units.
    pub fn cursor(&self) -> Option<u64> {
        self.cursor
    }

    /// Signals in view are still being read from the file.
    pub fn is_reading(&self) -> bool {
        // What is loaded now, not what the last frame could draw.
        let is_missing = |signal: &SignalRow| {
            let is_loaded = self.wave.as_ref().is_some_and(|wave| wave.signal(signal.id).is_some());
            !is_loaded && !self.unreadable.contains(&signal.id)
        };
        let visible = self.rows.get(self.sampled.rows.clone()).unwrap_or_default();
        self.reading.is_some() || visible.iter().filter_map(Row::signal).any(is_missing)
    }

    /// Number of signals drawn in the last frame.
    pub fn lane_count(&self) -> usize {
        self.sampled.lanes.iter().filter(|(_, lane)| lane.is_some()).count()
    }

    #[cfg(test)]
    pub(crate) fn lanes(&self) -> Bounds<Pixels> {
        self.area
    }

    #[cfg(test)]
    pub(crate) fn row_names(&self) -> Vec<String> {
        let name = |row: &Row| match row {
            Row::Scope { name, .. } => name.to_string(),
            Row::Signal(signal) => signal.name.to_string(),
        };
        self.rows.iter().map(name).collect()
    }

    #[cfg(test)]
    pub(crate) fn focus_filter(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.filter.focus_handle(cx), cx);
    }

    fn follow_state(&mut self, cx: &mut Context<Self>) {
        let wave = self.state.read(cx).wave().cloned();
        let same = match (&self.wave, &wave) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.wave = wave;
        self.reading = None;
        self.unreadable.clear();
        if let Some(wave) = &self.wave {
            let hierarchy = wave.hierarchy();
            let end = wave.end().max(1) as f64;
            // Another testbench has other scopes. Those of the last one stay in mind.
            let tops: Vec<String> =
                hierarchy.scopes().map(|top| hierarchy[top].name(hierarchy).to_owned()).collect();
            if !tops.iter().any(|top| self.selection.known.contains(top)) {
                self.selection.open.extend(rows::first_scopes(hierarchy));
                self.selection.known.extend(tops);
                (self.start, self.end) = (0., end);
            } else if self.end > end {
                // The view stays where it was when the same simulation has run again.
                (self.start, self.end) = (0., end);
            }
            self.cursor = self.cursor.filter(|time| *time <= wave.end());
            self.marker = self.marker.filter(|time| *time <= wave.end());
        }
        self.rebuild_rows(cx);
    }

    fn rebuild_rows(&mut self, cx: &mut Context<Self>) {
        // Its row may now be another one.
        self.menu = None;
        let selected = self.selected_row().map(|row| row.path().to_owned());
        self.rows = match &self.wave {
            Some(wave) => rows::rows(wave.hierarchy(), &self.selection),
            None => Vec::new(),
        };
        self.selected =
            selected.and_then(|path| self.rows.iter().position(|row| row.path() == path));
        self.generation += 1;
        cx.notify();
    }

    fn selected_row(&self) -> Option<&Row> {
        self.rows.get(self.selected?)
    }

    fn selected_signal(&self) -> Option<&SignalRow> {
        self.selected_row()?.signal()
    }

    fn radix_of(&self, path: &str) -> Radix {
        self.radix.get(path).copied().unwrap_or_default()
    }

    fn color_of(&self, path: &str) -> Option<usize> {
        self.colors.get(path).copied()
    }

    #[cfg(test)]
    pub(crate) fn format_of(&self, path: &str) -> (Radix, Option<usize>) {
        (self.radix_of(path), self.color_of(path))
    }

    #[cfg(test)]
    pub(crate) fn has_menu(&self) -> bool {
        self.menu.is_some()
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.rows.len() {
            self.selected = Some(index);
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    fn set_open(&mut self, path: &str, open: bool, cx: &mut Context<Self>) {
        if open {
            self.selection.open.insert(path.to_owned());
        } else {
            self.selection.open.remove(path);
        }
        self.rebuild_rows(cx);
    }
}

/// Moving through time.
impl WaveformPanel {
    fn span(&self) -> f64 {
        self.end - self.start
    }

    /// Moves the view, but not past the ends of the simulation.
    fn show(&mut self, start: f64, span: f64, cx: &mut Context<Self>) {
        let whole = self.wave.as_ref().map_or(1., |wave| wave.end().max(1) as f64);
        let span = span.clamp(SMALLEST_SPAN.min(whole), whole);
        self.start = start.clamp(0., whole - span);
        self.end = self.start + span;
        cx.notify();
    }

    /// `anchor` stays in place: 0 is the left border and 1 the right one.
    fn zoom(&mut self, factor: f64, anchor: f64, cx: &mut Context<Self>) {
        let fixed = self.start + self.span() * anchor;
        let whole = self.wave.as_ref().map_or(1., |wave| wave.end().max(1) as f64);
        let span = (self.span() * factor).clamp(SMALLEST_SPAN.min(whole), whole);
        self.show(fixed - span * anchor, span, cx);
    }

    /// For the keyboard: around the cursor if it is visible.
    fn zoom_at_cursor(&mut self, factor: f64, cx: &mut Context<Self>) {
        let cursor = self.cursor.map(|time| (time as f64 - self.start) / self.span());
        let anchor = cursor.filter(|at| (0.0..=1.0).contains(at)).unwrap_or(0.5);
        self.zoom(factor, anchor, cx);
    }

    fn place_cursor(&mut self, time: u64, cx: &mut Context<Self>) {
        self.cursor = Some(time);
        let time = time as f64;
        if time < self.start || time >= self.end {
            self.show(time - self.span() / 2., self.span(), cx);
        }
        cx.notify();
    }

    fn jump_to(&mut self, picoseconds: u64, cx: &mut Context<Self>) {
        // The event can arrive before the notification about the waveform it refers to.
        self.follow_state(cx);
        let Some(wave) = self.wave.clone() else {
            return;
        };
        let time = wave.from_picoseconds(picoseconds).min(wave.end());
        self.place_cursor(time, cx);
        // As long as nobody has chosen a part, the whole simulation is on display. That is too much
        // to read. What led to a message comes before it.
        if self.span() >= wave.end() as f64 {
            let times = wave.times();
            let at = times.partition_point(|other| *other < time);
            let last = (at + READABLE_STEPS / 3).min(times.len().saturating_sub(1));
            let first = at.saturating_sub(READABLE_STEPS * 2 / 3);
            if let (Some(start), Some(end)) = (times.get(first), times.get(last)) {
                self.show(*start as f64, end.saturating_sub(*start) as f64, cx);
            }
        }
    }

    fn step(
        &mut self,
        find: impl Fn(&WaveSource, SignalRef, u64) -> Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let (Some(wave), Some(signal)) = (&self.wave, self.selected_signal()) else {
            return;
        };
        let from = self.cursor.unwrap_or(self.start as u64);
        if let Some(time) = find(wave, signal.id, from) {
            self.place_cursor(time, cx);
        }
    }

    /// 0 at the left border of the lanes and 1 at the right one.
    fn column_at(&self, x: Pixels) -> f64 {
        let offset = f64::from((x - self.area.left()).as_f32());
        offset / f64::from(self.area.size.width.as_f32())
    }

    fn time_at(&self, x: Pixels) -> f64 {
        self.start + self.column_at(x) * self.span()
    }

    fn row_at(&self, y: Pixels) -> Option<usize> {
        let offset = y - self.area.top() - self.scroll_offset();
        let index = (offset / ROW_HEIGHT).floor();
        (index >= 0. && (index as usize) < self.rows.len()).then_some(index as usize)
    }

    /// Zero or negative.
    fn scroll_offset(&self) -> Pixels {
        self.scroll.0.borrow().base_handle.offset().y
    }

    /// The edge of the signal in this row closest to the mouse, or else the time itself.
    fn time_or_edge_at(&self, position: Point<Pixels>, row: Option<usize>) -> u64 {
        let exact = self.time_at(position.x).max(0.);
        let time = exact.round() as u64;
        let edges = || {
            let wave = self.wave.as_ref()?;
            let id = self.rows.get(row?)?.signal()?.id;
            let near = [wave.previous_change(id, time + 1), wave.next_change(id, time)];
            let distance = |edge: &u64| (*edge as f64 - exact).abs();
            let nearest =
                near.into_iter().flatten().min_by(|a, b| distance(a).total_cmp(&distance(b)));
            let pixels = |edge: &u64| {
                distance(edge) / self.span() * f64::from(self.area.size.width.as_f32())
            };
            nearest.filter(|edge| pixels(edge) <= SNAP)
        };
        edges().unwrap_or(time)
    }
}

/// Mouse.
impl WaveformPanel {
    fn mouse_down(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        match event.button {
            MouseButton::Middle => self.drag = Some(Drag::Pan(self.time_at(event.position.x))),
            MouseButton::Left => {
                let row = self.row_at(event.position.y);
                let time = self.time_or_edge_at(event.position, row);
                if let Some(row) = row {
                    self.selected = Some(row);
                }
                if event.click_count == 2 {
                    self.open_declaration(cx);
                } else if event.modifiers.shift {
                    self.marker = Some(time);
                } else {
                    self.cursor = Some(time);
                    self.drag = Some(Drag::Cursor);
                }
            }
            _ => return,
        }
        cx.notify();
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        match self.drag {
            // The button was released outside the window.
            Some(_) if event.pressed_button.is_none() => self.drag = None,
            Some(Drag::Pan(time)) => {
                let start = time - self.column_at(event.position.x) * self.span();
                self.show(start, self.span(), cx);
            }
            Some(Drag::Cursor) => {
                let row = self.row_at(event.position.y);
                let x = event.position.x.clamp(self.area.left(), self.area.right());
                let time = self.time_or_edge_at(point(x, event.position.y), row);
                self.cursor = Some(time);
            }
            Some(Drag::Names) => {
                // In a narrow panel the columns are smaller than they should be.
                let columns = self.scroll.0.borrow().base_handle.bounds().size.width;
                let moved = event.position.x - self.area.left();
                self.names_width = (columns - VALUE_WIDTH + moved).clamp(px(80.), px(800.));
            }
            None => return,
        }
        cx.notify();
    }

    fn scroll_wheel(&mut self, event: &ScrollEvent, window: &Window, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(window.line_height());
        let modifiers = event.modifiers;
        if modifiers.control {
            let handle = self.scroll.0.borrow().base_handle.clone();
            let lowest = -handle.max_offset().y;
            let offset = (handle.offset().y + delta.y).clamp(lowest, px(0.));
            handle.set_offset(point(px(0.), offset));
            cx.notify();
        } else if modifiers.shift || delta.x.abs() > delta.y.abs() {
            let pixels = if delta.x == px(0.) { delta.y } else { delta.x };
            let moved = f64::from(pixels / self.area.size.width) * self.span();
            self.show(self.start - moved, self.span(), cx);
        } else {
            let anchor = self.column_at(event.position.x).clamp(0., 1.);
            // Two notches of a wheel halve or double the span.
            self.zoom(2f64.powf(-f64::from(delta.y.as_f32()) / 120.), anchor, cx);
        }
        cx.stop_propagation();
    }

    fn open_declaration(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.selected_row().map(|row| row.path().to_owned()) {
            self.state.update(cx, |state, cx| state.open_declaration(&path, cx));
        }
    }
}

/// The menu of a right click.
impl WaveformPanel {
    fn open_menu(
        &mut self,
        row: Option<usize>,
        time: Option<u64>,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let row = row.filter(|row| *row < self.rows.len());
        if let Some(row) = row {
            self.selected = Some(row);
        }
        self.menu = Some(Menu { position, row, time });
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// For the keyboard: below the selected row.
    fn open_menu_at_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.selected else {
            return;
        };
        let below = self.area.top() + self.scroll_offset() + ROW_HEIGHT * (row + 1) as f32;
        let top = below.clamp(self.area.top(), self.area.bottom().max(self.area.top()));
        let position = point(self.area.left() + px(16.), top);
        self.open_menu(Some(row), None, position, window, cx);
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            cx.notify();
        }
    }

    fn run(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.menu.take().and_then(|menu| menu.row) {
            self.selected = Some(row);
        }
        let path = self.selected_row().map(|row| row.path().to_owned());
        match command {
            Command::Radix(radix) => {
                if let Some(path) = path {
                    self.radix.insert(path, radix);
                }
            }
            Command::Color(Some(at)) => {
                if let Some(path) = path {
                    self.colors.insert(path, at);
                }
            }
            Command::Color(None) => {
                if let Some(path) = path {
                    self.colors.remove(&path);
                }
            }
            Command::ResetFormat => {
                if let Some(path) = path {
                    self.radix.remove(&path);
                    self.colors.remove(&path);
                }
            }
            Command::TogglePin => self.toggle_pin(cx),
            Command::CopyName => {
                if let Some(path) = path {
                    cx.write_to_clipboard(ClipboardItem::new_string(path));
                }
            }
            Command::CopyValue => {
                if let Some(value) = self.value_at_cursor() {
                    cx.write_to_clipboard(ClipboardItem::new_string(value));
                }
            }
            Command::Declaration => self.open_declaration(cx),
            Command::Schematic => self.show_schematic(cx),
            Command::NextEdge => self.step(WaveSource::next_change, cx),
            Command::PreviousEdge => self.step(WaveSource::previous_change, cx),
            Command::CursorAt(time) => self.cursor = Some(time),
            Command::MarkerAt(time) => self.marker = Some(time),
            Command::ClearMarker => self.marker = None,
            Command::Open(open) => {
                if let Some(path) = path {
                    self.set_open(&path, open, cx);
                }
            }
            Command::Fit => self.show(0., f64::INFINITY, cx),
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn value_at_cursor(&self) -> Option<String> {
        let signal = self.selected_signal()?;
        self.wave.as_ref()?.value_at(signal.id, self.cursor?, self.radix_of(&signal.path))
    }

    fn toggle_pin(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.selected_signal().map(|signal| signal.path.clone()) {
            let pinned = &mut self.selection.pinned;
            match pinned.iter().position(|other| *other == path) {
                Some(at) => drop(pinned.remove(at)),
                None => pinned.push(path),
            }
            self.rebuild_rows(cx);
        }
    }

    fn show_schematic(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.selected_signal().map(|signal| signal.path.clone()) {
            self.state.update(cx, |state, cx| state.inspect(path, cx));
        }
    }

    fn render_menu(&self, menu: Menu, theme: &EdaTheme, cx: &mut Context<Self>) -> AnyElement {
        let separator = || div().h(px(1.)).my_1().mx_1().bg(theme.border).into_any_element();
        let section = |title: &'static str| {
            div()
                .px_3()
                .pt_1()
                .text_size(theme.text_size * 0.9)
                .text_color(theme.muted)
                .child(title)
                .into_any_element()
        };
        let header = |name: String, range: SharedString| {
            div()
                .flex()
                .gap_1()
                .px_3()
                .py_1()
                .overflow_hidden()
                .whitespace_nowrap()
                .font(theme.mono())
                .child(name)
                .child(div().text_color(theme.muted).child(range))
                .into_any_element()
        };
        let mut entries = Vec::new();
        match menu.row.and_then(|row| self.rows.get(row)) {
            Some(Row::Signal(signal)) => {
                entries.push(header(signal.path.clone(), signal.range.clone()));
                // The radix only changes how vectors are written.
                if signal.range.contains(':') {
                    let current = self.radix_of(&signal.path);
                    let choices = RADIX_CHOICES.iter().enumerate().map(|(at, (radix, label))| {
                        let (radix, label) = (*radix, *label);
                        toggle(("wave-radix", at), label, radix == current, theme)
                            .debug_selector(move || format!("wave-radix-{label}"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.run(Command::Radix(radix), window, cx);
                            }))
                    });
                    entries.push(section("Radix"));
                    let row = div().flex().flex_wrap().gap_1().px_2().py_1().children(choices);
                    entries.push(row.into_any_element());
                }
                let chosen = self.color_of(&signal.path);
                let mut swatches =
                    vec![swatch(None, theme.signal, "Theme", chosen.is_none(), theme, cx)];
                for at in 0..SIGNAL_COLORS.len() {
                    let (color, name) = (theme.signal_color(Some(at)), theme.signal_color_name(at));
                    swatches.push(swatch(Some(at), color, name, chosen == Some(at), theme, cx));
                }
                entries.push(section("Color"));
                entries
                    .push(div().flex().gap_1().px_2().py_1().children(swatches).into_any_element());
                entries.push(separator());
                let pin = if signal.pinned { "Unpin" } else { "Pin to Top" };
                let has_value = self.value_at_cursor().is_some();
                let is_formatted = self.radix.contains_key(&signal.path) || chosen.is_some();
                let items = [
                    ("copy-name", "Copy Name", None, Some(Command::CopyName)),
                    (
                        "copy-value",
                        "Copy Value at Cursor",
                        None,
                        has_value.then_some(Command::CopyValue),
                    ),
                    ("pin", pin, Some("Space"), Some(Command::TogglePin)),
                    ("declaration", "Go to Declaration", Some("Enter"), Some(Command::Declaration)),
                    ("schematic", "Show Logic Around It", Some("S"), Some(Command::Schematic)),
                    ("next", "Next Transition", Some("N"), Some(Command::NextEdge)),
                    ("previous", "Previous Transition", Some("P"), Some(Command::PreviousEdge)),
                    ("reset", "Reset Format", None, is_formatted.then_some(Command::ResetFormat)),
                ];
                for (id, label, hint, command) in items {
                    entries.push(menu_item(id, label, hint, command, theme, cx).into_any_element());
                }
            }
            Some(Row::Scope { path, open, .. }) => {
                entries.push(header(path.clone(), SharedString::default()));
                let (label, hint) = if *open { ("Collapse", "Left") } else { ("Expand", "Right") };
                let command = Some(Command::Open(!*open));
                entries.push(
                    menu_item("open", label, Some(hint), command, theme, cx).into_any_element(),
                );
                let copy = Some(Command::CopyName);
                entries.push(
                    menu_item("copy-path", "Copy Path", None, copy, theme, cx).into_any_element(),
                );
            }
            None => {}
        }
        if !entries.is_empty() {
            entries.push(separator());
        }
        if let Some(time) = menu.time {
            let here = [
                ("cursor-here", "Set Cursor Here", "Click", Command::CursorAt(time)),
                ("marker-here", "Set Marker Here", "Shift+Click", Command::MarkerAt(time)),
            ];
            for (id, label, hint, command) in here {
                entries.push(
                    menu_item(id, label, Some(hint), Some(command), theme, cx).into_any_element(),
                );
            }
        }
        if self.marker.is_some() {
            let clear = Some(Command::ClearMarker);
            entries.push(
                menu_item("clear-marker", "Clear Marker", None, clear, theme, cx)
                    .into_any_element(),
            );
        }
        let fit = Some(Command::Fit);
        entries.push(menu_item("fit", "Zoom to Fit", Some("F"), fit, theme, cx).into_any_element());

        let content = div()
            .id("wave-menu")
            .occlude()
            .flex()
            .flex_col()
            .py_1()
            .min_w(px(250.))
            .max_w(px(440.))
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .shadow_lg()
            .text_color(theme.text)
            .text_size(theme.text_size)
            .font_family(theme.ui_font.clone())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_menu(cx)))
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .children(entries);
        let placed = anchored().position(menu.position).snap_to_window_with_margin(px(8.));
        deferred(placed.child(content)).with_priority(1).into_any_element()
    }
}

fn menu_item(
    id: &'static str,
    label: impl Into<SharedString>,
    hint: Option<&'static str>,
    command: Option<Command>,
    theme: &EdaTheme,
    cx: &mut Context<WaveformPanel>,
) -> Stateful<Div> {
    let hover = theme.hover;
    let item = div()
        .id(id)
        .debug_selector(move || format!("wave-menu-{id}"))
        .flex()
        .items_center()
        .justify_between()
        .gap_6()
        .h(px(22.))
        .mx_1()
        .px_2()
        .rounded_sm()
        .child(label.into())
        .children(hint.map(|hint| div().text_color(theme.muted).child(hint)));
    match command {
        Some(command) => item
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .on_click(cx.listener(move |this, _, window, cx| this.run(command, window, cx))),
        None => item.text_color(theme.muted.opacity(0.6)),
    }
}

/// One colour to choose. `None` is the colour of the theme.
fn swatch(
    choice: Option<usize>,
    color: Hsla,
    name: &'static str,
    active: bool,
    theme: &EdaTheme,
    cx: &mut Context<WaveformPanel>,
) -> AnyElement {
    let ring = if active { theme.accent } else { theme.border.opacity(0.) };
    div()
        .id(("wave-color", choice.unwrap_or(SIGNAL_COLORS.len())))
        .debug_selector(move || match choice {
            Some(at) => format!("wave-color-{at}"),
            None => "wave-color-theme".to_owned(),
        })
        .flex_none()
        .size(px(22.))
        .p(px(2.))
        .rounded_sm()
        .border_2()
        .border_color(ring)
        .cursor_pointer()
        .tooltip(tooltip(name))
        .child(div().size_full().rounded_sm().bg(color))
        .on_click(
            cx.listener(move |this, _, window, cx| this.run(Command::Color(choice), window, cx)),
        )
        .into_any_element()
}

/// Drawing.
impl WaveformPanel {
    /// Everything that is needed to draw the lanes into `bounds`. Runs once per frame, after the
    /// list has been laid out, so both scroll together.
    fn prepare(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Frame> {
        let started = Instant::now();
        let wave = self.wave.clone()?;
        let area = Bounds::from_corners(
            point(bounds.left(), bounds.top() + RULER_HEIGHT),
            bounds.bottom_right(),
        );
        self.area = area;
        let width = (bounds.size.width.as_f32() * window.scale_factor()).round() as u32;
        if width == 0 || area.size.height <= px(0.) {
            return None;
        }
        let view = View { start: self.start, end: self.end, width };
        let offset = self.scroll_offset();
        let first = (-offset / ROW_HEIGHT).floor().max(0.) as usize;
        let count = (area.size.height / ROW_HEIGHT).ceil() as usize + 1;
        let visible = first.min(self.rows.len())..(first + count).min(self.rows.len());
        self.read_signals(&wave, visible.clone(), cx);

        let old = &self.sampled;
        if (old.view, &old.rows, old.generation) != (view, &visible, self.generation) {
            self.sampled = Rc::new(self.sample(&wave, view, visible));
        }
        let theme = EdaTheme::get(cx).clone();
        let lanes = &self.sampled.lanes;
        let radix = lanes.iter().map(|(row, _)| self.radix_of(self.rows[*row].path()));
        let colors =
            lanes.iter().map(|(row, _)| theme.signal_color(self.color_of(self.rows[*row].path())));
        let most_ticks = (bounds.size.width / (theme.text_size * 9.)) as usize;
        Some(Frame {
            bounds,
            area,
            offset,
            radix: radix.collect(),
            colors: colors.collect(),
            sampled: self.sampled.clone(),
            selected: self.selected,
            ticks: time::ticks(self.start, self.end, wave.unit_fs(), most_ticks),
            cursor: self.cursor,
            marker: self.marker,
            unit_fs: wave.unit_fs(),
            dragging: self.drag.is_some(),
            painter: Painter::new(theme, window, cx),
            preparation: started.elapsed(),
        })
    }

    fn sample(&self, wave: &WaveSource, view: View, visible: Range<usize>) -> Sampled {
        let signals: Vec<_> = visible
            .clone()
            .filter_map(|row| Some((row, wave.signal(self.rows[row].signal()?.id))))
            .collect();
        let present: Vec<_> = signals.iter().filter_map(|(_, signal)| signal.clone()).collect();
        let mut lanes = sample(&present, &Columns::new(wave.times(), &view)).into_iter();
        let lanes = signals
            .into_iter()
            .map(|(row, signal)| (row, signal.and_then(|_| lanes.next())))
            .collect();
        Sampled { view, rows: visible, generation: self.generation, lanes }
    }

    /// Reads the signals of these rows in the background, unless they are present.
    fn read_signals(
        &mut self,
        wave: &Arc<WaveSource>,
        visible: Range<usize>,
        cx: &mut Context<Self>,
    ) {
        if self.reading.is_some() {
            return;
        }
        let ids = self.rows[visible].iter().filter_map(|row| Some(row.signal()?.id));
        let ids: Vec<_> = ids.filter(|id| !self.unreadable.contains(id)).collect();
        if ids.iter().all(|id| wave.signal(*id).is_some()) {
            return;
        }
        let wave = wave.clone();
        let reading = cx.background_spawn(async move {
            let started = Instant::now();
            // Large files are shown signal by signal, small ones at once.
            while wave.load_some(&ids, READ_AT_ONCE) > 0 {
                if started.elapsed() > READ_PATIENCE {
                    return Vec::new();
                }
            }
            ids.into_iter().filter(|id| wave.signal(*id).is_none()).collect()
        });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let unreadable = reading.await;
            this.update(cx, |this, cx| {
                this.reading = None;
                this.unreadable.extend(unreadable);
                this.generation += 1;
                cx.notify();
            })
            .ok();
        }));
    }

    fn render_toolbar(&self, theme: &EdaTheme, cx: &mut Context<Self>) -> Div {
        let mut bar = toolbar(theme);
        let Some(wave) = &self.wave else {
            return bar.child("Waveform");
        };
        let femtoseconds = |time: u64| u128::from(time) * u128::from(wave.unit_fs());
        let readout = |name: &str, value: String| {
            div()
                .flex()
                .gap_1()
                .child(div().text_color(theme.muted).child(name.to_owned()))
                .child(div().font(theme.mono()).child(value))
        };
        bar = bar
            .child(self.filter.clone())
            .child(
                button("fit", "Fit", theme)
                    .tooltip(tooltip("Show the whole simulation (f)"))
                    .on_click(cx.listener(|this, _, _, cx| this.show(0., f64::INFINITY, cx))),
            )
            .child(
                button("zoom-out", "−", theme)
                    .tooltip(tooltip("Zoom out (-)"))
                    .on_click(cx.listener(|this, _, _, cx| this.zoom_at_cursor(2., cx))),
            )
            .child(
                button("zoom-in", "+", theme)
                    .tooltip(tooltip("Zoom in (+)"))
                    .on_click(cx.listener(|this, _, _, cx| this.zoom_at_cursor(0.5, cx))),
            );
        if let Some(cursor) = self.cursor {
            bar = bar.child(readout("cursor", time::format_time(femtoseconds(cursor))));
            if let Some(marker) = self.marker {
                let distance = femtoseconds(cursor.abs_diff(marker));
                let mut value = time::format_time(distance);
                if distance > 0 {
                    value = format!("{value} ({})", time::format_frequency(distance));
                }
                bar = bar.child(readout("Δ", value));
            }
        }
        let file = wave.path().file_name().unwrap_or_default().to_string_lossy().into_owned();
        let source = match self.state.read(cx).selected_seed() {
            Some(seed) => format!("seed {seed} · {file}"),
            None => file,
        };
        bar.child(div().flex_1())
            .when(self.is_reading(), |bar| {
                bar.child(div().text_color(theme.accent).child("reading…"))
            })
            .child(div().text_color(theme.muted).child(source))
    }

    fn render_row(&self, index: usize, theme: &EdaTheme, cx: &mut Context<Self>) -> Stateful<Div> {
        let row = &self.rows[index];
        let selected = self.selected == Some(index);
        let hover = theme.hover;
        let line = div()
            .id(index)
            .flex()
            .items_center()
            .h(ROW_HEIGHT)
            .w_full()
            .whitespace_nowrap()
            .hover(move |style| style.bg(hover))
            .when(selected, |line| line.bg(theme.selection));
        match row {
            Row::Scope { path, name, depth, open } => {
                let (path, open) = (path.clone(), *open);
                line.pl(INDENT * *depth as f32 + px(6.))
                    .gap_1()
                    .child(chevron(open, theme.muted))
                    .child(name.clone())
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        this.selected = Some(index);
                        if event.click_count() == 1 {
                            this.set_open(&path, !open, cx);
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            this.open_menu(Some(index), None, event.position, window, cx);
                            cx.stop_propagation();
                        }),
                    )
            }
            Row::Signal(signal) => {
                let wave = self.wave.as_ref().zip(self.cursor);
                let value = wave.and_then(|(wave, cursor)| {
                    wave.value_at(signal.id, cursor, self.radix_of(&signal.path))
                });
                let color = self.color_of(&signal.path).map(|at| theme.signal_color(Some(at)));
                line.font(theme.mono())
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .overflow_hidden()
                            .pl(INDENT * signal.depth as f32 + px(20.))
                            .gap_0p5()
                            .when(signal.pinned, |name| name.text_color(theme.accent))
                            .when_some(color, |name, color| {
                                name.child(
                                    div().flex_none().size(px(8.)).mr_0p5().rounded_sm().bg(color),
                                )
                            })
                            .child(signal.name.clone())
                            .child(div().text_color(theme.muted).child(signal.range.clone())),
                    )
                    .child(
                        value_column(theme)
                            .text_color(value_color(value.as_deref(), theme))
                            .child(value.unwrap_or_default()),
                    )
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        this.selected = Some(index);
                        if event.click_count() == 2 {
                            this.open_declaration(cx);
                        }
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            this.open_menu(Some(index), None, event.position, window, cx);
                            cx.stop_propagation();
                        }),
                    )
            }
        }
    }

    fn render_lanes(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (panel, painter) = (cx.entity(), cx.entity());
        let lanes = canvas(
            move |bounds, window, cx| {
                panel.update(cx, |panel, cx| panel.prepare(bounds, window, cx))
            },
            move |_, frame, window, cx| {
                if let Some(frame) = frame {
                    frame.paint(&painter, window, cx);
                }
            },
        );
        div()
            .id("lanes")
            .flex_1()
            .h_full()
            .min_w_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event, _, cx| this.mouse_down(event, cx)),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, event, _, cx| this.mouse_down(event, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    let row = this.row_at(event.position.y);
                    let time = this.time_or_edge_at(event.position, row);
                    this.open_menu(row, Some(time), event.position, window, cx);
                    cx.stop_propagation();
                }),
            )
            .on_scroll(cx.listener(|this, event, window, cx| this.scroll_wheel(event, window, cx)))
            .child(lanes.size_full())
    }

    fn render_body(&self, theme: &EdaTheme, cx: &mut Context<Self>) -> Div {
        let cursor = self.wave.as_ref().zip(self.cursor).map(|(wave, cursor)| {
            time::format_time(u128::from(cursor) * u128::from(wave.unit_fs()))
        });
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .h(RULER_HEIGHT)
            .border_b_1()
            .border_color(theme.border)
            .text_color(theme.muted)
            .child(div().flex_1().min_w_0().pl_2().child("Signal"))
            .child(
                value_column(theme)
                    .when(cursor.is_some(), |time| time.text_color(theme.cursor))
                    .child(cursor.unwrap_or_else(|| "Value".into())),
            );
        let list = uniform_list(
            "signals",
            self.rows.len(),
            cx.processor(|this, range: Range<usize>, _, cx| {
                let theme = EdaTheme::get(cx).clone();
                range.map(|index| this.render_row(index, &theme, cx)).collect()
            }),
        );
        let divider = div()
            .id("divider")
            .flex_none()
            .w(px(3.))
            .h_full()
            .bg(theme.border)
            .cursor_col_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.drag = Some(Drag::Names);
                    cx.notify();
                }),
            );
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .flex_col()
                    .h_full()
                    .w(self.names_width + VALUE_WIDTH)
                    .max_w(relative(COLUMNS_SHARE))
                    .child(header)
                    .child(list.track_scroll(&self.scroll).flex_1()),
            )
            .child(divider)
            .child(self.render_lanes(cx))
    }

    fn key_context(&self, window: &Window, cx: &App) -> KeyContext {
        let mut context = KeyContext::default();
        context.add(WAVEFORM);
        if !self.filter.focus_handle(cx).is_focused(window) {
            context.add(COMMAND_MODE);
        }
        context
    }
}

fn value_column(theme: &EdaTheme) -> Div {
    div()
        .flex_none()
        .w(VALUE_WIDTH)
        .max_w(relative(VALUE_SHARE))
        .px_1p5()
        .overflow_hidden()
        .whitespace_nowrap()
        .border_l_1()
        .border_color(theme.border)
}

fn value_color(value: Option<&str>, theme: &EdaTheme) -> gpui::Hsla {
    let digits = value.map(|value| value.trim_start_matches("0x").trim_start_matches("0b"));
    match digits {
        Some(digits) if digits.contains(['x', 'X']) => theme.unknown,
        Some(digits) if digits.contains(['z', 'Z']) => theme.high_z,
        _ => theme.text,
    }
}

impl Focusable for WaveformPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for WaveformPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = EdaTheme::get(cx).clone();
        let body = if self.wave.is_some() {
            self.render_body(&theme, cx)
        } else {
            placeholder(self.state.read(cx).without_wave(), &theme)
        };
        div()
            .id("waveform")
            .key_context(self.key_context(window, cx))
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &NextTransition, _, cx| {
                this.step(WaveSource::next_change, cx);
            }))
            .on_action(cx.listener(|this, _: &PreviousTransition, _, cx| {
                this.step(WaveSource::previous_change, cx);
            }))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.zoom_at_cursor(0.5, cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.zoom_at_cursor(2., cx)))
            .on_action(cx.listener(|this, _: &ZoomToFit, _, cx| this.show(0., f64::INFINITY, cx)))
            .on_action(cx.listener(|this, _: &SelectNextRow, _, cx| {
                this.select(this.selected.map_or(0, |row| row + 1), cx);
            }))
            .on_action(cx.listener(|this, _: &SelectPreviousRow, _, cx| {
                this.select(this.selected.map_or(0, |row| row.saturating_sub(1)), cx);
            }))
            .on_action(cx.listener(|this, _: &ExpandRow, _, cx| {
                if let Some(Row::Scope { path, open: false, .. }) = this.selected_row().cloned() {
                    this.set_open(&path, true, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CollapseRow, _, cx| this.collapse(cx)))
            .on_action(cx.listener(|this, _: &CycleRadix, _, cx| {
                if let Some(path) = this.selected_signal().map(|signal| signal.path.clone()) {
                    this.radix.insert(path.clone(), this.radix_of(&path).next());
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &TogglePin, _, cx| this.toggle_pin(cx)))
            .on_action(cx.listener(|this, _: &OpenDeclaration, _, cx| this.open_declaration(cx)))
            .on_action(cx.listener(|this, _: &ShowSchematic, _, cx| this.show_schematic(cx)))
            .on_action(cx.listener(|this, _: &OpenSignalMenu, window, cx| {
                this.open_menu_at_selection(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseSignalMenu, _, cx| {
                if this.menu.is_some() {
                    this.close_menu(cx);
                } else {
                    cx.propagate();
                }
            }))
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.background)
            .text_color(theme.text)
            .text_size(theme.text_size)
            .font_family(theme.ui_font.clone())
            .child(self.render_toolbar(&theme, cx))
            .child(body)
            .children(self.menu.map(|menu| self.render_menu(menu, &theme, cx)))
    }
}

impl WaveformPanel {
    /// Closes the selected scope, or goes to the scope the selected row is in.
    fn collapse(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row().cloned() else {
            return;
        };
        if let Row::Scope { path, open: true, .. } = &row {
            return self.set_open(path, false, cx);
        }
        if let Some((parent, _)) = row.path().rsplit_once('.')
            && let Some(index) = self.rows.iter().position(|row| row.path() == parent)
        {
            self.select(index, cx);
        }
    }
}

/// What one frame draws.
struct Frame {
    /// The ruler and the lanes.
    bounds: Bounds<Pixels>,
    /// The lanes.
    area: Bounds<Pixels>,
    offset: Pixels,
    sampled: Rc<Sampled>,
    /// For each lane.
    radix: Vec<Radix>,
    /// For each lane: the colour of its known values.
    colors: Vec<Hsla>,
    selected: Option<usize>,
    ticks: Vec<(u64, String)>,
    cursor: Option<u64>,
    marker: Option<u64>,
    unit_fs: u64,
    dragging: bool,
    painter: Painter,
    preparation: Duration,
}

impl Frame {
    fn x_of(&self, time: u64) -> Pixels {
        let view = &self.sampled.view;
        let column = view.x_of(time as f64).floor() / f64::from(view.width);
        self.bounds.left() + self.bounds.size.width * column as f32
    }

    fn row_top(&self, row: usize) -> Pixels {
        self.area.top() + self.offset + ROW_HEIGHT * row as f32
    }

    fn paint(self, panel: &Entity<WaveformPanel>, window: &mut Window, cx: &mut App) {
        let started = Instant::now();
        let mask = gpui::ContentMask { bounds: self.bounds };
        window.with_content_mask(Some(mask), |window| {
            window.paint_layer(|window| self.paint_ruler(window, cx));
            let mask = gpui::ContentMask { bounds: self.area };
            window.with_content_mask(Some(mask), |window| {
                window.paint_layer(|window| self.paint_background(window));
                window.paint_layer(|window| self.paint_lanes(window, cx));
            });
            window.paint_layer(|window| self.paint_cursors(window, cx));
        });
        if self.dragging {
            follow_drag(panel, window);
        }
        let duration = self.preparation + started.elapsed();
        panel.update(cx, |panel, _| panel.last_frame = duration);
    }

    /// The time at the top of a cursor and the place it takes, if the cursor is in view.
    fn flag(&self, time: u64) -> Option<(Bounds<Pixels>, String)> {
        let x = self.x_of(time);
        if x < self.bounds.left() || x >= self.bounds.right() {
            return None;
        }
        let label = time::format_time(u128::from(time) * u128::from(self.unit_fs));
        let width = self.painter.text_width(&label) + px(8.);
        // To the left of the line where there is no room on the right.
        let left = if x + width > self.bounds.right() { x - width } else { x };
        let origin = point(left, self.bounds.top() + px(3.));
        Some((Bounds::new(origin, size(width, px(18.))), label))
    }

    fn paint_ruler(&self, window: &mut Window, cx: &mut App) {
        let theme = &self.painter.theme;
        let ruler = Bounds::new(self.bounds.origin, size(self.bounds.size.width, RULER_HEIGHT));
        window.paint_quad(fill(ruler, theme.surface));
        let cursors = [self.marker, self.cursor].into_iter().flatten();
        let flags: Vec<Bounds<Pixels>> =
            cursors.filter_map(|time| Some(self.flag(time)?.0)).collect();
        for (time, label) in &self.ticks {
            let x = self.x_of(*time);
            self.painter.vertical_line(x, ruler, theme.border, window);
            let origin = point(x + px(4.), ruler.top());
            let end = origin.x + self.painter.text_width(label);
            // Half a number would be worse than none.
            if flags.iter().any(|flag| origin.x < flag.right() && end > flag.left()) {
                continue;
            }
            self.painter.text(label.clone().into(), origin, RULER_HEIGHT, theme.muted, window, cx);
        }
    }

    fn paint_background(&self, window: &mut Window) {
        let theme = &self.painter.theme;
        for (time, _) in &self.ticks {
            self.painter.vertical_line(
                self.x_of(*time),
                self.area,
                theme.border.opacity(0.5),
                window,
            );
        }
        if let Some(row) = self.selected {
            let origin = point(self.area.left(), self.row_top(row));
            let row = Bounds::new(origin, size(self.area.size.width, ROW_HEIGHT));
            window.paint_quad(fill(row, theme.selection));
        }
    }

    fn paint_lanes(&self, window: &mut Window, cx: &mut App) {
        let formats = self.radix.iter().zip(&self.colors);
        for ((row, lane), (radix, color)) in self.sampled.lanes.iter().zip(formats) {
            let origin = point(self.area.left(), self.row_top(*row));
            match lane {
                Some(lane) => self.painter.lane(lane, *radix, *color, origin, window, cx),
                None => {
                    let origin = origin + point(px(6.), px(0.));
                    let color = self.painter.theme.muted;
                    self.painter.text("…".into(), origin, ROW_HEIGHT, color, window, cx);
                }
            }
        }
    }

    fn paint_cursors(&self, window: &mut Window, cx: &mut App) {
        let theme = &self.painter.theme;
        for (time, color) in [(self.marker, theme.muted), (self.cursor, theme.cursor)] {
            let Some((time, (flag, label))) = time.and_then(|time| Some((time, self.flag(time)?)))
            else {
                continue;
            };
            self.painter.vertical_line(self.x_of(time), self.bounds, color, window);
            window.paint_quad(fill(flag, color));
            let origin = flag.origin + point(px(4.), px(0.));
            self.painter.text(label.into(), origin, px(18.), theme.background, window, cx);
        }
    }
}

/// While a mouse button is held the mouse may leave the lanes, so the whole window is listened to.
fn follow_drag(panel: &Entity<WaveformPanel>, window: &mut Window) {
    let moved = panel.downgrade();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
        if phase.capture() {
            moved.update(cx, |panel, cx| panel.mouse_move(event, cx)).ok();
        }
    });
    let released = panel.downgrade();
    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
        if phase.capture() {
            released
                .update(cx, |panel, cx| {
                    panel.drag = None;
                    cx.notify();
                })
                .ok();
        }
    });
}
