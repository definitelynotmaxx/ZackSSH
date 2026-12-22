//! The ZackSSH desktop app: one frameless window with a persistent sidebar.
//!
//! The sidebar lists saved hosts in its upper section and the currently open
//! sessions below them. The Hosts start page is the dashboard for managing
//! saved hosts and paints the bundled mountain wallpaper behind its cards.
//! Sessions keep running while the window is hidden in the system tray.
//!
//! The native Windows title bar is replaced by a theme-aware custom title bar
//! with drag, minimize, maximize/restore and close controls.
//!
//! All chrome is painted with the tokens from [`crate::theme`], and every icon
//! comes from [`crate::widgets::paint_icon`], so no Unicode symbol or emoji is
//! required.

use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, Frame, Id, Layout, Margin,
    PointerButton, Pos2, Rect, ResizeDirection, Response, RichText, ScrollArea, Sense, Stroke,
    StrokeKind, Ui, UiBuilder, Vec2,
};
use uuid::Uuid;
use zackssh::config::{
    AuthConfig, ConfigPaths, Host, HostStore, KeyStore, MAX_TERMINAL_FONT_SIZE,
    MIN_TERMINAL_FONT_SIZE, MacroActionConfig, MacroConfig, MacrosFile, Settings, Theme,
    ThemeStore, load_macros_file, write_atomic,
};
use zackssh::macros::{KeyChord, MacroEngine};
use zackssh::secrets::SecretStore;
use zackssh::ssh::{AuthPromptKind, SessionConfig};
use zackssh::zackkey::{self, ExportSelection, ImportOptions};

use crate::session::{AppSession, Bridge, SessionState};
use crate::terminal;
use crate::theme::{self, Metrics, Palette};
use crate::tray::{self, Tray, TrayCommand};
use crate::updater::Version;
use crate::updater::ui::{Notice as UpdateNotice, UpdateUi};
use crate::widgets::{self, ButtonStyle, Icon};

use crate::plugins::manager::{Effect, PluginNotice};
use crate::plugins::runtime::HostInfo;
use crate::plugins::ui as plugin_ui;
use crate::plugins::{PluginManager, PluginsUi};
use zackssh::plugins::{PluginLimits, PluginPaths};

/// How long a toast stays on screen, in seconds.
const TOAST_TTL: f64 = 4.5;

/// Sidebar width in points.
const SIDEBAR_WIDTH: f32 = 264.0;

/// Gap between host cards in the grid.
const CARD_GAP: f32 = 14.0;

/// Minimum host card width before the grid drops a column.
const CARD_MIN_WIDTH: f32 = 300.0;

/// Host card height.
const CARD_HEIGHT: f32 = 128.0;

/// Height of the custom title bar.
const TITLE_BAR_HEIGHT: f32 = 40.0;

/// PTY size requested before the first frame measures the real viewport.
const DEFAULT_COLS: u16 = 100;
const DEFAULT_ROWS: u16 = 30;

/// Everything the entry point preloads before the main window is created.
pub struct DashboardInit {
    pub paths: ConfigPaths,
    pub settings: Settings,
    pub hosts: Result<HostStore, String>,
    pub keys: Result<KeyStore, String>,
    /// Single-instance guard held for the process lifetime.
    pub guard: Option<crate::instance::InstanceGuard>,
}

/// Which hosts the dashboard grid shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HostFilter {
    All,
    Favorites,
    Other,
}

impl HostFilter {
    fn matches(self, host: &Host) -> bool {
        match self {
            HostFilter::All => true,
            HostFilter::Favorites => host.favorite,
            HostFilter::Other => !host.favorite,
        }
    }
}

/// A deferred UI action, applied after the frame has been drawn so that the UI
/// closures never mutate application state while it is borrowed.
#[derive(Clone)]
enum Action {
    Select(String),
    Connect(String),
    Edit(String),
    Delete(String),
    NewHost,
    ToggleFavorite(String),
    OpenSettings,
    ShowDashboard,
    ActivateSession(usize),
    CloseSession(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ToastKind {
    Info,
    Success,
    Error,
}

struct Toast {
    text: String,
    kind: ToastKind,
    born: f64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AuthKind {
    Agent,
    Key,
    Password,
}

/// The host editor's working copy.
struct EditorState {
    original: Option<String>,
    id: Uuid,
    name: String,
    address: String,
    port: String,
    user: String,
    auth: AuthKind,
    key_path: String,
    password: String,
    save_password: bool,
    favorite: bool,
    theme: Option<String>,
    icon: String,
    password_id: Option<Uuid>,
    key_id: Option<Uuid>,
    jump_host_id: Option<Uuid>,
    error: Option<String>,
}

impl EditorState {
    fn new_host() -> Self {
        Self {
            original: None,
            id: Uuid::new_v4(),
            name: String::new(),
            address: String::new(),
            port: "22".to_owned(),
            user: String::new(),
            auth: AuthKind::Agent,
            key_path: String::new(),
            password: String::new(),
            save_password: false,
            favorite: false,
            theme: None,
            icon: String::new(),
            password_id: None,
            key_id: None,
            jump_host_id: None,
            error: None,
        }
    }

    fn from_host(host: &Host, secrets: Option<&SecretStore>) -> Self {
        let (auth, key_path) = match &host.auth {
            AuthConfig::Agent => (AuthKind::Agent, String::new()),
            AuthConfig::Key { path } => (AuthKind::Key, path.clone()),
            AuthConfig::Password => (AuthKind::Password, String::new()),
        };
        let mut password = String::new();
        let mut save_password = false;
        let mut error = None;
        if host.auth.kind() == "password"
            && let Some(encoded) = &host.password_enc
        {
            match secrets {
                Some(store) => match store.decrypt(encoded) {
                    Ok(value) => {
                        password = value;
                        save_password = true;
                    }
                    Err(err) => {
                        error = Some(format!(
                            "The saved password could not be decrypted ({err}). Enter it again to save a new one."
                        ));
                    }
                },
                None => {
                    error = Some(
                        "Encrypted password storage is unavailable. Enter the password again or clear it."
                            .to_owned(),
                    );
                }
            }
        }
        Self {
            original: Some(host.name.clone()),
            id: host.id,
            name: host.name.clone(),
            address: host.address.clone(),
            port: host.port.to_string(),
            user: host.user.clone(),
            auth,
            key_path,
            password,
            save_password,
            favorite: host.favorite,
            theme: host.theme.clone(),
            icon: host.icon.clone().unwrap_or_default(),
            password_id: host.password_id,
            key_id: host.key_id,
            jump_host_id: host.jump_host_id,
            error,
        }
    }
}

/// Tabs of the settings dialog.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    General,
    KeyCommands,
    Keychain,
    Plugins,
}

/// Editable row of the key commands tab.
struct MacroRow {
    key: String,
    label: String,
    command: String,
    newline: bool,
    /// Extra actions of an existing multi-action macro are preserved even
    /// though the editor exposes the first `send` action as the command.
    extra: Vec<MacroActionConfig>,
}

impl MacroRow {
    fn from_config(config: &MacroConfig) -> Self {
        let mut command = String::new();
        let mut newline = true;
        let mut extra = Vec::new();
        let mut actions = config.actions.iter();
        if let Some(MacroActionConfig::Send { text, newline: has_newline }) = actions.next() {
            command = text.clone();
            newline = *has_newline;
        }
        extra.extend(actions.cloned());
        Self { key: config.key.clone(), label: config.label.clone(), command, newline, extra }
    }

    fn blank(existing: &[MacroRow]) -> Self {
        let key = (1..=12)
            .map(|number| format!("F{number}"))
            .find(|candidate| {
                !existing.iter().any(|row| row.key.trim().eq_ignore_ascii_case(candidate))
            })
            .unwrap_or_default();
        Self { key, label: String::new(), command: String::new(), newline: true, extra: Vec::new() }
    }

    fn to_config(&self) -> Result<MacroConfig, String> {
        let key = self.key.trim().to_owned();
        if key.is_empty() {
            return Err("a key is required (for example F3 or Ctrl+Shift+R)".to_owned());
        }
        KeyChord::parse(&key).map_err(|err| format!("invalid key {key:?}: {err}"))?;
        let mut actions =
            vec![MacroActionConfig::Send { text: self.command.clone(), newline: self.newline }];
        actions.extend(self.extra.iter().cloned());
        Ok(MacroConfig { key, label: self.label.trim().to_owned(), actions })
    }
}

fn build_macros(rows: &[MacroRow]) -> Result<(MacrosFile, MacroEngine), String> {
    let mut macros = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let config =
            row.to_config().map_err(|err| format!("Key command #{}: {err}.", index + 1))?;
        macros.push(config);
    }
    let file = MacrosFile { macros };
    let engine = MacroEngine::from_file(&file).map_err(|err| err.to_string())?;
    Ok((file, engine))
}

/// The settings dialog's working copy.
struct SettingsDraft {
    tab: SettingsTab,
    theme: String,
    font_size: f32,
    tray_mode: bool,
    autostart: bool,
    /// Check for a newer release on every start.
    auto_update: bool,
    macros: Vec<MacroRow>,
    error: Option<String>,
    /// Keychain export: include managed keys.
    kc_export_keys: bool,
    /// Keychain export: include hosts.
    kc_export_hosts: bool,
    /// Keychain export: include saved passwords.
    kc_export_passwords: bool,
    /// Keychain export: include application settings.
    kc_export_settings: bool,
    /// Vault password used when exporting.
    kc_password: String,
    /// Vault password entered for the next import.
    kc_import_password: String,
    /// Apply the file's settings during import.
    kc_import_apply_settings: bool,
    /// Last keychain status message and whether it was an error.
    kc_status: Option<(String, bool)>,
}

impl SettingsDraft {
    /// Fresh keychain section defaults.
    fn keychain_defaults() -> Self {
        Self {
            tab: SettingsTab::General,
            theme: String::new(),
            font_size: 0.0,
            tray_mode: false,
            autostart: false,
            auto_update: true,
            macros: Vec::new(),
            error: None,
            kc_export_keys: true,
            kc_export_hosts: true,
            kc_export_passwords: true,
            kc_export_settings: false,
            kc_password: String::new(),
            kc_import_password: String::new(),
            kc_import_apply_settings: false,
            kc_status: None,
        }
    }
}

/// The application state.
pub struct ZackApp {
    ctx: egui::Context,
    paths: ConfigPaths,
    settings: Settings,
    hosts: HostStore,
    themes: ThemeStore,
    theme: Theme,
    palette: Palette,

    bridge: Bridge,
    sessions: Vec<AppSession>,
    /// `None` shows the Hosts start page; `Some(index)` shows that session.
    active: Option<usize>,
    next_id: u64,
    macros: MacroEngine,
    secrets: Option<SecretStore>,
    keys: KeyStore,
    wallpaper: Option<egui::TextureHandle>,
    icons: crate::hosticon::HostIcons,
    clipboard: terminal::SystemClipboard,

    filter: HostFilter,
    selected: Option<String>,

    editor: Option<EditorState>,
    confirm_delete: Option<String>,
    settings_draft: Option<SettingsDraft>,
    preview_theme: Option<String>,

    secret: String,
    secret_needs_focus: bool,
    focus_terminal: bool,

    toasts: Vec<Toast>,
    action: Option<Action>,

    updater: UpdateUi,

    plugins: PluginManager,
    plugins_ui: PluginsUi,

    tray: Option<Tray>,
    tray_dirty: bool,
    tray_attempted: bool,
    /// Single-instance guard; dropped before the updater restarts the process.
    instance: Option<crate::instance::InstanceGuard>,
    quitting: bool,
    started: Instant,
}

impl ZackApp {
    /// Build the app from state preloaded by the entry point.
    pub fn new(cc: &eframe::CreationContext<'_>, init: DashboardInit) -> anyhow::Result<Self> {
        let DashboardInit { paths, settings, hosts, keys, guard } = init;
        let themes = ThemeStore::load(&paths.themes_dir());
        let theme = themes.resolve(Some(&settings.theme)).clone();
        theme::install_fonts(&cc.egui_ctx);
        let palette = theme::install(&cc.egui_ctx, &theme);
        let bridge = Bridge::new(&cc.egui_ctx)?;

        let mut startup_errors = Vec::new();
        let wallpaper = match crate::wallpaper::load(&cc.egui_ctx) {
            Ok(texture) => Some(texture),
            Err(err) => {
                startup_errors.push(err);
                None
            }
        };
        let mut host_store = HostStore::default();
        match hosts {
            Ok(store) => host_store = store,
            Err(err) => startup_errors.push(format!("Could not load hosts: {err}")),
        }

        let secrets = match SecretStore::load_or_create(&paths.secrets_key_file()) {
            Ok(store) => Some(store),
            Err(err) => {
                startup_errors.push(format!("Encrypted password storage is unavailable: {err}"));
                None
            }
        };

        let mut key_store = KeyStore::default();
        match keys {
            Ok(store) => key_store = store,
            Err(err) => startup_errors.push(format!("Could not load keys: {err}")),
        }

        let macros = match load_macros_file(&paths.macros_file()) {
            Ok(file) => match MacroEngine::from_file(&file) {
                Ok(engine) => engine,
                Err(err) => {
                    startup_errors.push(format!("Could not load key commands: {err}"));
                    MacroEngine::default()
                }
            },
            Err(err) => {
                startup_errors.push(format!("Could not load key commands: {err}"));
                MacroEngine::default()
            }
        };

        let icons_dir = paths.dir().join("icons");
        let current_version = zackssh::updater::check::parse_version(env!("CARGO_PKG_VERSION"))
            .unwrap_or_else(|_| Version::new(0, 0, 0));
        let skipped = settings
            .skipped_version
            .as_deref()
            .and_then(|text| zackssh::updater::check::parse_version(text).ok());
        let updater = UpdateUi::new(paths.dir(), current_version, settings.auto_update, skipped);
        let plugins =
            PluginManager::new(PluginPaths::new(paths.dir()), PluginLimits::default(), None);
        let mut app = Self {
            ctx: cc.egui_ctx.clone(),
            paths,
            settings,
            hosts: host_store,
            themes,
            theme,
            palette,
            bridge,
            sessions: Vec::new(),
            active: None,
            next_id: 1,
            macros,
            secrets,
            keys: key_store,
            wallpaper,
            icons: crate::hosticon::HostIcons::new(icons_dir),
            clipboard: terminal::SystemClipboard::new(),
            filter: HostFilter::All,
            selected: None,
            editor: None,
            confirm_delete: None,
            settings_draft: None,
            preview_theme: None,
            secret: String::new(),
            secret_needs_focus: false,
            focus_terminal: false,
            toasts: Vec::new(),
            action: None,
            updater,
            plugins,
            plugins_ui: PluginsUi::new(),
            tray: None,
            tray_dirty: false,
            tray_attempted: false,
            instance: guard,
            quitting: false,
            started: Instant::now(),
        };

        for message in startup_errors {
            app.toast(message, ToastKind::Error);
        }
        app.sync_tray(true);
        Ok(app)
    }

