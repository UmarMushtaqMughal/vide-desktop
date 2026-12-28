use eda_netlist::{Cone, ConeOptions, Layout, Netlist, NodeKind, Style, layout};
use serde_json::{Value, json};
use std::collections::HashMap;

/// Builds Yosys JSON from a short description.
#[derive(Default)]
struct Circuit {
    wires: HashMap<String, u32>,
    ports: serde_json::Map<String, Value>,
    cells: serde_json::Map<String, Value>,
}

impl Circuit {
    fn wire(&mut self, name: &str) -> u32 {
        let next = self.wires.len() as u32 + 2;
        *self.wires.entry(name.into()).or_insert(next)
    }

    fn port(&mut self, name: &str, direction: &str) -> &mut Self {
        let bit = self.wire(name);
        self.ports.insert(name.into(), json!({"direction": direction, "bits": [bit]}));
        self
    }

    fn cell(&mut self, kind: &str, inputs: &[(&str, &str)], output: &str) -> &mut Self {
        let mut directions = serde_json::Map::new();
        let mut connections = serde_json::Map::new();
        for (pin, net) in inputs {
            directions.insert((*pin).into(), json!("input"));
            connections.insert((*pin).into(), json!([self.wire(net)]));
        }
        let pin = if kind.contains("dff") { "Q" } else { "Y" };
        directions.insert(pin.into(), json!("output"));
        connections.insert(pin.into(), json!([self.wire(output)]));
        let line = self.cells.len() + 1;
        self.cells.insert(
            format!("$c{line:05}"),
            json!({"hide_name": 1, "type": kind, "attributes": {"src": format!("d.sv:{line}.1-{line}.9")},
                   "port_directions": directions, "connections": connections}),
        );
        self
    }

    fn netlist(&self) -> Netlist {
        let nets: serde_json::Map<String, Value> = self
            .wires
            .iter()
            .map(|(name, bit)| {
                (
                    name.clone(),
                    json!({"hide_name": 0, "bits": [bit], "attributes": {"src": "d.sv:1.1"}}),
                )
            })
            .collect();
        let design = json!({"modules": {"top": {"attributes": {"top": "1"}, "ports": self.ports,
                                                "cells": self.cells, "netnames": nets}}});
        Netlist::parse(design.to_string().as_bytes(), str::to_owned).unwrap()
    }
}

/// a, b -> and -> x -> not -> y -> dff -> q -> or(q, c) -> z -> xor(z, a) -> w -> port
fn pipeline() -> Netlist {
    let mut circuit = Circuit::default();
    for input in ["a", "b", "c", "clk"] {
        circuit.port(input, "input");
    }
    circuit
        .port("w", "output")
        .cell("$and", &[("A", "a"), ("B", "b")], "x")
        .cell("$not", &[("A", "x")], "y")
        .cell("$dff", &[("CLK", "clk"), ("D", "y")], "q")
        .cell("$or", &[("A", "q"), ("B", "c")], "z")
        .cell("$xor", &[("A", "z"), ("B", "a")], "w");
    circuit.netlist()
}

fn titles(cone: &Cone) -> Vec<(&str, i32)> {
    let mut titles: Vec<_> =
        cone.nodes.iter().map(|node| (node.title.as_str(), node.distance)).collect();
    titles.sort_by_key(|(title, distance)| (*distance, *title));
    titles
}

fn options(fan_in: u32, fan_out: u32, cross_registers: bool) -> ConeOptions {
    ConeOptions { fan_in, fan_out, cross_registers, ..ConeOptions::default() }
}

#[test]
fn hops_are_counted_in_cells_on_both_sides() {
    let netlist = pipeline();
    let cone = netlist.cone("y", &options(1, 1, false)).unwrap();
    assert_eq!(titles(&cone), [("~", -1), ("q", 1)]);
    let cone = netlist.cone("y", &options(2, 1, false)).unwrap();
    assert_eq!(titles(&cone), [("&", -2), ("~", -1), ("q", 1)]);
}

#[test]
fn registers_end_the_search_unless_crossed() {
    let netlist = pipeline();
    let stopped = netlist.cone("z", &options(3, 0, false)).unwrap();
    assert_eq!(titles(&stopped), [("c", -2), ("q", -2), ("|", -1)]);
    let crossed = netlist.cone("z", &options(3, 0, true)).unwrap();
    assert!(titles(&crossed).contains(&("~", -3)), "{:?}", titles(&crossed));
    assert!(!titles(&crossed).iter().any(|(title, _)| *title == "clk"), "the clock is not data");
}

#[test]
fn asking_for_the_clock_shows_its_registers() {
    let cone = pipeline().cone("clk", &options(1, 1, false)).unwrap();
    assert_eq!(titles(&cone), [("clk", -1), ("q", 1)]);
    assert!(cone.edges.iter().all(|edge| edge.selected));
}

