//! The ZackSSH desktop application: state, layout and event handling.
//!
//! The layout is deliberately quiet: one sidebar for navigation, one main
//! surface that switches between the host dashboard and live terminals, a slim
//! status bar, and modal dialogs for editing. All chrome is painted with the
//! tokens from [`crate::theme`], and every icon comes from
//! [`crate::widgets::paint_icon`], so no Unicode symbol or emoji is required.

use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Id, Layout, Margin,
    Pos2, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2,
};
use zackssh::config::{AuthConfig, ConfigPaths, Host, HostStore, Settings, Theme, ThemeStore};
use zackssh::ssh::{AuthPromptKind, SessionConfig};

use crate::session::{AppSession, Bridge, SessionState};
use crate::terminal;
use crate::theme::{self, Metrics, Palette};
use crate::widgets::{self, ButtonStyle, Icon};

/// PTY size requested before the first frame measures the real viewport.
const DEFAULT_COLS: u16 = 100;
const DEFAULT_ROWS: u16 = 30;

/// How long a toast stays on screen, in seconds.
const TOAST_TTL: f64 = 4.5;

/// Default sidebar width in points.
const SIDEBAR_WIDTH: f32 = 276.0;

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
    Activate(usize),
    Close(usize),
    CycleTheme,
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
    name: String,
    address: String,
    port: String,
    user: String,
    auth: AuthKind,
    key_path: String,
    favorite: bool,
    theme: Option<String>,
    error: Option<String>,
}

impl EditorState {
    fn new_host() -> Self {
        Self {
            original: None,
            name: String::new(),
            address: String::new(),
            port: "22".to_owned(),
            user: String::new(),
            auth: AuthKind::Agent,
            key_path: String::new(),
            favorite: false,
            theme: None,
            error: None,
        }
    }

    fn from_host(host: &Host) -> Self {
        let (auth, key_path) = match &host.auth {
            AuthConfig::Agent => (AuthKind::Agent, String::new()),
            AuthConfig::Key { path } => (AuthKind::Key, path.clone()),
            AuthConfig::Password => (AuthKind::Password, String::new()),
        };
        Self {
            original: Some(host.name.clone()),
            name: host.name.clone(),
            address: host.address.clone(),
            port: host.port.to_string(),
            user: host.user.clone(),
            auth,
            key_path,
            favorite: host.favorite,
            theme: host.theme.clone(),
            error: None,
        }
    }
}

/// The application.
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
    active: usize,
    next_id: u64,

    search: String,
    selected: Option<String>,

    editor: Option<EditorState>,
    confirm_delete: Option<String>,
    secret: String,
    secret_needs_focus: bool,

    toasts: Vec<Toast>,
    action: Option<Action>,

    font_size: f32,
    focus_terminal: bool,
    started: Instant,
}

