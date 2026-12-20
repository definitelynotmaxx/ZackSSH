//! System tray icon and host menu for tray mode.
//!
//! On Windows the tray icon is created and updated on the UI (main) thread
//! with `tray-icon`. Menu clicks are forwarded to a global queue and wake the
//! egui context, so the app keeps reacting while its window is hidden.
//! Other platforms get a no-op implementation.

use eframe::egui;
use zackssh::config::Host;

/// Whether the tray icon is implemented on this platform.
pub const SUPPORTED: bool = cfg!(windows);

/// A command chosen from the tray menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayCommand {
    /// Show and focus the main window.
    Open,
    /// Show the main window and open its settings dialog.
    Settings,
    /// Open a session tab for the named host and show the main window.
    Connect(String),
    /// Exit the application.
    Quit,
}

/// Parse a menu item id into a command.
#[cfg(windows)]
fn parse(id: &str) -> Option<TrayCommand> {
    match id {
        "open" => Some(TrayCommand::Open),
        "settings" => Some(TrayCommand::Settings),
        "quit" => Some(TrayCommand::Quit),
        _ => id.strip_prefix("host:").map(|name| TrayCommand::Connect(name.to_owned())),
    }
}

#[cfg(windows)]
mod platform {
    use std::sync::{Mutex, Once};

    use eframe::egui;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{TrayIcon, TrayIconBuilder};
    use zackssh::config::Host;

    use super::{TrayCommand, parse};

    static QUEUE: Mutex<Vec<String>> = Mutex::new(Vec::new());

    pub struct Inner {
        icon: TrayIcon,
    }

    impl Inner {
        pub fn new(ctx: &egui::Context, hosts: &[Host]) -> Result<Self, String> {
            install_handler(ctx);
            const SIZE: u32 = 32;
            let icon = tray_icon::Icon::from_rgba(crate::icon::rgba(SIZE as usize), SIZE, SIZE)
                .map_err(|err| format!("Could not create the tray icon: {err}"))?;
            let icon = TrayIconBuilder::new()
                .with_menu(Box::new(build_menu(hosts)))
                .with_icon(icon)
                .with_tooltip("ZackSSH")
                .with_menu_on_left_click(true)
                .with_menu_on_right_click(true)
                .build()
                .map_err(|err| format!("Could not create the tray icon: {err}"))?;
            Ok(Self { icon })
        }

        pub fn set_hosts(&self, hosts: &[Host]) {
            self.icon.set_menu(Some(Box::new(build_menu(hosts))));
        }
    }

    pub fn drain() -> Vec<TrayCommand> {
        let Ok(mut queue) = QUEUE.lock() else {
            return Vec::new();
        };
        queue.drain(..).filter_map(|id| parse(&id)).collect()
    }

    fn install_handler(ctx: &egui::Context) {
        static ONCE: Once = Once::new();
        let ctx = ctx.clone();
        ONCE.call_once(move || {
            MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
                if let Ok(mut queue) = QUEUE.lock() {
                    queue.push(event.id.0);
                }
                ctx.request_repaint();
            }));
        });
    }

    /// Menus treat `&` as a mnemonic marker; double it to show it literally.
    fn escape_label(label: &str) -> String {
        label.replace('&', "&&")
    }

    fn build_menu(hosts: &[Host]) -> Menu {
        let menu = Menu::new();
        let mut ordered: Vec<&Host> = hosts.iter().collect();
        ordered.sort_by(|a, b| {
            b.favorite
                .cmp(&a.favorite)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.name.cmp(&b.name))
        });

        let _ = menu.append(&MenuItem::with_id("open", "Open ZackSSH", true, None));
        let _ = menu.append(&PredefinedMenuItem::separator());
        if ordered.is_empty() {
            let _ = menu.append(&MenuItem::with_id("noop", "No hosts saved", false, None));
        } else {
            for host in ordered {
                let id = format!("host:{}", host.name);
                let _ = menu.append(&MenuItem::with_id(id, escape_label(&host.name), true, None));
            }
        }
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&MenuItem::with_id("settings", "Settings...", true, None));
        let _ = menu.append(&MenuItem::with_id("quit", "Quit ZackSSH", true, None));
        menu
    }
}

/// Handle to the tray icon. Dropping it removes the icon from the tray.
pub struct Tray {
    #[cfg(windows)]
    inner: platform::Inner,
}

impl Tray {
    /// Create the tray icon and menu showing `hosts`.
    pub fn new(ctx: &egui::Context, hosts: &[Host]) -> Result<Self, String> {
        #[cfg(windows)]
        {
            Ok(Self { inner: platform::Inner::new(ctx, hosts)? })
        }
        #[cfg(not(windows))]
        {
            let _ = (ctx, hosts);
            Ok(Self {})
        }
    }

    /// Replace the host entries in the tray menu.
    pub fn set_hosts(&self, hosts: &[Host]) {
        #[cfg(windows)]
        self.inner.set_hosts(hosts);
        #[cfg(not(windows))]
        let _ = hosts;
    }
}

/// Drain pending tray menu clicks.
pub fn poll() -> Vec<TrayCommand> {
    #[cfg(windows)]
    {
        platform::drain()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}
