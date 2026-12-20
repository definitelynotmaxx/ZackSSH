#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

//! ZackSSH desktop - a fast, modern SSH client.
//!
//! The GUI reuses the `zackssh` library (config, SSH sessions, terminal
//! emulation) and talks to it only through channels, so the UI thread never
//! blocks on network I/O.
//!
//! Release builds use the Windows GUI subsystem, so launching `zack-app.exe`
//! never opens a console window (and never starts the `zack` CLI).

mod app;
mod session;
mod terminal;
mod theme;
mod widgets;

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui;

fn main() -> eframe::Result {
    let config_dir = parse_config_dir();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("ZackSSH")
            .with_app_id("zackssh")
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([780.0, 500.0])
            .with_icon(Arc::new(app_icon())),
        ..Default::default()
    };

    eframe::run_native(
        "ZackSSH",
        options,
        Box::new(move |cc| {
            let app = app::ZackApp::new(cc, config_dir)?;
            Ok(Box::new(app) as Box<dyn eframe::App>)
        }),
    )
}

/// Parse `--config-dir <DIR>` or `--config-dir=<DIR>` from the command line.
/// When absent, configuration discovery honours `ZACKSSH_CONFIG_DIR` and the
/// platform default.
fn parse_config_dir() -> Option<PathBuf> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if let Some(value) = arg.strip_prefix("--config-dir=") {
            if !value.is_empty() {
                return Some(PathBuf::from(value));
            }
        } else if arg == "--config-dir" {
            return args.next().map(PathBuf::from);
        }
    }
    None
}

// -- Window icon -------------------------------------------------------------

/// The window icon: a rounded accent tile with a terminal prompt, rasterized
/// at startup so no image format decoder is needed.
fn app_icon() -> egui::IconData {
    const SIZE: usize = 64;
    const ACCENT: [f32; 3] = [0x7a as f32, 0xa2 as f32, 0xf7 as f32];
    const GLYPH: [f32; 3] = [0x12 as f32, 0x15 as f32, 0x20 as f32];

    let mut rgba = vec![0u8; SIZE * SIZE * 4];
    let (pixels, _) = rgba.as_chunks_mut::<4>();
    for (y, row) in pixels.as_chunks_mut::<SIZE>().0.iter_mut().enumerate() {
        for (x, pixel) in row.iter_mut().enumerate() {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let tile = rounded_rect_coverage(px, py, 32.0, 32.0, 28.0, 14.0);
            let prompt = [
                capsule_coverage(px, py, 20.0, 22.0, 31.0, 32.0, 3.0),
                capsule_coverage(px, py, 31.0, 32.0, 20.0, 42.0, 3.0),
                capsule_coverage(px, py, 35.0, 42.0, 45.0, 42.0, 3.0),
            ]
            .into_iter()
            .fold(0.0f32, f32::max)
            .min(tile);
            let mut rgb = [0u8; 3];
            for (channel, slot) in rgb.iter_mut().enumerate() {
                *slot =
                    (ACCENT[channel] + (GLYPH[channel] - ACCENT[channel]) * prompt).round() as u8;
            }
            *pixel = [rgb[0], rgb[1], rgb[2], (tile * 255.0).round() as u8];
        }
    }
    egui::IconData { rgba, width: SIZE as u32, height: SIZE as u32 }
}

/// Anti-aliased coverage of a rounded square centered at `(cx, cy)`.
fn rounded_rect_coverage(px: f32, py: f32, cx: f32, cy: f32, half: f32, radius: f32) -> f32 {
    let qx = (px - cx).abs() - (half - radius);
    let qy = (py - cy).abs() - (half - radius);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let dist = outside + qx.max(qy).min(0.0) - radius;
    (0.5 - dist).clamp(0.0, 1.0)
}

/// Anti-aliased coverage of a thick line segment with round caps.
fn capsule_coverage(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32, half_width: f32) -> f32 {
    let vx = bx - ax;
    let vy = by - ay;
    let wx = px - ax;
    let wy = py - ay;
    let t = ((wx * vx + wy * vy) / (vx * vx + vy * vy)).clamp(0.0, 1.0);
    let dx = wx - vx * t;
    let dy = wy - vy * t;
    let dist = (dx * dx + dy * dy).sqrt() - half_width;
    (0.5 - dist).clamp(0.0, 1.0)
}