impl ZackApp {
    /// Build the app from eframe's creation context. `config_dir` overrides the
    /// configuration directory (from `--config-dir`); otherwise discovery honours
    /// `ZACKSSH_CONFIG_DIR` and the platform default.
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        config_dir: Option<std::path::PathBuf>,
    ) -> anyhow::Result<Self> {
        let paths = match config_dir {
            Some(dir) => ConfigPaths::from_dir(dir),
            None => ConfigPaths::discover()
                .unwrap_or_else(|_| ConfigPaths::from_dir(std::env::temp_dir().join("zackssh"))),
        };
        let _ = paths.ensure_dirs();

        let settings = Settings::load(&paths.settings_file()).unwrap_or_default();
        let themes = ThemeStore::load(&paths.themes_dir());
        let theme = themes.resolve(Some(&settings.theme)).clone();
        theme::install_fonts(&cc.egui_ctx);
        let palette = theme::install(&cc.egui_ctx, &theme);
        let bridge = Bridge::new(&cc.egui_ctx)?;

        let mut app = Self {
            ctx: cc.egui_ctx.clone(),
            paths,
            settings,
            hosts: HostStore::default(),
            themes,
            theme,
            palette,
            bridge,
            sessions: Vec::new(),
            active: 0,
            next_id: 1,
            search: String::new(),
            selected: None,
            editor: None,
            confirm_delete: None,
            secret: String::new(),
            secret_needs_focus: false,
            toasts: Vec::new(),
            action: None,
            font_size: 14.0,
            focus_terminal: false,
            started: Instant::now(),
        };

        match HostStore::load(&app.paths.hosts_file()) {
            Ok(hosts) => app.hosts = hosts,
            Err(err) => app.toast(format!("Could not load hosts: {err}"), ToastKind::Error),
        }
        Ok(app)
    }

    // -- event handling ---------------------------------------------------

    /// Drain pending session events.
    fn pump(&mut self) {
        while let Some((id, event)) = self.bridge.try_recv() {
            let Some(session) = self.sessions.iter_mut().find(|s| s.id == id) else {
                continue;
            };
            session.apply(event);
            if matches!(session.state, SessionState::Awaiting(_)) {
                self.secret_needs_focus = true;
            }
        }
    }

    fn dispatch(&mut self, action: Action) {
        match action {
            Action::Select(name) => self.selected = Some(name),
            Action::Connect(name) => {
                if let Some(host) = self.hosts.get(&name).cloned() {
                    self.open_host(&host);
                }
            }
            Action::Edit(name) => {
                if let Some(host) = self.hosts.get(&name) {
                    self.editor = Some(EditorState::from_host(host));
                }
            }
            Action::Delete(name) => self.confirm_delete = Some(name),
            Action::NewHost => self.editor = Some(EditorState::new_host()),
            Action::ToggleFavorite(name) => {
                if self.hosts.toggle_favorite(&name).is_some() {
                    self.persist_hosts();
                }
            }
            Action::Activate(index) => {
                self.active = index;
                self.focus_terminal = true;
            }
            Action::Close(index) => self.close_session(index),
            Action::CycleTheme => {
                let next = self.themes.next_id(&self.theme.id);
                self.set_theme(next);
            }
        }
    }

    fn open_host(&mut self, host: &Host) {
        self.spawn_session(SessionConfig::from_host(host));
    }

    fn spawn_session(&mut self, config: SessionConfig) {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let handle = self.bridge.spawn(id, &config, DEFAULT_COLS, DEFAULT_ROWS);
        let since = self.started.elapsed().as_secs_f64();
        let session = AppSession::new(id, &config, DEFAULT_COLS, DEFAULT_ROWS, since, handle);
        self.sessions.push(session);
        self.active = self.sessions.len() - 1;
        self.focus_terminal = true;
    }

    fn reconnect(&mut self, index: usize) {
        let Some(old) = self.sessions.get(index) else {
            return;
        };
        let config = old.config.clone();
        let (cols, rows) = old.size;
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let handle = self.bridge.spawn(id, &config, cols, rows);
        let since = self.started.elapsed().as_secs_f64();
        let session = AppSession::new(id, &config, cols, rows, since, handle);
        if let Some(slot) = self.sessions.get_mut(index) {
            *slot = session;
        }
        self.active = index;
        self.focus_terminal = true;
    }

    fn close_session(&mut self, index: usize) {
        if index >= self.sessions.len() {
            return;
        }
        let session = self.sessions.remove(index);
        session.handle.disconnect();
        if self.sessions.is_empty() {
            self.active = 0;
            self.focus_terminal = false;
        } else if self.active >= self.sessions.len() {
            self.active = self.sessions.len() - 1;
        }
    }

    // -- persistence ------------------------------------------------------

    fn persist_hosts(&mut self) {
        if let Err(err) = self.hosts.save(&self.paths.hosts_file()) {
            self.toast(format!("Could not save hosts: {err}"), ToastKind::Error);
        }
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
        let host = Host {
            name: editor.name.trim().to_owned(),
            address: editor.address.trim().to_owned(),
            port,
            user: editor.user.trim().to_owned(),
            auth,
            theme: editor.theme.clone(),
            favorite: editor.favorite,
        };
        host.validate()?;
        match &editor.original {
            Some(original) => self.hosts.update(original, host)?,
            None => self.hosts.add(host)?,
        }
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

    fn set_theme(&mut self, id: String) {
        if !self.themes.contains(&id) {
            return;
        }
        self.settings.theme = id.clone();
        let theme = self.themes.resolve(Some(&id)).clone();
        self.theme = theme;
        self.palette = theme::install(&self.ctx, &self.theme);
        if let Err(err) = self.settings.save(&self.paths.settings_file()) {
            self.toast(format!("Could not save settings: {err}"), ToastKind::Error);
        }
    }

    fn toast(&mut self, text: impl Into<String>, kind: ToastKind) {
        let born = self.started.elapsed().as_secs_f64();
        self.toasts.push(Toast { text: text.into(), kind, born });
        if self.toasts.len() > 5 {
            self.toasts.remove(0);
        }
    }

    fn active_prompt(&self) -> Option<(AuthPromptKind, String, String)> {
        let session = self.sessions.get(self.active)?;
        match &session.state {
            SessionState::Awaiting(prompt) => {
                Some((prompt.kind, prompt.message.clone(), session.name.clone()))
            }
            _ => None,
        }
    }

    fn submit_secret(&mut self) {
        let secret = std::mem::take(&mut self.secret);
        if let Some(session) = self.sessions.get_mut(self.active) {
            session.handle.secret(secret);
        }
        self.secret_needs_focus = false;
    }

    fn cancel_secret(&mut self) {
        self.secret.clear();
        self.secret_needs_focus = false;
        if let Some(session) = self.sessions.get_mut(self.active) {
            session.handle.cancel();
        }
    }

    // -- layout -----------------------------------------------------------

    fn layout(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        egui::Panel::left("zack-sidebar")
            .resizable(true)
            .default_size(SIDEBAR_WIDTH)
            .min_size(236.0)
            .max_size(400.0)
            .frame(Frame::NONE.fill(palette.sidebar).inner_margin(Margin::symmetric(12, 14)))
            .show(ui, |ui| self.sidebar(ui));

        egui::Panel::bottom("zack-status")
            .exact_size(36.0)
            .frame(Frame::NONE.fill(palette.sidebar).inner_margin(Margin::symmetric(14, 5)))
            .show(ui, |ui| self.status_bar(ui));

        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(palette.bg).inner_margin(Margin::symmetric(22, 18)))
            .show(ui, |ui| self.main_area(ui));
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let mut action = None;

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 9.0;
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
            widgets::paint_logo(ui.painter(), rect, &palette);
            ui.label(RichText::new("ZackSSH").font(theme::semibold(16.0)).color(palette.fg));
        });
        ui.add_space(14.0);

        widgets::search_field(ui, &mut self.search, "Search hosts", &palette);
        ui.add_space(8.0);

        if widgets::button_sized(
            ui,
            "New host",
            Some(Icon::Plus),
            ButtonStyle::Primary,
            &palette,
            Some(ui.available_width()),
            Metrics::CONTROL_HEIGHT,
        )
        .clicked()
        {
            action = Some(Action::NewHost);
        }
        ui.add_space(16.0);

        let entries: Vec<Host> = self
            .hosts
            .search(&self.search)
            .into_iter()
            .filter_map(|index| self.hosts.hosts().get(index).cloned())
            .collect();
        let searching = !self.search.trim().is_empty();

        if entries.is_empty() {
            ui.add_space(6.0);
            let text = if searching {
                "No hosts match your search."
            } else {
                "No hosts yet. Add your first server above."
            };
            ui.label(RichText::new(text).font(theme::regular(12.0)).color(palette.dim));
        } else {
            let favorites: Vec<&Host> = entries.iter().filter(|host| host.favorite).collect();
            let others: Vec<&Host> = entries.iter().filter(|host| !host.favorite).collect();
            ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                if !favorites.is_empty() {
                    widgets::section_label(ui, "FAVORITES", &palette);
                    ui.add_space(2.0);
                    for host in &favorites {
                        let selected = self.selected.as_deref() == Some(host.name.as_str());
                        let response = widgets::host_row(ui, host, &palette, selected);
                        if response.double_clicked() {
                            action = Some(Action::Connect(host.name.clone()));
                        } else if response.clicked() {
                            action = Some(Action::Select(host.name.clone()));
                        }
                    }
                    ui.add_space(12.0);
                }
                if !others.is_empty() {
                    let title = if favorites.is_empty() { "HOSTS" } else { "OTHER HOSTS" };
                    widgets::section_label(ui, title, &palette);
                    ui.add_space(2.0);
                    for host in &others {
                        let selected = self.selected.as_deref() == Some(host.name.as_str());
                        let response = widgets::host_row(ui, host, &palette, selected);
                        if response.double_clicked() {
                            action = Some(Action::Connect(host.name.clone()));
                        } else if response.clicked() {
                            action = Some(Action::Select(host.name.clone()));
                        }
                    }
                }
            });
        }

        self.action = action;
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let theme_name = self.theme.name.clone();
        let mut font = self.font_size;
        let mut cycle = false;

        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let (dot, text) = match self.sessions.get(self.active) {
                Some(session) => (
                    status_color(&session.state, &palette),
                    format!("{} - {}", session.name, status_text(session)),
                ),
                None => (
                    if self.hosts.hosts().is_empty() { palette.faint } else { palette.success },
                    "Ready".to_owned(),
                ),
            };
            let (rect, _) = ui.allocate_exact_size(Vec2::new(8.0, 16.0), Sense::hover());
            ui.painter().circle_filled(rect.center(), 3.5, dot);
            ui.label(RichText::new(text).font(theme::regular(12.0)).color(palette.dim));

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if widgets::small_button(ui, &theme_name, Some(Icon::Sliders), &palette)
                    .on_hover_text("Switch theme")
                    .clicked()
                {
                    cycle = true;
                }
                ui.add_space(4.0);
                if widgets::small_icon_button(ui, Icon::Plus, "Larger terminal text", &palette)
                    .clicked()
                {
                    font = (font + 1.0).min(28.0);
                }
                ui.label(
                    RichText::new(format!("{font:.0}"))
                        .font(theme::regular(11.0))
                        .color(palette.faint),
                );
                if widgets::small_icon_button(ui, Icon::Minus, "Smaller terminal text", &palette)
                    .clicked()
                {
                    font = (font - 1.0).max(9.0);
                }
            });
        });

        self.font_size = font;
        if cycle {
            self.action = Some(Action::CycleTheme);
        }
    }

    fn main_area(&mut self, ui: &mut Ui) {
        if self.sessions.is_empty() {
            self.dashboard(ui);
        } else {
            self.session_tabs(ui);
            ui.add_space(10.0);
            self.session_view(ui);
        }
    }

    fn dashboard(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let entries: Vec<Host> = self.hosts.hosts().to_vec();
        let favorites = entries.iter().filter(|host| host.favorite).count();
        let mut action = None;

        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(RichText::new("Hosts").font(theme::semibold(24.0)).color(palette.fg));
                let subtitle = if entries.is_empty() {
                    "Add a server to connect with one click.".to_owned()
                } else {
                    let noun = if entries.len() == 1 { "host" } else { "hosts" };
                    if favorites > 0 {
                        let fav = if favorites == 1 { "favorite" } else { "favorites" };
                        format!("{} {noun} - {favorites} {fav}", entries.len())
                    } else {
                        format!("{} {noun}", entries.len())
                    }
                };
                ui.label(RichText::new(subtitle).font(theme::regular(12.5)).color(palette.dim));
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

        if entries.is_empty() {
            self.empty_state(ui, &palette);
            self.action = action;
            return;
        }

        if let Some(selected) = self.selected.clone()
            && let Some(host) = entries.iter().find(|host| host.name == selected)
        {
            if let Some(host_action) = self.host_details(ui, host) {
                action = Some(host_action);
            }
            ui.add_space(16.0);
        }

        widgets::section_label(ui, "ALL HOSTS", &palette);
        ui.add_space(8.0);
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(12.0, 12.0);
            ui.horizontal_wrapped(|ui| {
                for host in &entries {
                    let selected = self.selected.as_deref() == Some(host.name.as_str());
                    let response = widgets::host_card(ui, host, &palette, selected);
                    if response.double_clicked() {
                        action = Some(Action::Connect(host.name.clone()));
                    } else if response.clicked() {
                        action = Some(Action::Select(host.name.clone()));
                    }
                }
            });
        });

        self.action = action;
    }

    fn empty_state(&mut self, ui: &mut Ui, palette: &Palette) {
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.16).clamp(24.0, 120.0));
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(56.0), Sense::hover());
            let tile = Rect::from_center_size(rect.center(), Vec2::splat(56.0));
            ui.painter().rect_filled(tile, CornerRadius::same(16), palette.surface);
            ui.painter().rect_stroke(
                tile,
                CornerRadius::same(16),
                Stroke::new(1.0, palette.border),
                StrokeKind::Inside,
            );
            widgets::paint_icon(
                ui.painter(),
                Rect::from_center_size(rect.center(), Vec2::splat(26.0)),
                Icon::Terminal,
                palette.accent,
            );
            ui.add_space(14.0);
            ui.label(RichText::new("No hosts yet").font(theme::semibold(19.0)).color(palette.fg));
            ui.add_space(2.0);
            ui.label(
                RichText::new("Add a server to connect with one click.")
                    .font(theme::regular(12.5))
                    .color(palette.dim),
            );
            ui.add_space(16.0);
            if widgets::button_with_icon(
                ui,
                "Add your first host",
                Icon::Plus,
                ButtonStyle::Primary,
                palette,
            )
            .clicked()
            {
                self.action = Some(Action::NewHost);
            }
        });
    }

    fn host_details(&self, ui: &mut Ui, host: &Host) -> Option<Action> {
        let palette = self.palette;
        let mut action = None;
        Frame::NONE
            .fill(palette.surface)
            .stroke(Stroke::new(1.0, palette.border))
            .corner_radius(CornerRadius::same(Metrics::RADIUS_LG))
            .inner_margin(Margin::same(16))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(48.0), Sense::hover());
                    widgets::paint_avatar(ui.painter(), rect, &host.name);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(
                            RichText::new(&host.name).font(theme::semibold(17.0)).color(palette.fg),
                        );
                        ui.label(
                            RichText::new(host.endpoint())
                                .font(theme::mono(11.5))
                                .color(palette.dim),
                        );
                        let label = widgets::auth_label(host);
                        let (pill, _) = ui.allocate_exact_size(
                            Vec2::new(widgets::pill_width(ui.painter(), label), 18.0),
                            Sense::hover(),
                        );
                        widgets::draw_pill(ui.painter(), pill, label, &palette);
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if widgets::button_with_icon(
                            ui,
                            "Connect",
                            Icon::Enter,
                            ButtonStyle::Primary,
                            &palette,
                        )
                        .clicked()
                        {
                            action = Some(Action::Connect(host.name.clone()));
                        }
                        if widgets::button_with_icon(
                            ui,
                            "Edit",
                            Icon::Pencil,
                            ButtonStyle::Secondary,
                            &palette,
                        )
                        .clicked()
                        {
                            action = Some(Action::Edit(host.name.clone()));
                        }
                        if widgets::icon_button_tip(
                            ui,
                            Icon::Trash,
                            "Delete host",
                            ButtonStyle::DangerGhost,
                            &palette,
                        )
                        .clicked()
                        {
                            action = Some(Action::Delete(host.name.clone()));
                        }
                        let (star, tip) = if host.favorite {
                            (Icon::StarFilled, "Remove from favorites")
                        } else {
                            (Icon::Star, "Add to favorites")
                        };
                        if widgets::icon_button_tip(ui, star, tip, ButtonStyle::Ghost, &palette)
                            .clicked()
                        {
                            action = Some(Action::ToggleFavorite(host.name.clone()));
                        }
                    });
                });
            });
        action
    }

    fn session_tabs(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
            for index in 0..self.sessions.len() {
                let session = &self.sessions[index];
                let dot = status_color(&session.state, &palette);
                let title = session.name.clone();
                let selected = index == self.active;
                let tab = session_tab(ui, &palette, &title, dot, selected);
                if tab.close {
                    action = Some(Action::Close(index));
                } else if tab.select {
                    action = Some(Action::Activate(index));
                }
            }
            if widgets::icon_button_tip(ui, Icon::Plus, "New host", ButtonStyle::Ghost, &palette)
                .clicked()
            {
                action = Some(Action::NewHost);
            }
        });
        if action.is_some() {
            self.action = action;
        }
    }

    fn session_view(&mut self, ui: &mut Ui) {
        let now = self.started.elapsed().as_secs_f64();
        let palette = self.palette;
        let font_size = self.font_size;
        let mut reconnect = false;
        let mut close = false;
        let mut cancel = false;

        let theme = &self.theme;
        let Some(session) = self.sessions.get_mut(self.active) else {
            return;
        };

        match session.state.clone() {
            SessionState::Connected => {
                let focus = std::mem::take(&mut self.focus_terminal);
                let area = ui.available_rect_before_wrap();
                let radius = CornerRadius::same(Metrics::RADIUS_LG);
                ui.painter().rect_filled(area, radius, palette.term_bg);
                let inner = area.shrink2(Vec2::new(12.0, 10.0));
                let font = FontId::monospace(font_size);
                let mut output =
                    terminal::TerminalOutput { input: Vec::new(), resize: None, focused: false };
                ui.scope_builder(
                    UiBuilder::new().max_rect(inner).layout(Layout::top_down(Align::Min)),
                    |ui| {
                        output =
                            terminal::show(ui, &mut session.emulator, theme, &palette, font, focus);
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
            }
            SessionState::Connecting | SessionState::Awaiting(_) => {
                ui.vertical_centered(|ui| {
                    ui.add_space((ui.available_height() * 0.26).clamp(20.0, 160.0));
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
                        cancel = true;
                    }
                });
            }
            SessionState::Ended { reason, clean } => {
                let (title, tint, icon, icon_color) = if clean {
                    ("Session closed", palette.surface, Icon::Terminal, palette.dim)
                } else {
                    ("Connection failed", palette.error_soft, Icon::Close, palette.error)
                };
                ui.vertical_centered(|ui| {
                    ui.add_space((ui.available_height() * 0.24).clamp(20.0, 150.0));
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
                            reconnect = true;
                        }
                        if widgets::button(ui, "Close tab", ButtonStyle::Secondary, &palette)
                            .clicked()
                        {
                            close = true;
                        }
                    });
                });
            }
        }

        if cancel && let Some(session) = self.sessions.get_mut(self.active) {
            session.handle.cancel();
        }
        if reconnect {
            self.reconnect(self.active);
        }
        if close {
            self.close_session(self.active);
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
            .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-18.0, -48.0))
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
        self.secret_modal();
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

    fn schedule_repaint(&self) {
        let busy = self.sessions.iter().any(AppSession::is_pending);
        if busy || !self.toasts.is_empty() {
            self.ctx.request_repaint();
        } else if !self.sessions.is_empty() {
            self.ctx.request_repaint_after(Duration::from_millis(530));
        }
    }
}

