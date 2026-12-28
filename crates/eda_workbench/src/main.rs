//! `eda_workbench [workspace]`

use anyhow::{Context, ensure};
use eda_panels::EdaWorkspaceState;
use eda_workbench::Workbench;
use gpui::{
    App, AppContext, Bounds, TaskExt, TitlebarOptions, WindowBounds, WindowOptions, px, size,
};
use std::path::PathBuf;

fn main() -> anyhow::Result<()> {
    let workspace = std::env::args_os().nth(1).map_or_else(|| PathBuf::from("."), PathBuf::from);
    let workspace = std::path::absolute(workspace).context("no such directory")?;
    let manifest = if workspace.is_dir() { workspace.join("ide.toml") } else { workspace };
    ensure!(manifest.is_file(), "no {}", manifest.display());

    gpui_platform::application().run(move |cx: &mut App| {
        eda_panels::init(cx);
        eda_workbench::bind_keys(cx);
        let state = EdaWorkspaceState::global(cx);
        state.update(cx, |state, cx| state.open(manifest, cx));
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let screen = cx.primary_display().map(|display| display.visible_bounds().size);
        let wanted = size(px(1500.), px(900.));
        let extent = screen.map_or(wanted, |screen| wanted.min(&screen.map(|side| side * 0.95)));
        let bounds = Bounds::centered(None, extent, cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("EDA workbench".into()),
                ..TitlebarOptions::default()
            }),
            ..WindowOptions::default()
        };
        cx.open_window(options, |_, cx| cx.new(|cx| Workbench::new(state, cx)))
            .detach_and_log_err(cx);
        cx.activate(true);
    });
    Ok(())
}
