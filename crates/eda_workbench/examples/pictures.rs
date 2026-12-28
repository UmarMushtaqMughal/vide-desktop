//! Runs all seeds of a project in a hidden window and saves pictures of the panels.
//!
//! `cargo run --release -p eda_workbench --example pictures -- examples/uvm_alu alu.result docs`

use eda_panels::{EdaWorkspaceState, NetlistState, StatusItem};
use eda_workbench::Workbench;
use gpui::{
    AnyWindowHandle, App, AppContext, AsyncApp, Bounds, Entity, WindowBounds, WindowHandle,
    WindowOptions, px, size,
};
use std::path::{Path, PathBuf};
use std::time::Duration;

const WIDTH: f32 = 1500.;
const HEIGHT: f32 = 900.;

fn main() {
    let mut arguments = std::env::args().skip(1);
    let usage = "usage: pictures <workspace> <net> <directory>";
    let mut next = || arguments.next().expect(usage);
    let (workspace, net, directory) = (next(), next(), PathBuf::from(next()));
    let manifest = std::path::absolute(workspace).unwrap().join("ide.toml");
    gpui_platform::application().run(move |cx: &mut App| {
        eda_panels::init(cx);
        let state = EdaWorkspaceState::global(cx);
        state.update(cx, |state, cx| state.open(manifest, cx));
        let bounds = Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            show: false,
            focus: false,
            ..WindowOptions::default()
        };
        let shared = state.clone();
        let window = cx.open_window(options, |_, cx| cx.new(|cx| Workbench::new(shared, cx)));
        cx.spawn(async move |cx| {
            let window = window.await.unwrap();
            // A window that was never shown has no size yet.
            window.update(cx, |_, window, _| window.resize(size(px(WIDTH), px(HEIGHT)))).unwrap();
            take_pictures(&state, &window, &net, &directory, cx).await;
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

async fn take_pictures(
    state: &Entity<EdaWorkspaceState>,
    window: &WindowHandle<Workbench>,
    net: &str,
    directory: &Path,
    cx: &mut AsyncApp,
) {
    let any = (*window).into();
    state.update(cx, |state, cx| state.run_sweep(cx));
    wait(state, any, cx, |state| !state.is_busy()).await;
    println!("{}", state.read_with(cx, |state, _| StatusItem::verdict(state)));

    let schematic = window.update(cx, |this, _, _| this.schematic.clone()).unwrap();
    schematic.update(cx, |schematic, cx| schematic.set_hops(2, cx));
    state.update(cx, |state, cx| state.inspect(net, cx));
    wait(state, any, cx, |state| {
        matches!(state.netlist(), NetlistState::Ready(_) | NetlistState::Failed(_))
    })
    .await;
    save(any, &directory.join("overview.png"), cx).await;

    // As if the first error had been clicked.
    state.update(cx, |state, cx| {
        if let Some(line) = state.current_line() {
            state.visit_line(line, cx);
        }
    });
    let waveform = window.update(cx, |this, _, _| this.waveform.clone()).unwrap();
    waveform.update(cx, |waveform, cx| {
        let around = waveform.cursor().unwrap_or(0) as f64;
        waveform.show_time(around - 60_000., around + 40_000., cx);
    });
    save(any, &directory.join("error.png"), cx).await;
    println!("last waveform frame {:?}", waveform.read_with(cx, |this, _| this.last_frame()));
}

async fn save(window: AnyWindowHandle, picture: &Path, cx: &mut AsyncApp) {
    // Enough time for files that are read in the background.
    for _ in 0..20 {
        draw(window, cx);
        cx.background_executor().timer(Duration::from_millis(20)).await;
    }
    let image = cx.update_window(window, |_, window, _| window.render_to_image()).unwrap();
    image.unwrap().save(picture).unwrap();
    println!("saved {}", picture.display());
}

async fn wait(
    state: &Entity<EdaWorkspaceState>,
    window: AnyWindowHandle,
    cx: &mut AsyncApp,
    done: impl Fn(&EdaWorkspaceState) -> bool,
) {
    while !state.read_with(cx, |state, _| done(state)) {
        draw(window, cx);
        cx.background_executor().timer(Duration::from_millis(50)).await;
    }
}

/// Hidden windows get no frames from the system.
fn draw(window: AnyWindowHandle, cx: &mut AsyncApp) {
    cx.update_window(window, |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    })
    .unwrap();
}