impl eframe::App for ZackApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.pump();
        self.layout(ui);
        self.draw_toasts();
        self.draw_modals();
        if let Some(action) = self.action.take() {
            self.dispatch(action);
        }
        self.schedule_repaint();
    }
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

struct TabAction {
    select: bool,
    close: bool,
}

/// A session tab: a status dot, the name and a close affordance.
fn session_tab(
    ui: &mut Ui,
    palette: &Palette,
    title: &str,
    dot: Color32,
    selected: bool,
) -> TabAction {
    let font = theme::medium(12.5);
    let text_width =
        ui.painter().layout_no_wrap(title.to_owned(), font.clone(), palette.fg).size().x;
    let width = 14.0 + 8.0 + 8.0 + text_width + 10.0 + 20.0 + 8.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 32.0), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    let radius = CornerRadius::same(Metrics::RADIUS);

    let bg = if selected {
        palette.surface
    } else if response.hovered() {
        palette.raised
    } else {
        Color32::TRANSPARENT
    };
    let painter = ui.painter();
    if bg != Color32::TRANSPARENT {
        painter.rect_filled(rect, radius, bg);
    }
    if selected {
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(1.0, palette.border_strong),
            StrokeKind::Inside,
        );
        painter.line_segment(
            [
                Pos2::new(rect.left() + 10.0, rect.bottom() - 1.5),
                Pos2::new(rect.right() - 10.0, rect.bottom() - 1.5),
            ],
            Stroke::new(2.0, palette.accent),
        );
    }

    painter.circle_filled(Pos2::new(rect.left() + 18.0, rect.center().y), 3.5, dot);
    let text_left = rect.left() + 30.0;
    let text_right = rect.right() - 32.0;
    let clip = Rect::from_min_max(
        Pos2::new(text_left, rect.top()),
        Pos2::new(text_right.max(text_left + 4.0), rect.bottom()),
    );
    painter.with_clip_rect(clip).text(
        Pos2::new(text_left, rect.center().y),
        Align2::LEFT_CENTER,
        title,
        font,
        if selected { palette.fg } else { palette.dim },
    );

    let close_rect =
        Rect::from_center_size(Pos2::new(rect.right() - 16.0, rect.center().y), Vec2::splat(20.0));
    let close_response = ui
        .interact(close_rect, Id::unique(("tab-close", title)), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    if close_response.hovered() {
        ui.painter().rect_filled(
            close_rect,
            CornerRadius::same(Metrics::RADIUS_SM),
            palette.error_soft,
        );
    }
    let close_color = if close_response.hovered() { palette.error } else { palette.faint };
    widgets::paint_icon(ui.painter(), close_rect.shrink(4.5), Icon::Close, close_color);

    TabAction { select: response.clicked(), close: close_response.clicked() }
}

/// The status dot color for a session state.
fn status_color(state: &SessionState, palette: &Palette) -> Color32 {
    match state {
        SessionState::Connected => palette.success,
        SessionState::Connecting | SessionState::Awaiting(_) => palette.warning,
        SessionState::Ended { clean: true, .. } => palette.dim,
        SessionState::Ended { clean: false, .. } => palette.error,
    }
}

/// Short human-readable status for the status bar.
fn status_text(session: &AppSession) -> String {
    match &session.state {
        SessionState::Connecting => session.stage.label().to_owned(),
        SessionState::Awaiting(_) => "waiting for password".to_owned(),
        SessionState::Connected => "connected".to_owned(),
        SessionState::Ended { reason, .. } => reason.clone(),
    }
}
