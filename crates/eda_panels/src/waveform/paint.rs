//! Draws sampled lanes.
//!
//! A lane has at most one run per pixel column, but forty lanes of two thousand columns are still
//! many shapes. Neighbouring edges therefore become one filled block, and only the slanted ends of
//! bus values, where they are wide enough to be seen, are drawn as paths.

use crate::EdaTheme;
use eda_wave::{Lane, Radix, Run, Shape};
use gpui::{
    App, Bounds, FillOptions, FillRule, Font, Hsla, PathBuilder, PathStyle, Pixels, Point,
    SharedString, TextAlign, TextRun, Window, fill, pattern_slash, point, px, size,
};

pub(super) const ROW_HEIGHT: Pixels = px(24.);
/// Space above and below a lane.
const INSET: Pixels = px(5.);
/// Horizontal extent of the slanted end of a bus value.
const SLANT: f32 = 3.;
/// A bus value narrower than this is drawn as a box.
const NARROW: f32 = 8.;
/// Room a label needs besides its own width.
const LABEL_MARGIN: Pixels = px(8.);

pub(super) struct Painter {
    pub theme: EdaTheme,
    font: Font,
    char_width: Pixels,
    /// Device pixels per logical pixel. Columns are device pixels.
    scale: f32,
    /// Thickness of a line: a whole number of device pixels, so that lines stay sharp.
    line: Pixels,
}

impl Painter {
    pub(super) fn new(theme: EdaTheme, window: &Window, cx: &App) -> Self {
        let scale = window.scale_factor();
        let char_width = theme.char_width(cx);
        let font = theme.mono();
        Self { theme, font, char_width, scale, line: px(scale.round().max(1.) / scale) }
    }

    fn color(&self, shape: Shape) -> Hsla {
        match shape {
            Shape::Unknown => self.theme.unknown,
            Shape::HighZ => self.theme.high_z,
            _ => self.theme.signal,
        }
    }

    /// `origin` is the top left corner of the lane.
    pub(super) fn lane(
        &self,
        lane: &Lane,
        radix: Radix,
        signal: Hsla,
        origin: Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let mut pen = Pen {
            painter: self,
            signal,
            origin,
            high: origin.y + INSET,
            low: origin.y + ROW_HEIGHT - INSET,
            wall: None,
            ends: Vec::new(),
            window,
        };
        for (at, run) in lane.runs.iter().enumerate() {
            let next = lane.runs.get(at + 1);
            let to = next.map_or(lane.width, |next| next.x);
            if lane.one_bit {
                pen.one_bit(run, to);
            } else {
                pen.bus(run, to, next.is_some());
            }
        }
        pen.finish();
        if !lane.one_bit {
            self.labels(lane, radix, origin, window, cx);
        }
    }

    fn labels(
        &self,
        lane: &Lane,
        radix: Radix,
        origin: Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        // Formatting a value costs more than comparing two numbers, and no label is shorter.
        let shortest = self.char_width * 3. + LABEL_MARGIN;
        for (at, run) in lane.runs.iter().enumerate() {
            let width = px((lane.end_of(at) - run.x) as f32 / self.scale);
            if width < shortest {
                continue;
            }
            let Some(label) = lane.label(run, radix) else {
                continue;
            };
            let label_width = self.char_width * label.chars().count() as f32;
            if width <= label_width + LABEL_MARGIN {
                continue;
            }
            let left = origin.x + px(run.x as f32 / self.scale) + LABEL_MARGIN / 2. + px(1.);
            let color = match run.shape {
                Shape::Unknown | Shape::HighZ => self.color(run.shape),
                _ => self.theme.text,
            };
            self.text(label.into(), point(left, origin.y), ROW_HEIGHT, color, window, cx);
        }
    }

    pub(super) fn text(
        &self,
        text: SharedString,
        origin: Point<Pixels>,
        line_height: Pixels,
        color: Hsla,
        window: &mut Window,
        cx: &mut App,
    ) {
        let run = TextRun {
            len: text.len(),
            font: self.font.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = window.text_system().shape_line(text, self.theme.text_size, &[run], None);
        // Only fails when a glyph cannot be rasterised, and then the rest is still readable.
        line.paint(origin, line_height, TextAlign::Left, None, window, cx).ok();
    }

    pub(super) fn text_width(&self, text: &str) -> Pixels {
        self.char_width * text.chars().count() as f32
    }

    pub(super) fn vertical_line(
        &self,
        x: Pixels,
        area: Bounds<Pixels>,
        color: Hsla,
        window: &mut Window,
    ) {
        let line = Bounds::new(point(x, area.top()), size(self.line, area.size.height));
        window.paint_quad(fill(line, color));
    }
}

struct Pen<'a> {
    painter: &'a Painter,
    /// The colour of known values in this lane.
    signal: Hsla,
    origin: Point<Pixels>,
    high: Pixels,
    low: Pixels,
    /// Columns with edges, not yet drawn, and their colour.
    wall: Option<(u32, u32, Hsla)>,
    /// Slanted ends: column of the tip, whether it opens to the right, and the colour.
    ends: Vec<(u32, bool, Hsla)>,
    window: &'a mut Window,
}

