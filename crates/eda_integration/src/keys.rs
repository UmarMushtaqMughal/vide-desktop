//! Key bindings.
//!
//! F5, Shift+F5, Ctrl+Shift+L and Ctrl+Shift+G all have a meaning in Zed, and keep it in a folder
//! without an `ide.toml`. In a project F5 runs the simulation wherever the focus is. The other two
//! are too useful in every editor, so they change only in Verilog files and in the EDA panels.

use crate::dock::PANEL;
use eda_panels::actions::{
    FastLint, RunSeedSweep, RunSim, ShowSchematic, StopJob, panel_key_bindings,
};
use gpui::{App, KeyBinding};
use keymap_editor::KeymapEventChannel;
use settings::{BaseKeymap, KeybindSource, Settings as _};

/// Shift+F5 stops the debugger while one is running.
const WINDOW: &str = "Workspace && !debugger_session";
const VERILOG: &str = "Workspace > Editor && \
                       (extension == sv || extension == svh || extension == v || extension == vh)";

pub fn init(cx: &mut App) {
    insert(cx);
    // Zed rebuilds the keymap whenever the user's file changes, and that removes these bindings.
    cx.observe_global::<KeymapEventChannel>(insert).detach();
}

fn bindings() -> Vec<KeyBinding> {
    let mut bindings = panel_key_bindings();
    bindings.extend([
        KeyBinding::new("f5", RunSim, Some(WINDOW)),
        KeyBinding::new("shift-f5", RunSeedSweep, Some(WINDOW)),
        KeyBinding::new("ctrl-f5", StopJob, Some(WINDOW)),
        KeyBinding::new("ctrl-shift-l", FastLint, Some(VERILOG)),
        KeyBinding::new("ctrl-shift-l", FastLint, Some(PANEL)),
        KeyBinding::new("ctrl-shift-g", ShowSchematic, Some(VERILOG)),
    ]);
    for binding in &mut bindings {
        binding.set_meta(KeybindSource::Default.meta());
    }
    bindings
}

/// Later bindings win, so these go after Zed's and before the user's.
fn insert(cx: &mut App) {
    if *BaseKeymap::get_global(cx) == BaseKeymap::None {
        return;
    }
    let mut all: Vec<KeyBinding> = cx.key_bindings().borrow().bindings().cloned().collect();
    let is_from =
        |binding: &KeyBinding, source: KeybindSource| binding.meta() == Some(source.meta());
    let is_ours = |binding: &KeyBinding| {
        is_from(binding, KeybindSource::Default) && binding.action().partial_eq(&RunSim)
    };
    if all.iter().any(is_ours) {
        return;
    }
    let first_of_user = all.iter().position(|binding| is_from(binding, KeybindSource::User));
    let at = first_of_user.unwrap_or(all.len());
    all.splice(at..at, bindings());
    cx.clear_key_bindings();
    cx.bind_keys(all);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{KeyContext, Keymap, Keystroke, actions};

    actions!(zed_stand_in, [ToggleGitPanel, Rerun, SelectAllMatches, StopDebugger]);

    /// Names of the actions a key leads to, the one that is tried first in front.
    fn actions_for(key: &'static str, contexts: &[&str]) -> Vec<&'static str> {
        let mut all = vec![
            KeyBinding::new("f5", Rerun, Some("Workspace")),
            KeyBinding::new("ctrl-shift-g", ToggleGitPanel, Some("Workspace")),
            KeyBinding::new("shift-f5", StopDebugger, Some("Workspace && debugger_session")),
            KeyBinding::new("ctrl-shift-l", SelectAllMatches, Some("Editor")),
        ];
        all.extend(bindings());
        let stack: Vec<KeyContext> =
            contexts.iter().map(|context| KeyContext::parse(context).unwrap()).collect();
        let (found, _) =
            Keymap::new(all).bindings_for_input(&[Keystroke::parse(key).unwrap()], &stack);
        found.iter().map(|binding| binding.action().name()).collect()
    }

    #[test]
    fn the_keys_come_before_those_of_zed_and_leave_them_in_place() {
        let verilog = ["Workspace", "Pane", "Editor mode=full extension=sv"];
        assert_eq!(actions_for("f5", &verilog), ["eda::RunSim", "zed_stand_in::Rerun"]);
        assert_eq!(actions_for("shift-f5", &verilog), ["eda::RunSeedSweep"]);
        assert_eq!(
            actions_for("ctrl-shift-l", &verilog),
            ["eda::FastLint", "zed_stand_in::SelectAllMatches"]
        );
        assert_eq!(
            actions_for("ctrl-shift-g", &verilog),
            ["eda::ShowSchematic", "zed_stand_in::ToggleGitPanel"]
        );
        let panel = ["Workspace", "Dock", "EdaPanel", "EdaWaveform command_mode"];
        assert_eq!(actions_for("f5", &panel)[0], "eda::RunSim");
        assert_eq!(actions_for("n", &panel), ["eda::NextTransition"]);

        // Without an ide.toml, the first action passes the key on to the second.
        let rust = ["Workspace", "Pane", "Editor mode=full extension=rs"];
        assert_eq!(actions_for("f5", &rust), ["eda::RunSim", "zed_stand_in::Rerun"]);
        assert_eq!(actions_for("ctrl-shift-l", &rust), ["zed_stand_in::SelectAllMatches"]);
        assert_eq!(actions_for("ctrl-shift-g", &rust), ["zed_stand_in::ToggleGitPanel"]);
    }

    #[test]
    fn a_running_debugger_keeps_its_stop_key() {
        let contexts = ["Workspace debugger_session", "Pane", "Editor mode=full extension=sv"];
        assert_eq!(actions_for("shift-f5", &contexts), ["zed_stand_in::StopDebugger"]);
    }
}
