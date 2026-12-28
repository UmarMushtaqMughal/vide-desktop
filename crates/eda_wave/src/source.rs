use crate::format::{Radix, format_value};
use rustc_hash::FxHashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use wellen::{Hierarchy, LoadOptions, Signal, SignalRef, SignalSource, TimescaleUnit, viewers};

#[derive(Debug, thiserror::Error)]
pub enum WaveError {
    #[error("cannot open {0}: {1}")]
    Open(PathBuf, std::io::Error),
    #[error("cannot read {0}: {1}")]
    Read(PathBuf, wellen::WellenError),
}

/// An open waveform file.
///
/// FST signals are read from disk on demand. For VCD and GHW `wellen` keeps the whole file in memory
/// in compressed form and only the decoded signals count towards the budget.
///
/// Loading happens behind its own lock, so a slow load on a background thread never blocks a frame
/// that draws signals already present.
pub struct WaveSource {
    path: PathBuf,
    hierarchy: Hierarchy,
    times: Vec<u64>,
    source: Mutex<SignalSource>,
    loaded: RwLock<Loaded>,
    budget: usize,
}

#[derive(Default)]
struct Loaded {
    signals: FxHashMap<SignalRef, Slot>,
    bytes: usize,
    clock: u64,
}

struct Slot {
    signal: Arc<Signal>,
    bytes: usize,
    last_shown: u64,
}

impl std::fmt::Debug for WaveSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WaveSource").field("path", &self.path).finish_non_exhaustive()
    }
}

impl WaveSource {
    /// Reads the header and the time table. Call it on a background thread.
    pub fn open(path: &Path, budget: usize) -> Result<Self, WaveError> {
        // `wellen` panics when the file cannot be opened.
        std::fs::File::open(path).map_err(|error| WaveError::Open(path.into(), error))?;
        let read = |error| WaveError::Read(path.into(), error);
        let header = viewers::read_header_from_file(path, &LoadOptions::default()).map_err(read)?;
        let body = viewers::read_body(header.body, &header.hierarchy, None).map_err(read)?;
        Ok(Self {
            path: path.into(),
            hierarchy: header.hierarchy,
            times: body.time_table,
            source: Mutex::new(body.source),
            loaded: RwLock::default(),
            budget,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn hierarchy(&self) -> &Hierarchy {
        &self.hierarchy
    }

    /// Every time at which anything changes, in file units.
    pub fn times(&self) -> &[u64] {
        &self.times
    }

    pub fn end(&self) -> u64 {
        self.times.last().copied().unwrap_or(0)
    }

    /// Femtoseconds per file unit.
    pub fn unit_fs(&self) -> u64 {
        let Some(timescale) = self.hierarchy.timescale() else {
            return 1_000;
        };
        let unit = match timescale.unit {
            TimescaleUnit::FemtoSeconds => 1,
            TimescaleUnit::PicoSeconds => 1_000,
            TimescaleUnit::NanoSeconds => 1_000_000,
            TimescaleUnit::MicroSeconds => 1_000_000_000,
            TimescaleUnit::MilliSeconds => 1_000_000_000_000,
            TimescaleUnit::Seconds => 1_000_000_000_000_000,
            _ => 1_000,
        };
        unit * u64::from(timescale.factor.max(1))
    }

    pub fn from_picoseconds(&self, picoseconds: u64) -> u64 {
        let units = u128::from(picoseconds) * 1_000 / u128::from(self.unit_fs());
        u64::try_from(units).unwrap_or(u64::MAX)
    }

    pub fn to_picoseconds(&self, time: u64) -> u64 {
        let picoseconds = u128::from(time) * u128::from(self.unit_fs()) / 1_000;
        u64::try_from(picoseconds).unwrap_or(u64::MAX)
    }

    /// Makes `visible` available and then drops the signals shown longest ago until the budget is
    /// met. Visible signals are never dropped. Blocks while reading, so call it on a background
    /// thread. Returns how many signals had to be read.
    pub fn load(&self, visible: &[SignalRef]) -> usize {
        self.load_some(visible, usize::MAX)
    }

    /// Like [`WaveSource::load`], but reads at most `limit` signals, so that a caller can show the
    /// first ones of a large file before the last are decoded.
    pub fn load_some(&self, visible: &[SignalRef], limit: usize) -> usize {
        let is_missing = |id: &SignalRef| !self.loaded.read().unwrap().signals.contains_key(id);
        let mut missing: Vec<_> = visible.iter().copied().filter(is_missing).collect();
        let read = if missing.is_empty() {
            Vec::new()
        } else {
            let mut source = self.source.lock().unwrap();
            // Another thread may have loaded some of them while this one waited.
            missing.retain(is_missing);
            missing.truncate(limit);
            source.load_signals(&missing, &self.hierarchy, true)
        };
        let count = read.len();

        let mut loaded = self.loaded.write().unwrap();
        loaded.clock += 1;
        let now = loaded.clock;
        for signal in read {
            let bytes = signal.size_in_memory();
            let id = signal.signal_ref();
            let slot = Slot { bytes, last_shown: now, signal: Arc::new(signal) };
            loaded.bytes += bytes;
            if let Some(replaced) = loaded.signals.insert(id, slot) {
                loaded.bytes -= replaced.bytes;
            }
        }
        for id in visible {
            if let Some(slot) = loaded.signals.get_mut(id) {
                slot.last_shown = now;
            }
        }
        loaded.evict(self.budget, now);
        count
    }

    /// `None` until [`WaveSource::load`] has brought it in.
    pub fn signal(&self, id: SignalRef) -> Option<Arc<Signal>> {
        Some(self.loaded.read().unwrap().signals.get(&id)?.signal.clone())
    }

    /// Bytes held by decoded signals.
    pub fn signal_bytes(&self) -> usize {
        self.loaded.read().unwrap().bytes
    }

    pub fn value_at(&self, id: SignalRef, time: u64, radix: Radix) -> Option<String> {
        let signal = self.signal(id)?;
        let index = self.times.partition_point(|entry| *entry <= time).checked_sub(1)?;
        let change = signal.time_indices().partition_point(|entry| *entry <= index as u32);
        Some(format_value(signal.data().get_value_at(change.checked_sub(1)?), radix))
    }

    pub fn next_change(&self, id: SignalRef, time: u64) -> Option<u64> {
        let signal = self.signal(id)?;
        let after = self.times.partition_point(|entry| *entry <= time) as u32;
        let change = signal.time_indices().partition_point(|entry| *entry < after);
        self.times.get(*signal.time_indices().get(change)? as usize).copied()
    }

    pub fn previous_change(&self, id: SignalRef, time: u64) -> Option<u64> {
        let signal = self.signal(id)?;
        let at = self.times.partition_point(|entry| *entry < time) as u32;
        let change = signal.time_indices().partition_point(|entry| *entry < at).checked_sub(1)?;
        self.times.get(signal.time_indices()[change] as usize).copied()
    }
}

impl Loaded {
    fn evict(&mut self, budget: usize, now: u64) {
        if self.bytes <= budget {
            return;
        }
        let mut hidden: Vec<_> = self
            .signals
            .iter()
            .filter(|(_, slot)| slot.last_shown != now)
            .map(|(id, slot)| (slot.last_shown, *id))
            .collect();
        hidden.sort_unstable();
        for (_, id) in hidden {
            if self.bytes <= budget {
                break;
            }
            if let Some(slot) = self.signals.remove(&id) {
                self.bytes -= slot.bytes;
            }
        }
    }
}