impl Pen<'_> {
    fn color(&self, shape: Shape) -> Hsla {
        match shape {
            Shape::Unknown | Shape::HighZ => self.painter.color(shape),
            _ => self.signal,
        }
    }

    fn x(&self, column: u32) -> Pixels {
        self.origin.x + px(column as f32 / self.painter.scale)
    }

    fn box_between(&self, from: Pixels, to: Pixels) -> Bounds<Pixels> {
        let height = self.low + self.painter.line - self.high;
        Bounds::new(point(from, self.high), size(to - from, height))
    }

    fn horizontal(&mut self, from: Pixels, to: Pixels, y: Pixels, color: Hsla) {
        let line = Bounds::new(point(from, y), size(to - from, self.painter.line));
        self.window.paint_quad(fill(line, color));
    }

    fn edge(&mut self, column: u32, color: Hsla) {
        self.wall = match self.wall {
            Some((from, to, same)) if to == column && same == color => Some((from, to + 1, same)),
            _ => {
                self.flush();
                Some((column, column + 1, color))
            }
        };
    }

    fn flush(&mut self) {
        if let Some((from, to, color)) = self.wall.take() {
            let width = (self.x(to) - self.x(from)).max(self.painter.line);
            let from = self.x(from);
            let block = self.box_between(from, from + width);
            self.window.paint_quad(fill(block, color));
        }
    }

    fn one_bit(&mut self, run: &Run, to: u32) {
        let color = self.color(run.shape);
        let is_edge = run.edges > 0 && run.x > 0 && run.shape != Shape::Dense;
        if is_edge {
            self.edge(run.x, color);
            if to == run.x + 1 && run.shape != Shape::Unknown {
                return;
            }
        }
        let (left, right) = (self.x(run.x), self.x(to));
        match run.shape {
            Shape::Absent | Shape::Event => {}
            Shape::Low => self.horizontal(left, right, self.low, color),
            Shape::High => self.horizontal(left, right, self.high, color),
            Shape::HighZ => self.horizontal(left, right, (self.low + self.high) / 2., color),
            Shape::Unknown | Shape::Bus => self.outlined_box(left, right, color),
            Shape::Dense => self.dense(left, right),
        }
    }

    fn outlined_box(&mut self, left: Pixels, right: Pixels, color: Hsla) {
        let body = self.box_between(left, right);
        self.window.paint_quad(fill(body, color.opacity(0.25)));
        self.horizontal(left, right, self.high, color);
        self.horizontal(left, right, self.low, color);
    }

    fn dense(&mut self, left: Pixels, right: Pixels) {
        let color = self.signal;
        let body = self.box_between(left, right);
        self.window.paint_quad(fill(body, color.opacity(0.35)));
        self.window.paint_quad(fill(body, pattern_slash(color, 1., 4.)));
    }

    fn bus(&mut self, run: &Run, to: u32, ends_with_edge: bool) {
        let color = self.color(run.shape);
        let (left, right) = (self.x(run.x), self.x(to));
        let begins_with_edge = run.edges > 0 && run.x > 0;
        match run.shape {
            Shape::Absent | Shape::Event => return,
            Shape::Dense => return self.dense(left, right),
            Shape::HighZ => {
                return self.horizontal(left, right, (self.low + self.high) / 2., color);
            }
            _ => {}
        }
        if right - left < px(NARROW) {
            if begins_with_edge {
                self.edge(run.x, color);
            }
            if to > run.x + 1 {
                self.horizontal(left, right, self.high, color);
                self.horizontal(left, right, self.low, color);
            }
            return;
        }
        let (mut from, mut until) = (left, right);
        if begins_with_edge {
            self.ends.push((run.x, true, color));
            from += px(SLANT);
        }
        if ends_with_edge {
            self.ends.push((to, false, color));
            until -= px(SLANT);
        }
        if run.shape == Shape::Unknown {
            let body = self.box_between(from, until);
            self.window.paint_quad(fill(body, color.opacity(0.25)));
        }
        self.horizontal(from, until, self.high, color);
        self.horizontal(from, until, self.low, color);
    }

    fn finish(mut self) {
        self.flush();
        let ends = std::mem::take(&mut self.ends);
        for color in [self.signal, self.painter.theme.unknown] {
            let mut path = PathBuilder::fill()
                .with_style(PathStyle::Fill(FillOptions { fill_rule: FillRule::NonZero }));
            let mut is_empty = true;
            for (column, opens_right, _) in ends.iter().filter(|end| end.2 == color) {
                path.add_polygon(&self.end(*column, *opens_right), true);
                is_empty = false;
            }
            if !is_empty && let Ok(path) = path.build() {
                self.window.paint_path(path, color);
            }
        }
    }

    /// The outline of `<` or `>`, as thick as the horizontal lines it joins.
    fn end(&self, column: u32, opens_right: bool) -> [Point<Pixels>; 6] {
        let line = self.painter.line;
        let (top, bottom) = (self.high, self.low + line);
        let half = (bottom - top) / 2.;
        let slant = if opens_right { px(SLANT) } else { px(-SLANT) };
        // Measured horizontally, a slanted line is thicker than across.
        let thickness = line * (SLANT * SLANT + half.as_f32().powi(2)).sqrt() / half.as_f32();
        let thickness = if opens_right { thickness } else { -thickness };
        let tip = self.x(column);
        [
            point(tip + slant, top),
            point(tip, top + half),
            point(tip + slant, bottom),
            point(tip + slant + thickness, bottom),
            point(tip + thickness, top + half),
            point(tip + slant + thickness, top),
        ]
    }
}
