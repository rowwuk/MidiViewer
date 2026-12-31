#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod config;
mod midi;
mod overview;
mod piano_roll;
mod playback;
mod theme;
mod widgets;

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{IconData, ViewportBuilder, WindowLevel, pos2, vec2};

fn main() -> eframe::Result {
    let store = config::ConfigStore::load();
    let cfg = store.config.clone();
    let initial_path: Option<PathBuf> = std::env::args_os().nth(1).map(PathBuf::from);

    let size = cfg
        .window
        .map(|w| vec2(w.width, w.height))
        .unwrap_or_else(|| vec2(1360.0, 860.0));
    let mut viewport = ViewportBuilder::default()
        .with_title("MidiViewer")
        .with_app_id("MidiViewer")
        .with_inner_size(size)
        .with_min_inner_size(vec2(900.0, 600.0))
        .with_icon(Arc::new(make_icon()))
        .with_window_level(if cfg.always_on_top {
            WindowLevel::AlwaysOnTop
        } else {
            WindowLevel::Normal
        });
    if let Some(w) = cfg.window {
        viewport = viewport.with_position(pos2(w.x, w.y));
    }
    if cfg.maximized {
        viewport = viewport.with_maximized(true);
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "MidiViewer",
        options,
        Box::new(move |cc| {
            Ok(Box::new(app::MidiViewerApp::new(
                cc,
                store,
                initial_path,
            )))
        }),
    )
}

/// A 64×64 app icon generated at runtime: amber rounded square with a dark
/// play triangle. No image assets need to ship with the executable.
fn make_icon() -> IconData {
    const N: usize = 64;
    let amber = [241.0f32, 178.0, 88.0];
    let highlight = [255.0f32, 211.0, 143.0];
    let dark = [27.0f32, 20.0, 9.0];

    fn rounded_rect_sdf(px: f32, py: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> f32 {
        let cx = (x0 + x1) * 0.5;
        let cy = (y0 + y1) * 0.5;
        let hx = (x1 - x0) * 0.5 - r;
        let hy = (y1 - y0) * 0.5 - r;
        let qx = (px - cx).abs() - hx;
        let qy = (py - cy).abs() - hy;
        let ox = qx.max(0.0);
        let oy = qy.max(0.0);
        (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
    }

    fn in_triangle(px: f32, py: f32, a: (f32, f32), b: (f32, f32), c: (f32, f32)) -> bool {
        let d1 = (px - b.0) * (a.1 - b.1) - (a.0 - b.0) * (py - b.1);
        let d2 = (px - c.0) * (b.1 - c.1) - (b.0 - c.0) * (py - c.1);
        let d3 = (px - a.0) * (c.1 - a.1) - (c.0 - a.0) * (py - a.1);
        let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
        let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
        !(has_neg && has_pos)
    }

    let mut rgba = vec![0u8; N * N * 4];
    for y in 0..N {
        for x in 0..N {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let d = rounded_rect_sdf(px, py, 2.0, 2.0, 62.0, 62.0, 14.0);
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }
            let t = ((px + py) / 124.0).clamp(0.0, 1.0);
            let mut col = [0.0f32; 3];
            for k in 0..3 {
                col[k] = amber[k] + (highlight[k] - amber[k]) * (1.0 - t) * 0.45;
            }
            if in_triangle(px, py, (24.0, 17.0), (47.0, 32.0), (24.0, 47.0)) {
                col = dark;
            }
            let i = (y * N + x) * 4;
            rgba[i] = col[0].round() as u8;
            rgba[i + 1] = col[1].round() as u8;
            rgba[i + 2] = col[2].round() as u8;
            rgba[i + 3] = (cov * 255.0).round() as u8;
        }
    }

    IconData {
        rgba,
        width: N as u32,
        height: N as u32,
    }
}
