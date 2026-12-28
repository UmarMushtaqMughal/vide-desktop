//! What surrounds the editor: the bar with the run buttons, the activity bar at the left edge and
//! the tabs of the bottom dock.

use crate::activity::ActivityBar;
use crate::dock::DockPanel;
use crate::file_bar::FileBar;
use crate::icons;
use crate::problems::ProblemsPanel;
use crate::situation::Situation;
use crate::tabs::DockTabs;
use crate::toolbar::Toolbar;
use db::kvp::KeyValueStore;
use gpui::{App, AppContext as _, Context, Entity, UpdateGlobal as _, Window, actions};
use settings::{
    CliDefaultOpenBehavior, DefaultOpenBehavior, DockPosition, DockSide, FontFeaturesContent,
    IconThemeName, IconThemeSelection, SettingsStore, ShowDiagnostics,
};
use util::ResultExt as _;
use workspace::{Pane, Workspace};

actions!(
    eda,
    [
        /// Shows or hides the bar with the run buttons.
        ToggleToolbar,
        /// Shows or hides the activity bar. Without it, Zed's status bar has the panel buttons.
        ToggleActivityBar,
    ]
);

/// Changes a few defaults of Zed, so that what matters is on the screen. The user's settings still
/// win.
pub fn init(cx: &mut App) {
    SettingsStore::update_global(cx, |store, cx| {
        store.update_default_settings(cx, |content| {
            content.title_bar.get_or_insert_default().show_menus = Some(true);
            let icon_theme = IconThemeName(icons::THEME.into());
            content.theme.icon_theme = Some(IconThemeSelection::Static(icon_theme));
            // No ligatures. They would show a non-blocking assignment as "less or equal".
            let features = [("calt".to_owned(), 0)].into_iter().collect();
            content.theme.buffer_font_features = Some(FontFeaturesContent(features));
            let tabs = content.tabs.get_or_insert_default();
            tabs.file_icons = Some(true);
            tabs.show_diagnostics = Some(ShowDiagnostics::Errors);
            // The files stand on the left. The right side belongs to the design.
            content.project_panel.get_or_insert_default().dock = Some(DockSide::Left);
            content.git_panel.get_or_insert_default().dock = Some(DockPosition::Left);
            content.outline_panel.get_or_insert_default().dock = Some(DockSide::Left);
            content.collaboration_panel.get_or_insert_default().dock = Some(DockPosition::Left);
            content.agent.get_or_insert_default().dock = Some(DockPosition::Right);
            // A window for each project. Zed would put a second one behind a list of AI threads.
            content.workspace.default_open_behavior = Some(DefaultOpenBehavior::NewWindow);
            content.workspace.cli_default_open_behavior = Some(CliDefaultOpenBehavior::NewWindow);
        });
    });
}

/// Names of the bars that are hidden.
const HIDDEN_KEY: &str = "eda-hidden-bars";
const TOOLBAR: &str = "toolbar";
const ACTIVITY_BAR: &str = "activity-bar";

pub fn attach(
    workspace: &mut Workspace,
    situation: &Entity<Situation>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let handle = workspace.weak_handle();
    let docks = [workspace.left_dock().clone(), workspace.right_dock().clone()];
    let bottom = workspace.bottom_dock().clone();
    let toolbar = cx.new(|cx| Toolbar::new(handle.clone(), situation.clone(), cx));
    let activity_bar = cx.new(|cx| ActivityBar::new(handle.clone(), docks, cx));
    if let Some(problems) = workspace.panel::<DockPanel<ProblemsPanel>>(cx) {
        let problems = problems.read(cx).view().clone();
        let state = situation.read(cx).state();
        let tabs = cx.new(|cx| DockTabs::new(handle, bottom.clone(), state, problems, window, cx));
        bottom.update(cx, |dock, cx| dock.set_header(Some(tabs.into()), cx));
    }

    let hidden = hidden(cx);
    if !hidden.contains(TOOLBAR) {
        workspace.set_toolbar_item(Some(toolbar.clone().into()), cx);
    }
    if !hidden.contains(ACTIVITY_BAR) {
        workspace.set_activity_bar(Some(activity_bar.clone().into()), cx);
    }
    workspace.register_action(move |workspace, _: &ToggleToolbar, _, cx| {
        let is_shown = toggle(TOOLBAR, cx);
        workspace.set_toolbar_item(is_shown.then(|| toolbar.clone().into()), cx);
    });
    workspace.register_action(move |workspace, _: &ToggleActivityBar, _, cx| {
        let is_shown = toggle(ACTIVITY_BAR, cx);
        workspace.set_activity_bar(is_shown.then(|| activity_bar.clone().into()), cx);
    });

    let pane = workspace.active_pane().clone();
    add_file_bar(workspace, &pane, situation, window, cx);
    let situation = situation.clone();
    let this = cx.entity();
    cx.subscribe_in(&this, window, move |workspace, _, event, window, cx| {
        if let workspace::Event::PaneAdded(pane) = event {
            add_file_bar(workspace, pane, &situation, window, cx);
        }
    })
    .detach();
}

fn add_file_bar(
    workspace: &Workspace,
    pane: &Entity<Pane>,
    situation: &Entity<Situation>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let handle = workspace.weak_handle();
    let bar = cx.new(|cx| FileBar::new(handle, situation.clone(), cx));
    pane.update(cx, |pane, cx| {
        pane.toolbar().update(cx, |toolbar, cx| toolbar.add_item(bar, window, cx));
    });
}

fn hidden(cx: &App) -> String {
    KeyValueStore::global(cx).read_kvp(HIDDEN_KEY).log_err().flatten().unwrap_or_default()
}

/// Remembers the change for the next window. Returns whether the bar is shown from now on.
fn toggle(bar: &str, cx: &App) -> bool {
    let hidden = hidden(cx);
    let mut names: Vec<&str> = hidden.split_whitespace().collect();
    let was_hidden = names.contains(&bar);
    if was_hidden {
        names.retain(|name| *name != bar);
    } else {
        names.push(bar);
    }
    let names = names.join(" ");
    let store = KeyValueStore::global(cx);
    cx.background_spawn(async move {
        store.write_kvp(HIDDEN_KEY.to_owned(), names).await.log_err();
    })
    .detach();
    was_hidden
}
