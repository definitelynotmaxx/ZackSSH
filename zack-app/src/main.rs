#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

//! ZackSSH desktop — a fast, modern SSH client.
//!
//! The GUI reuses the `zackssh` library (config, SSH sessions, terminal
//! emulation) and talks to it only through channels, so the UI thread never
//! blocks on network I/O.

mod app;
mod session;
mod terminal;
mod theme;
mod widgets;

use std::path::PathBuf;

use eframe::egui;

fn main() -> eframe::Result {
    let config_dir = parse_config_dir();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("ZackSSH")
            .with_app_id("zackssh")
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([760.0, 480.0]),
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
