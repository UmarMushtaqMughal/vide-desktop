//! The logic around one net.

use crate::widgets::{button, placeholder, toggle, toolbar, tooltip};
use crate::{EdaEvent, EdaTheme, EdaWorkspaceState, NetlistState};
use eda_netlist::{Cone, ConeOptions, Layout, Netlist, NodeKind, Rect, Style, layout};
use gpui::{
    App, BorderStyle, Bounds, ContentMask, Context, Div, Entity, FillOptions, FillRule,
    FocusHandle, Focusable, Hsla, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, PathBuilder, PathStyle, Pixels, Point, Render,
    ScrollEvent, SharedString, StatefulInteractiveElement, Styled, Subscription, TextAlign,
    TextRun, Window, canvas, div, fill, point, prelude::FluentBuilder, px, quad, size,
};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

const MARGIN: f32 = 24.;
/// How far the mouse may be from a wire it points at.
const REACH: f32 = 4.;

pub struct SchematicPanel {
    state: Entity<EdaWorkspaceState>,
    focus: FocusHandle,
    /// Hierarchical name, as it was asked for.
    net: Option<String>,
    hops: u32,
    /// `None` until the user decides otherwise than the manifest.
    cross_registers: Option<bool>,
    /// What `drawing` was made from.
    netlist: Option<Arc<Netlist>>,
    drawing: Option<Rc<Drawing>>,
    zoom: f32,
    /// Origin of the drawing, relative to `area`.
    offset: Point<Pixels>,
    /// Show the whole drawing in the next frame, when the size of the panel is known.
    fit: bool,
    hovered: Option<Part>,
    /// The net highlighted by a click.
    active: Option<usize>,
    /// Last position of the mouse while it moves the drawing.
    drag: Option<Point<Pixels>>,
    area: Bounds<Pixels>,
    _subscriptions: Vec<Subscription>,
}

/// A cone and everything about it that does not depend on zoom and position.
struct Drawing {
    cone: Cone,
    layout: Layout,
    /// For each edge the net it belongs to. All edges of a net start at the same node.
    net_of: Vec<usize>,
    /// Net and position of the points where its wire branches.
    junctions: Vec<(usize, (f32, f32))>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Node(usize),
    Net(usize),
}

impl Drawing {
    fn new(cone: Cone, char_width: f32) -> Self {
        let layout = layout(&cone, &Style { char_width, ..Style::default() });
        let mut nets = BTreeMap::new();
        let net_of: Vec<usize> = cone
            .edges
            .iter()
            .map(|edge| {
                let next = nets.len();
                *nets.entry((edge.from, edge.net.clone())).or_insert(next)
            })
            .collect();
        let junctions = junctions(&layout.edges, &net_of);
        Self { cone, layout, net_of, junctions }
    }

    fn part_at(&self, (x, y): (f32, f32), reach: f32) -> Option<Part> {
        if let Some(node) = self.layout.nodes.iter().position(|node| node.contains(x, y)) {
            return Some(Part::Node(node));
        }
        let distance = |points: &Vec<(f32, f32)>| {
            let segments = points.windows(2).map(|pair| distance((x, y), pair[0], pair[1]));
            segments.fold(f32::INFINITY, f32::min)
        };
        let distances = self.layout.edges.iter().map(distance).enumerate();
        let (edge, nearest) = distances.min_by(|a, b| a.1.total_cmp(&b.1))?;
        (nearest <= reach).then(|| Part::Net(self.net_of[edge]))
    }

    /// Name and width of a net, for people.
    fn net_title(&self, net: usize) -> String {
        let edges = self.cone.edges.iter().zip(&self.net_of).filter(|(_, of)| **of == net);
        let width = edges.clone().map(|(edge, _)| edge.width).max().unwrap_or(1);
        let bits = if width == 1 { "1 bit".into() } else { format!("{width} bits") };
        match edges.clone().map(|(edge, _)| edge.net.as_str()).next() {
            Some(name) if !name.is_empty() => format!("{name} ({bits})"),
            _ => format!("unnamed result ({bits})"),
        }
    }

    fn net_name(&self, net: usize) -> Option<&str> {
        let edge = self.net_of.iter().position(|of| *of == net)?;
        Some(self.cone.edges[edge].net.as_str()).filter(|name| !name.is_empty())
    }
}