    // -- window, tray and sessions ----------------------------------------

    fn active_session(&self) -> Option<usize> {
        self.active.filter(|&index| index < self.sessions.len())
    }

    fn show_window(&mut self) {
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn is_maximized(ctx: &egui::Context) -> bool {
        ctx.input(|input| input.viewport().maximized.unwrap_or(false))
    }

    /// Create, update or remove the tray icon so it matches the settings.
    fn sync_tray(&mut self, force: bool) {
        if !self.settings.ready_mode || !tray::SUPPORTED {
            self.tray = None;
            self.tray_dirty = false;
            self.tray_attempted = false;
            return;
        }
        if force {
            self.tray_attempted = false;
        }
        if self.tray.is_none() {
            if self.tray_attempted {
                return;
            }
            self.tray_attempted = true;
            match Tray::new(&self.ctx, self.hosts.hosts()) {
                Ok(tray) => {
                    self.tray = Some(tray);
                    self.tray_dirty = false;
                }
                Err(err) => {
                    self.tray_dirty = false;
                    self.toast(err, ToastKind::Error);
                }
            }
            return;
        }
        if force || self.tray_dirty {
            if let Some(tray) = &self.tray {
                tray.set_hosts(self.hosts.hosts());
            }
            self.tray_dirty = false;
        }
    }

    /// State that must run even while the window is hidden in the tray.
    fn logic_impl(&mut self) {
        let close_requested = self.ctx.input(|input| input.viewport().close_requested());
        if close_requested && !self.quitting && self.settings.ready_mode && tray::SUPPORTED {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }

        self.pump();

        // A second launch asked this instance to show itself.
        if self.instance.as_ref().is_some_and(crate::instance::InstanceGuard::take_show_request) {
            self.show_window();
        }

        self.updater.maybe_auto_check();
        let notices = self.updater.poll();
        self.handle_update_notices(notices);

        self.poll_plugins();

        for command in tray::poll() {
            match command {
                TrayCommand::Open => self.show_window(),
                TrayCommand::Settings => {
                    self.show_window();
                    self.open_settings();
                }
                TrayCommand::Connect(name) => {
                    self.show_window();
                    self.connect_host(&name);
                }
                TrayCommand::Quit => {
                    self.quitting = true;
                    self.disconnect_all();
                    self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        self.sync_tray(false);
    }

    /// Drain pending session events.
    fn pump(&mut self) {
        while let Some((id, event)) = self.bridge.try_recv() {
            let Some(index) = self.sessions.iter().position(|session| session.id == id) else {
                continue;
            };
            let was_pending = self.sessions[index].is_pending();
            self.sessions[index].apply(event);
            let awaiting = matches!(self.sessions[index].state, SessionState::Awaiting(_));
            let connected = matches!(self.sessions[index].state, SessionState::Connected);
            if awaiting {
                if self.active != Some(index) {
                    self.secret.clear();
                }
                self.active = Some(index);
                self.secret_needs_focus = true;
            } else if was_pending && connected && self.active == Some(index) {
                self.focus_terminal = true;
            }
        }
    }

    fn disconnect_all(&mut self) {
        for session in &self.sessions {
            session.handle.disconnect();
        }
    }

    // -- plugins ----------------------------------------------------------

    /// Drain the plugin manager's background work and apply its side effects.
    ///
    /// Runs every frame (even while hidden in the tray, so plugins keep
    /// working): toasts are surfaced, clipboard/notification effects applied,
    /// and `on_load` is called on any newly runnable plugin.
    fn poll_plugins(&mut self) {
        let notices = self.plugins.poll();
        self.handle_plugin_notices(notices);

        for effect in self.plugins.take_effects() {
            match effect {
                Effect::Clipboard(text) => {
                    terminal::ClipboardAccess::set_text(&mut self.clipboard, &text);
                }
                Effect::Notify { title, body } => {
                    let text = if body.is_empty() { title } else { format!("{title}: {body}") };
                    self.toast(text, ToastKind::Info);
                }
            }
        }

        let infos = self.host_infos();
        self.plugins.load_enabled(&infos);
    }

    /// Turn plugin notices into toasts.
    fn handle_plugin_notices(&mut self, notices: Vec<PluginNotice>) {
        for notice in notices {
            match notice {
                PluginNotice::Info(text) => self.toast(text, ToastKind::Info),
                PluginNotice::Error(text) => self.toast(text, ToastKind::Error),
                PluginNotice::Disabled { name, reason } => {
                    self.toast(reason.message(&name), ToastKind::Error);
                }
            }
        }
    }

    /// A secret-free snapshot of the saved hosts, for the `hosts:read`
    /// capability. Never includes passwords or key material.
    fn host_infos(&self) -> Vec<HostInfo> {
        self.hosts
            .hosts()
            .iter()
            .map(|host| HostInfo {
                name: host.name.clone(),
                address: host.address.clone(),
                port: host.port,
                user: host.user.clone(),
                auth: host.auth.kind().to_owned(),
            })
            .collect()
    }

    fn connect_host(&mut self, name: &str) {
        let Some(host) = self.hosts.get(name).cloned() else {
            self.toast(format!("Host \"{name}\" no longer exists"), ToastKind::Error);
            return;
        };
        let mut config = SessionConfig::from_host(&host);
        if let Some(encoded) = &host.password_enc {
            match self.secrets.as_ref() {
                Some(store) => match store.decrypt(encoded) {
                    Ok(password) => config.password = Some(password),
                    Err(err) => {
                        self.toast(
                            format!(
                                "Could not decrypt the saved password for {}: {err}. You will be asked for it.",
                                host.name
                            ),
                            ToastKind::Error,
                        );
                    }
                },
                None => self.toast(
                    "Encrypted password storage is unavailable; you will be asked for the password.",
                    ToastKind::Error,
                ),
            }
        }
        self.spawn_session(config, host.theme.clone());
    }

    fn spawn_session(&mut self, config: SessionConfig, theme_override: Option<String>) {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let handle = self.bridge.spawn(id, &config, DEFAULT_COLS, DEFAULT_ROWS);
        let since = self.started.elapsed().as_secs_f64();
        let mut session = AppSession::new(id, &config, DEFAULT_COLS, DEFAULT_ROWS, since, handle);
        session.theme = theme_override;
        self.sessions.push(session);
        self.active = Some(self.sessions.len() - 1);
        self.focus_terminal = true;
        self.plugins.notify_connect(&config.name);
    }

    fn reconnect(&mut self, index: usize) {
        let Some(old) = self.sessions.get(index) else {
            return;
        };
        let config = old.config.clone();
        let theme_override = old.theme.clone();
        let (cols, rows) = old.size;
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let handle = self.bridge.spawn(id, &config, cols, rows);
        let since = self.started.elapsed().as_secs_f64();
        let mut session = AppSession::new(id, &config, cols, rows, since, handle);
        session.theme = theme_override;
        if let Some(slot) = self.sessions.get_mut(index) {
            let old = std::mem::replace(slot, session);
            old.handle.disconnect();
        }
        self.active = Some(index);
        self.focus_terminal = true;
        self.secret_needs_focus = false;
    }

    fn close_session(&mut self, index: usize) {
        if index >= self.sessions.len() {
            return;
        }
        let session = self.sessions.remove(index);
        session.handle.disconnect();
        self.plugins.notify_disconnect(&session.name);
        match self.active {
            Some(active) if active == index => {
                self.active = if self.sessions.is_empty() {
                    None
                } else {
                    Some(active.min(self.sessions.len() - 1))
                };
            }
            Some(active) if active > index => {
                self.active = Some(active - 1);
            }
            _ => {}
        }
        self.secret.clear();
        self.focus_terminal = self.active.is_some();
    }

    // -- event handling ---------------------------------------------------

    fn dispatch(&mut self, action: Action) {
        match action {
            Action::Select(name) => self.selected = Some(name),
            Action::Connect(name) => self.connect_host(&name),
            Action::Edit(name) => {
                if let Some(host) = self.hosts.get(&name).cloned() {
                    let editor = EditorState::from_host(&host, self.secrets.as_ref());
                    self.editor = Some(editor);
                }
            }
            Action::Delete(name) => self.confirm_delete = Some(name),
            Action::NewHost => self.editor = Some(EditorState::new_host()),
            Action::ToggleFavorite(name) => {
                if self.hosts.toggle_favorite(&name).is_some() {
                    self.persist_hosts();
                }
            }
            Action::OpenSettings => self.open_settings(),
            Action::ShowDashboard => {
                self.active = None;
                self.focus_terminal = false;
            }
            Action::ActivateSession(index) => {
                if index < self.sessions.len() {
                    if self.active != Some(index) {
                        self.secret.clear();
                    }
                    self.active = Some(index);
                    self.focus_terminal = true;
                    if matches!(self.sessions[index].state, SessionState::Awaiting(_)) {
                        self.secret_needs_focus = true;
                    }
                }
            }
            Action::CloseSession(index) => self.close_session(index),
        }
    }

    fn open_settings(&mut self) {
        self.preview_theme = None;
        let (macros, error) = match load_macros_file(&self.paths.macros_file()) {
            Ok(file) => (file.macros.iter().map(MacroRow::from_config).collect(), None),
            Err(err) => (Vec::new(), Some(format!("Could not load key commands: {err}"))),
        };
        self.settings_draft = Some(SettingsDraft {
            tab: SettingsTab::General,
            theme: self.settings.theme.clone(),
            font_size: self.settings.terminal_font_size,
            tray_mode: self.settings.ready_mode && tray::SUPPORTED,
            autostart: self.settings.autostart && tray::SUPPORTED,
            auto_update: self.settings.auto_update,
            macros,
            error,
            ..SettingsDraft::keychain_defaults()
        });
    }

    /// Apply a theme immediately while the settings dialog is open.
    fn preview_theme(&mut self, id: &str) {
        if !self.themes.contains(id) {
            return;
        }
        let theme = self.themes.resolve(Some(id)).clone();
        self.theme = theme;
        self.palette = theme::install(&self.ctx, &self.theme);
        self.preview_theme = Some(id.to_owned());
        self.ctx.request_repaint();
    }

    /// Revert any live theme preview and close the settings dialog.
    fn cancel_settings(&mut self) {
        if self.preview_theme.take().is_some() {
            let theme = self.themes.resolve(Some(&self.settings.theme)).clone();
            self.theme = theme;
            self.palette = theme::install(&self.ctx, &self.theme);
        }
        self.settings_draft = None;
    }

    fn save_settings(&mut self) {
        let Some(draft) = self.settings_draft.take() else {
            return;
        };
        if !self.themes.contains(&draft.theme) {
            self.settings_draft = Some(SettingsDraft {
                error: Some("Choose a theme from the list.".to_owned()),
                ..draft
            });
            return;
        }

        let (macro_file, macro_engine) = match build_macros(&draft.macros) {
            Ok(result) => result,
            Err(message) => {
                self.settings_draft = Some(SettingsDraft { error: Some(message), ..draft });
                return;
            }
        };
        let macro_body = match macro_file.to_toml() {
            Ok(body) => body,
            Err(err) => {
                self.settings_draft = Some(SettingsDraft {
                    error: Some(format!("Could not save key commands: {err}")),
                    ..draft
                });
                return;
            }
        };

        let previous = self.settings.clone();
        if (draft.autostart || previous.autostart)
            && let Err(message) = crate::autostart::apply(draft.autostart)
        {
            self.settings_draft = Some(SettingsDraft { error: Some(message), ..draft });
            return;
        }

        let macro_text =
            format!("# ZackSSH key commands - edited in the desktop app.\n{macro_body}");
        if let Err(err) = write_atomic(&self.paths.macros_file(), &macro_text) {
            let _ = crate::autostart::apply(previous.autostart);
            self.settings_draft = Some(SettingsDraft {
                error: Some(format!("Could not save key commands: {err}")),
                ..draft
            });
            return;
        }
        self.macros = macro_engine;

        self.settings.theme = draft.theme.clone();
        self.settings.terminal_font_size =
            draft.font_size.clamp(MIN_TERMINAL_FONT_SIZE, MAX_TERMINAL_FONT_SIZE);
        self.settings.ready_mode = draft.tray_mode && tray::SUPPORTED;
        self.settings.autostart = draft.autostart && tray::SUPPORTED && self.settings.ready_mode;
        self.settings.auto_update = draft.auto_update;

        if let Err(err) = self.settings.save(&self.paths.settings_file()) {
            self.settings = previous;
            let _ = crate::autostart::apply(self.settings.autostart);
            self.settings_draft = Some(SettingsDraft {
                error: Some(format!("Could not save settings: {err}")),
                ..draft
            });
            return;
        }

        let theme = self.themes.resolve(Some(&self.settings.theme)).clone();
        self.theme = theme;
        self.palette = theme::install(&self.ctx, &self.theme);
        self.preview_theme = None;
        self.sync_tray(true);
        self.updater.set_preferences(self.settings.auto_update, self.skipped_version());
        self.toast("Settings saved", ToastKind::Success);
    }

    /// The skipped version from the persisted settings, if it parses.
    fn skipped_version(&self) -> Option<Version> {
        self.settings
            .skipped_version
            .as_deref()
            .and_then(|text| zackssh::updater::check::parse_version(text).ok())
    }

    /// Persist a "skip this version" choice and refresh the updater policy.
    fn persist_skipped(&mut self, version: &Version) {
        self.settings.skipped_version = Some(version.to_string());
        if let Err(err) = self.settings.save(&self.paths.settings_file()) {
            self.toast(format!("Could not save settings: {err}"), ToastKind::Error);
            return;
        }
        self.updater.set_preferences(self.settings.auto_update, self.skipped_version());
    }

    /// Act on the notices produced by the updater UI and worker.
    fn handle_update_notices(&mut self, notices: Vec<UpdateNotice>) {
        for notice in notices {
            match notice {
                UpdateNotice::Info(message) => self.toast(message, ToastKind::Success),
                UpdateNotice::Error(message) => self.toast(message, ToastKind::Error),
                UpdateNotice::SkipVersion(version) => self.persist_skipped(&version),
                UpdateNotice::StartDownload(release) => self.updater.start_download(release),
                UpdateNotice::Restart { path, version } => self.restart_into(&path, &version),
                UpdateNotice::Dismiss => self.updater.dismiss(),
            }
        }
    }

    /// Disconnect sessions, flush settings, swap in the downloaded binary and
    /// restart. On any failure the running version is left untouched.
    fn restart_into(&mut self, path: &std::path::Path, version: &Version) {
        self.disconnect_all();
        if let Err(err) = self.settings.save(&self.paths.settings_file()) {
            self.toast(format!("Could not save settings before restart: {err}"), ToastKind::Error);
            return;
        }
        // Release the single-instance lock so the replacement can take it.
        self.instance = None;
        match self.updater.perform_restart(path, version) {
            Ok(()) => {
                self.quitting = true;
                self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(err) => {
                self.toast(format!("The update could not be applied: {err}"), ToastKind::Error);
            }
        }
    }

    // -- keychain ---------------------------------------------------------

    /// Export the selected categories to a `.zackkey` file chosen by the user.
    /// Returns a `(message, is_error)` pair for the status line.
    fn keychain_export(&mut self, draft: &SettingsDraft) -> (String, bool) {
        let selection = ExportSelection {
            keys: draft.kc_export_keys,
            hosts: draft.kc_export_hosts,
            passwords: draft.kc_export_passwords,
            settings: draft.kc_export_settings,
        };
        if !selection.any() {
            return ("Select at least one category to export.".to_owned(), true);
        }
        let Some(secrets) = self.secrets.as_ref() else {
            return ("Encrypted password storage is unavailable.".to_owned(), true);
        };
        let Some(path) = rfd::FileDialog::new()
            .set_title("Export keychain")
            .set_file_name("zackssh-keychain.zackkey")
            .add_filter("ZackSSH keychain", &["zackkey"])
            .save_file()
        else {
            return ("Export cancelled.".to_owned(), false);
        };
        let payload = match zackkey::build_payload(
            self.hosts.hosts(),
            &self.keys,
            secrets,
            &self.paths.keys_dir(),
            Some(&self.settings),
            selection,
        ) {
            Ok(payload) => payload,
            Err(err) => return (format!("Export failed: {err}"), true),
        };
        match zackkey::write_zackkey_file(&path, &draft.kc_password, &payload) {
            Ok(()) => (
                format!(
                    "Exported {} host(s), {} key(s) and {} password(s) to {}.",
                    payload.hosts.len(),
                    payload.keys.len(),
                    payload.passwords.len(),
                    path.display()
                ),
                false,
            ),
            Err(err) => (format!("Export failed: {err}"), true),
        }
    }

    /// Merge a `.zackkey` file chosen by the user into the local stores.
    fn keychain_import(&mut self, draft: &SettingsDraft) -> (String, bool) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Import keychain")
            .add_filter("ZackSSH keychain", &["zackkey"])
            .pick_file()
        else {
            return ("Import cancelled.".to_owned(), false);
        };
        let Some(secrets) = self.secrets.as_ref() else {
            return ("Encrypted password storage is unavailable.".to_owned(), true);
        };
        let keys_dir = self.paths.keys_dir();
        let options = ImportOptions { apply_settings: draft.kc_import_apply_settings };
        let context = zackkey::ImportContext {
            keys_dir: &keys_dir,
            secrets,
            settings: Some(&mut self.settings),
            options,
        };
        let summary = zackkey::import_zackkey_file(
            &path,
            &draft.kc_import_password,
            &mut self.hosts,
            &mut self.keys,
            context,
        );
        let summary = match summary {
            Ok(summary) => summary,
            Err(err) => return (format!("Import failed: {err}"), true),
        };
        if let Err(err) = self.hosts.save(&self.paths.hosts_file()) {
            return (format!("Imported but could not save hosts: {err}"), true);
        }
        if let Err(err) = self.keys.save(&self.paths.keys_file()) {
            return (format!("Imported but could not save keys: {err}"), true);
        }
        if summary.settings_applied {
            if let Err(err) = self.settings.save(&self.paths.settings_file()) {
                return (format!("Imported but could not save settings: {err}"), true);
            }
            let theme = self.themes.resolve(Some(&self.settings.theme)).clone();
            self.theme = theme;
            self.palette = theme::install(&self.ctx, &self.theme);
        }
        self.tray_dirty = true;
        (summary.describe(), false)
    }

    // -- persistence ------------------------------------------------------

    fn persist_hosts(&mut self) {
        if let Err(err) = self.hosts.save(&self.paths.hosts_file()) {
            self.toast(format!("Could not save hosts: {err}"), ToastKind::Error);
        }
        self.tray_dirty = true;
    }

    fn save_editor(&mut self, editor: &EditorState) -> Result<(), String> {
        let port: u16 = editor
            .port
            .trim()
            .parse()
            .map_err(|_| "Port must be a number between 1 and 65535.".to_owned())?;
        let auth = match editor.auth {
            AuthKind::Agent => AuthConfig::Agent,
            AuthKind::Key => AuthConfig::Key { path: editor.key_path.trim().to_owned() },
            AuthKind::Password => AuthConfig::Password,
        };
        let password_enc = if matches!(&auth, AuthConfig::Password) && editor.save_password {
            if editor.password.is_empty() {
                return Err("Enter a password or uncheck \"Save password\".".to_owned());
            }
            let store = self
                .secrets
                .as_ref()
                .ok_or_else(|| "Encrypted password storage is unavailable.".to_owned())?;
            let encrypted = store
                .encrypt(&editor.password)
                .map_err(|err| format!("Could not encrypt the password: {err}"))?;
            Some(encrypted)
        } else {
            None
        };
        let password_id =
            password_enc.as_ref().map(|_| editor.password_id.unwrap_or_else(Uuid::new_v4));
        let host = Host {
            id: editor.id,
            name: editor.name.trim().to_owned(),
            address: editor.address.trim().to_owned(),
            port,
            user: editor.user.trim().to_owned(),
            auth,
            theme: editor.theme.clone(),
            favorite: editor.favorite,
            icon: {
                let value = editor.icon.trim();
                if value.is_empty() { None } else { Some(value.to_owned()) }
            },
            password_enc,
            password_id,
            key_id: editor.key_id,
            jump_host_id: editor.jump_host_id,
        };
        host.validate()?;
        match &editor.original {
            Some(original) => self.hosts.update(original, host)?,
            None => self.hosts.add(host)?,
        }
        self.selected = Some(editor.name.trim().to_owned());
        self.persist_hosts();
        Ok(())
    }

    fn delete_host(&mut self, name: &str) {
        if self.hosts.remove(name).is_some() {
            if self.selected.as_deref() == Some(name) {
                self.selected = None;
            }
            self.persist_hosts();
            self.toast(format!("Deleted {name}"), ToastKind::Info);
        }
    }

    fn toast(&mut self, text: impl Into<String>, kind: ToastKind) {
        let born = self.started.elapsed().as_secs_f64();
        self.toasts.push(Toast { text: text.into(), kind, born });
        if self.toasts.len() > 5 {
            self.toasts.remove(0);
        }
    }

    // -- secrets and status ------------------------------------------------

    fn active_prompt(&self) -> Option<(AuthPromptKind, String, String)> {
        let index = self.active_session()?;
        let session = self.sessions.get(index)?;
        match &session.state {
            SessionState::Awaiting(prompt) => {
                Some((prompt.kind, prompt.message.clone(), session.name.clone()))
            }
            _ => None,
        }
    }

    fn submit_secret(&mut self) {
        let secret = std::mem::take(&mut self.secret);
        if let Some(index) = self.active_session()
            && let Some(session) = self.sessions.get_mut(index)
        {
            session.handle.secret(secret);
        }
        self.secret_needs_focus = false;
    }

    fn cancel_secret(&mut self) {
        self.secret.clear();
        self.secret_needs_focus = false;
        if let Some(index) = self.active_session()
            && let Some(session) = self.sessions.get_mut(index)
        {
            session.handle.cancel();
        }
    }

    // -- layout -----------------------------------------------------------

    fn layout(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let outer = ui.max_rect();
        let active = self.active_session();

        egui::Panel::top("zack-titlebar")
            .exact_size(TITLE_BAR_HEIGHT)
            .frame(Frame::NONE.fill(palette.sidebar))
            .show(ui, |ui| self.title_bar(ui));

        egui::Panel::bottom("zack-status")
            .exact_size(30.0)
            .frame(Frame::NONE.fill(palette.sidebar).inner_margin(Margin::symmetric(16, 4)))
            .show(ui, |ui| self.status_bar(ui));

        egui::Panel::left("zack-sidebar")
            .exact_size(SIDEBAR_WIDTH)
            .frame(Frame::NONE.fill(palette.sidebar).inner_margin(Margin::symmetric(12, 14)))
            .show(ui, |ui| self.sidebar(ui));

        if let Some(index) = active {
            egui::CentralPanel::default()
                .frame(Frame::NONE.fill(palette.bg).inner_margin(Margin::symmetric(12, 10)))
                .show(ui, |ui| {
                    theme::paint_background(
                        ui.painter(),
                        ui.max_rect().expand2(Vec2::new(12.0, 10.0)),
                        &palette,
                    );
                    self.session_view(ui, index);
                });
        } else {
            egui::CentralPanel::default()
                .frame(Frame::NONE.fill(palette.bg).inner_margin(Margin::symmetric(26, 20)))
                .show(ui, |ui| {
                    crate::wallpaper::paint(
                        ui.painter(),
                        ui.max_rect().expand2(Vec2::new(26.0, 20.0)),
                        &palette,
                        self.wallpaper.as_ref(),
                    );
                    self.dashboard(ui);
                });
        }

        self.resize_edges(ui, outer);
    }

    /// Invisible resize handles around the frameless window. They are added
    /// after the panels so they sit on top at the window border, while the
    /// title bar buttons keep their own corner.
    fn resize_edges(&mut self, ui: &mut Ui, outer: Rect) {
        if Self::is_maximized(&self.ctx) {
            return;
        }
        let w = 5.0;
        let corner = 10.0;
        let controls_left = outer.right() - 3.0 * 46.0;
        let zones = [
            (
                Rect::from_min_max(outer.left_top(), Pos2::new(controls_left, outer.top() + w)),
                ResizeDirection::North,
                CursorIcon::ResizeNorth,
            ),
            (
                Rect::from_min_max(
                    Pos2::new(outer.left(), outer.bottom() - w),
                    outer.right_bottom(),
                ),
                ResizeDirection::South,
                CursorIcon::ResizeSouth,
            ),
            (
                Rect::from_min_max(outer.left_top(), Pos2::new(outer.left() + w, outer.bottom())),
                ResizeDirection::West,
                CursorIcon::ResizeWest,
            ),
            (
                Rect::from_min_max(
                    Pos2::new(outer.right() - w, outer.top() + TITLE_BAR_HEIGHT),
                    outer.right_bottom(),
                ),
                ResizeDirection::East,
                CursorIcon::ResizeEast,
            ),
            (
                Rect::from_min_max(
                    outer.left_top(),
                    Pos2::new(outer.left() + corner, outer.top() + corner),
                ),
                ResizeDirection::NorthWest,
                CursorIcon::ResizeNorthWest,
            ),
            (
                Rect::from_min_max(
                    Pos2::new(outer.left(), outer.bottom() - corner),
                    Pos2::new(outer.left() + corner, outer.bottom()),
                ),
                ResizeDirection::SouthWest,
                CursorIcon::ResizeSouthWest,
            ),
            (
                Rect::from_min_max(
                    Pos2::new(outer.right() - corner, outer.bottom() - corner),
                    outer.right_bottom(),
                ),
                ResizeDirection::SouthEast,
                CursorIcon::ResizeSouthEast,
            ),
        ];

        for (index, (rect, direction, cursor)) in zones.into_iter().enumerate() {
            if !rect.is_positive() {
                continue;
            }
            let response = ui
                .interact(rect, ui.make_persistent_id(("zack-resize", index)), Sense::drag())
                .on_hover_cursor(cursor);
            if response.drag_started() {
                self.ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
            }
        }
    }

    fn title_bar(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let rect = ui.max_rect();
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, palette.border));

        let controls_width = 3.0 * 46.0;
        let drag_rect =
            Rect::from_min_max(rect.min, Pos2::new(rect.right() - controls_width, rect.bottom()));
        let drag = ui.interact(
            drag_rect,
            ui.make_persistent_id("zack-title-drag"),
            Sense::click_and_drag(),
        );
        if drag.double_clicked() {
            let maximize = !Self::is_maximized(&self.ctx);
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(maximize));
        } else if drag.drag_started_by(PointerButton::Primary) {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }

        let page = match self.active_session() {
            Some(index) => self.sessions[index].name.clone(),
            None => "Hosts".to_owned(),
        };
        let logo_rect = Rect::from_min_size(
            Pos2::new(drag_rect.left() + 14.0, drag_rect.center().y - 9.0),
            Vec2::splat(18.0),
        );
        widgets::paint_logo(ui.painter(), logo_rect, &palette);
        let title_rect = ui.painter().text(
            Pos2::new(logo_rect.right() + 9.0, drag_rect.center().y),
            Align2::LEFT_CENTER,
            "ZackSSH",
            theme::semibold(13.0),
            palette.fg,
        );
        ui.painter().text(
            Pos2::new(title_rect.right() + 9.0, drag_rect.center().y),
            Align2::LEFT_CENTER,
            format!("/ {page}"),
            theme::regular(13.0),
            palette.dim,
        );

        let controls_rect =
            Rect::from_min_max(Pos2::new(rect.right() - controls_width, rect.top()), rect.max);
        let maximized = Self::is_maximized(&self.ctx);
        let mut window_action = None;

        // Plugin toolbar buttons, right-aligned just before the window controls.
        let infos = self.host_infos();
        let toolbars = self.plugins.render_toolbars(&infos);
        let mut toolbar_click: Option<(String, String)> = None;
        if !toolbars.is_empty() {
            let right = controls_rect.left() - 10.0;
            let left = (right - 360.0).max(drag_rect.left() + 180.0);
            if right > left {
                let strip = Rect::from_min_max(
                    Pos2::new(left, rect.top()),
                    Pos2::new(right, rect.bottom()),
                );
                ui.scope_builder(
                    UiBuilder::new().max_rect(strip).layout(Layout::right_to_left(Align::Center)),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        for button in &toolbars {
                            let response =
                                widgets::button(ui, &button.label, ButtonStyle::Ghost, &palette);
                            if response.on_hover_text(&button.name).clicked() {
                                toolbar_click = Some((button.id.clone(), button.button_id.clone()));
                            }
                        }
                    },
                );
            }
        }
        if let Some((id, button_id)) = toolbar_click {
            self.plugins.toolbar_click(&id, &button_id);
        }

        ui.scope_builder(
            UiBuilder::new().max_rect(controls_rect).layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let buttons = [
                    (Icon::Minimize, 0u8),
                    (if maximized { Icon::Restore } else { Icon::Maximize }, 1u8),
                    (Icon::Close, 2u8),
                ];
                for (icon, action) in buttons {
                    let (button_rect, response) =
                        ui.allocate_exact_size(Vec2::new(46.0, rect.height()), Sense::click());
                    let response = response.on_hover_cursor(CursorIcon::PointingHand);
                    let hovered = response.hovered();
                    let is_close = action == 2;
                    let (fill, color) = if is_close && hovered {
                        (palette.error, palette.on_accent)
                    } else if hovered {
                        (palette.raised, palette.fg)
                    } else {
                        (Color32::TRANSPARENT, palette.dim)
                    };
                    if fill != Color32::TRANSPARENT {
                        ui.painter().rect_filled(button_rect, CornerRadius::same(0), fill);
                    }
                    widgets::paint_icon(
                        ui.painter(),
                        Rect::from_center_size(button_rect.center(), Vec2::splat(16.0)),
                        icon,
                        color,
                    );
                    if response.clicked() {
                        window_action = Some(action);
                    }
                }
            },
        );

