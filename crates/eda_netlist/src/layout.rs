//! Arranges a cone in columns from left to right (Sugiyama's method, without external tools).
//!
//! 1. Edges that would close a cycle are set aside; they are feedback and run below the drawing.
//! 2. Every node gets the longest-path layer, so all other edges point to the right.
//! 3. An edge across several layers gets a bend point in each, which reserves room for it.
//! 4. The order within layers is improved by barycentre sweeps, keeping the best one seen.
//! 5. Vertical positions minimise the squared distance to the neighbours without overlap.
//! 6. Edges are drawn with right angles, each net on a track of its own between two layers.

use crate::cone::Cone;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    pub char_width: f32,
    pub line_height: f32,
    pub padding: f32,
    /// Smallest vertical distance between two nodes.
    pub node_gap: f32,
    /// Vertical distance between two wires entering the same node. Nodes with many inputs grow.
    pub pin_gap: f32,
    /// Free space beside a node before the first track.
    pub layer_gap: f32,
    /// Distance between two vertical wires.
    pub track_gap: f32,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            char_width: 7.4,
            line_height: 16.0,
            padding: 10.0,
            node_gap: 18.0,
            pin_gap: 9.0,
            layer_gap: 22.0,
            track_gap: 9.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        (self.x..=self.right()).contains(&x) && (self.y..=self.bottom()).contains(&y)
    }
}

/// Positions for the nodes and edges of a cone, in the same order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub nodes: Vec<Rect>,
    /// Corner points from the driver to the load.
    pub edges: Vec<Vec<(f32, f32)>>,
    pub width: f32,
    pub height: f32,
}

/// A node, or the bend of a long edge.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Item {
    Node(usize),
    /// Net (index of the driver and net) passing through a layer.
    Bend(usize, usize),
}

pub fn layout(cone: &Cone, style: &Style) -> Layout {
    let count = cone.nodes.len();
    if count == 0 {
        return Layout::default();
    }
    let pairs: Vec<(usize, usize)> = cone.edges.iter().map(|edge| (edge.from, edge.to)).collect();
    let feedback = feedback_edges(count, &pairs);
    let layer = layers(count, &pairs, &feedback);
    let layer_count = layer.iter().max().map_or(1, |last| last + 1);

    // Edges of the same net from the same driver share one path as far as possible.
    let mut nets: BTreeMap<(usize, &str), usize> = BTreeMap::new();
    let net_of: Vec<usize> = cone
        .edges
        .iter()
        .enumerate()
        .map(|(at, edge)| {
            let next = nets.len();
            // Unnamed nets are only the same when they come from the same edge.
            if edge.net.is_empty() {
                usize::MAX - at
            } else {
                *nets.entry((edge.from, edge.net.as_str())).or_insert(next)
            }
        })
        .collect();

    let mut columns: Vec<Vec<Item>> = vec![Vec::new(); layer_count];
    for (node, &at) in layer.iter().enumerate() {
        columns[at].push(Item::Node(node));
    }
    // Per edge the items it passes, driver first.
    let mut paths: Vec<Vec<Item>> = Vec::with_capacity(cone.edges.len());
    for (at, &(from, to)) in pairs.iter().enumerate() {
        let mut path = vec![Item::Node(from)];
        if !feedback[at] {
            let between = columns.iter_mut().enumerate().take(layer[to]).skip(layer[from] + 1);
            for (number, column) in between {
                let bend = Item::Bend(net_of[at], number);
                if !column.contains(&bend) {
                    column.push(bend);
                }
                path.push(bend);
            }
        }
        path.push(Item::Node(to));
        paths.push(path);
    }
    let mut links: Vec<(Item, Item)> = paths
        .iter()
        .zip(&feedback)
        .filter(|(_, feedback)| !**feedback)
        .flat_map(|(path, _)| path.windows(2).map(|pair| (pair[0], pair[1])))
        .collect();
    links.sort_unstable();
    links.dedup();

    let columns = order(columns, &links);
    let mut inputs = vec![0; count];
    for &(_, to) in &pairs {
        inputs[to] += 1;
    }
    let size = |item: &Item| match item {
        Item::Node(node) => {
            let pins = (inputs[*node] + 1) as f32 * style.pin_gap;
            let node = &cone.nodes[*node];
            let characters = node.title.chars().count().max(node.detail.chars().count());
            let lines = if node.detail.is_empty() { 1.0 } else { 2.0 };
            let width = characters as f32 * style.char_width + 2.0 * style.padding;
            (width.max(44.0), (lines * style.line_height + style.padding).max(pins))
        }
        Item::Bend(..) => (0.0, 0.0),
    };
    let centers = vertical(&columns, &links, &size, style);

    Router {
        cone,
        style,
        columns: &columns,
        centers: &centers,
        paths: &paths,
        feedback: &feedback,
        net_of: &net_of,
    }
    .route(size)
}

