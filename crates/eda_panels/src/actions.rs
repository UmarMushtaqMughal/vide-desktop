//! Commands, and the keys the panels bind for themselves.

use gpui::{KeyBinding, actions};

actions!(
    eda,
    [
        /// Builds the simulation if necessary and runs the selected seed.
        RunSim,
        /// Runs every seed of the regression.
        RunSeedSweep,
        /// Checks the RTL without building it.
        FastLint,
        /// Ends the running build or simulation.
        StopJob,
        /// Shows the logic around the signal under the cursor.
        ShowSchematic,
        /// Moves the waveform cursor to the next transition of the selected signal.
        NextTransition,
        /// Moves the waveform cursor to the previous transition of the selected signal.
        PreviousTransition,
        /// Halves the visible time span.
        ZoomIn,
        /// Doubles the visible time span.
        ZoomOut,
        /// Shows the whole simulation.
        ZoomToFit,
        /// Selects the row below.
        SelectNextRow,
        /// Selects the row above.
        SelectPreviousRow,
        /// Opens the selected scope.
        ExpandRow,
        /// Closes the selected scope, or the scope of the selected signal.
        CollapseRow,
        /// Shows the values of the selected signal in the next number format.
        CycleRadix,
        /// Keeps the selected signal at the top of the list, or releases it.
        TogglePin,
        /// Opens the declaration of the selected signal.
        OpenDeclaration,
        /// Opens the menu of the selected row: radix, colour, pin, declaration and more.
        OpenSignalMenu,
        /// Closes the menu of a right click in the waveform.
        CloseSignalMenu,
    ]
);

/// Set on a panel unless one of its text fields has the focus, where letters are text.
pub(crate) const COMMAND_MODE: &str = "command_mode";
pub(crate) const WAVEFORM: &str = "EdaWaveform";

/// Keys inside the panels. The host binds the application-wide ones, because which of those are
/// free depends on the editor.
pub fn panel_key_bindings() -> Vec<KeyBinding> {
    let context = format!("{WAVEFORM} && {COMMAND_MODE}");
    let context = Some(context.as_str());
    let mut bindings = vec![
        KeyBinding::new("n", NextTransition, context),
        KeyBinding::new("p", PreviousTransition, context),
        KeyBinding::new("+", ZoomIn, context),
        KeyBinding::new("=", ZoomIn, context),
        KeyBinding::new("-", ZoomOut, context),
        KeyBinding::new("f", ZoomToFit, context),
        KeyBinding::new("down", SelectNextRow, context),
        KeyBinding::new("up", SelectPreviousRow, context),
        KeyBinding::new("right", ExpandRow, context),
        KeyBinding::new("left", CollapseRow, context),
        KeyBinding::new("r", CycleRadix, context),
        KeyBinding::new("space", TogglePin, context),
        KeyBinding::new("enter", OpenDeclaration, context),
        KeyBinding::new("s", ShowSchematic, context),
        KeyBinding::new("shift-f10", OpenSignalMenu, context),
    ];
    // Also while the filter field has the focus, so that the menu never stays open.
    bindings.push(KeyBinding::new("escape", CloseSignalMenu, Some(WAVEFORM)));
    bindings
}