        match window_action {
            Some(0) => {
                self.ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }
            Some(1) => {
                let maximize = !Self::is_maximized(&self.ctx);
                self.ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(maximize));
            }
            Some(2) => {
                self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            _ => {}
        }
    }

    // -- dashboard --------------------------------------------------------

    fn sidebar(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let full = ui.available_rect_before_wrap();
        let footer_height = 40.0;
        let footer_top = (full.bottom() - footer_height).max(full.top());
        let body_rect = Rect::from_min_max(full.min, Pos2::new(full.right(), footer_top));
        let footer_rect = Rect::from_min_max(Pos2::new(full.left(), footer_top), full.max);
        let mut action = None;

        ui.scope_builder(
            UiBuilder::new().max_rect(body_rect).layout(Layout::top_down(Align::Min)),
            |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                if nav_row(ui, &palette, Icon::Server, "Hosts", self.active_session().is_none())
                    .clicked()
                {
                    action = Some(Action::ShowDashboard);
                }
                ui.add_space(2.0);
                if widgets::button_sized(
                    ui,
                    "New host",
                    Some(Icon::Plus),
                    ButtonStyle::Primary,
                    &palette,
                    Some(ui.available_width()),
                    36.0,
                )
                .clicked()
                {
                    action = Some(Action::NewHost);
                }
                ui.add_space(2.0);

                let area = ui.available_rect_before_wrap();
                if area.width() <= 0.0 || area.height() <= 0.0 {
                    return;
                }
                let entries: Vec<Host> = self
                    .hosts
                    .search("")
                    .into_iter()
                    .filter_map(|index| self.hosts.hosts().get(index).cloned())
                    .collect();
                let favorites = entries.iter().filter(|host| host.favorite).count();
                let others = entries.len() - favorites;
                let hosts_height = hosts_content_height(favorites, others, entries.is_empty())
                    .min((area.height() * 0.60).max(80.0))
                    .max(24.0);
                let hosts_rect =
                    Rect::from_min_size(area.min, Vec2::new(area.width(), hosts_height));
                let sessions_top = (hosts_rect.bottom() + 12.0).min(area.bottom());
                let below_hosts =
                    Rect::from_min_max(Pos2::new(area.left(), sessions_top), area.max);

                // Plugin sidebar panels occupy a bounded strip above the
                // sessions, so a chatty plugin cannot push sessions off-screen.
                let infos = self.host_infos();
                let panels = self.plugins.render_panels(&infos);
                let panels_height = if panels.is_empty() {
                    0.0
                } else {
                    (below_hosts.height() * 0.35).clamp(64.0, 220.0)
                };
                let panels_rect = Rect::from_min_size(
                    below_hosts.min,
                    Vec2::new(below_hosts.width(), panels_height),
                );
                let sessions_rect = Rect::from_min_max(
                    Pos2::new(below_hosts.left(), below_hosts.top() + panels_height),
                    below_hosts.max,
                );

                if !panels.is_empty() {
                    ui.scope_builder(
                        UiBuilder::new().max_rect(panels_rect).layout(Layout::top_down(Align::Min)),
                        |ui| {
                            let (line, _) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), 1.0),
                                Sense::hover(),
                            );
                            ui.painter().hline(
                                line.x_range(),
                                line.center().y,
                                Stroke::new(1.0, palette.border),
                            );
                            ui.add_space(6.0);
                            ScrollArea::vertical()
                                .id_salt("zack-sidebar-plugins")
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 8.0;
                                    for panel in &panels {
                                        widgets::section_label(
                                            ui,
                                            &panel.name.to_uppercase(),
                                            &palette,
                                        );
                                        ui.add_space(2.0);
                                        plugin_ui::render_panel(
                                            ui,
                                            panel,
                                            &mut self.plugins,
                                            &palette,
                                        );
                                    }
                                });
                        },
                    );
                }

                ui.scope_builder(
                    UiBuilder::new().max_rect(hosts_rect).layout(Layout::top_down(Align::Min)),
                    |ui| {
                        if entries.is_empty() {
                            widgets::section_label(ui, "HOSTS", &palette);
                        } else {
                            let favorites: Vec<&Host> =
                                entries.iter().filter(|host| host.favorite).collect();
                            let others: Vec<&Host> =
                                entries.iter().filter(|host| !host.favorite).collect();
                            ScrollArea::vertical()
                                .id_salt("zack-sidebar-hosts")
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    if !favorites.is_empty() {
                                        widgets::section_label(ui, "FAVORITES", &palette);
                                        ui.add_space(2.0);
                                        for host in &favorites {
                                            let selected = self.selected.as_deref()
                                                == Some(host.name.as_str());
                                            let response = widgets::host_row(
                                                ui,
                                                host,
                                                &palette,
                                                selected,
                                                &self.icons,
                                            );
                                            if response.double_clicked() {
                                                action = Some(Action::Connect(host.name.clone()));
                                            } else if response.clicked() {
                                                action = Some(Action::Select(host.name.clone()));
                                            }
                                        }
                                        ui.add_space(10.0);
                                    }
                                    if !others.is_empty() {
                                        let title = if favorites.is_empty() {
                                            "HOSTS"
                                        } else {
                                            "OTHER HOSTS"
                                        };
                                        widgets::section_label(ui, title, &palette);
                                        ui.add_space(2.0);
                                        for host in &others {
                                            let selected = self.selected.as_deref()
                                                == Some(host.name.as_str());
                                            let response = widgets::host_row(
                                                ui,
                                                host,
                                                &palette,
                                                selected,
                                                &self.icons,
                                            );
                                            if response.double_clicked() {
                                                action = Some(Action::Connect(host.name.clone()));
                                            } else if response.clicked() {
                                                action = Some(Action::Select(host.name.clone()));
                                            }
                                        }
                                    }
                                });
                        }
                    },
                );

                ui.scope_builder(
                    UiBuilder::new().max_rect(sessions_rect).layout(Layout::top_down(Align::Min)),
                    |ui| {
                        let (line, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 1.0),
                            Sense::hover(),
                        );
                        ui.painter().hline(
                            line.x_range(),
                            line.center().y,
                            Stroke::new(1.0, palette.border),
                        );
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            widgets::section_label(ui, "SESSIONS", &palette);
                            if !self.sessions.is_empty() {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(
                                        RichText::new(self.sessions.len().to_string())
                                            .font(theme::regular(10.5))
                                            .color(palette.faint),
                                    );
                                });
                            }
                        });
                        if self.sessions.is_empty() {
                            return;
                        }
                        ui.add_space(2.0);
                        let rows: Vec<(usize, u64, String, String, Color32)> = self
                            .sessions
                            .iter()
                            .enumerate()
                            .map(|(index, session)| {
                                let (dot, _) = session_status(&session.state, &palette);
                                (
                                    index,
                                    session.id,
                                    session.name.clone(),
                                    session.endpoint.clone(),
                                    dot,
                                )
                            })
                            .collect();
                        let active = self.active_session();
                        ScrollArea::vertical()
                            .id_salt("zack-sidebar-sessions")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                for (index, id, name, endpoint, dot) in rows {
                                    let selected = active == Some(index);
                                    let row_id = ui.make_persistent_id(("zack-session-close", id));
                                    let row = session_row(
                                        ui, &palette, &name, &endpoint, dot, selected, row_id,
                                    );
                                    if row.close {
                                        action = Some(Action::CloseSession(index));
                                    } else if row.select {
                                        action = Some(Action::ActivateSession(index));
                                    }
                                }
                            });
                    },
                );
            },
        );

        ui.scope_builder(
            UiBuilder::new().max_rect(footer_rect).layout(Layout::top_down(Align::Min)),
            |ui| {
                ui.painter().hline(
                    footer_rect.x_range(),
                    footer_rect.top() + 0.5,
                    Stroke::new(1.0, palette.border),
                );
                ui.add_space(7.0);
                if widgets::button_sized(
                    ui,
                    "Settings",
                    Some(Icon::Gear),
                    ButtonStyle::Ghost,
                    &palette,
                    Some(footer_rect.width()),
                    32.0,
                )
                .clicked()
                {
                    action = Some(Action::OpenSettings);
                }
            },
        );

        if action.is_some() {
            self.action = action;
        }
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let (rect, _) = ui.allocate_exact_size(Vec2::new(8.0, 16.0), Sense::hover());
            if let Some(index) = self.active_session() {
                let session = &self.sessions[index];
                let (dot, label) = session_status(&session.state, &palette);
                ui.painter().circle_filled(rect.center(), 3.5, dot);
                ui.label(RichText::new(label).font(theme::regular(11.5)).color(palette.dim));
                ui.label(
                    RichText::new(&session.endpoint).font(theme::mono(11.0)).color(palette.faint),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(&session.name)
                            .font(theme::regular(11.0))
                            .color(palette.faint),
                    );
                });
            } else {
                let host_count = self.hosts.hosts().len();
                ui.painter().circle_filled(rect.center(), 3.5, palette.accent);
                ui.label(RichText::new("Hosts").font(theme::regular(11.5)).color(palette.dim));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let hosts = if host_count == 1 {
                        "1 host".to_owned()
                    } else {
                        format!("{host_count} hosts")
                    };
                    ui.label(RichText::new(hosts).font(theme::regular(11.0)).color(palette.faint));
                });
            }
        });
    }

    fn dashboard(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let total = self.hosts.hosts().len();
        let favorites = self.hosts.hosts().iter().filter(|host| host.favorite).count();
        let mut action = None;

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(54.0), Sense::hover());
            ui.painter().rect(
                rect,
                CornerRadius::same(15),
                palette.surface,
                Stroke::new(1.0, palette.border),
                StrokeKind::Inside,
            );
            widgets::paint_icon(
                ui.painter(),
                Rect::from_center_size(rect.center(), Vec2::splat(24.0)),
                Icon::Server,
                palette.accent,
            );
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new("Hosts").font(theme::semibold(30.0)).color(palette.fg));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::button_with_icon(
                    ui,
                    "New host",
                    Icon::Plus,
                    ButtonStyle::Primary,
                    &palette,
                )
                .clicked()
                {
                    action = Some(Action::NewHost);
                }
            });
        });
        ui.add_space(18.0);

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if widgets::filter_chip(
                ui,
                "All",
                total,
                palette.accent,
                self.filter == HostFilter::All,
                &palette,
            )
            .clicked()
            {
                self.filter = HostFilter::All;
            }
            if widgets::filter_chip(
                ui,
                "Favorites",
                favorites,
                palette.warning,
                self.filter == HostFilter::Favorites,
                &palette,
            )
            .clicked()
            {
                self.filter = HostFilter::Favorites;
            }
            if widgets::filter_chip(
                ui,
                "Other",
                total - favorites,
                palette.dim,
                self.filter == HostFilter::Other,
                &palette,
            )
            .clicked()
            {
                self.filter = HostFilter::Other;
            }
        });
        ui.add_space(14.0);

        let entries: Vec<Host> = self
            .hosts
            .search("")
            .into_iter()
            .filter_map(|index| self.hosts.hosts().get(index).cloned())
            .filter(|host| self.filter.matches(host))
            .collect();

        if entries.is_empty() {
            self.empty_state(ui, &palette);
            if action.is_some() {
                self.action = action;
            }
            return;
        }

        let available = ui.available_width();
        let columns =
            (((available + CARD_GAP) / (CARD_MIN_WIDTH + CARD_GAP)).floor() as usize).max(1);
        let card_width =
            ((available - CARD_GAP * (columns as f32 - 1.0)) / columns as f32).max(180.0);
        let mut popup_action = None;

        ScrollArea::vertical().id_salt("zack-dashboard-scroll").auto_shrink([false, false]).show(
            ui,
            |ui| {
                ui.spacing_mut().item_spacing = Vec2::new(CARD_GAP, CARD_GAP);
                for row in entries.chunks(columns) {
                    ui.horizontal(|ui| {
                        for host in row {
                            let selected = self.selected.as_deref() == Some(host.name.as_str());
                            let card = widgets::host_card(
                                ui,
                                host,
                                &palette,
                                selected,
                                Vec2::new(card_width, CARD_HEIGHT),
                                &self.icons,
                            );
                            if card.response.double_clicked() {
                                action = Some(Action::Connect(host.name.clone()));
                            } else if card.response.clicked() {
                                action = Some(Action::Select(host.name.clone()));
                            }
                            if card.favorite.clicked() {
                                action = Some(Action::ToggleFavorite(host.name.clone()));
                            }

                            let menu_frame = Frame::NONE
                                .fill(palette.surface)
                                .stroke(Stroke::new(1.0, palette.border_strong))
                                .corner_radius(CornerRadius::same(Metrics::RADIUS))
                                .inner_margin(Margin::same(4))
                                .shadow(egui::Shadow {
                                    offset: [0, 8],
                                    blur: 22,
                                    spread: 0,
                                    color: Color32::from_black_alpha(70),
                                });
                            egui::Popup::menu(&card.menu).frame(menu_frame).width(190.0).show(
                                |ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    if widgets::menu_item(
                                        ui,
                                        "Open session",
                                        Some(Icon::Enter),
                                        false,
                                        &palette,
                                    ) {
                                        popup_action = Some(Action::Connect(host.name.clone()));
                                        ui.close();
                                    }
                                    if widgets::menu_item(
                                        ui,
                                        "Edit host",
                                        Some(Icon::Pencil),
                                        false,
                                        &palette,
                                    ) {
                                        popup_action = Some(Action::Edit(host.name.clone()));
                                        ui.close();
                                    }
                                    let (fav_label, fav_icon) = if host.favorite {
                                        ("Remove from favorites", Icon::StarFilled)
                                    } else {
                                        ("Add to favorites", Icon::Star)
                                    };
                                    if widgets::menu_item(
                                        ui,
                                        fav_label,
                                        Some(fav_icon),
                                        false,
                                        &palette,
                                    ) {
                                        popup_action =
                                            Some(Action::ToggleFavorite(host.name.clone()));
                                        ui.close();
                                    }
                                    let width = ui.available_width();
                                    let (divider, _) = ui
                                        .allocate_exact_size(Vec2::new(width, 9.0), Sense::hover());
                                    ui.painter().hline(
                                        divider.x_range(),
                                        divider.center().y,
                                        Stroke::new(1.0, palette.border),
                                    );
                                    if widgets::menu_item(
                                        ui,
                                        "Delete host",
                                        Some(Icon::Trash),
                                        true,
                                        &palette,
                                    ) {
                                        popup_action = Some(Action::Delete(host.name.clone()));
                                        ui.close();
                                    }
                                },
                            );
                        }
                    });
                }
            },
        );

        if popup_action.is_some() {
            action = popup_action;
        }
        if action.is_some() {
            self.action = action;
        }
    }

    fn empty_state(&mut self, ui: &mut Ui, palette: &Palette) {
        let filtered = self.filter != HostFilter::All;
        let mut show_all = false;
        let mut add_host = false;

        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.14).clamp(24.0, 110.0));
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(60.0), Sense::hover());
            let tile = Rect::from_center_size(rect.center(), Vec2::splat(60.0));
            ui.painter().rect_filled(tile, CornerRadius::same(17), palette.surface);
            ui.painter().rect_stroke(
                tile,
                CornerRadius::same(17),
                Stroke::new(1.0, palette.border),
                StrokeKind::Inside,
            );
            widgets::paint_icon(
                ui.painter(),
                Rect::from_center_size(rect.center(), Vec2::splat(28.0)),
                Icon::Server,
                palette.accent,
            );
            ui.add_space(14.0);
            let (title, subtitle) = if filtered {
                ("Nothing in this view", "Switch filters or add a new host.")
            } else {
                ("No hosts yet", "Add your first server to get started.")
            };
            ui.label(RichText::new(title).font(theme::semibold(20.0)).color(palette.fg));
            ui.add_space(3.0);
            ui.label(RichText::new(subtitle).font(theme::regular(12.5)).color(palette.dim));
            ui.add_space(16.0);
            if filtered {
                if widgets::button(ui, "Show all hosts", ButtonStyle::Secondary, palette).clicked()
                {
                    show_all = true;
                }
            } else if widgets::button_with_icon(
                ui,
                "Add your first host",
                Icon::Plus,
                ButtonStyle::Primary,
                palette,
            )
            .clicked()
            {
                add_host = true;
            }
        });

        if show_all {
            self.filter = HostFilter::All;
        }
        if add_host {
            self.action = Some(Action::NewHost);
        }
    }

    // -- session ----------------------------------------------------------

    fn session_view(&mut self, ui: &mut Ui, index: usize) {
        let palette = self.palette;
        let Some(session_ref) = self.sessions.get(index) else {
            return;
        };
        let theme = match session_ref.theme.as_deref() {
            Some(id) if self.themes.contains(id) => self.themes.resolve(Some(id)).clone(),
            _ => self.theme.clone(),
        };
        let now = self.started.elapsed().as_secs_f64();
        let font_size = self.settings.terminal_font_size;
        let focus_request = std::mem::take(&mut self.focus_terminal);
        let mut reconnect = false;
        let mut close = false;
        let mut cancel = false;
        let mut font_changed = None;

        let macros = &self.macros;
        let clipboard = &mut self.clipboard;
        let Some(session) = self.sessions.get_mut(index) else {
            return;
        };
        if session.terminal.font_size != font_size {
            session.terminal.font_size = font_size;
        }
        let ended = matches!(session.state, SessionState::Ended { .. });

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let (avatar, _) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::hover());
            widgets::paint_avatar_round(ui.painter(), avatar, &session.name);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(
                    RichText::new(&session.name).font(theme::semibold(15.0)).color(palette.fg),
                );
                ui.label(
                    RichText::new(&session.endpoint).font(theme::mono(11.0)).color(palette.dim),
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if ended {
                    if widgets::button_sized(
                        ui,
                        "Close session",
                        None,
                        ButtonStyle::Secondary,
                        &palette,
                        None,
                        28.0,
                    )
                    .clicked()
                    {
                        close = true;
                    }
                    if widgets::button_sized(
                        ui,
                        "Reconnect",
                        Some(Icon::Enter),
                        ButtonStyle::Primary,
                        &palette,
                        None,
                        28.0,
                    )
                    .clicked()
                    {
                        reconnect = true;
                    }
                } else {
                    let (dot, label) = session_status(&session.state, &palette);
                    let width = widgets::status_pill_width(ui.painter(), label);
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 24.0), Sense::hover());
                    widgets::draw_status_pill(ui.painter(), rect, label, dot, &palette);
                }
            });
        });
        ui.add_space(10.0);

        match session.state.clone() {
            SessionState::Connected => {
                let area = ui.available_rect_before_wrap();
                let radius = CornerRadius::same(Metrics::RADIUS_LG);
                ui.painter().rect_filled(area, radius, palette.term_bg);
                let inner = area.shrink2(Vec2::new(12.0, 10.0));
                let mut output = terminal::TerminalOutput::default();
                ui.scope_builder(
                    UiBuilder::new().max_rect(inner).layout(Layout::top_down(Align::Min)),
                    |ui| {
                        output = terminal::show(
                            ui,
                            &mut session.terminal,
                            &mut session.emulator,
                            &theme,
                            &palette,
                            focus_request,
                            macros,
                            clipboard,
                        );
                    },
                );
                let border = if output.focused { palette.accent } else { palette.border };
                ui.painter().rect_stroke(
                    area,
                    radius,
                    Stroke::new(1.0, border),
                    StrokeKind::Inside,
                );
                if let Some((cols, rows)) = output.resize {
                    session.size = (cols, rows);
                    session.handle.resize(cols, rows);
                }
                if !output.input.is_empty() {
                    session.handle.input(output.input);
                }
                if output.disconnect {
                    session.handle.disconnect();
                }
                if output.reconnect {
                    reconnect = true;
                }
                font_changed = output.font_changed;
            }
            SessionState::Connecting | SessionState::Awaiting(_) => {
                let mut cancel_clicked = false;
                center_card(ui, |ui| {
                    ui.add(egui::Spinner::new().size(26.0).color(palette.accent));
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new(format!("Connecting to {}", session.name))
                            .font(theme::semibold(17.0))
                            .color(palette.fg),
                    );
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(&session.endpoint).font(theme::mono(12.0)).color(palette.dim),
                    );
                    ui.add_space(8.0);
                    let elapsed = (now - session.since).max(0.0);
                    ui.label(
                        RichText::new(format!("{} - {elapsed:.0}s", session.stage.label()))
                            .font(theme::medium(11.5))
                            .color(palette.accent),
                    );
                    ui.add_space(18.0);
                    if widgets::button(ui, "Cancel", ButtonStyle::Secondary, &palette).clicked() {
                        cancel_clicked = true;
                    }
                });
                if cancel_clicked {
                    cancel = true;
                }
            }
            SessionState::Ended { reason, clean } => {
                let (title, tint, icon, icon_color) = if clean {
                    ("Session closed", palette.surface, Icon::Terminal, palette.dim)
                } else {
                    ("Connection failed", palette.error_soft, Icon::Close, palette.error)
                };
                let mut reconnect_clicked = false;
                let mut close_clicked = false;
                center_card(ui, |ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(48.0), Sense::hover());
                    let tile = Rect::from_center_size(rect.center(), Vec2::splat(48.0));
                    ui.painter().rect_filled(tile, CornerRadius::same(14), tint);
                    widgets::paint_icon(
                        ui.painter(),
                        Rect::from_center_size(rect.center(), Vec2::splat(22.0)),
                        icon,
                        icon_color,
                    );
                    ui.add_space(12.0);
                    ui.label(RichText::new(title).font(theme::semibold(18.0)).color(if clean {
                        palette.fg
                    } else {
                        palette.error
                    }));
                    ui.add_space(4.0);
                    ui.label(RichText::new(&reason).font(theme::regular(12.0)).color(palette.dim));
                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        if widgets::button_with_icon(
                            ui,
                            "Reconnect",
                            Icon::Enter,
                            ButtonStyle::Primary,
                            &palette,
                        )
                        .clicked()
                        {
                            reconnect_clicked = true;
                        }
                        if widgets::button(ui, "Close session", ButtonStyle::Secondary, &palette)
                            .clicked()
                        {
                            close_clicked = true;
                        }
                    });
                });
                if reconnect_clicked {
                    reconnect = true;
                } else if close_clicked {
                    close = true;
                }
            }
        }

        if let Some(size) = font_changed {
            self.settings.terminal_font_size = size;
            if let Err(err) = self.settings.save(&self.paths.settings_file()) {
                self.toast(format!("Could not save settings: {err}"), ToastKind::Error);
            }
        }
        if reconnect {
            self.reconnect(index);
        } else if close {
            self.close_session(index);
        } else if cancel && let Some(session) = self.sessions.get(index) {
            session.handle.cancel();
        }
    }

    // -- overlays ---------------------------------------------------------

    fn draw_toasts(&mut self) {
        if self.toasts.is_empty() {
            return;
        }
        let ctx = self.ctx.clone();
        let now = self.started.elapsed().as_secs_f64();
        self.toasts.retain(|toast| now - toast.born < TOAST_TTL);
        if self.toasts.is_empty() {
            return;
        }
        let palette = self.palette;
        let mut dismiss = None;

        egui::Area::new(Id::unique("zack-toasts"))
            .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-18.0, -46.0))
            .order(egui::Order::Foreground)
            .interactable(true)
            .show(&ctx, |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    for (index, toast) in self.toasts.iter().enumerate() {
                        let age = (now - toast.born) as f32;
                        let fade =
                            (1.0 - ((age - (TOAST_TTL as f32 - 1.0)) / 1.0)).clamp(0.25, 1.0);
                        let accent = match toast.kind {
                            ToastKind::Info => palette.accent,
                            ToastKind::Success => palette.success,
                            ToastKind::Error => palette.error,
                        };
                        let out = Frame::NONE
                            .fill(palette.surface)
                            .stroke(Stroke::new(1.0, palette.border_strong.gamma_multiply(fade)))
                            .corner_radius(CornerRadius::same(Metrics::RADIUS))
                            .inner_margin(Margin::symmetric(12, 10))
                            .show(ui, |ui| {
                                ui.set_max_width(340.0);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    let (dot, _) = ui
                                        .allocate_exact_size(Vec2::new(8.0, 16.0), Sense::hover());
                                    ui.painter().circle_filled(
                                        dot.center(),
                                        3.5,
                                        accent.gamma_multiply(fade),
                                    );
                                    ui.label(
                                        RichText::new(&toast.text)
                                            .font(theme::regular(12.5))
                                            .color(palette.fg.gamma_multiply(fade)),
                                    );
                                });
                            });
                        if ui
                            .interact(
                                out.response.rect,
                                Id::unique(("toast", index)),
                                Sense::click(),
                            )
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .clicked()
                        {
                            dismiss = Some(index);
                        }
                    }
                });
            });

        if let Some(index) = dismiss
            && index < self.toasts.len()
        {
            self.toasts.remove(index);
        }
    }

    fn draw_modals(&mut self) {
        if self.confirm_delete.is_some() {
            self.confirm_modal();
        }
        if self.editor.is_some() {
            self.editor_modal();
        }
        if self.settings_draft.is_some() {
            self.settings_modal();
        }
        if self.active_prompt().is_some() {
            self.secret_modal();
        }
        let ctx = self.ctx.clone();
        let palette = self.palette;
        let notices = self.updater.show(&ctx, &palette);
        self.handle_update_notices(notices);
        self.plugins_ui.consent_modal(&ctx, &mut self.plugins, &palette);
    }

    fn modal_frame(palette: &Palette) -> Frame {
        Frame::NONE
            .fill(palette.surface)
            .stroke(Stroke::new(1.0, palette.border))
            .corner_radius(CornerRadius::same(14))
            .inner_margin(Margin::same(20))
            .shadow(egui::Shadow {
                offset: [0, 12],
                blur: 32,
                spread: 0,
                color: Color32::from_black_alpha(110),
            })
    }

    fn secret_modal(&mut self) {
        let Some((kind, message, name)) = self.active_prompt() else {
            return;
        };
        let ctx = self.ctx.clone();
        let palette = self.palette;
        let mut submit = false;
        let mut cancel = false;

        let response = egui::Modal::new(Id::unique("zack-secret"))
            .frame(Self::modal_frame(&palette))
            .backdrop_color(Color32::from_black_alpha(130))
            .show(&ctx, |ui| {
                ui.set_width(380.0);
                ui.label(RichText::new(kind.title()).font(theme::semibold(19.0)).color(palette.fg));
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!("{name} - {message}"))
                        .font(theme::regular(12.0))
                        .color(palette.dim),
                );
                ui.add_space(10.0);
                let field = widgets::password_edit(ui, &mut self.secret, "Enter secret", &palette);
                if self.secret_needs_focus {
                    field.request_focus();
                    self.secret_needs_focus = false;
                }
                if field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                    submit = true;
                }
                ui.add_space(12.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::button_with_icon(
                        ui,
                        "Connect",
                        Icon::Enter,
                        ButtonStyle::Primary,
                        &palette,
                    )
                    .clicked()
                    {
                        submit = true;
                    }
                    if widgets::button(ui, "Cancel", ButtonStyle::Ghost, &palette).clicked() {
                        cancel = true;
                    }
                });
            });

        if response.should_close() {
            cancel = true;
        }
        if submit {
            self.submit_secret();
        } else if cancel {
            self.cancel_secret();
        }
    }

    fn settings_modal(&mut self) {
        let Some(mut draft) = self.settings_draft.take() else {
            return;
        };
        let ctx = self.ctx.clone();
        let palette = self.palette;
        let theme_options: Vec<(String, String)> = self
            .themes
            .themes()
            .iter()
            .map(|theme| (theme.id.clone(), theme.name.clone()))
            .collect();
        let tray_supported = tray::SUPPORTED;
        let autostart_supported = crate::autostart::SUPPORTED;
        let config_dir = self.paths.dir().display().to_string();
        let key_path = self.paths.secrets_key_file().display().to_string();
        let host_count = self.hosts.len();
        let key_count = self.keys.len();
        let secrets_available = self.secrets.is_some();
        let mut save = false;
        let mut cancel = false;
        let mut chosen_theme = None;
        let mut export_requested = false;
        let mut import_requested = false;
        let mut check_now = false;
        let updater_checking = self.updater.is_checking();
        let max_scroll = (ctx.content_rect().height() - 240.0).clamp(180.0, 430.0);

        let response = egui::Modal::new(Id::unique("zack-settings"))
            .frame(Self::modal_frame(&palette))
            .backdrop_color(Color32::from_black_alpha(130))
            .show(&ctx, |ui| {
                ui.set_width(620.0);
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
                ui.label(RichText::new("Settings").font(theme::semibold(20.0)).color(palette.fg));
                ui.label(
                    RichText::new("Personalise ZackSSH, startup and terminal key commands.")
                        .font(theme::regular(12.0))
                        .color(palette.dim),
                );
                ui.add_space(4.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(560.0, 36.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        widgets::segmented(
                            ui,
                            &mut draft.tab,
                            &[
                                (SettingsTab::General, "General"),
                                (SettingsTab::KeyCommands, "Key commands"),
                                (SettingsTab::Keychain, "Keychain"),
                                (SettingsTab::Plugins, "Plugins"),
                            ],
                            &palette,
                        );
                    },
                );
                ui.add_space(6.0);

                ScrollArea::vertical()
                    .id_salt("zack-settings-scroll")
                    .max_height(max_scroll)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        match draft.tab {
                            SettingsTab::General => {
                                widgets::section_label(ui, "APPEARANCE", &palette);
                                Frame::NONE
                                    .fill(palette.bg)
                                    .stroke(Stroke::new(1.0, palette.border))
                                    .corner_radius(CornerRadius::same(Metrics::RADIUS_LG))
                                    .inner_margin(Margin::same(14))
                                    .show(ui, |ui| {
                                        ui.spacing_mut().item_spacing = Vec2::new(8.0, 10.0);
                                        setting_row(
                                            ui,
                                            "Theme",
                                            "Colors for the app and terminal sessions.",
                                            &palette,
                                            |ui| {
                                                egui::ComboBox::from_id_salt("settings-theme")
                                                    .selected_text(
                                                        RichText::new(theme_name(
                                                            &theme_options,
                                                            &draft.theme,
                                                        ))
                                                        .font(theme::regular(12.5))
                                                        .color(palette.fg),
                                                    )
                                                    .width(190.0)
                                                    .show_ui(ui, |ui| {
                                                        for (id, name) in &theme_options {
                                                            if ui
                                                                .selectable_label(
                                                                    *id == draft.theme,
                                                                    name,
                                                                )
                                                                .clicked()
                                                            {
                                                                chosen_theme = Some(id.clone());
                                                            }
                                                        }
                                                    });
                                            },
                                        );
                                        hairline(ui, &palette);
                                        setting_row(
                                            ui,
                                            "Terminal text size",
                                            "Point size used in terminal sessions.",
                                            &palette,
                                            |ui| {
                                                if widgets::icon_button(
                                                    ui,
                                                    Icon::Plus,
                                                    ButtonStyle::Secondary,
                                                    &palette,
                                                )
                                                .clicked()
                                                {
                                                    draft.font_size = (draft.font_size + 1.0)
                                                        .min(MAX_TERMINAL_FONT_SIZE);
                                                }
                                                ui.add_sized(
                                                    [42.0, 30.0],
                                                    egui::Label::new(
                                                        RichText::new(format!(
                                                            "{:.0}",
                                                            draft.font_size
                                                        ))
                                                        .font(theme::medium(13.0))
                                                        .color(palette.fg),
                                                    )
                                                    .selectable(false),
                                                );
                                                if widgets::icon_button(
                                                    ui,
                                                    Icon::Minus,
                                                    ButtonStyle::Secondary,
                                                    &palette,
                                                )
                                                .clicked()
                                                {
                                                    draft.font_size = (draft.font_size - 1.0)
                                                        .max(MIN_TERMINAL_FONT_SIZE);
                                                }
                                            },
                                        );
                                    });
                                ui.add_space(10.0);

                                widgets::section_label(ui, "BACKGROUND & STARTUP", &palette);
                                Frame::NONE
                                    .fill(palette.bg)
                                    .stroke(Stroke::new(1.0, palette.border))
                                    .corner_radius(CornerRadius::same(Metrics::RADIUS_LG))
                                    .inner_margin(Margin::same(14))
                                    .show(ui, |ui| {
                                        ui.spacing_mut().item_spacing = Vec2::new(8.0, 10.0);
                                        let tray_description = if tray_supported {
                                            "Closing the window keeps ZackSSH and its sessions running in the system tray. Open hosts from the tray menu."
                                        } else {
                                            "Only available on Windows."
                                        };
                                        setting_row(
                                            ui,
                                            "Keep running in tray",
                                            tray_description,
                                            &palette,
                                            |ui| {
                                                if widgets::toggle(
                                                    ui,
                                                    &mut draft.tray_mode,
                                                    tray_supported,
                                                    &palette,
                                                ) && !draft.tray_mode
                                                {
                                                    draft.autostart = false;
                                                }
                                            },
                                        );
                                        hairline(ui, &palette);
                                        let autostart_description = if autostart_supported {
                                            "Launch hidden in the tray when you sign in."
                                        } else {
                                            "Only available on Windows."
                                        };
                                        setting_row(
                                            ui,
                                            "Start with Windows",
                                            autostart_description,
                                            &palette,
                                            |ui| {
                                                let enabled =
                                                    draft.tray_mode && autostart_supported;
                                                if widgets::toggle(
                                                    ui,
                                                    &mut draft.autostart,
                                                    enabled,
                                                    &palette,
                                                ) && !enabled
                                                {
                                                    draft.autostart = false;
                                                }
                                            },
                                        );
                                    });
                                ui.add_space(10.0);

                                widgets::section_label(ui, "STORAGE", &palette);
                                Frame::NONE
                                    .fill(palette.bg)
                                    .stroke(Stroke::new(1.0, palette.border))
                                    .corner_radius(CornerRadius::same(Metrics::RADIUS_LG))
                                    .inner_margin(Margin::same(14))
                                    .show(ui, |ui| {
                                        ui.spacing_mut().item_spacing.y = 3.0;
                                        ui.label(
                                            RichText::new("Configuration folder")
                                                .font(theme::medium(12.0))
                                                .color(palette.fg),
                                        );
                                        ui.label(
                                            RichText::new(&config_dir)
                                                .font(theme::mono(11.0))
                                                .color(palette.dim),
                                        );
                                        ui.add_space(8.0);
                                        ui.label(
                                            RichText::new("Encryption key file")
                                                .font(theme::medium(12.0))
                                                .color(palette.fg),
                                        );
                                        ui.label(
                                            RichText::new(&key_path)
                                                .font(theme::mono(11.0))
                                                .color(palette.dim),
                                        );
                                        ui.add_space(8.0);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(
                                                    "Saved passwords are encrypted in hosts.toml with ChaCha20-Poly1305. Keep secrets.key private: anyone who can read it can decrypt the saved passwords.",
                                                )
                                                .font(theme::regular(11.0))
                                                .color(palette.dim),
                                            )
                                            .wrap(),
                                        );
                                    });
                                ui.add_space(10.0);

                                widgets::section_label(ui, "UPDATES", &palette);
                                Frame::NONE
                                    .fill(palette.bg)
                                    .stroke(Stroke::new(1.0, palette.border))
                                    .corner_radius(CornerRadius::same(Metrics::RADIUS_LG))
                                    .inner_margin(Margin::same(14))
                                    .show(ui, |ui| {
                                        ui.spacing_mut().item_spacing = Vec2::new(8.0, 10.0);
                                        if crate::updater::ui::update_settings_row(
                                            ui,
                                            &palette,
                                            &mut draft.auto_update,
                                            updater_checking,
                                        ) {
                                            check_now = true;
                                        }
                                    });
                            }
                            SettingsTab::KeyCommands => {
                                ui.label(
                                    RichText::new("Press a key in a terminal session to send its command instead of the key's normal input. Key names look like F3, Ctrl+Shift+R or Alt+1.")
                                        .font(theme::regular(12.0))
                                        .color(palette.dim),
                                );
                                ui.add_space(8.0);
                                if draft.macros.is_empty() {
                                    ui.label(
                                        RichText::new("No key commands yet.")
                                            .font(theme::regular(12.0))
                                            .color(palette.faint),
                                    );
                                    ui.add_space(6.0);
                                }
                                let mut remove_row: Option<usize> = None;
                                for (index, row) in draft.macros.iter_mut().enumerate() {
                                    Frame::NONE
                                        .fill(palette.bg)
                                        .stroke(Stroke::new(1.0, palette.border))
                                        .corner_radius(CornerRadius::same(Metrics::RADIUS_LG))
                                        .inner_margin(Margin::same(12))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 10.0;
                                                field_sized(
                                                    ui,
                                                    &palette,
                                                    "Key",
                                                    &mut row.key,
                                                    "F3",
                                                    96.0,
                                                );
                                                field_sized(
                                                    ui,
                                                    &palette,
                                                    "Label",
                                                    &mut row.label,
                                                    "Optional",
                                                    170.0,
                                                );
                                                ui.vertical(|ui| {
                                                    ui.label(
                                                        RichText::new("On press")
                                                            .font(theme::medium(11.5))
                                                            .color(palette.dim),
                                                    );
                                                    ui.add_space(7.0);
                                                    ui.checkbox(
                                                        &mut row.newline,
                                                        RichText::new("Send Enter")
                                                            .font(theme::regular(12.5))
                                                            .color(palette.fg),
                                                    );
                                                });
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        if widgets::icon_button_tip(
                                                            ui,
                                                            Icon::Trash,
                                                            "Remove key command",
                                                            ButtonStyle::Ghost,
                                                            &palette,
                                                        )
                                                        .clicked()
                                                        {
                                                            remove_row = Some(index);
                                                        }
                                                    },
                                                );
                                            });
                                            field(
                                                ui,
                                                &palette,
                                                "Command",
                                                &mut row.command,
                                                "For example: clear",
                                            );
                                        });
                                    ui.add_space(8.0);
                                }
                                if let Some(index) = remove_row
                                    && index < draft.macros.len()
                                {
                                    draft.macros.remove(index);
                                }
                                if widgets::button_with_icon(
                                    ui,
                                    "Add key command",
                                    Icon::Plus,
                                    ButtonStyle::Secondary,
                                    &palette,
                                )
                                .clicked()
                                {
                                    let row = MacroRow::blank(&draft.macros);
                                    draft.macros.push(row);
                                }
                            }
                            SettingsTab::Keychain => {
                                widgets::section_label(ui, "EXPORT KEYCHAIN", &palette);
                                Frame::NONE
                                    .fill(palette.bg)
                                    .stroke(Stroke::new(1.0, palette.border))
                                    .corner_radius(CornerRadius::same(Metrics::RADIUS_LG))
                                    .inner_margin(Margin::same(14))
                                    .show(ui, |ui| {
                                        ui.spacing_mut().item_spacing = Vec2::new(8.0, 9.0);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(
                                                    "Write saved data to a single .zackkey file protected by one password. The password is never stored.",
                                                )
                                                .font(theme::regular(11.5))
                                                .color(palette.dim),
                                            )
                                            .wrap(),
                                        );
                                        ui.checkbox(
                                            &mut draft.kc_export_keys,
                                            RichText::new(format!("Keys ({key_count})"))
                                                .font(theme::regular(12.5))
                                                .color(palette.fg),
                                        );
                                        ui.checkbox(
                                            &mut draft.kc_export_hosts,
                                            RichText::new(format!("Hosts ({host_count})"))
                                                .font(theme::regular(12.5))
                                                .color(palette.fg),
                                        );
                                        ui.checkbox(
                                            &mut draft.kc_export_passwords,
                                            RichText::new("Saved passwords")
                                                .font(theme::regular(12.5))
                                                .color(palette.fg),
                                        );
                                        ui.checkbox(
                                            &mut draft.kc_export_settings,
                                            RichText::new("Application settings")
                                                .font(theme::regular(12.5))
                                                .color(palette.fg),
                                        );
                                        ui.add_space(2.0);
                                        ui.label(
                                            RichText::new("Vault password")
                                                .font(theme::medium(11.5))
                                                .color(palette.dim),
                                        );
                                        widgets::password_edit(
                                            ui,
                                            &mut draft.kc_password,
                                            "At least 8 characters",
                                            &palette,
                                        );
                                        let (score, label) = password_strength(&draft.kc_password);
                                        let (rect, _) = ui.allocate_exact_size(
                                            Vec2::new(ui.available_width().min(260.0), 6.0),
                                            Sense::hover(),
                                        );
                                        ui.painter().rect_filled(
                                            rect,
                                            CornerRadius::same(3),
                                            palette.border,
                                        );
                                        let mut filled = rect;
                                        filled.set_width(rect.width() * score);
                                        ui.painter().rect_filled(
                                            filled,
                                            CornerRadius::same(3),
                                            strength_color(score, &palette),
                                        );
                                        ui.label(
                                            RichText::new(format!("Strength: {label}"))
                                                .font(theme::regular(11.0))
                                                .color(palette.dim),
                                        );
                                        if !secrets_available {
                                            ui.label(
                                                RichText::new(
                                                    "Encrypted password storage is unavailable, so passwords cannot be exported.",
                                                )
                                                .font(theme::regular(11.0))
                                                .color(palette.warning),
                                            );
                                        }
                                        ui.add_space(2.0);
                                        if widgets::button_with_icon(
                                            ui,
                                            "Export to file…",
                                            Icon::Plus,
                                            ButtonStyle::Secondary,
                                            &palette,
                                        )
                                        .clicked()
                                        {
                                            export_requested = true;
                                        }
                                    });
                                ui.add_space(12.0);
                                widgets::section_label(ui, "IMPORT KEYCHAIN", &palette);
                                Frame::NONE
                                    .fill(palette.bg)
                                    .stroke(Stroke::new(1.0, palette.border))
                                    .corner_radius(CornerRadius::same(Metrics::RADIUS_LG))
                                    .inner_margin(Margin::same(14))
                                    .show(ui, |ui| {
                                        ui.spacing_mut().item_spacing = Vec2::new(8.0, 9.0);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(
                                                    "Merge a .zackkey file into this installation. Existing entries are never overwritten; colliding host names get an -imp suffix.",
                                                )
                                                .font(theme::regular(11.5))
                                                .color(palette.dim),
                                            )
                                            .wrap(),
                                        );
                                        ui.label(
                                            RichText::new("Vault password")
                                                .font(theme::medium(11.5))
                                                .color(palette.dim),
                                        );
                                        widgets::password_edit(
                                            ui,
                                            &mut draft.kc_import_password,
                                            "Password of the .zackkey file",
                                            &palette,
                                        );
                                        ui.checkbox(
                                            &mut draft.kc_import_apply_settings,
                                            RichText::new("Apply the file's application settings")
                                                .font(theme::regular(12.5))
                                                .color(palette.fg),
                                        );
                                        ui.add_space(2.0);
                                        if widgets::button_with_icon(
                                            ui,
                                            "Import from file…",
                                            Icon::Plus,
                                            ButtonStyle::Secondary,
                                            &palette,
                                        )
                                        .clicked()
                                        {
                                            import_requested = true;
                                        }
                                    });
                                if let Some((message, is_error)) = &draft.kc_status {
                                    ui.add_space(8.0);
                                    let color =
                                        if *is_error { palette.error } else { palette.success };
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(message)
                                                .font(theme::regular(12.0))
                                                .color(color),
                                        )
                                        .wrap(),
                                    );
                                }
                            }
                            SettingsTab::Plugins => {
                                self.plugins_ui.tab(ui, &mut self.plugins, &palette);
                            }
                        }
                    });

                if let Some(error) = &draft.error {
                    ui.add_space(4.0);
                    Frame::NONE
                        .fill(palette.error_soft)
                        .corner_radius(CornerRadius::same(Metrics::RADIUS))
                        .inner_margin(Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new(error)
                                    .font(theme::regular(12.0))
                                    .color(palette.error),
                            );
                        });
                }

                ui.add_space(8.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::button(ui, "Save changes", ButtonStyle::Primary, &palette)
                        .clicked()
                    {
                        save = true;
                    }
                    if widgets::button(ui, "Cancel", ButtonStyle::Ghost, &palette).clicked() {
                        cancel = true;
                    }
                });
            });

        if let Some(id) = chosen_theme {
            draft.theme = id.clone();
            self.preview_theme(&id);
        }
        if export_requested {
            draft.kc_status = Some(self.keychain_export(&draft));
        }
        if import_requested {
            draft.kc_status = Some(self.keychain_import(&draft));
        }
        if check_now {
            self.settings.auto_update = draft.auto_update;
            self.updater.set_preferences(self.settings.auto_update, self.skipped_version());
            self.updater.start_check(true);
        }
        let closed = response.should_close();
        if save {
            self.settings_draft = Some(draft);
            self.save_settings();
        } else if cancel || closed {
            self.cancel_settings();
        } else {
            self.settings_draft = Some(draft);
        }
    }

    fn editor_modal(&mut self) {
        let Some(mut editor) = self.editor.take() else {
            return;
        };
        let ctx = self.ctx.clone();
        let palette = self.palette;
        let theme_ids: Vec<String> =
            self.themes.themes().iter().map(|theme| theme.id.clone()).collect();
        let mut save = false;
        let mut cancel = false;
        let max_form = (ctx.content_rect().height() - 230.0).clamp(180.0, 560.0);

        let response = egui::Modal::new(Id::unique("zack-editor"))
            .frame(Self::modal_frame(&palette))
            .backdrop_color(Color32::from_black_alpha(130))
            .show(&ctx, |ui| {
                ui.set_width(460.0);
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
                ui.label(
                    RichText::new(if editor.original.is_some() { "Edit host" } else { "New host" })
                        .font(theme::semibold(19.0))
                        .color(palette.fg),
                );
                ui.label(
                    RichText::new(if editor.original.is_some() {
                        "Update the connection details for this server."
                    } else {
                        "Save a server to connect to it with one click."
                    })
                    .font(theme::regular(12.0))
                    .color(palette.dim),
                );
                ui.add_space(6.0);
                ScrollArea::vertical()
                    .id_salt("zack-editor-scroll")
                    .max_height(max_form)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        field(ui, &palette, "Name", &mut editor.name, "Production server");
                ui.horizontal(|ui| {
                    let spacing = ui.spacing().item_spacing.x;
                    let port_width = 80.0;
                    let address_width = (ui.available_width() - port_width - spacing).max(120.0);
                    field_sized(
                        ui,
                        &palette,
                        "Address",
                        &mut editor.address,
                        "example.com",
                        address_width,
                    );
                    field_sized(ui, &palette, "Port", &mut editor.port, "22", port_width);
                });
                field(ui, &palette, "User", &mut editor.user, "root");

                ui.add_space(2.0);
                ui.label(
                    RichText::new("Authentication").font(theme::medium(11.5)).color(palette.dim),
                );
                widgets::segmented(
                    ui,
                    &mut editor.auth,
                    &[
                        (AuthKind::Agent, "SSH agent"),
                        (AuthKind::Key, "Key file"),
                        (AuthKind::Password, "Password"),
                    ],
                    &palette,
                );
                if editor.auth == AuthKind::Key {
                    ui.add_space(4.0);
                    field(ui, &palette, "Key path", &mut editor.key_path, "~/.ssh/id_ed25519");
                } else if editor.auth == AuthKind::Password {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("Password").font(theme::medium(11.5)).color(palette.dim),
                    );
                    ui.add_space(1.0);
                    widgets::password_edit(ui, &mut editor.password, "Server password", &palette);
                    ui.add_space(4.0);
                    ui.checkbox(
                        &mut editor.save_password,
                        RichText::new("Save password (encrypted)")
                            .font(theme::regular(12.5))
                            .color(palette.fg),
                    );
                    if editor.save_password {
                        ui.label(
                            RichText::new(
                                "Stored encrypted in hosts.toml. The encryption key stays in secrets.key.",
                            )
                            .font(theme::regular(11.0))
                            .color(palette.dim),
                        );
                    }
                    ui.add_space(2.0);
                }

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.checkbox(
                        &mut editor.favorite,
                        RichText::new("Favorite").font(theme::regular(12.5)).color(palette.fg),
                    );
                    ui.add_space(12.0);
                    ui.label(RichText::new("Theme").font(theme::medium(11.5)).color(palette.dim));
                    egui::ComboBox::from_id_salt("editor-theme")
                        .selected_text(
                            RichText::new(
                                editor.theme.clone().unwrap_or_else(|| "Global theme".to_owned()),
                            )
                            .font(theme::regular(12.5))
                            .color(palette.fg),
                        )
                        .show_ui(ui, |ui| {
                            if ui.selectable_label(editor.theme.is_none(), "Global theme").clicked()
                            {
                                editor.theme = None;
                            }
                            for id in &theme_ids {
                                let is_current = editor.theme.as_deref() == Some(id.as_str());
                                if ui.selectable_label(is_current, id).clicked() {
                                    editor.theme = Some(id.clone());
                                }
                            }
                        });
                });

                ui.add_space(6.0);
                ui.label(RichText::new("Icon").font(theme::medium(11.5)).color(palette.dim));
                ui.add_space(1.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    if widgets::chip(ui, "Auto", editor.icon.trim().is_empty(), &palette).clicked()
                    {
                        editor.icon.clear();
                    }
                    for kind in crate::hosticon::IconKind::ALL {
                        let selected =
                            crate::hosticon::IconKind::from_id(editor.icon.trim()) == Some(kind);
                        if widgets::chip(ui, kind.label(), selected, &palette).clicked() {
                            editor.icon = kind.id().to_owned();
                        }
                    }
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if widgets::button(ui, "Choose image...", ButtonStyle::Secondary, &palette)
                        .clicked()
                        && let Some(path) = rfd::FileDialog::new()
                            .set_title("Choose a host icon")
                            .add_filter("Images", &["png", "jpg", "jpeg", "ico", "gif", "bmp", "webp"])
                            .pick_file()
                    {
                        editor.icon = path.to_string_lossy().into_owned();
                    }
                    let is_custom = !editor.icon.trim().is_empty()
                        && crate::hosticon::IconKind::from_id(editor.icon.trim()).is_none();
                    if is_custom {
                        ui.label(
                            RichText::new(editor.icon.clone())
                                .font(theme::regular(11.0))
                                .color(palette.dim),
                        );
                    }
                });
                ui.label(
                    RichText::new(
                        "Auto uses the website favicon for domains, otherwise a server icon.",
                    )
                    .font(theme::regular(11.0))
                    .color(palette.dim),
                );

                if let Some(error) = &editor.error {
                    Frame::NONE
                        .fill(palette.error_soft)
                        .corner_radius(CornerRadius::same(Metrics::RADIUS))
                        .inner_margin(Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new(error)
                                    .font(theme::regular(12.0))
                                    .color(palette.error),
                            );
                        });
                }
                    });

                ui.add_space(8.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::button(ui, "Save host", ButtonStyle::Primary, &palette).clicked() {
                        save = true;
                    }
                    if widgets::button(ui, "Cancel", ButtonStyle::Ghost, &palette).clicked() {
                        cancel = true;
                    }
                });
            });

        let closed = response.should_close();
        if save {
            match self.save_editor(&editor) {
                Ok(()) => self.toast("Host saved", ToastKind::Success),
                Err(message) => {
                    editor.error = Some(message);
                    self.editor = Some(editor);
                }
            }
        } else if !cancel && !closed {
            self.editor = Some(editor);
        }
    }

    fn confirm_modal(&mut self) {
        let Some(name) = self.confirm_delete.clone() else {
            return;
        };
        let ctx = self.ctx.clone();
        let palette = self.palette;
        let mut confirm = false;
        let mut cancel = false;

        let response = egui::Modal::new(Id::unique("zack-confirm"))
            .frame(Self::modal_frame(&palette))
            .backdrop_color(Color32::from_black_alpha(130))
            .show(&ctx, |ui| {
                ui.set_width(360.0);
                ui.label(
                    RichText::new("Delete host").font(theme::semibold(19.0)).color(palette.fg),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!("Delete \"{name}\"? This cannot be undone."))
                        .font(theme::regular(13.0))
                        .color(palette.dim),
                );
                ui.add_space(12.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::button_with_icon(
                        ui,
                        "Delete",
                        Icon::Trash,
                        ButtonStyle::Danger,
                        &palette,
                    )
                    .clicked()
                    {
                        confirm = true;
                    }
                    if widgets::button(ui, "Cancel", ButtonStyle::Ghost, &palette).clicked() {
                        cancel = true;
                    }
                });
            });

        if response.should_close() {
            cancel = true;
        }
        if confirm {
            self.delete_host(&name);
        }
        if confirm || cancel {
            self.confirm_delete = None;
        }
    }
}

