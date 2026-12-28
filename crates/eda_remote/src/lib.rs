//! Runs simulations on a compute farm.
//!
//! [`RemoteBackend`] implements the same [`eda_sim::Backend`] as the local tools and reports the
//! same events, so the editor does not know the difference. Only sources travel to the farm, and
//! only those it does not have; waveforms stay there and are viewed through [`RemoteWave`].

mod client;
mod convert;
mod paths;
mod wave;

pub use client::{Auth, RemoteBackend, RemoteConfig, RemoteError, SyncReport};
pub use paths::VirtualPaths;
pub use wave::{RemoteScope, RemoteSignal, RemoteWave, decode_lane, encode_lane};
