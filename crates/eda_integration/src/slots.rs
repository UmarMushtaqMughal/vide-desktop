//! The buttons that show and hide panels. The activity bar has those of the side docks, the tabs
//! of the bottom dock its own. They do what the buttons in Zed's status bar do.

use crate::dock::EdaPanel as _;
use crate::icons;
use eda_panels::WaveformPanel;
use gpui::{ClickEvent, Entity};
use std::sync::Arc;
use ui::ContextMenu;
use ui::prelude::*;
use workspace::add_hide_button_entry;
use workspace::dock::{Dock, DockPosition, PanelHandle};

/// A panel and its place in a dock.
pub struct Slot {
    /// Identifies the panel.
    pub name: &'static str,
    pub label: SharedString,
    pub icon: Icon,
    /// A number the panel wants to be seen, such as changed files.
    pub badge: Option<SharedString>,
    pub is_shown: bool,
    dock: Entity<Dock>,
    panel: Arc<dyn PanelHandle>,
}

/// Every panel of a dock whose button the user has not hidden.
pub fn slots(dock: &Entity<Dock>, window: &Window, cx: &App) -> Vec<Slot> {
    let this = dock.read(cx);
    let shown = this.visible_panel().map(|panel| panel.panel_id());
    this.panels()
        .filter_map(|panel| {
            let name = panel.persistent_name();
            // Without an icon the user has hidden the button.
            let usual_icon = panel.icon(window, cx)?;
            Some(Slot {
                name,
                label: label(name).into(),
                icon: icon(name).unwrap_or_else(|| Icon::new(usual_icon)),
                badge: panel.icon_label(window, cx).map(SharedString::from),
                is_shown: shown == Some(panel.panel_id()),
                dock: dock.clone(),
                panel: panel.clone(),
            })
        })
        .collect()
}

/// Short names, since they stand next to each other all the time.
fn label(name: &'static str) -> &'static str {
    match name {
        "Project Panel" => "Files",
        "Outline Panel" => "Outline",
        "GitPanel" => "Git",
        "AgentPanel" => "Agent",
        "CollabPanel" => "Collab",
        "TerminalPanel" => "Terminal",
        "DebugPanel" => "Debugger",
        other => other,
    }
}

fn icon(name: &'static str) -> Option<Icon> {
    match name {
        "Project Panel" => Some(Icon::new(IconName::FileTree)),
        "GitPanel" => Some(Icon::new(IconName::GitBranch)),
        WaveformPanel::NAME => Some(icons::waveform()),
        _ => None,
    }
}

impl Slot {
    /// Shows the panel, or closes the dock if it already shows it.
    pub fn on_click(
        &self,
        window: &Window,
        cx: &App,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let dock = self.dock.read(cx);
        let action =
            if self.is_shown { dock.toggle_action() } else { self.panel.toggle_action(window, cx) };
        let focus = dock.panel_button_focus_handle(window, cx);
        move |_, window, cx| {
            window.focus(&focus, cx);
            window.dispatch_action(action.boxed_clone(), cx);
        }
    }

    /// Where the panel is docked, and whether it has a button.
    pub fn menu(&self) -> impl Fn(&mut Window, &mut App) -> Entity<ContextMenu> + 'static {
        let panel = self.panel.clone();
        move |window, cx| {
            let current = panel.position(window, cx);
            let hide = panel.hide_button_setting(cx);
            let places = [
                (DockPosition::Left, "Dock Left"),
                (DockPosition::Right, "Dock Right"),
                (DockPosition::Bottom, "Dock Bottom"),
            ];
            let possible = places.map(|(place, _)| panel.position_is_valid(place, cx));
            let panel = panel.clone();
            ContextMenu::build(window, cx, move |mut menu, _, _| {
                for ((place, label), is_possible) in places.into_iter().zip(possible) {
                    if !is_possible {
                        continue;
                    }
                    let panel = panel.clone();
                    let is_current = place == current;
                    menu = menu.toggleable_entry(
                        label,
                        is_current,
                        IconPosition::Start,
                        None,
                        move |window, cx| {
                            if !is_current {
                                panel.set_position(place, window, cx);
                            }
                        },
                    );
                }
                match hide {
                    Some(hide) => add_hide_button_entry(menu.separator(), hide),
                    None => menu,
                }
            })
        }
    }
}
