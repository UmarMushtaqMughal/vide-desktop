//! Which logic drives a signal, and what does it drive?
//!
//! [`extract`] turns the RTL into a [`Netlist`] with Yosys. [`Netlist::cone`] picks the few cells
//! around one net, and [`layout`] arranges them for drawing.

mod cone;
mod extract;
mod graph;
mod layout;

pub use cone::{Cone, ConeOptions, Edge, Node, NodeKind};
pub use extract::{ExtractError, Extraction, FrontEnd, extract};
pub use graph::{Netlist, NetlistError};
pub use layout::{Layout, Rect, Style, layout};
