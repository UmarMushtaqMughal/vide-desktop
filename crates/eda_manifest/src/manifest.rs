use eda_core::SimEngine;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// `ide.toml`. Unknown keys are errors: a misspelt `defines` must not silently build the wrong
/// configuration.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub project: Project,
    #[serde(default)]
    pub sources: Sources,
    #[serde(default)]
    pub sim: Sim,
    #[serde(default)]
    pub harness: Harness,
    #[serde(default)]
    pub uvm: Uvm,
    #[serde(default)]
    pub regression: Regression,
    #[serde(default)]
    pub schematic: Schematic,
    #[serde(default)]
    pub cache: CacheConfig,
    #[serde(default)]
    pub waves: Waves,
    /// Values for `$NAME` in filelists. They win over the process environment.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub name: String,
    /// Simulation top module.
    pub top: String,
}

/// Every entry is written like a filelist line: a source file, a glob, `-f list.f`, `-F list.f`,
/// `+incdir+dir` and so on. A bare `list.f` means `-f list.f`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct Sources {
    /// All sources in compile order. Those the design under test needs count as RTL, the others as
    /// testbench.
    pub files: Vec<String>,
    /// For telling the two apart by hand: synthesizable sources. The schematic is extracted from
    /// RTL alone.
    pub rtl: Vec<String>,
    /// Testbench sources. A design without any gets a generated clock and reset harness.
    pub tb: Vec<String>,
    pub include_dirs: Vec<String>,
    /// Applied after the filelists, so a value here wins.
    pub defines: BTreeMap<String, DefineValue>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum DefineValue {
    /// `true` defines the macro without a value, `false` leaves it undefined.
    Flag(bool),
    Integer(i64),
    Text(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Profile {
    /// FST tracing, unoptimised model code.
    #[default]
    DebugWaves,
    /// No tracing, optimised model code. For long regressions.
    Fast,
}

impl fmt::Display for Profile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::DebugWaves => "debug_waves",
            Self::Fast => "fast",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct Sim {
    pub engine: SimEngine,
    pub profile: Profile,
    /// For modules without a `timescale` of their own.
    pub timescale: String,
    /// Extra compile options, part of the build key.
    pub verilator_flags: Vec<String>,
    pub icarus_flags: Vec<String>,
    /// Run-time only, never part of the build key.
    pub plusargs: Vec<String>,
    /// Files the design opens at run time (`$readmemh`, `$fopen`). Each seed runs in its own
    /// directory, so these are linked into it under the same relative path.
    pub runtime_files: Vec<String>,
    /// Wall-clock limit per seed. 0 means none.
    pub timeout_secs: u64,
}

impl Default for Sim {
    fn default() -> Self {
        Self {
            engine: SimEngine::Verilator,
            profile: Profile::default(),
            timescale: "1ns/1ps".into(),
            verilator_flags: Vec::new(),
            icarus_flags: Vec::new(),
            plusargs: Vec::new(),
            runtime_files: Vec::new(),
            timeout_secs: 0,
        }
    }
}

/// The generated C++ driver for a design without a testbench.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct Harness {
    /// Port names. Detected from the usual spellings when left out.
    pub clock: Option<String>,
    pub reset: Option<String>,
    pub max_cycles: u64,
    pub reset_cycles: u64,
}

impl Default for Harness {
    fn default() -> Self {
        Self { clock: None, reset: None, max_cycles: 1000, reset_cycles: 5 }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct Uvm {
    pub enabled: bool,
    pub test: Option<String>,
    pub verbosity: String,
}

impl Default for Uvm {
    fn default() -> Self {
        Self { enabled: false, test: None, verbosity: "UVM_LOW".into() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct Regression {
    pub seeds: Seeds,
    /// Simulations at a time. 0 means one less than the number of physical cores.
    pub jobs: usize,
}

/// `"1..20"`, `7`, or a list mixing both. TOML has no range syntax, so ranges are strings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Seeds(pub Vec<u32>);

/// Verilator documents 1 to 2^31-1 as fixed seeds. Zero means "pick one", which could not be
/// reproduced afterwards.
const SEED_RANGE: std::ops::RangeInclusive<u32> = 1..=i32::MAX as u32;

impl Default for Seeds {
    fn default() -> Self {
        Self(vec![1])
    }
}

impl Seeds {
    pub fn parse(text: &str) -> Result<Self, String> {
        Self::from_specs(text.split(',').map(|part| Spec::Text(part.trim().to_owned())))
    }

    fn from_specs(specs: impl IntoIterator<Item = Spec>) -> Result<Self, String> {
        let mut seeds = Vec::new();
        for spec in specs {
            let (first, last) = match spec {
                Spec::Number(seed) => (seed, seed),
                Spec::Text(text) => {
                    let number = |part: &str| {
                        part.trim().trim_start_matches('=').parse::<u32>().map_err(|_| {
                            format!("`{text}` is not a seed or a range such as \"1..20\"")
                        })
                    };
                    match text.split_once("..") {
                        Some((first, last)) => (number(first)?, number(last)?),
                        None => (number(&text)?, number(&text)?),
                    }
                }
            };
            if !SEED_RANGE.contains(&first) || !SEED_RANGE.contains(&last) {
                return Err("seeds must be between 1 and 2147483647".into());
            }
            if first > last {
                return Err(format!("seed range {first}..{last} is empty"));
            }
            if (last - first) as usize >= 100_000 {
                return Err(format!("seed range {first}..{last} has more than 100000 entries"));
            }
            seeds.extend(first..=last);
        }
        seeds.sort_unstable();
        seeds.dedup();
        if seeds.is_empty() {
            return Err("at least one seed is needed".into());
        }
        Ok(Self(seeds))
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Spec {
    Number(u32),
    Text(String),
}

impl<'de> Deserialize<'de> for Seeds {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Many(Vec<Spec>),
            One(Spec),
        }
        let specs = match Raw::deserialize(deserializer)? {
            Raw::Many(specs) => specs,
            Raw::One(spec) => vec![spec],
        };
        Self::from_specs(specs).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct Schematic {
    /// Top of the synthesizable part. Yosys picks one when left out.
    pub top: Option<String>,
    pub fan_in: u32,
    pub fan_out: u32,
    pub cross_registers: bool,
    pub max_nodes: usize,
}

impl Default for Schematic {
    fn default() -> Self {
        Self { top: None, fan_in: 2, fan_out: 2, cross_registers: false, max_nodes: 60 }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct CacheConfig {
    /// Total for finished builds and compiler objects.
    pub max_size_gb: f64,
    /// Keep Verilator's generated C++ next to the executable.
    pub keep_intermediates: bool,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self { max_size_gb: 4.0, keep_intermediates: false }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct Waves {
    pub memory_budget_mb: usize,
}

impl Default for Waves {
    fn default() -> Self {
        Self { memory_budget_mb: 512 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_accept_ranges_numbers_and_lists() {
        let seeds = |text: &str| {
            let manifest = format!("[project]\nname='a'\ntop='t'\n[regression]\nseeds={text}");
            toml::from_str::<Manifest>(&manifest).map(|manifest| manifest.regression.seeds.0)
        };
        assert_eq!(seeds("'1..4'").unwrap(), [1, 2, 3, 4]);
        assert_eq!(seeds("7").unwrap(), [7]);
        assert_eq!(seeds("[42, '3..5', 4]").unwrap(), [3, 4, 5, 42]);
        for bad in ["0", "'0..3'", "'5..1'", "[]", "'x'", "'1..900000'"] {
            assert!(seeds(bad).is_err(), "{bad} was accepted");
        }
    }

    #[test]
    fn misspelt_keys_are_rejected() {
        let error = toml::from_str::<Manifest>("[project]\nname='a'\ntop='t'\n[sim]\nplusarg=[]")
            .unwrap_err()
            .to_string();
        assert!(error.contains("plusarg"), "{error}");
    }
}