/// Distance from a point to a horizontal or vertical segment.
fn distance((x, y): (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let nearest_x = x.clamp(a.0.min(b.0), a.0.max(b.0));
    let nearest_y = y.clamp(a.1.min(b.1), a.1.max(b.1));
    (x - nearest_x).hypot(y - nearest_y)
}

/// Corners of one wire that lie in the middle of another wire of the same net.
fn junctions(edges: &[Vec<(f32, f32)>], net_of: &[usize]) -> Vec<(usize, (f32, f32))> {
    let mut found: Vec<(usize, (f32, f32))> = Vec::new();
    for (corners, net) in edges.iter().zip(net_of) {
        let inner = corners.get(1..corners.len().saturating_sub(1)).unwrap_or_default();
        for &corner in inner {
            let splits =
                edges.iter().zip(net_of).filter(|(_, other)| *other == net).any(|(other, _)| {
                    other.windows(2).any(|pair| {
                        let is_end = pair.iter().any(|end| {
                            (end.0 - corner.0).abs() < 0.5 && (end.1 - corner.1).abs() < 0.5
                        });
                        !is_end && distance(corner, pair[0], pair[1]) < 0.5
                    })
                });
            if splits && !found.contains(&(*net, corner)) {
                found.push((*net, corner));
            }
        }
    }
    found
}

impl SchematicPanel {
    pub fn new(state: Entity<EdaWorkspaceState>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |this, _, cx| this.follow_netlist(cx)),
            cx.subscribe(&state, |this, _, event, cx| {
                if let EdaEvent::InspectNet(net) = event {
                    this.net = Some(net.clone());
                    this.draw(cx);
                }
            }),
            cx.observe_global::<EdaTheme>(|this, cx| this.draw(cx)),
        ];
        Self {
            state,
            focus: cx.focus_handle(),
            net: None,
            hops: 1,
            cross_registers: None,
            netlist: None,
            drawing: None,
            zoom: 1.,
            offset: Point::default(),
            fit: false,
            hovered: None,
            active: None,
            drag: None,
            area: Bounds::default(),
            _subscriptions: subscriptions,
        }
    }

    /// The part of the design that is drawn.
    pub fn cone(&self) -> Option<&Cone> {
        Some(&self.drawing.as_ref()?.cone)
    }

    pub fn set_hops(&mut self, hops: u32, cx: &mut Context<Self>) {
        self.hops = hops;
        self.draw(cx);
    }

    fn follow_netlist(&mut self, cx: &mut Context<Self>) {
        let current = match self.state.read(cx).netlist() {
            NetlistState::Ready(netlist) => Some(netlist.clone()),
            _ => None,
        };
        let same = match (&self.netlist, &current) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.netlist = current;
            self.draw(cx);
        }
        cx.notify();
    }

    fn crosses_registers(&self, cx: &App) -> bool {
        let graph = self.state.read(cx).graph();
        let default = graph.is_some_and(|graph| graph.manifest.schematic.cross_registers);
        self.cross_registers.unwrap_or(default)
    }

    fn draw(&mut self, cx: &mut Context<Self>) {
        let graph = self.state.read(cx).graph();
        let options = ConeOptions {
            fan_in: self.hops,
            fan_out: self.hops,
            cross_registers: self.crosses_registers(cx),
            max_nodes: graph.map_or(60, |graph| graph.manifest.schematic.max_nodes),
        };
        let cone = self.netlist.as_ref().zip(self.net.as_ref());
        let cone = cone.and_then(|(netlist, net)| netlist.cone(net, &options));
        let char_width = EdaTheme::get(cx).char_width(cx).as_f32();
        self.drawing = cone.map(|cone| Rc::new(Drawing::new(cone, char_width)));
        self.hovered = None;
        self.active = None;
        self.fit = true;
        cx.notify();
    }

    /// From window to drawing coordinates.
    fn locate(&self, position: Point<Pixels>) -> (f32, f32) {
        let local = position - self.area.origin - self.offset;
        (local.x.as_f32() / self.zoom, local.y.as_f32() / self.zoom)
    }

    fn part_at(&self, position: Point<Pixels>) -> Option<Part> {
        self.drawing.as_ref()?.part_at(self.locate(position), REACH / self.zoom)
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let part = self.part_at(event.position);
        let drawing = self.drawing.clone();
        match (part, drawing) {
            (Some(Part::Node(node)), Some(drawing)) if event.button == MouseButton::Left => {
                self.active = None;
                if event.click_count == 2
                    && let Some(place) = drawing.cone.nodes[node].location.clone()
                {
                    self.state.update(cx, |state, cx| state.open_source(place, cx));
                }
            }
            (Some(Part::Net(net)), Some(drawing)) if event.button == MouseButton::Left => {
                self.active = Some(net);
                if event.click_count == 2
                    && let Some(name) = drawing.net_name(net)
                {
                    self.state.update(cx, |state, cx| state.inspect(name, cx));
                }
            }
            _ => {
                self.active = None;
                self.drag = Some(event.position);
            }
        }
        cx.notify();
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if let Some(last) = self.drag.filter(|_| event.pressed_button.is_some()) {
            self.offset += event.position - last;
            self.drag = Some(event.position);
            cx.notify();
            return;
        }
        self.drag = None;
        let hovered = self.part_at(event.position);
        if self.hovered != hovered {
            self.hovered = hovered;
            cx.notify();
        }
    }

    fn scroll(&mut self, event: &ScrollEvent, window: &Window, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(window.line_height()).y.as_f32();
        let zoom = (self.zoom * 2f32.powf(delta / 240.)).clamp(0.1, 4.);
        // The point under the mouse stays there.
        let (x, y) = self.locate(event.position);
        self.offset = event.position - self.area.origin - point(px(x * zoom), px(y * zoom));
        self.zoom = zoom;
        cx.stop_propagation();
        cx.notify();
    }

    fn prepare(&mut self, area: Bounds<Pixels>, cx: &App) -> Option<Picture> {
        self.area = area;
        let drawing = self.drawing.clone()?;
        if self.fit {
            self.fit = false;
            let (width, height) = (drawing.layout.width, drawing.layout.height);
            let room =
                |panel: Pixels, drawing: f32| (panel.as_f32() - 2. * MARGIN) / drawing.max(1.);
            let zoom = room(area.size.width, width).min(room(area.size.height, height));
            self.zoom = zoom.clamp(0.1, 1.);
            self.offset = point(
                (area.size.width - px(width * self.zoom)) / 2.,
                (area.size.height - px(height * self.zoom)) / 2.,
            );
        }
        Some(Picture {
            drawing,
            area,
            origin: area.origin + self.offset,
            zoom: self.zoom,
            hovered: self.hovered,
            active: self.active,
            theme: EdaTheme::get(cx).clone(),
        })
    }

    fn render_toolbar(&self, theme: &EdaTheme, cx: &mut Context<Self>) -> Div {
        let hops = [(1, "1 hop"), (2, "2 hops")].map(|(hops, label)| {
            toggle(label, label, self.hops == hops, theme)
                .on_click(cx.listener(move |this, _, _, cx| this.set_hops(hops, cx)))
        });
        let crossing = self.crosses_registers(cx);
        let bar = toolbar(theme)
            .children(hops)
            .child(
                toggle("registers", "Cross registers", crossing, theme)
                    .tooltip(tooltip("Follow signals through flip-flops and memories"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.cross_registers = Some(!crossing);
                        this.draw(cx);
                    })),
            )
            .child(button("fit", "Fit", theme).on_click(cx.listener(|this, _, _, cx| {
                this.fit = true;
                cx.notify();
            })))
            .child(div().flex_1());
        let Some(drawing) = &self.drawing else {
            return bar;
        };
        let pointed = match self.hovered {
            Some(Part::Net(net)) => Some(drawing.net_title(net)),
            Some(Part::Node(node)) => {
                let place = drawing.cone.nodes[node].location.as_ref();
                place.map(|place| {
                    let name = place.file.rsplit('/').next().unwrap_or(&place.file);
                    format!("{name}:{}", place.line)
                })
            }
            None => self.active.map(|net| drawing.net_title(net)),
        };
        let merged = drawing.cone.merged;
        bar.when(merged > 0, |bar| {
            let note = format!("{merged} cells in groups");
            bar.child(div().text_color(theme.warning).child(note))
        })
        .child(
            div()
                .font(theme.mono())
                .text_color(if pointed.is_some() { theme.text } else { theme.muted })
                .child(pointed.unwrap_or_else(|| drawing.cone.net.clone())),
        )
    }

    /// Why there is nothing to draw.
    fn explanation(&self, cx: &App) -> String {
        let Some(net) = &self.net else {
            return "Put the cursor on a signal in the source and click Schematic,\n\
                    or select one in the waveform and press S."
                .into();
        };
        match self.state.read(cx).netlist() {
            NetlistState::Extracting => "Reading the design…".into(),
            NetlistState::Failed(error) => error.clone(),
            NetlistState::Absent => "No design has been read yet.".into(),
            NetlistState::Ready(_) => format!(
                "{net} is not in the netlist. It contains what is synthesised from sources.rtl, \
                 without signals of the testbench and without logic that has no effect."
            ),
        }
    }
}