impl eframe::App for ZackApp {
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.logic_impl();
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.icons.sync(&self.ctx, self.hosts.hosts());
        self.layout(ui);
        self.draw_toasts();
        self.draw_modals();
        if let Some(action) = self.action.take() {
            self.dispatch(action);
        }
        let pending = self.sessions.iter().any(AppSession::is_pending);
        if pending
            || !self.toasts.is_empty()
            || self.icons.is_loading()
            || self.updater.is_busy()
            || self.plugins.is_busy()
        {
            self.ctx.request_repaint_after(Duration::from_millis(100));
        }
        // Poll the single-instance wake file even while otherwise idle.
        if self.instance.is_some() {
            self.ctx.request_repaint_after(Duration::from_millis(500));
        }
    }
}

impl Drop for ZackApp {
    fn drop(&mut self) {
        self.disconnect_all();
    }
}

// -- helpers -----------------------------------------------------------------

struct SessionRowResponse {
    select: bool,
    close: bool,
}

/// A sidebar navigation row (icon + label) that highlights when active.
fn nav_row(ui: &mut Ui, palette: &Palette, icon: Icon, label: &str, selected: bool) -> Response {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    let radius = CornerRadius::same(Metrics::RADIUS_SM);
    if selected {
        ui.painter().rect(
            rect,
            radius,
            palette.surface,
            Stroke::new(1.0, palette.border),
            StrokeKind::Inside,
        );
    } else if response.hovered() {
        ui.painter().rect_filled(rect, radius, palette.raised);
    }
    widgets::paint_icon(
        ui.painter(),
        Rect::from_center_size(Pos2::new(rect.left() + 20.0, rect.center().y), Vec2::splat(16.0)),
        icon,
        if selected { palette.accent } else { palette.dim },
    );
    ui.painter().text(
        Pos2::new(rect.left() + 40.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        if selected { theme::medium(13.0) } else { theme::regular(13.0) },
        if selected { palette.fg } else { palette.dim },
    );
    response
}

/// One running session in the sidebar: status dot, name and endpoint, plus a
/// close button on the right.
fn session_row(
    ui: &mut Ui,
    palette: &Palette,
    name: &str,
    endpoint: &str,
    dot: Color32,
    selected: bool,
    id: Id,
) -> SessionRowResponse {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 46.0), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    let hovered = response.hovered();
    let radius = CornerRadius::same(Metrics::RADIUS_SM);
    if selected {
        ui.painter().rect(
            rect,
            radius,
            palette.surface,
            Stroke::new(1.0, palette.border),
            StrokeKind::Inside,
        );
        let bar = Rect::from_min_max(
            Pos2::new(rect.left() + 1.0, rect.top() + 8.0),
            Pos2::new(rect.left() + 3.0, rect.bottom() - 8.0),
        );
        ui.painter().rect_filled(bar, CornerRadius::same(1), palette.accent);
    } else if hovered {
        ui.painter().rect_filled(rect, radius, palette.raised);
    }

    ui.painter().circle_filled(Pos2::new(rect.left() + 16.0, rect.center().y), 4.0, dot);

    let text_left = rect.left() + 32.0;
    let text_right = rect.right() - 34.0;
    let clip = Rect::from_min_max(
        Pos2::new(text_left, rect.top()),
        Pos2::new(text_right.max(text_left + 20.0), rect.bottom()),
    );
    let content = ui.painter().with_clip_rect(ui.painter().clip_rect().intersect(clip));
    content.text(
        Pos2::new(text_left, rect.center().y - 8.0),
        Align2::LEFT_CENTER,
        name,
        theme::medium(12.5),
        palette.fg,
    );
    content.text(
        Pos2::new(text_left, rect.center().y + 9.0),
        Align2::LEFT_CENTER,
        endpoint,
        theme::regular(11.0),
        palette.dim,
    );

    let close_rect =
        Rect::from_center_size(Pos2::new(rect.right() - 16.0, rect.center().y), Vec2::splat(20.0));
    let close_response =
        ui.interact(close_rect, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    if close_response.hovered() {
        ui.painter().rect_filled(close_rect, CornerRadius::same(4), palette.raised);
    }
    widgets::paint_icon(
        ui.painter(),
        Rect::from_center_size(close_rect.center(), Vec2::splat(11.0)),
        Icon::Close,
        if close_response.hovered() { palette.fg } else { palette.dim },
    );
    let close = close_response.clicked();

    SessionRowResponse { select: response.clicked() && !close, close }
}

/// Estimated height of the sidebar's host list so the sessions section can sit
/// right below it instead of being pinned to the bottom.
fn hosts_content_height(favorites: usize, others: usize, empty: bool) -> f32 {
    const ROW: f32 = 48.0;
    const ROW_GAP: f32 = 2.0;
    const LABEL: f32 = 18.0;
    if empty {
        return LABEL;
    }
    let mut height = 0.0;
    if favorites > 0 {
        height += LABEL + 4.0 + favorites as f32 * (ROW + ROW_GAP) + 10.0;
    }
    if others > 0 {
        height += LABEL + 4.0 + others as f32 * (ROW + ROW_GAP);
    }
    height
}

/// Status color and label for a session state.
fn session_status(state: &SessionState, palette: &Palette) -> (Color32, &'static str) {
    match state {
        SessionState::Connecting => (palette.warning, "Connecting"),
        SessionState::Awaiting(_) => (palette.warning, "Secret needed"),
        SessionState::Connected => (palette.success, "Connected"),
        SessionState::Ended { clean: true, .. } => (palette.dim, "Closed"),
        SessionState::Ended { clean: false, .. } => (palette.error, "Disconnected"),
    }
}

/// Center a small column of content in the available area.
fn center_card(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.26).clamp(20.0, 160.0));
        content(ui);
    });
}