/// Marks the edges whose removal leaves no cycle.
fn feedback_edges(count: usize, edges: &[(usize, usize)]) -> Vec<bool> {
    #[derive(Clone, Copy, PartialEq)]
    enum State {
        New,
        Open,
        Done,
    }
    let mut outgoing: Vec<Vec<usize>> = vec![Vec::new(); count];
    for (at, &(from, _)) in edges.iter().enumerate() {
        outgoing[from].push(at);
    }
    let mut state = vec![State::New; count];
    let mut feedback = vec![false; edges.len()];
    // Nodes are sorted from drivers to loads, so starting in order keeps the main flow forward.
    for root in 0..count {
        if state[root] != State::New {
            continue;
        }
        state[root] = State::Open;
        let mut stack = vec![(root, 0)];
        while let Some((node, next)) = stack.last_mut() {
            let Some(&edge) = outgoing[*node].get(*next) else {
                state[*node] = State::Done;
                stack.pop();
                continue;
            };
            *next += 1;
            let to = edges[edge].1;
            match state[to] {
                State::New => {
                    state[to] = State::Open;
                    stack.push((to, 0));
                }
                State::Open => feedback[edge] = true,
                State::Done => {}
            }
        }
    }
    feedback
}

/// Longest path from the left. Nodes without drivers then move right, next to what they feed.
fn layers(count: usize, edges: &[(usize, usize)], feedback: &[bool]) -> Vec<usize> {
    let forward: Vec<(usize, usize)> = edges
        .iter()
        .zip(feedback)
        .filter(|(_, feedback)| !**feedback)
        .map(|(edge, _)| *edge)
        .collect();
    let mut layer = vec![0; count];
    // At most `count` rounds, since the longest path has fewer edges than there are nodes.
    for _ in 0..count {
        let mut changed = false;
        for &(from, to) in &forward {
            if layer[to] <= layer[from] {
                layer[to] = layer[from] + 1;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    for node in 0..count {
        if !forward.iter().any(|edge| edge.1 == node)
            && let Some(first) =
                forward.iter().filter(|edge| edge.0 == node).map(|e| layer[e.1]).min()
        {
            layer[node] = first - 1;
        }
    }
    layer
}

fn positions(columns: &[Vec<Item>]) -> BTreeMap<Item, usize> {
    columns
        .iter()
        .flat_map(|column| column.iter().enumerate().map(|(at, item)| (*item, at)))
        .collect()
}

fn crossings(columns: &[Vec<Item>], links: &[(Item, Item)]) -> usize {
    let at = positions(columns);
    let mut total = 0;
    for column in columns {
        let ends: Vec<(usize, usize)> = links
            .iter()
            .filter(|link| column.contains(&link.0))
            .map(|link| (at[&link.0], at[&link.1]))
            .collect();
        for (first, a) in ends.iter().enumerate() {
            total += ends[first + 1..]
                .iter()
                .filter(|b| (a.0 < b.0 && a.1 > b.1) || (a.0 > b.0 && a.1 < b.1))
                .count();
        }
    }
    total
}

fn order(mut columns: Vec<Vec<Item>>, links: &[(Item, Item)]) -> Vec<Vec<Item>> {
    const SWEEPS: usize = 16;
    let mut best = (crossings(&columns, links), columns.clone());
    for sweep in 0..SWEEPS {
        let to_the_right = sweep % 2 == 0;
        let last = columns.len();
        let layers: Vec<usize> = if to_the_right {
            (1..last).collect()
        } else {
            (0..last.saturating_sub(1)).rev().collect()
        };
        for layer in layers {
            let at = positions(&columns);
            let center = |item: &Item| {
                let neighbours: Vec<usize> = links
                    .iter()
                    .filter_map(|(from, to)| match to_the_right {
                        true => (to == item).then(|| at[from]),
                        false => (from == item).then(|| at[to]),
                    })
                    .collect();
                // Items without neighbours on that side stay where they are.
                if neighbours.is_empty() {
                    at[item] as f64
                } else {
                    neighbours.iter().sum::<usize>() as f64 / neighbours.len() as f64
                }
            };
            let mut keyed: Vec<(f64, Item)> =
                columns[layer].iter().map(|item| (center(item), *item)).collect();
            keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
            columns[layer] = keyed.into_iter().map(|(_, item)| item).collect();
        }
        let count = crossings(&columns, links);
        if count < best.0 {
            best = (count, columns.clone());
        }
    }
    best.1
}

/// Vertical centre of every item.
fn vertical(
    columns: &[Vec<Item>],
    links: &[(Item, Item)],
    size: &impl Fn(&Item) -> (f32, f32),
    style: &Style,
) -> BTreeMap<Item, f32> {
    let distance = |above: &Item, below: &Item| {
        let gap = match (above, below) {
            (Item::Bend(..), Item::Bend(..)) => style.track_gap,
            _ => style.node_gap,
        };
        size(above).1 / 2.0 + gap + size(below).1 / 2.0
    };
    let mut centers = BTreeMap::new();
    for column in columns {
        let mut y = 0.0;
        for (at, item) in column.iter().enumerate() {
            if at > 0 {
                y += distance(&column[at - 1], item);
            }
            centers.insert(*item, y);
        }
    }
    for round in 0..24 {
        let forward = round % 2 == 0;
        let layers: Vec<usize> =
            if forward { (0..columns.len()).collect() } else { (0..columns.len()).rev().collect() };
        for layer in layers {
            let column = &columns[layer];
            let wanted: Vec<f32> = column
                .iter()
                .map(|item| {
                    let neighbours: Vec<f32> = links
                        .iter()
                        .filter_map(|(from, to)| {
                            if to == item {
                                Some(centers[from])
                            } else {
                                (from == item).then(|| centers[to])
                            }
                        })
                        .collect();
                    if neighbours.is_empty() {
                        centers[item]
                    } else {
                        neighbours.iter().sum::<f32>() / neighbours.len() as f32
                    }
                })
                .collect();
            let gaps: Vec<f32> =
                column.windows(2).map(|pair| distance(&pair[0], &pair[1])).collect();
            for (item, y) in column.iter().zip(spread(&wanted, &gaps)) {
                centers.insert(*item, y);
            }
        }
    }
    centers
}

/// The positions closest to `wanted` (least squares) that keep at least `gaps` between neighbours.
///
/// Subtracting the accumulated gaps turns the spacing into "not decreasing", which pooling adjacent
/// violators solves exactly.
fn spread(wanted: &[f32], gaps: &[f32]) -> Vec<f32> {
    let mut offsets = vec![0.0; wanted.len()];
    for at in 1..wanted.len() {
        offsets[at] = offsets[at - 1] + gaps[at - 1];
    }
    // Mean and number of members of each pool.
    let mut pools: Vec<(f32, usize)> = Vec::new();
    for (value, offset) in wanted.iter().zip(&offsets) {
        pools.push((value - offset, 1));
        while let [.., above, below] = pools.as_slice()
            && above.0 > below.0
        {
            let members = above.1 + below.1;
            let mean = (above.0 * above.1 as f32 + below.0 * below.1 as f32) / members as f32;
            pools.truncate(pools.len() - 2);
            pools.push((mean, members));
        }
    }
    let levels = pools.into_iter().flat_map(|(mean, members)| std::iter::repeat_n(mean, members));
    levels.zip(offsets).map(|(level, offset)| level + offset).collect()
}

struct Router<'a> {
    cone: &'a Cone,
    style: &'a Style,
    columns: &'a [Vec<Item>],
    centers: &'a BTreeMap<Item, f32>,
    paths: &'a [Vec<Item>],
    feedback: &'a [bool],
    net_of: &'a [usize],
}

impl Router<'_> {
    fn route(&self, size: impl Fn(&Item) -> (f32, f32)) -> Layout {
        let layer_of: BTreeMap<Item, usize> = self
            .columns
            .iter()
            .enumerate()
            .flat_map(|(layer, column)| column.iter().map(move |item| (*item, layer)))
            .collect();
        let entry = self.entry_points(&size);

        // Tracks between two layers, one per net and side. Channel `n` lies left of layer `n`.
        let mut tracks: Vec<BTreeMap<(usize, bool), (f32, f32)>> =
            vec![BTreeMap::new(); self.columns.len() + 1];
        for (edge, path) in self.paths.iter().enumerate() {
            if self.feedback[edge] {
                // Leaves in the channel right of the driver, returns in the one left of the load.
                let (from, to) = (path[0], path[path.len() - 1]);
                tracks[layer_of[&from] + 1].insert((self.net_of[edge], true), (f32::MAX, 0.0));
                tracks[layer_of[&to]].insert((usize::MAX / 2 - edge, true), (f32::MIN, 0.0));
                continue;
            }
            for pair in path.windows(2) {
                let start = self.centers[&pair[0]];
                let end = entry.get(&(edge, pair[1])).copied().unwrap_or(self.centers[&pair[1]]);
                let channel = &mut tracks[layer_of[&pair[1]]];
                channel
                    .entry((self.net_of[edge], false))
                    .and_modify(|span| span.1 += end - start)
                    .or_insert((start, end - start));
            }
        }
        let tracks: Vec<BTreeMap<(usize, bool), usize>> =
            tracks.into_iter().map(assign_tracks).collect();

        let mut nodes = vec![Rect::default(); self.cone.nodes.len()];
        let mut channel_x = Vec::with_capacity(tracks.len());
        let mut x = 0.0;
        for (layer, column) in self.columns.iter().enumerate() {
            channel_x.push(x + self.style.layer_gap);
            x += self.channel_width(&tracks[layer], layer == 0);
            let width = column.iter().map(|item| size(item).0).fold(0.0, f32::max);
            for item in column {
                if let Item::Node(node) = item {
                    let (own_width, height) = size(item);
                    let y = self.centers[item] - height / 2.0;
                    // Drivers end and loads begin at the channel, whatever their width.
                    nodes[*node] =
                        Rect { x: x + (width - own_width) / 2.0, y, width: own_width, height };
                }
            }
            x += width;
        }
        channel_x.push(x + self.style.layer_gap);
        x += self.channel_width(&tracks[self.columns.len()], true);

        let bottom = nodes.iter().map(Rect::bottom).fold(f32::MIN, f32::max);
        let lowest_bend = self.centers.values().copied().fold(bottom, f32::max);
        let mut lane = lowest_bend + self.style.node_gap;
        let mut edges = Vec::with_capacity(self.paths.len());
        for (edge, path) in self.paths.iter().enumerate() {
            let track = |channel: usize, key| {
                channel_x[channel] + tracks[channel][&key] as f32 * self.style.track_gap
            };
            let (Item::Node(from), Item::Node(to)) = (path[0], path[path.len() - 1]) else {
                unreachable!("a path begins and ends at a node");
            };
            let start_y = self.centers[&path[0]];
            let end_y = entry[&(edge, path[path.len() - 1])];
            let mut points = vec![(nodes[from].right(), start_y)];
            // Height of the wire where it was last drawn.
            let mut y = start_y;
            if self.feedback[edge] {
                let out = track(layer_of[&path[0]] + 1, (self.net_of[edge], true));
                let back = track(layer_of[&path[path.len() - 1]], (usize::MAX / 2 - edge, true));
                points.extend([(out, y), (out, lane), (back, lane), (back, end_y)]);
                lane += self.style.track_gap;
                y = end_y;
            } else {
                for item in &path[1..] {
                    let next =
                        if *item == path[path.len() - 1] { end_y } else { self.centers[item] };
                    // A step too small to see is left out, and the wire stays level.
                    if (next - y).abs() > 0.5 {
                        let bend_x = track(layer_of[item], (self.net_of[edge], false));
                        points.extend([(bend_x, y), (bend_x, next)]);
                        y = next;
                    }
                }
            }
            points.push((nodes[to].x, y));
            edges.push(points);
        }

        // Move everything into the positive quadrant.
        let top = nodes
            .iter()
            .map(|node| node.y)
            .chain(edges.iter().flatten().map(|p| p.1))
            .fold(f32::MAX, f32::min);
        nodes.iter_mut().for_each(|node| node.y -= top);
        edges.iter_mut().flatten().for_each(|point| point.1 -= top);
        let height = nodes
            .iter()
            .map(Rect::bottom)
            .chain(edges.iter().flatten().map(|p| p.1))
            .fold(0.0, f32::max);
        Layout { nodes, edges, width: x, height }
    }

    fn channel_width<K: Ord>(&self, tracks: &BTreeMap<K, usize>, outermost: bool) -> f32 {
        if tracks.is_empty() && outermost {
            return 0.0;
        }
        2.0 * self.style.layer_gap + tracks.len().saturating_sub(1) as f32 * self.style.track_gap
    }

    /// Where each edge enters its load: spread along the left side, in the order of the drivers.
    fn entry_points(&self, size: &impl Fn(&Item) -> (f32, f32)) -> BTreeMap<(usize, Item), f32> {
        let mut arriving: BTreeMap<Item, Vec<(f32, usize)>> = BTreeMap::new();
        for (edge, path) in self.paths.iter().enumerate() {
            let load = path[path.len() - 1];
            // Feedback arrives from below.
            let from =
                if self.feedback[edge] { f32::MAX } else { self.centers[&path[path.len() - 2]] };
            arriving.entry(load).or_default().push((from, edge));
        }
        let mut entry = BTreeMap::new();
        for (load, mut edges) in arriving {
            edges.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            let height = size(&load).1;
            let step = height / (edges.len() + 1) as f32;
            for (at, (_, edge)) in edges.iter().enumerate() {
                let y = self.centers[&load] - height / 2.0 + step * (at + 1) as f32;
                entry.insert((*edge, load), y);
            }
        }
        entry
    }
}

/// Orders the vertical wires of one channel so that few of them cross: of two nets going down the
/// upper one turns further right, of two going up the lower one.
fn assign_tracks(spans: BTreeMap<(usize, bool), (f32, f32)>) -> BTreeMap<(usize, bool), usize> {
    let mut order: Vec<_> = spans.into_iter().collect();
    order.sort_by(|(_, a), (_, b)| {
        let (down_a, down_b) = (a.1 >= 0.0, b.1 >= 0.0);
        down_a.cmp(&down_b).then(if down_a { b.0.total_cmp(&a.0) } else { a.0.total_cmp(&b.0) })
    });
    order.into_iter().enumerate().map(|(track, (key, _))| (key, track)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spreading_keeps_order_gaps_and_the_mean() {
        let wanted = [10.0, 9.0, 0.0, 50.0];
        let placed = spread(&wanted, &[5.0, 5.0, 5.0]);
        for pair in placed.windows(2) {
            assert!(pair[1] - pair[0] >= 5.0 - 1e-3, "{placed:?}");
        }
        assert_eq!(placed[3], 50.0);
        let mean = |values: &[f32]| values.iter().sum::<f32>() / values.len() as f32;
        assert!((mean(&placed[..3]) - mean(&wanted[..3])).abs() < 1e-3, "{placed:?}");
        assert_eq!(spread(&[0.0, 100.0], &[5.0]), [0.0, 100.0]);
    }

    #[test]
    fn removing_feedback_edges_leaves_no_cycle() {
        let edges = [(0, 1), (1, 2), (2, 0), (2, 3), (3, 3), (3, 1)];
        let feedback = feedback_edges(4, &edges);
        assert_eq!(feedback, [false, false, true, false, true, true]);
        let layer = layers(4, &edges, &feedback);
        for (&(from, to), feedback) in edges.iter().zip(&feedback) {
            assert!(*feedback || layer[from] < layer[to]);
        }
    }
}
