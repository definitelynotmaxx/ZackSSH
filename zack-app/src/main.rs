#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

//! ZackSSH desktop - a fast, modern SSH client.
//!
//! One window with a persistent sidebar: saved hosts sit above the running
//! sessions, and the Hosts start page shows an embedded mountain wallpaper.
//! The native title bar is replaced by a frameless, custom-painted title bar
//! that follows the active theme.
//!
//! Release builds use the Windows GUI subsystem, so launching `zack-app.exe`
//! never opens a console window (and never starts the `zack` CLI).

mod app;
mod autostart;
mod hosticon;
mod icon;
mod instance;
mod plugins;
mod session;
mod terminal;
mod theme;
mod tray;
mod updater;
mod wallpaper;
mod widgets;

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui;
use zackssh::config::{ConfigPaths, HostStore, KeyStore, Settings};

fn main() -> eframe::Result {
    let args = Args::parse();
    let paths = resolve_paths(args.config_dir);
    let _ = paths.ensure_dirs();
    // Single instance: a second launch asks the running copy to show itself and
    // exits, so no duplicate window or tray icon appears.
    let guard = match instance::InstanceGuard::acquire(paths.dir()) {
        Ok(Some(guard)) => Some(guard),
        Ok(None) => return Ok(()),
        Err(_) => None,
    };
    run_dashboard(paths, args.minimized, guard)
}

/// Command-line options.
struct Args {
    config_dir: Option<PathBuf>,
    minimized: bool,
}

impl Args {
    /// Parse `--config-dir <DIR>` (or `--config-dir=<DIR>`) and `--minimized`.
    fn parse() -> Self {
        let mut parsed = Self { config_dir: None, minimized: false };
        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            if let Some(value) = arg.strip_prefix("--config-dir=") {
                if !value.is_empty() {
                    parsed.config_dir = Some(PathBuf::from(value));
                }
            } else if arg == "--config-dir" {
                if let Some(value) = args.next() {
                    parsed.config_dir = Some(PathBuf::from(value));
                }
            } else if arg == "--minimized" {
                parsed.minimized = true;
            }
        }
        parsed
    }
}

/// Resolve the configuration directory; discovery honours
/// `ZACKSSH_CONFIG_DIR` and the platform default.
fn resolve_paths(config_dir: Option<PathBuf>) -> ConfigPaths {
    match config_dir {
        Some(dir) => ConfigPaths::from_dir(dir),
        None => ConfigPaths::discover()
            .unwrap_or_else(|_| ConfigPaths::from_dir(std::env::temp_dir().join("zackssh"))),
    }
}

/// Run the main window (persistent sidebar with hosts above sessions).
fn run_dashboard(
    paths: ConfigPaths,
    minimized: bool,
    guard: Option<instance::InstanceGuard>,
) -> eframe::Result {
    let _ = paths.ensure_dirs();
    // Assign stable ids to any legacy entries before anything reads them.
    let _ = zackssh::config::migrate_dir(&paths);
    let settings = Settings::load(&paths.settings_file()).unwrap_or_default();
    let hosts = HostStore::load(&paths.hosts_file()).map_err(|err| err.to_string());
    let keys = KeyStore::load(&paths.keys_file()).map_err(|err| err.to_string());
    // Refresh the autostart command so it points at this executable.
    if settings.autostart {
        let _ = autostart::apply(true);
    }
    let start_hidden = minimized && settings.ready_mode && tray::SUPPORTED;

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("ZackSSH")
            .with_app_id("zackssh")
            .with_decorations(false)
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([820.0, 520.0])
            .with_icon(Arc::new(icon::window_icon()))
            .with_visible(!start_hidden),
        ..Default::default()
    };
    let init = app::DashboardInit { paths, settings, hosts, keys, guard };

    eframe::run_native(
        "ZackSSH",
        options,
        Box::new(move |cc| {
            let app = app::ZackApp::new(cc, init)?;
            Ok(Box::new(app) as Box<dyn eframe::App>)
        }),
    )
}
