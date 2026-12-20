#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

//! ZackSSH desktop - a fast, modern SSH client.
//!
//! One executable plays two roles. Without arguments it opens the dashboard, a
//! host manager. Every SSH session gets its own OS process and native window,
//! started with `--connect <HOST>`; connecting begins in the constructor while
//! the first frame is laid out. In Ready mode the dashboard also lives in the
//! system tray and launches terminal windows directly from its menu.
//!
//! Release builds use the Windows GUI subsystem, so launching `zack-app.exe`
//! never opens a console window (and never starts the `zack` CLI).

mod app;
mod autostart;
mod connect;
mod icon;
mod session;
mod terminal;
mod theme;
mod tray;
mod widgets;

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui;
use zackssh::config::{ConfigPaths, HostStore, Settings, ThemeStore};

fn main() -> eframe::Result {
    let args = Args::parse();
    let paths = resolve_paths(args.config_dir.clone());
    match args.connect {
        Some(name) => run_connect(paths, &name),
        None => run_dashboard(paths, args.minimized, args.config_dir),
    }
}

/// Command-line options.
struct Args {
    config_dir: Option<PathBuf>,
    connect: Option<String>,
    minimized: bool,
}

impl Args {
    /// Parse `--config-dir <DIR>`, `--connect <HOST>` (or `--flag=value` forms)
    /// and `--minimized`.
    fn parse() -> Self {
        let mut parsed = Self { config_dir: None, connect: None, minimized: false };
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
            } else if let Some(value) = arg.strip_prefix("--connect=") {
                if !value.is_empty() {
                    parsed.connect = Some(value.to_owned());
                }
            } else if arg == "--connect" {
                if let Some(value) = args.next() {
                    parsed.connect = Some(value);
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

/// Run the host dashboard (the main window).
fn run_dashboard(
    paths: ConfigPaths,
    minimized: bool,
    config_dir: Option<PathBuf>,
) -> eframe::Result {
    let _ = paths.ensure_dirs();
    let settings = Settings::load(&paths.settings_file()).unwrap_or_default();
    let hosts = HostStore::load(&paths.hosts_file()).map_err(|err| err.to_string());
    // Refresh the autostart command so it points at this executable.
    if settings.autostart {
        let _ = autostart::apply(true);
    }
    let start_hidden = minimized && settings.ready_mode && tray::SUPPORTED;

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("ZackSSH")
            .with_app_id("zackssh")
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([820.0, 520.0])
            .with_icon(Arc::new(icon::window_icon()))
            .with_visible(!start_hidden),
        ..Default::default()
    };
    let init = app::DashboardInit { paths, settings, hosts, config_dir };

    eframe::run_native(
        "ZackSSH",
        options,
        Box::new(move |cc| {
            let app = app::ZackApp::new(cc, init)?;
            Ok(Box::new(app) as Box<dyn eframe::App>)
        }),
    )
}

/// Run a dedicated terminal window for one saved host.
fn run_connect(paths: ConfigPaths, name: &str) -> eframe::Result {
    let settings = Settings::load(&paths.settings_file()).unwrap_or_default();
    let themes = ThemeStore::load(&paths.themes_dir());
    let host = match HostStore::load(&paths.hosts_file()) {
        Ok(store) => match store.get(name) {
            Some(host) => Ok(host.clone()),
            None => Err(format!("The host \"{name}\" is not saved in this configuration.")),
        },
        Err(err) => Err(format!("Could not load hosts: {err}")),
    };
    let title = match &host {
        Ok(host) => format!("ZackSSH - {}", host.name),
        Err(_) => format!("ZackSSH - {name}"),
    };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(title)
            .with_app_id("zackssh")
            .with_inner_size([980.0, 640.0])
            .with_min_inner_size([560.0, 360.0])
            .with_icon(Arc::new(icon::window_icon())),
        ..Default::default()
    };
    let init = connect::ConnectInit { settings, themes, host };

    eframe::run_native(
        "ZackSSH",
        options,
        Box::new(move |cc| {
            let app = connect::ConnectApp::new(cc, init)?;
            Ok(Box::new(app) as Box<dyn eframe::App>)
        }),
    )
}