impl Focusable for SchematicPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SchematicPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = EdaTheme::get(cx).clone();
        let body = if self.drawing.is_some() {
            let panel = cx.entity();
            let drawn = cx.entity();
            let drawing = canvas(
                move |bounds, _, cx| panel.update(cx, |panel, cx| panel.prepare(bounds, cx)),
                move |_, picture: Option<Picture>, window, cx| {
                    if let Some(picture) = picture {
                        picture.paint(window, cx);
                    }
                    follow_mouse(&drawn, window);
                },
            );
            div()
                .id("drawing")
                .flex_1()
                .min_h_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event, _, cx| this.mouse_down(event, cx)),
                )
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(|this, event, _, cx| this.mouse_down(event, cx)),
                )
                .on_mouse_move(cx.listener(|this, event, _, cx| this.mouse_move(event, cx)))
                .on_scroll(cx.listener(|this, event, window, cx| this.scroll(event, window, cx)))
                .child(drawing.size_full())
                .into_any_element()
        } else {
            placeholder(self.explanation(cx), &theme).into_any_element()
        };
        div()
            .id("schematic")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.background)
            .text_color(theme.text)
            .text_size(theme.text_size)
            .font_family(theme.ui_font.clone())
            .child(self.render_toolbar(&theme, cx))
            .child(body)
    }
}

