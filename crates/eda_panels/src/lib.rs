//! The views of the EDA engine and the state they share, written in GPUI without the editor.
//!
//! `eda_workbench` shows them in a window of their own; `crates/eda_integration` docks them in Zed.

pub mod actions;
mod log;
mod schematic;
mod seed_matrix;
mod state;
mod status;
#[cfg(test)]
mod tests;
mod theme;
mod time;
mod uvm_log;
mod waveform;
mod widgets;

pub use log::{Content, Log, LogLine};
pub use schematic::SchematicPanel;
pub use seed_matrix::SeedMatrixPanel;
pub use state::{
    EdaEvent, EdaWorkspaceState, Fallback, LintOutcome, NetlistState, Outcome, SeedState,
    ToolchainResult, View, error_output, verified_toolchain,
};
pub use status::StatusItem;
pub use theme::EdaTheme;
pub use uvm_log::UvmLogPanel;
pub use waveform::WaveformPanel;

use actions::{FastLint, RunSeedSweep, RunSim, StopJob};
use gpui::{App, Context};

/// Creates a first state and handles the application-wide commands. Call once, before any panel is
/// made, and bind the keys of [`actions::panel_key_bindings`].
pub fn init(cx: &mut App) {
    if !cx.has_global::<EdaTheme>() {
        cx.set_global(EdaTheme::default());
    }
    let state = EdaWorkspaceState::create(cx);
    EdaWorkspaceState::set_global(state, cx);

    fn with_state(
        cx: &mut App,
        command: fn(&mut EdaWorkspaceState, &mut Context<EdaWorkspaceState>),
    ) {
        let state = EdaWorkspaceState::global(cx);
        if state.read(cx).manifest_path().is_some() {
            state.update(cx, command);
        } else {
            // Without an EDA project the keys keep the meaning they have in the editor.
            cx.propagate();
        }
    }
    cx.on_action(|_: &RunSim, cx| with_state(cx, EdaWorkspaceState::run_sim));
    cx.on_action(|_: &RunSeedSweep, cx| with_state(cx, EdaWorkspaceState::run_sweep));
    cx.on_action(|_: &FastLint, cx| with_state(cx, |state, cx| state.lint(None, cx)));
    cx.on_action(|_: &StopJob, cx| with_state(cx, EdaWorkspaceState::cancel));
}
