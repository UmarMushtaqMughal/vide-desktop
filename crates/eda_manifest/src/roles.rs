//! Which files a design needs, and which of them are the design under test.

use crate::Role;
use crate::facts::{FileFacts, UnitKind};
use std::collections::{BTreeMap, HashMap};

/// The units of a set of files and what each file needs.
#[derive(Clone, Debug, Default)]
pub(crate) struct Hierarchy {
    /// Of two units with one name, the first counts, as in Verilator.
    units: BTreeMap<String, (usize, UnitKind)>,
    /// For each file, the files it refers to and what it finds there.
    needs: Vec<Vec<(usize, UnitKind)>>,
    /// Files that declare something nobody refers to by a name known here.
    is_always_needed: Vec<bool>,
}

impl Hierarchy {
    /// `files` has the facts of each source, followed by those of its headers. `with_uvm`: tests
    /// are started by name, so packages with UVM classes are always needed.
    pub fn new(files: &[Vec<&FileFacts>], with_uvm: bool) -> Self {
        let mut units = BTreeMap::new();
        let mut by_key = HashMap::new();
        for (at, facts) in files.iter().enumerate() {
            for unit in facts.iter().flat_map(|facts| &facts.units) {
                units.entry(unit.name.clone()).or_insert((at, unit.kind));
                by_key.entry(FileFacts::key(&unit.name)).or_insert((at, unit.kind));
            }
        }
        let needs_of = |file: usize, facts: &FileFacts| -> Vec<(usize, UnitKind)> {
            let found = facts.names().iter().filter_map(|name| Some((name, by_key.get(name)?)));
            let is_needed = |(name, (at, kind)): &(&u32, &(usize, UnitKind))| {
                let is_design = matches!(kind, UnitKind::Module { .. } | UnitKind::Program);
                *at != file && (!is_design || facts.instantiates(**name))
            };
            found.filter(is_needed).map(|(_, unit)| *unit).collect()
        };
        let needs = files.iter().enumerate().map(|(file, facts)| {
            let mut needs: Vec<_> = facts.iter().flat_map(|facts| needs_of(file, facts)).collect();
            needs.sort_unstable_by_key(|(file, _)| *file);
            needs.dedup();
            needs
        });
        let is_always_needed = |facts: &Vec<&FileFacts>| {
            facts.iter().all(|facts| facts.units.is_empty())
                || facts[0].is_loose
                || (with_uvm && facts.iter().any(|facts| facts.imports_uvm))
        };
        Self {
            needs: needs.collect(),
            is_always_needed: files.iter().map(is_always_needed).collect(),
            units,
        }
    }

    pub fn units(&self) -> impl Iterator<Item = (&str, usize)> {
        self.units.iter().map(|(name, (file, _))| (name.as_str(), *file))
    }

    pub fn file_of(&self, unit: &str) -> Option<usize> {
        self.units.get(unit).map(|unit| unit.0)
    }

    /// The first module or interface of a file.
    pub fn top_of(&self, file: usize) -> Option<&str> {
        let is_top = |kind| matches!(kind, UnitKind::Module { .. } | UnitKind::Interface);
        let mut units = self.units.iter().filter(|(_, (at, kind))| *at == file && is_top(*kind));
        units.next().map(|(name, _)| name.as_str())
    }

    /// Whether the simulation top drives itself. A design with ports has to be driven from outside.
    pub fn drives_itself(&self, top: &str) -> bool {
        self.units.get(top).is_some_and(|(_, kind)| *kind != UnitKind::Module { has_ports: true })
    }

    /// What the simulation top needs is compiled. Of that, what the design under test needs is
    /// RTL and the rest is testbench. The design is `schematic_top`, or else the largest module
    /// with ports below the simulation top.
    pub fn roles(&self, top: &str, schematic_top: Option<&str>) -> Vec<Role> {
        let Some(top_file) = self.file_of(top) else {
            return vec![Role::Rtl; self.needs.len()];
        };
        let always = (0..self.needs.len()).filter(|file| self.is_always_needed[*file]);
        let used = self.needed_by(always.chain([top_file]));
        let size = |needed: &Vec<bool>| needed.iter().filter(|needed| **needed).count();
        let design = match schematic_top.and_then(|name| self.file_of(name)) {
            Some(file) => Some(self.needed_by([file])),
            None if !self.drives_itself(top) => Some(used.clone()),
            // Of equally large ones, the first.
            None => self
                .designs_below(top_file)
                .into_iter()
                .map(|file| self.needed_by([file]))
                .reduce(|best, other| if size(&other) > size(&best) { other } else { best }),
        };
        let is_design = |file: usize| design.as_ref().is_some_and(|design| design[file]);
        let role = |(file, is_used): (usize, bool)| match (is_design(file), is_used) {
            (true, _) => Role::Rtl,
            (false, true) => Role::Tb,
            (false, false) => Role::Unused,
        };
        used.into_iter().enumerate().map(role).collect()
    }