/// A labeled text field that fills the available width.
fn field(ui: &mut Ui, palette: &Palette, label: &str, value: &mut String, hint: &str) {
    ui.label(RichText::new(label).font(theme::medium(11.5)).color(palette.dim));
    ui.add_space(1.0);
    widgets::text_edit(ui, value, hint, palette);
    ui.add_space(4.0);
}

/// A labeled text field constrained to `width`.
fn field_sized(
    ui: &mut Ui,
    palette: &Palette,
    label: &str,
    value: &mut String,
    hint: &str,
    width: f32,
) {
    ui.vertical(|ui| {
        ui.set_width(width);
        field(ui, palette, label, value, hint);
    });
}

/// Resolve a theme id to its display name.
fn theme_name(options: &[(String, String)], id: &str) -> String {
    options
        .iter()
        .find(|(option_id, _)| option_id == id)
        .map(|(_, name)| name.clone())
        .unwrap_or_else(|| id.to_owned())
}

/// Estimate a vault password's strength as a `0.0..=1.0` score plus a label.
/// This is a lightweight heuristic (length plus character-class variety), not a
/// dictionary check; it only guides the user.
fn password_strength(password: &str) -> (f32, &'static str) {
    let len = password.chars().count();
    if len == 0 {
        return (0.0, "Enter a password");
    }
    let mut classes = 0;
    if password.chars().any(|c| c.is_ascii_lowercase()) {
        classes += 1;
    }
    if password.chars().any(|c| c.is_ascii_uppercase()) {
        classes += 1;
    }
    if password.chars().any(|c| c.is_ascii_digit()) {
        classes += 1;
    }
    if password.chars().any(|c| !c.is_ascii_alphanumeric()) {
        classes += 1;
    }
    let len_score = (len as f32 / 20.0).min(1.0);
    let class_score = classes as f32 / 4.0;
    let score = (len_score * 0.6 + class_score * 0.4).clamp(0.0, 1.0);
    let label = match score {
        s if s < 0.4 => "Weak",
        s if s < 0.7 => "Fair",
        s if s < 0.9 => "Good",
        _ => "Strong",
    };
    (score, label)
}

/// Color for a password-strength score.
fn strength_color(score: f32, palette: &Palette) -> Color32 {
    match score {
        s if s < 0.4 => palette.error,
        s if s < 0.7 => palette.warning,
        _ => palette.success,
    }
}

/// One row of the settings dialog: text on the left, controls on the right.
fn setting_row(
    ui: &mut Ui,
    title: &str,
    description: &str,
    palette: &Palette,
    controls: impl FnOnce(&mut Ui),
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        ui.vertical(|ui| {
            ui.set_max_width(300.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(RichText::new(title).font(theme::medium(12.5)).color(palette.fg));
            ui.add(
                egui::Label::new(
                    RichText::new(description).font(theme::regular(11.0)).color(palette.dim),
                )
                .wrap(),
            );
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| controls(ui));
    });
}

/// A thin horizontal divider spanning the available width.
fn hairline(ui: &mut Ui, palette: &Palette) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 1.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.0, palette.border));
}