/// The button can be released anywhere in the window.
fn follow_mouse(panel: &Entity<SchematicPanel>, window: &mut Window) {
    let panel = panel.downgrade();
    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
        if phase.capture() {
            panel.update(cx, |panel, _| panel.drag = None).ok();
        }
    });
}

/// What one frame draws.
struct Picture {
    drawing: Rc<Drawing>,
    area: Bounds<Pixels>,
    origin: Point<Pixels>,
    zoom: f32,
    hovered: Option<Part>,
    active: Option<usize>,
    theme: EdaTheme,
}

impl Picture {
    fn at(&self, (x, y): (f32, f32)) -> Point<Pixels> {
        self.origin + point(px(x * self.zoom), px(y * self.zoom))
    }

    fn paint(&self, window: &mut Window, cx: &mut App) {
        window.with_content_mask(Some(ContentMask { bounds: self.area }), |window| {
            // Highlighted wires on top of the others.
            for emphasised in [false, true] {
                window.paint_layer(|window| self.paint_wires(emphasised, window));
            }
            window.paint_layer(|window| {
                for (node, bounds) in self.drawing.layout.nodes.iter().enumerate() {
                    self.paint_node(node, bounds, window, cx);
                }
            });
        });
    }

    fn is_emphasised(&self, net: usize) -> bool {
        self.active == Some(net) || self.hovered == Some(Part::Net(net))
    }

    fn paint_wires(&self, emphasised: bool, window: &mut Window) {
        let Drawing { cone, layout, net_of, junctions } = &*self.drawing;
        let color_of = |net: usize| {
            let selected =
                cone.edges.iter().zip(net_of).any(|(edge, of)| *of == net && edge.selected);
            match (self.is_emphasised(net), selected) {
                (true, _) => self.theme.cursor,
                (false, true) => self.theme.accent,
                (false, false) => self.theme.muted,
            }
        };
        for ((edge, corners), net) in cone.edges.iter().zip(&layout.edges).zip(net_of) {
            if self.is_emphasised(*net) != emphasised {
                continue;
            }
            // Buses are thicker than single wires.
            let width = if edge.width > 1 { 2. } else { 1. } + if emphasised { 1. } else { 0. };
            let color = color_of(*net);
            for pair in corners.windows(2) {
                window.paint_quad(fill(self.wire(pair[0], pair[1], width), color));
            }
            if let [.., before, end] = corners[..] {
                self.paint_arrow(before, end, color, window);
            }
        }
        for (net, corner) in junctions {
            if self.is_emphasised(*net) == emphasised {
                let radius = px((3. * self.zoom).max(2.));
                let dot = Bounds::from_corners(
                    self.at(*corner) - point(radius, radius),
                    self.at(*corner) + point(radius, radius),
                );
                window.paint_quad(fill(dot, color_of(*net)).corner_radii(radius));
            }
        }
    }

    fn wire(&self, from: (f32, f32), to: (f32, f32), width: f32) -> Bounds<Pixels> {
        let (from, to) = (self.at(from), self.at(to));
        let half = px(width / 2.);
        Bounds::from_corners(
            point(from.x.min(to.x) - half, from.y.min(to.y) - half),
            point(from.x.max(to.x) + half, from.y.max(to.y) + half),
        )
    }

