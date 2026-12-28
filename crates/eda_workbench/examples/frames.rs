//! Measures how long the waveform panel takes per frame, in a hidden window of 1920 by 1080 pixels.
//!
//! `cargo run --release -p eda_workbench --example frames -- waves.fst`

use eda_panels::{EdaWorkspaceState, WaveformPanel};
use gpui::{
    App, AppContext, AsyncApp, Bounds, Entity, WindowBounds, WindowHandle, WindowOptions, px, size,
};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const FRAMES: usize = 120;

fn main() {
    let wave = PathBuf::from(std::env::args().nth(1).expect("usage: frames <waveform>"));
    gpui_platform::application().run(move |cx: &mut App| {
        eda_panels::init(cx);
        let state = EdaWorkspaceState::global(cx);
        let extent = size(px(1920.), px(1080.));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, extent, cx))),
            show: false,
            focus: false,
            ..WindowOptions::default()
        };
        let shared = state.clone();
        let window = cx.open_window(options, |_, cx| cx.new(|cx| WaveformPanel::new(shared, cx)));
        cx.spawn(async move |cx| {
            let window = window.await.unwrap();
            let scale = window.update(cx, |_, window, _| {
                let scale = window.scale_factor();
                // The size is meant in device pixels.
                window.resize(extent.map(|side| side / scale));
                scale
            });
            println!("scale factor {}", scale.unwrap());
            measure(&state, &window, wave, cx).await;
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

async fn measure(
    state: &Entity<EdaWorkspaceState>,
    window: &WindowHandle<WaveformPanel>,
    wave: PathBuf,
    cx: &mut AsyncApp,
) {
    let started = Instant::now();
    state.update(cx, |state, cx| state.load_wave(wave, cx));
    while state.read_with(cx, |state, _| state.wave().is_none()) {
        cx.background_executor().timer(Duration::from_millis(5)).await;
    }
    println!("opened in {:.2} s", started.elapsed().as_secs_f64());

    // Every signal, as many as fit.
    window.update(cx, |panel, _, cx| panel.find(".", cx)).unwrap();
    let started = Instant::now();
    let mut first = None;
    loop {
        draw(window, cx);
        cx.background_executor().timer(Duration::from_millis(10)).await;
        let (reading, lanes) =
            window.update(cx, |panel, _, _| (panel.is_reading(), panel.lane_count())).unwrap();
        let wave = state.read_with(cx, |state, _| state.wave().cloned()).unwrap();
        if first.is_none() && wave.signal_bytes() > 0 {
            first = Some(started.elapsed());
        }
        if !reading {
            let (first, all) = (first.unwrap_or_default(), started.elapsed());
            println!(
                "{lanes} lanes: the first after {:.2} s, all after {:.2} s, {:.0} MB",
                first.as_secs_f64(),
                all.as_secs_f64(),
                wave.signal_bytes() as f64 / 1e6
            );
            break;
        }
    }

    let end = state.read_with(cx, |state, _| state.wave().unwrap().end()) as f64;
    println!("{:>12}  {:>22}  {:>22}", "", "lanes, ms", "whole window, ms");
    println!("{:>12}  {:>10} {:>11}  {:>10} {:>11}", "span", "median", "95 %", "median", "95 %");
    for share in [1., 10., 100., 1e4, 1e6] {
        let span = (end / share).max(10.);
        let start = if share == 1. { 0. } else { end / 3. };
        let (mut lanes, mut windows) = (Vec::new(), Vec::new());
        for frame in 0..FRAMES {
            window
                .update(cx, |panel, _, cx| {
                    // Zooming where there is nothing to pan. Both invalidate every lane.
                    let moved = frame as f64 * span / 200.;
                    let start = if share == 1. { moved } else { start + moved };
                    panel.show_time(start, start + span - if share == 1. { moved } else { 0. }, cx);
                })
                .unwrap();
            let started = Instant::now();
            draw(window, cx);
            windows.push(started.elapsed());
            lanes.push(window.update(cx, |panel, _, _| panel.last_frame()).unwrap());
        }
        let mut row = format!("{:>12}", format!("1/{share}"));
        for mut times in [lanes, windows] {
            times.sort();
            let milliseconds = |at: usize| times[at].as_secs_f64() * 1e3;
            let (median, slow) = (milliseconds(FRAMES / 2), milliseconds(FRAMES * 95 / 100));
            row += &format!("  {median:>10.2} {slow:>11.2}");
        }
        println!("{row}");
    }
}

fn draw(window: &WindowHandle<WaveformPanel>, cx: &mut AsyncApp) {
    cx.update_window((*window).into(), |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    })
    .unwrap();
}