#[test]
fn a_path_from_the_testbench_finds_the_net() {
    let mut circuit = Circuit::default();
    circuit.port("a", "input").cell("$not", &[("A", "a")], "u_core.busy");
    let netlist = circuit.netlist();
    assert_eq!(netlist.resolve("tb_top.dut.u_core.busy"), Some("u_core.busy"));
    assert_eq!(netlist.resolve("tb_top.dut.a[3]"), Some("a"));
    assert_eq!(netlist.resolve("tb_top.dut.nothing"), None);
    assert_eq!(netlist.declaration("dut.a").unwrap().to_string(), "d.sv:1:1");
}

#[test]
fn a_counter_has_one_feedback_edge_and_does_not_hang() {
    let mut circuit = Circuit::default();
    circuit.port("clk", "input").cell("$add", &[("A", "n")], "next").cell(
        "$dff",
        &[("CLK", "clk"), ("D", "next")],
        "n",
    );
    let cone = circuit.netlist().cone("n", &options(4, 4, true)).unwrap();
    assert_eq!(cone.nodes.len(), 2, "{:?}", titles(&cone));
    assert_eq!(cone.edges.len(), 2);
    check(&cone, &layout(&cone, &Style::default()));
}

/// One net with `loads` cells, spread over ten instances.
fn wide(loads: usize) -> Netlist {
    let mut circuit = Circuit::default();
    circuit.port("en", "input");
    for load in 0..loads {
        let output = format!("u_lane{}.out{load}", load % 10);
        circuit.cell("$not", &[("A", "en")], &output);
        circuit.cell("$and", &[("A", &output)], &format!("deep{load}"));
    }
    circuit.netlist()
}

#[test]
fn a_large_cone_is_merged_by_instance_first() {
    let netlist = wide(200);
    let cone = netlist.cone("en", &options(2, 1, false)).unwrap();
    assert!(cone.nodes.len() <= 60, "{}", cone.nodes.len());
    let groups: Vec<_> = cone.nodes.iter().filter(|node| node.kind == NodeKind::Group).collect();
    assert!(groups.iter().any(|node| node.title.starts_with("u_lane")), "{groups:?}");
    let drawn: usize = cone.nodes.iter().map(|node| node.members).sum();
    assert_eq!(drawn, 201, "every cell is accounted for");
    for limit in [1, 2, 3, 7, 30] {
        let options = ConeOptions { max_nodes: limit, ..options(2, 2, false) };
        let cone = netlist.cone("en", &options).unwrap();
        // One node per distance is the coarsest drawing: the driver and two hops of loads.
        assert!(cone.nodes.len() <= limit.max(3), "{limit}: {}", cone.nodes.len());
        check(&cone, &layout(&cone, &Style::default()));
    }
}

/// What must hold for every drawing.
fn check(cone: &Cone, drawing: &Layout) {
    assert_eq!((drawing.nodes.len(), drawing.edges.len()), (cone.nodes.len(), cone.edges.len()));
    for (at, a) in drawing.nodes.iter().enumerate() {
        assert!(a.x >= 0.0 && a.y >= 0.0 && a.right() <= drawing.width + 0.01, "{a:?}");
        assert!(a.bottom() <= drawing.height + 0.01, "{a:?} {}", drawing.height);
        for b in &drawing.nodes[at + 1..] {
            let apart =
                a.right() <= b.x || b.right() <= a.x || a.bottom() <= b.y || b.bottom() <= a.y;
            assert!(apart, "{a:?} overlaps {b:?}");
        }
    }
    for (edge, points) in cone.edges.iter().zip(&drawing.edges) {
        let (from, to) = (drawing.nodes[edge.from], drawing.nodes[edge.to]);
        let (first, last) = (points[0], points[points.len() - 1]);
        assert!(
            (first.0 - from.right()).abs() < 0.01 && from.contains(first.0, first.1),
            "{first:?} {from:?}"
        );
        assert!((last.0 - to.x).abs() < 0.01 && to.contains(last.0, last.1), "{last:?} {to:?}");
        for pair in points.windows(2) {
            let straight = pair[0].0 == pair[1].0 || pair[0].1 == pair[1].1;
            assert!(straight, "a diagonal segment: {pair:?}");
        }
    }
}

#[test]
fn random_circuits_are_laid_out_without_overlap() {
    let mut state = 11u64;
    let mut random = move |limit: usize| {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (state >> 33) as usize % limit
    };
    for round in 0..60 {
        let mut circuit = Circuit::default();
        circuit.port("clk", "input").port("n0", "input").port("n1", "input");
        let cells = 3 + random(70);
        for cell in 0..cells {
            let output = format!("n{}", cell + 2);
            let (a, b) = (format!("n{}", random(cells + 2)), format!("n{}", random(cells + 2)));
            if random(4) == 0 {
                circuit.cell("$dff", &[("CLK", "clk"), ("D", &a)], &output);
            } else {
                circuit.cell("$and", &[("A", &a), ("B", &b)], &output);
            }
        }
        let netlist = circuit.netlist();
        let net = format!("n{}", random(cells) + 2);
        let cone = netlist.cone(&net, &options(4, 4, round % 2 == 0)).unwrap();
        assert!(cone.nodes.len() <= 60);
        let drawing = layout(&cone, &Style::default());
        check(&cone, &drawing);
        assert_eq!(drawing, layout(&cone, &Style::default()), "the drawing must be repeatable");
    }
}