    fn paint_arrow(&self, before: (f32, f32), end: (f32, f32), color: Hsla, window: &mut Window) {
        let tip = self.at(end);
        let (length, half) = (px(6. * self.zoom), px(3.5 * self.zoom));
        // The last piece is horizontal; feedback can arrive from the right.
        let back = if before.0 <= end.0 { -length } else { length };
        let mut path = PathBuilder::fill()
            .with_style(PathStyle::Fill(FillOptions { fill_rule: FillRule::NonZero }));
        path.add_polygon(&[tip, tip + point(back, -half), tip + point(back, half)], true);
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }

    fn paint_node(&self, index: usize, bounds: &Rect, window: &mut Window, cx: &mut App) {
        let theme = &self.theme;
        let node = &self.drawing.cone.nodes[index];
        let color = match node.kind {
            NodeKind::Input | NodeKind::Output => theme.success,
            NodeKind::Register => theme.accent,
            NodeKind::Memory => theme.warning,
            NodeKind::Logic | NodeKind::BlackBox | NodeKind::Group => theme.muted,
        };
        let corner = self.at((bounds.x, bounds.y));
        let extent = size(px(bounds.width * self.zoom), px(bounds.height * self.zoom));
        let body = Bounds::new(corner, extent);
        let radius = match node.kind {
            NodeKind::Input | NodeKind::Output => extent.height / 2.,
            _ => px(3. * self.zoom),
        };
        let style = match node.kind {
            NodeKind::BlackBox => BorderStyle::Dashed,
            _ => BorderStyle::Solid,
        };
        let outline =
            |body: Bounds<Pixels>| quad(body, radius, theme.surface, px(1.), color, style);
        if node.kind == NodeKind::Group {
            // A second sheet behind the first.
            let shift = px(4. * self.zoom);
            window.paint_quad(outline(Bounds::new(corner + point(shift, shift), extent)));
        }
        window.paint_quad(outline(body));
        if self.hovered == Some(Part::Node(index)) {
            window.paint_quad(fill(body, theme.selection).corner_radii(radius));
        }
        if node.kind == NodeKind::Register {
            self.paint_clock_input(body, color, window);
        }
        let line_height = px(Style::default().line_height * self.zoom);
        let lines = [(&node.title, theme.text), (&node.detail, theme.muted)];
        let lines = lines.into_iter().filter(|(text, _)| !text.is_empty());
        let count = lines.clone().count() as f32;
        let mut top = body.center().y - line_height * count / 2.;
        for (text, color) in lines {
            self.paint_text(
                text,
                point(body.left(), top),
                extent.width,
                line_height,
                color,
                window,
                cx,
            );
            top += line_height;
        }
    }

    /// The triangle that marks an edge-triggered cell. It fits into the space beside the text.
    fn paint_clock_input(&self, body: Bounds<Pixels>, color: Hsla, window: &mut Window) {
        let corner = body.bottom_left();
        let place = |x: f32, y: f32| corner + point(px(x * self.zoom), px(-y * self.zoom));
        let mut path = PathBuilder::stroke(px(1.));
        path.move_to(place(0., 14.));
        path.line_to(place(6., 9.));
        path.line_to(place(0., 4.));
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }

    #[expect(clippy::too_many_arguments, reason = "position, extent and style of one line")]
    fn paint_text(
        &self,
        text: &str,
        origin: Point<Pixels>,
        width: Pixels,
        line_height: Pixels,
        color: Hsla,
        window: &mut Window,
        cx: &mut App,
    ) {
        let text_size = self.theme.text_size * self.zoom;
        if text_size < px(4.) {
            return;
        }
        let text: SharedString = text.to_owned().into();
        let run = TextRun {
            len: text.len(),
            font: self.theme.mono(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = window.text_system().shape_line(text, text_size, &[run], None);
        line.paint(origin, line_height, TextAlign::Center, Some(width), window, cx).ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wires_of_one_net_meet_in_a_junction() {
        // A trunk that goes on to the right, and a branch that leaves it downwards.
        let trunk = vec![(0., 0.), (40., 0.)];
        let branch = vec![(0., 0.), (20., 0.), (20., 30.), (40., 30.)];
        let edges = [trunk, branch];
        assert_eq!(junctions(&edges, &[0, 0]), [(0, (20., 0.))]);
        assert_eq!(junctions(&edges, &[0, 1]), [], "different nets only cross");
    }

    #[test]
    fn distance_to_a_segment() {
        assert_eq!(distance((5., 3.), (0., 0.), (10., 0.)), 3.);
        assert_eq!(distance((13., 4.), (0., 0.), (10., 0.)), 5.);
        assert_eq!(distance((2., 5.), (0., 9.), (0., 1.)), 2.);
    }
}
