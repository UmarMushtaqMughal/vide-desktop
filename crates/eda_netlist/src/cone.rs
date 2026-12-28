//! The cells within a few hops of one net.

use crate::graph::{Cell, Direction, Netlist, Pin, Terminal, Wire, readable};
use eda_core::Location;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConeOptions {
    /// Cells to follow towards the drivers.
    pub fan_in: u32,
    /// Cells to follow towards the loads.
    pub fan_out: u32,
    /// Continue through registers and memories instead of stopping there.
    pub cross_registers: bool,
    /// Never return more nodes than this; surplus siblings are merged into groups.
    pub max_nodes: usize,
}

impl Default for ConeOptions {
    fn default() -> Self {
        Self { fan_in: 2, fan_out: 2, cross_registers: false, max_nodes: 60 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum NodeKind {
    Input,
    Output,
    Logic,
    Register,
    Memory,
    /// A module without source.
    BlackBox,
    /// Several cells merged to keep the drawing readable.
    Group,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub kind: NodeKind,
    pub title: String,
    pub detail: String,
    pub location: Option<Location>,
    /// Negative towards the drivers, positive towards the loads.
    pub distance: i32,
    /// Cells this node stands for.
    pub members: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    /// Empty for an unnamed intermediate result.
    pub net: String,
    pub width: u32,
    /// Belongs to the selected net.
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cone {
    pub net: String,
    pub width: u32,
    pub declaration: Option<Location>,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    /// Cells that were merged into groups.
    pub merged: usize,
}

/// Which group a terminal at some distance goes into. `None` leaves it as it is.
type Rule = fn(&Netlist, Terminal, i32) -> Option<Key>;

impl Netlist {
    /// Breadth-first search around the net `path` refers to, see [`Netlist::resolve`].
    pub fn cone(&self, path: &str, options: &ConeOptions) -> Option<Cone> {
        let name = self.resolve(path)?.to_owned();
        let net = self.net(&name)?;
        let focus: Vec<Wire> =
            Pin { name: String::new(), direction: Direction::Input, bits: net.bits.clone() }
                .wires()
                .collect();

        let mut search = Search {
            netlist: self,
            focus: focus.iter().copied().collect(),
            options,
            distance: BTreeMap::new(),
        };
        search.walk(&focus, Side::Drivers);
        search.walk(&focus, Side::Loads);
        let found = search.distance;

        let grouping = self.group(&found, options.max_nodes);
        let (nodes, edges) = self.draw(&found, &grouping, &focus);
        Some(Cone {
            net: readable(&name),
            width: net.bits.len() as u32,
            declaration: net.location.clone(),
            merged: nodes
                .iter()
                .filter(|node| node.kind == NodeKind::Group)
                .map(|n| n.members)
                .sum(),
            nodes,
            edges,
        })
    }

    /// Assigns every terminal the key of the node that represents it.
    fn group(&self, found: &BTreeMap<Terminal, i32>, limit: usize) -> BTreeMap<Terminal, Key> {
        let limit = limit.max(1);
        let mut keys: BTreeMap<Terminal, Key> =
            found.keys().map(|&terminal| (terminal, Key::Single(terminal))).collect();
        // From fine to coarse. The last rule leaves at most one node per distance and direction.
        let rules: [Rule; 4] = [
            |netlist, terminal, distance| {
                Some(Key::Instance(distance, netlist.instance_of(terminal)?))
            },
            |netlist, terminal, distance| {
                Some(Key::Statement(distance, netlist.statement_of(terminal)?))
            },
            |netlist, terminal, distance| Some(Key::Kind(distance, netlist.kind(terminal))),
            |_, _, distance| Some(Key::Distance(distance)),
        ];
        let mut count = keys.len();
        for rule in rules {
            if count <= limit {
                break;
            }
            let mut siblings: BTreeMap<Key, Vec<Terminal>> = BTreeMap::new();
            for (&terminal, &distance) in found {
                if let Some(key) = rule(self, terminal, distance) {
                    siblings.entry(key).or_default().push(terminal);
                }
            }
            let mut siblings: Vec<_> = siblings.into_iter().collect();
            siblings.sort_by_key(|(_, members)| std::cmp::Reverse(members.len()));
            for (key, members) in siblings {
                let before: FxHashSet<Key> =
                    members.iter().map(|terminal| keys[terminal].clone()).collect();
                if count <= limit {
                    break;
                }
                if before.len() < 2 {
                    continue;
                }
                // Another member may already sit in a finer group shared with other terminals, so
                // the whole finer group moves.
                for own in keys.values_mut() {
                    if before.contains(own) {
                        *own = key.clone();
                    }
                }
                count = count + 1 - before.len();
            }
        }
        keys
    }

    fn instance_of(&self, terminal: Terminal) -> Option<String> {
        let Terminal::Cell(at) = terminal else {
            return None;
        };
        let cell = &self.cells[at as usize];
        self.scope(outputs(cell).next()?).map(str::to_owned)
    }

    fn statement_of(&self, terminal: Terminal) -> Option<(String, u32)> {
        let Terminal::Cell(at) = terminal else {
            return None;
        };
        let location = self.cells[at as usize].location.as_ref()?;
        Some((location.file.clone(), location.line))
    }

    fn kind(&self, terminal: Terminal) -> NodeKind {
        match terminal {
            Terminal::Port(at) => match self.ports[at as usize].pin.direction {
                Direction::Input => NodeKind::Input,
                _ => NodeKind::Output,
            },
            Terminal::Cell(at) => {
                let cell = &self.cells[at as usize];
                if cell.is_memory() {
                    NodeKind::Memory
                } else if cell.is_sequential() {
                    NodeKind::Register
                } else if cell.kind.starts_with('$') {
                    NodeKind::Logic
                } else {
                    NodeKind::BlackBox
                }
            }
        }
    }

    fn draw(
        &self,
        found: &BTreeMap<Terminal, i32>,
        keys: &BTreeMap<Terminal, Key>,
        focus: &[Wire],
    ) -> (Vec<Node>, Vec<Edge>) {
        let mut index: BTreeMap<&Key, usize> = BTreeMap::new();
        let mut nodes: Vec<Node> = Vec::new();
        // Left to right, so the drawing does not depend on hash order.
        let mut order: Vec<_> =
            found.iter().map(|(terminal, distance)| (*distance, *terminal)).collect();
        order.sort_unstable();
        for (distance, terminal) in order {
            let key = &keys[&terminal];
            match index.get(key) {
                Some(&at) => nodes[at].members += 1,
                None => {
                    index.insert(key, nodes.len());
                    nodes.push(self.node(terminal, distance, key));
                }
            }
        }
        for node in nodes.iter_mut().filter(|node| node.kind == NodeKind::Group) {
            node.detail = format!("{} cells", node.members);
        }

        // One edge per pair of nodes and source net, however many bits it has.
        let mut wires: BTreeMap<(usize, usize, u32), Vec<Wire>> = BTreeMap::new();
        let focus: FxHashSet<Wire> = focus.iter().copied().collect();
        for &terminal in found.keys() {
            let to = index[&keys[&terminal]];
            for (group, pin) in self.inputs(terminal, &focus).enumerate() {
                for wire in pin.wires() {
                    for driver in self.drivers.get(&wire).into_iter().flatten() {
                        if let Some(key) = keys.get(driver)
                            && (index[key] != to || keys[&terminal] == Key::Single(terminal))
                        {
                            // Pins of a group are not told apart.
                            let pin =
                                if nodes[to].kind == NodeKind::Group { 0 } else { group as u32 };
                            wires.entry((index[key], to, pin)).or_default().push(wire);
                        }
                    }
                }
            }
        }
        let edges = wires
            .into_iter()
            .map(|((from, to, _), mut wires)| {
                wires.dedup();
                Edge {
                    from,
                    to,
                    net: self.describe(&wires).unwrap_or_default(),
                    width: wires.len() as u32,
                    selected: wires.iter().any(|wire| focus.contains(wire)),
                }
            })
            .collect();
        (nodes, edges)
    }

    /// Input pins worth drawing. Clock and reset only when they are what was asked for.
    fn inputs(&self, terminal: Terminal, focus: &FxHashSet<Wire>) -> impl Iterator<Item = &Pin> {
        let pins: &[Pin] = match terminal {
            Terminal::Port(at) => std::slice::from_ref(&self.ports[at as usize].pin),
            Terminal::Cell(at) => &self.cells[at as usize].pins,
        };
        let listens = move |pin: &&Pin| match terminal {
            Terminal::Port(_) => pin.direction != Direction::Input,
            Terminal::Cell(_) => pin.direction != Direction::Output,
        };
        let wanted: Vec<&Pin> = pins
            .iter()
            .filter(listens)
            .filter(|pin| {
                pin.wires().any(|wire| focus.contains(&wire) || !self.control.contains(&wire))
            })
            .collect();
        wanted.into_iter()
    }

    fn node(&self, terminal: Terminal, distance: i32, key: &Key) -> Node {
        let kind = self.kind(terminal);
        let mut node = Node {
            kind,
            title: String::new(),
            detail: String::new(),
            location: None,
            distance,
            members: 1,
        };
        match terminal {
            Terminal::Port(at) => {
                let pin = &self.ports[at as usize].pin;
                node.title = pin.name.clone();
                node.detail = match kind {
                    NodeKind::Input => "input".into(),
                    _ => "output".into(),
                };
                node.location = self.net(&pin.name).and_then(|net| net.location.clone());
            }
            Terminal::Cell(at) => {
                let cell = &self.cells[at as usize];
                (node.title, node.detail) = self.caption(cell, kind);
                node.location = cell.location.clone();
            }
        }
        if let Some(title) = key.title() {
            node.kind = NodeKind::Group;
            node.title = title;
        }
        node
    }

    fn caption(&self, cell: &Cell, kind: NodeKind) -> (String, String) {
        let output: Vec<Wire> = outputs(cell).collect();
        let result = self.describe(&output);
        match kind {
            NodeKind::Register => {
                let clock = cell.pin("CLK").map(|pin| pin.wires().collect::<Vec<_>>());
                let clock = clock.and_then(|wires| self.describe(&wires));
                let detail = match clock {
                    Some(clock) => format!("register @{clock}"),
                    None => "latch".into(),
                };
                (result.unwrap_or_else(|| "register".into()), detail)
            }
            NodeKind::Memory => {
                let access = if cell.kind.contains("rd") { "memory read" } else { "memory write" };
                (result.unwrap_or_else(|| "memory".into()), access.into())
            }
            NodeKind::BlackBox => (readable(&cell.kind), "no source".into()),
            _ => {
                let mut title = operator(&cell.kind).to_owned();
                let constant = |name| cell.pin(name).and_then(Pin::constant);
                if cell.kind != "$mux" && cell.kind != "$pmux" {
                    match (constant("A"), constant("B")) {
                        (None, Some(value)) => title = format!("{title} {value}"),
                        (Some(value), None) => title = format!("{value} {title}"),
                        _ => {}
                    }
                }
                (title, result.unwrap_or_default())
            }
        }
    }
}

fn outputs(cell: &Cell) -> impl Iterator<Item = Wire> + '_ {
    cell.pins.iter().filter(|pin| pin.direction != Direction::Input).flat_map(Pin::wires)
}

fn operator(kind: &str) -> &str {
    match kind {
        "$add" => "+",
        "$sub" | "$neg" => "-",
        "$mul" => "*",
        "$div" | "$divfloor" => "/",
        "$mod" | "$modfloor" => "%",
        "$and" | "$reduce_and" => "&",
        "$or" | "$reduce_or" | "$reduce_bool" => "|",
        "$xor" | "$reduce_xor" => "^",
        "$xnor" | "$reduce_xnor" => "~^",
        "$not" => "~",
        "$logic_and" => "&&",
        "$logic_or" => "||",
        "$logic_not" => "!",
        "$eq" | "$eqx" => "==",
        "$ne" | "$nex" => "!=",
        "$lt" => "<",
        "$le" => "<=",
        "$gt" => ">",
        "$ge" => ">=",
        "$shl" | "$sshl" => "<<",
        "$shr" | "$shift" | "$shiftx" => ">>",
        "$sshr" => ">>>",
        "$mux" | "$pmux" | "$bmux" => "mux",
        other => other.trim_start_matches('$'),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Key {
    Single(Terminal),
    Instance(i32, String),
    Statement(i32, (String, u32)),
    Kind(i32, NodeKind),
    Distance(i32),
}

impl Key {
    fn title(&self) -> Option<String> {
        Some(match self {
            Self::Single(_) => return None,
            Self::Instance(_, scope) => scope.clone(),
            Self::Statement(_, (file, line)) => {
                format!("{}:{line}", file.rsplit('/').next().unwrap_or(file))
            }
            Self::Kind(_, kind) => match kind {
                NodeKind::Input => "inputs".into(),
                NodeKind::Output => "outputs".into(),
                NodeKind::Register => "registers".into(),
                NodeKind::Memory => "memories".into(),
                NodeKind::BlackBox => "black boxes".into(),
                NodeKind::Logic | NodeKind::Group => "logic".into(),
            },
            Self::Distance(distance) if *distance < 0 => "drivers".into(),
            Self::Distance(_) => "loads".into(),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Drivers,
    Loads,
}

struct Search<'a> {
    netlist: &'a Netlist,
    focus: FxHashSet<Wire>,
    options: &'a ConeOptions,
    distance: BTreeMap<Terminal, i32>,
}

impl Search<'_> {
    fn walk(&mut self, start: &[Wire], side: Side) {
        let netlist = self.netlist;
        let (map, limit, sign): (&FxHashMap<Wire, Vec<Terminal>>, _, _) = match side {
            Side::Drivers => (&netlist.drivers, self.options.fan_in, -1),
            Side::Loads => (&netlist.loads, self.options.fan_out, 1),
        };
        let mut frontier = start.to_vec();
        let mut seen: FxHashSet<Wire> = frontier.iter().copied().collect();
        // A cell on a feedback path is found from both sides and keeps the first distance.
        let mut visited: FxHashSet<Terminal> = FxHashSet::default();
        for hop in 1..=limit as i32 {
            let mut next = Vec::new();
            for wire in std::mem::take(&mut frontier) {
                for &terminal in map.get(&wire).into_iter().flatten() {
                    if !visited.insert(terminal) {
                        continue;
                    }
                    self.distance.entry(terminal).or_insert(sign * hop);
                    let Terminal::Cell(at) = terminal else {
                        continue;
                    };
                    let cell = &netlist.cells[at as usize];
                    if cell.is_sequential() && !self.options.cross_registers {
                        continue;
                    }
                    let wanted = match side {
                        Side::Drivers => Direction::Input,
                        Side::Loads => Direction::Output,
                    };
                    for pin in cell.pins.iter().filter(|pin| pin.direction == wanted) {
                        // Following a clock or reset would reach every register of the design.
                        next.extend(pin.wires().filter(|wire| {
                            !netlist.control.contains(wire) || self.focus.contains(wire)
                        }));
                    }
                }
            }
            next.retain(|wire| seen.insert(*wire));
            frontier = next;
        }
    }
}
