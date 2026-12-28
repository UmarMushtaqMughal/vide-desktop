//! Reads FST, VCD and GHW files for a viewer.
//!
//! [`WaveSource`] loads only the signals asked for and forgets the least recently shown ones when a
//! memory budget is exceeded. [`sample`] reduces a signal to at most one run per pixel column, so
//! the cost of a frame depends on the width of the view and not on the number of transitions.

mod format;
mod sample;
mod source;

pub use format::{Radix, format_value};
pub use sample::{Columns, Lane, Run, Shape, View, sample};
pub use source::{WaveError, WaveSource};
pub use wellen::{Hierarchy, Scope, ScopeRef, ScopeType, Signal, SignalRef, Var, VarRef};