    /// Files with modules a testbench can drive. A module without ports is a part of the testbench,
    /// such as a harness, and what it contains counts as well.
    fn designs_below(&self, testbench: usize) -> Vec<usize> {
        let mut designs = Vec::new();
        let mut seen = vec![false; self.needs.len()];
        seen[testbench] = true;
        let mut queue = vec![testbench];
        while let Some(file) = queue.pop() {
            for &(at, kind) in &self.needs[file] {
                match kind {
                    UnitKind::Module { has_ports: true } => designs.push(at),
                    UnitKind::Module { has_ports: false } if !seen[at] => {
                        seen[at] = true;
                        queue.push(at);
                    }
                    _ => {}
                }
            }
        }
        designs.sort_unstable();
        designs.dedup();
        designs
    }

    fn needed_by(&self, files: impl IntoIterator<Item = usize>) -> Vec<bool> {
        let mut needed = vec![false; self.needs.len()];
        let mut queue: Vec<usize> = files.into_iter().collect();
        for file in &queue {
            needed[*file] = true;
        }
        while let Some(file) = queue.pop() {
            for &(at, _) in &self.needs[file] {
                if !needed[at] {
                    needed[at] = true;
                    queue.push(at);
                }
            }
        }
        needed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One letter for each file: RTL, testbench or unused.
    fn roles(top: &str, schematic_top: Option<&str>, files: &[&str]) -> String {
        let facts: Vec<_> = files.iter().map(|text| FileFacts::scan(text.as_bytes())).collect();
        let facts: Vec<_> = facts.iter().map(|facts| vec![facts]).collect();
        let letter = |role| match role {
            Role::Rtl => 'R',
            Role::Tb => 'T',
            Role::Unused => '-',
        };
        Hierarchy::new(&facts, true).roles(top, schematic_top).into_iter().map(letter).collect()
    }

    const PACKAGE: &str = "package p; endpackage";
    const LEAF: &str = "module leaf(input clk); endmodule";
    const DUT: &str =
        "module dut import p::*; (input clk, bus_if.slave bus); leaf l(clk); endmodule";
    const BUS: &str = "interface bus_if(input clk); endinterface";
    const MONITOR: &str = "module monitor(input clk); endmodule";

    #[test]
    fn the_largest_module_below_the_testbench_is_the_design() {
        let tb = "module tb; bus_if bus(clk); monitor m(clk); dut d(clk, bus); endmodule";
        assert_eq!(roles("tb", None, &[PACKAGE, BUS, LEAF, DUT, MONITOR, tb]), "RRRRTT");
        assert_eq!(roles("tb", Some("leaf"), &[PACKAGE, BUS, LEAF, DUT, MONITOR, tb]), "TTRTTT");
    }

    #[test]
    fn a_harness_without_ports_is_looked_through() {
        let harness = "module th; dut d(clk, bus); endmodule";
        let tb = "module tb; th th(); endmodule";
        assert_eq!(roles("tb", None, &[PACKAGE, BUS, LEAF, DUT, harness, tb]), "RRRRTT");
    }

    #[test]
    fn a_design_without_testbench_is_all_rtl() {
        assert_eq!(roles("dut", None, &[PACKAGE, BUS, LEAF, DUT]), "RRRR");
        assert_eq!(roles("missing", None, &[LEAF, DUT]), "RR");
        assert_eq!(roles("tb", None, &["module tb; initial $finish; endmodule"]), "T");
    }

    #[test]
    fn what_the_top_does_not_need_is_left_out() {
        let (tb, other) =
            ("module tb; dut d(clk, bus); endmodule", "module other; leaf l(); endmodule");
        let copy = "module dut(input clk); broken";
        assert_eq!(roles("tb", None, &[PACKAGE, BUS, LEAF, DUT, tb, other, copy]), "RRRRT--");
        assert_eq!(roles("other", None, &[PACKAGE, BUS, LEAF, DUT, tb, other, copy]), "--R--T-");
        // These have effects without being mentioned.
        let tests = "package tests; import uvm_pkg::*; endpackage";
        let loose = ["`define A 1", "typedef int word_t;", "bind leaf monitor m(clk);", tests];
        assert_eq!(
            roles("tb", None, &[LEAF, tb, loose[0], loose[1], loose[2], loose[3]]),
            "-TTTTT"
        );
    }
}
