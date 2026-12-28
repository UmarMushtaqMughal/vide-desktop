//! The menus of the application, with what an IDE for SystemVerilog has besides.

use crate::dock::{
    ToggleDesign, ToggleLog, ToggleProblems, ToggleSchematic, ToggleSeeds, ToggleWaveform,
};
use crate::frame::{ToggleActivityBar, ToggleToolbar};
use eda_panels::actions::{FastLint, RunSeedSweep, RunSim, ShowSchematic, StopJob};
use gpui::{Menu, MenuItem};
use zed_actions::eda::{
    GenerateTestbench, ImportProject, NewProject, NewSvModule, NewUvmComponent, NewVerilogProject,
    UserManual,
};

fn is_named(item: &MenuItem, wanted: &str) -> bool {
    matches!(item, MenuItem::Action { name, .. } if name == wanted)
}

/// Whether an entry leads to people or services of Zed Industries. They have nothing to do with
/// this program.
fn is_foreign(item: &MenuItem) -> bool {
    const NAMES: [&str; 4] = ["Collab Panel", "View Telemetry", "Email Us...", "Join the Team"];
    matches!(item, MenuItem::Action { name, .. }
        if NAMES.contains(&name.as_ref()) || name.ends_with(" Twitter"))
}

/// Adds to the menus of the editor.
pub fn extend(mut menus: Vec<Menu>) -> Vec<Menu> {
    let named = |menus: &[Menu], name: &str| menus.iter().position(|menu| menu.name == name);
    for menu in &mut menus {
        menu.items.retain(|item| !is_foreign(item));
        for item in &mut menu.items {
            if let MenuItem::Action { name, .. } = item {
                match name.as_ref() {
                    "Documentation" => *name = "Documentation of the Editor (zed.dev)".into(),
                    "View Release Notes Locally" => *name = "View Release Notes".into(),
                    _ => {}
                }
            }
        }
    }
    if let Some(help) = named(&menus, "Help") {
        menus[help].items.insert(0, MenuItem::action("User Manual", UserManual));
    }
    if let Some(file) = named(&menus, "File") {
        let items = &mut menus[file].items;
        let new = [
            MenuItem::action("New Verilog Project…", NewVerilogProject),
            MenuItem::action("New SystemVerilog Project…", NewProject),
            MenuItem::action("Import Verilog Folder…", ImportProject),
            MenuItem::separator(),
        ];
        items.splice(0..0, new);
    }
    if let Some(view) = named(&menus, "View") {
        let items = &mut menus[view].items;
        let last_dock = items.iter().position(|item| is_named(item, "Toggle All Docks"));
        let at = last_dock.map_or(items.len(), |at| at + 1);
        let bars = [
            MenuItem::action("Toggle Run Toolbar", ToggleToolbar),
            MenuItem::action("Toggle Activity Bar", ToggleActivityBar),
        ];
        items.splice(at..at, bars);
    }
    let design = Menu {
        name: "Design".into(),
        disabled: false,
        items: vec![
            MenuItem::action("New Module…", NewSvModule),
            MenuItem::action("Generate Testbench for This File", GenerateTestbench),
            MenuItem::action("New UVM Component…", NewUvmComponent),
            MenuItem::separator(),
            MenuItem::action("Lint", FastLint),
            MenuItem::action("Schematic of the Signal at the Cursor", ShowSchematic),
            MenuItem::separator(),
            MenuItem::action("Hierarchy and Tests", ToggleDesign),
            MenuItem::action("Problems", ToggleProblems),
            MenuItem::action("Schematic", ToggleSchematic),
        ],
    };
    let simulate = Menu {
        name: "Simulate".into(),
        disabled: false,
        items: vec![
            MenuItem::action("Run", RunSim),
            MenuItem::action("Run All Seeds", RunSeedSweep),
            MenuItem::action("Stop", StopJob),
            MenuItem::separator(),
            MenuItem::action("Log", ToggleLog),
            MenuItem::action("Seeds", ToggleSeeds),
            MenuItem::action("Waveform", ToggleWaveform),
        ],
    };
    let at = named(&menus, "Run").unwrap_or(menus.len());
    menus.splice(at..at, [design, simulate]);
    menus
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menus_of_the_editor_stay() {
        let menu = |name: &str| Menu {
            name: name.to_owned().into(),
            disabled: false,
            items: vec![MenuItem::separator()],
        };
        let names = |menus: &[Menu]| -> Vec<String> {
            menus.iter().map(|menu| menu.name.to_string()).collect()
        };
        let mut menus: Vec<Menu> = ["VIDE", "File", "View", "Run", "Help"].map(menu).into();
        menus[0].items.push(MenuItem::action("Check for Updates", NewProject));
        menus[2].items.insert(0, MenuItem::action("Toggle All Docks", NewProject));
        menus[4].items.extend([
            MenuItem::action("VIDE Twitter", NewProject),
            MenuItem::action("Join the Team", NewProject),
            MenuItem::action("Documentation", NewProject),
        ]);
        let extended = extend(menus);
        let expected = ["VIDE", "File", "View", "Design", "Simulate", "Run", "Help"];
        assert_eq!(names(&extended), expected);
        let action = |menu: usize, item: usize| match &extended[menu].items[item] {
            MenuItem::Action { name, .. } => name.to_string(),
            _ => panic!("not an action"),
        };
        assert_eq!((action(0, 1).as_str(), extended[0].items.len()), ("Check for Updates", 2));
        assert_eq!(action(1, 0), "New Verilog Project…");
        assert_eq!(extended[1].items.len(), 5);
        assert_eq!(action(6, 0), "User Manual");
        let help = action(6, 2);
        assert_eq!((help.ends_with("(zed.dev)"), extended[6].items.len()), (true, 3));
        assert_eq!((action(2, 1).as_str(), extended[2].items.len()), ("Toggle Run Toolbar", 4));
        assert_eq!(names(&extend(vec![menu("Help")])), ["Help", "Design", "Simulate"]);
    }
}
