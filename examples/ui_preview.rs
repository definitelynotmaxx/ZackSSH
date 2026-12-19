//! Development aid: prints the wide-layout host dashboard as plain text so the
//! layout can be eyeballed without a real terminal.
//!
//! ```text
//! cargo run --example ui_preview -- 120 32
//! ```
//!
//! The first two arguments are the viewport size (default `120 32`). The host
//! list below is a sample set; nothing is read from or written to your real
//! configuration directory.

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use tokio::sync::mpsc;
use zackssh::app::{App, AppData};
use zackssh::config::{ConfigPaths, HostStore, Settings, ThemeStore, load_macros_file};
use zackssh::macros::MacroEngine;

const HOSTS: &str = r#"
[[host]]
name = "prod-web-1"
address = "203.0.113.10"
port = 22
user = "deploy"
auth = { type = "agent" }
theme = "dracula"

[[host]]
name = "homelab"
address = "192.168.1.50"
user = "root"
auth = { type = "key", path = "~/.ssh/id_ed25519" }
favorite = true

[[host]]
name = "nas"
address = "nas.local"
port = 2222
user = "admin"
auth = { type = "password" }

[[host]]
name = "raspberry-pi"
address = "192.168.1.80"
user = "pi"
auth = { type = "password" }
favorite = true
"#;

fn main() {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::from_dir(dir.path().join("cfg"));
    paths.bootstrap().unwrap();
    let hosts = HostStore::from_toml(HOSTS).unwrap();
    let macros_file = load_macros_file(&paths.macros_file()).unwrap();
    let macros = MacroEngine::from_file(&macros_file).unwrap();
    let themes = ThemeStore::load(&paths.themes_dir());
    let (events_tx, _events_rx) = mpsc::unbounded_channel();
    let data = AppData { paths, hosts, macros, themes, settings: Settings::default() };
    let cols: u16 = std::env::args().nth(1).and_then(|v| v.parse().ok()).unwrap_or(120);
    let rows: u16 = std::env::args().nth(2).and_then(|v| v.parse().ok()).unwrap_or(32);
    let mut app = App::new(data, events_tx, cols, rows);

    let backend = TestBackend::new(cols, rows);
    let mut terminal = Terminal::new(backend).unwrap();
    let completed = terminal.draw(|frame| app.draw(frame)).unwrap();
    let buffer = completed.buffer;
    let area = buffer.area;
    for y in 0..area.height {
        let line: String = (0..area.width)
            .map(|x| buffer.cell((x, y)).map(|cell| cell.symbol()).unwrap_or(" "))
            .collect();
        println!("{y:02}|{}|", line.trim_end());
    }
}
