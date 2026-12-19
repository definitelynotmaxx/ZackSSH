//! The ZackSSH desktop application: state, layout and event handling.

use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Frame, Id, Layout, Margin, Pos2, Rect,
    RichText, ScrollArea, Sense, Stroke, TextEdit, Ui, Vec2,
};
use zackssh::config::{AuthConfig, ConfigPaths, Host, HostStore, Settings, Theme, ThemeStore};
use zackssh::ssh::{AuthPromptKind, SessionConfig};

use crate::session::{AppSession, Bridge, SessionState};
use crate::terminal;
use crate::theme::{self, Palette};
use crate::widgets;

/// PTY size requested before the first frame measures the real viewport.
const DEFAULT_COLS: u16 = 100;
const DEFAULT_ROWS: u16 = 30;

/// How long a toast stays on screen, in seconds.
const TOAST_TTL: f64 = 4.5;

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
            .default_size(252.0)
            .min_size(210.0)
            .max_size(380.0)
            .frame(Frame::NONE.fill(palette.surface).inner_margin(Margin::same(12)))
            .show(ui, |ui| self.sidebar(ui));

        egui::Panel::bottom("zack-status")
            .frame(Frame::NONE.fill(palette.surface).inner_margin(Margin::symmetric(12, 6)))
            .show(ui, |ui| self.status_bar(ui));

        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(palette.bg))
            .show(ui, |ui| self.main_area(ui));
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        ui.horizontal(|ui| {
            ui.label(RichText::new("â—†").color(palette.accent).size(16.0));
            ui.label(RichText::new("ZackSSH").strong().size(17.0));
        });
        ui.add_space(8.0);
        ui.add(
            TextEdit::singleline(&mut self.search)
                .hint_text("Search hostsâ€¦")
                .desired_width(f32::INFINITY),
        );
        ui.add_space(8.0);

        let mut action = None;
        if ui.add_sized([ui.available_width(), 30.0], egui::Button::new("+  New host")).clicked() {
            action = Some(Action::NewHost);
        }
        ui.add_space(10.0);
        ui.label(RichText::new("HOSTS").size(11.0).color(palette.dim));
        ui.add_space(4.0);

        let entries: Vec<Host> = self
            .hosts
            .search(&self.search)
            .into_iter()
            .filter_map(|index| self.hosts.hosts().get(index).cloned())
            .collect();

        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            if entries.is_empty() {
                ui.add_space(8.0);
                ui.label(RichText::new("No matches").size(12.0).color(palette.dim));
            }
            for host in &entries {
                let selected = self.selected.as_deref() == Some(host.name.as_str());
                let response = widgets::host_row(ui, host, &palette, selected);
                if response.clicked() {
                    action = Some(Action::Select(host.name.clone()));
                }
                if response.double_clicked() {
                    action = Some(Action::Connect(host.name.clone()));
                }
            }
        });

        self.action = action;
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let theme_name = self.theme.name.clone();
        let mut font = self.font_size;
        let mut cycle = false;

        ui.horizontal(|ui| {
            let (dot, text) = match self.sessions.get(self.active) {
                Some(session) => (
                    status_color(&session.state, &palette),
                    format!("{} Â· {}", session.name, status_text(session)),
                ),
                None => (palette.dim, "Ready".to_owned()),
            };
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
            ui.painter().circle_filled(rect.center(), 4.0, dot);
            ui.label(RichText::new(text).color(palette.dim).size(12.0));

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("A+").clicked() {
                    font = (font + 1.0).min(28.0);
                }
                if ui.small_button("Aâˆ’").clicked() {
                    font = (font - 1.0).max(9.0);
                }
                if ui.small_button(format!("theme: {theme_name}")).clicked() {
                    cycle = true;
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
            ui.add_space(4.0);
            self.session_view(ui);
        }
    }

    fn dashboard(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let entries: Vec<Host> = self.hosts.hosts().to_vec();
        let favorites = entries.iter().filter(|host| host.favorite).count();

        ui.add_space(12.0);
        let mut action = None;
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new("Hosts").size(22.0).strong());
                ui.label(
                    RichText::new(format!("{} saved Â· {favorites} favorites", entries.len()))
                        .size(12.0)
                        .color(palette.dim),
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("+  New host").clicked() {
                    action = Some(Action::NewHost);
                }
            });
        });
        ui.add_space(14.0);

        if entries.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.25);
                ui.label(RichText::new("No hosts yet").size(20.0).strong());
                ui.add_space(4.0);
                ui.label(RichText::new("Add your first server to get started.").color(palette.dim));
                ui.add_space(14.0);
                if ui.button("+  New host").clicked() {
                    action = Some(Action::NewHost);
                }
            });
            self.action = action;
            return;
        }

        if let Some(selected) = self.selected.clone()
            && let Some(host) = entries.iter().find(|host| host.name == selected)
        {
            if let Some(host_action) = self.host_details(ui, host) {
                action = Some(host_action);
            }
            ui.add_space(14.0);
        }

        ui.label(RichText::new("ALL HOSTS").size(11.0).color(palette.dim));
        ui.add_space(6.0);
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for host in &entries {
                    let selected = self.selected.as_deref() == Some(host.name.as_str());
                    let response = widgets::host_card(ui, host, &palette, selected);
                    if response.clicked() {
                        action = Some(Action::Select(host.name.clone()));
                    }
                    if response.double_clicked() {
                        action = Some(Action::Connect(host.name.clone()));
                    }
                }
            });
        });

        self.action = action;
    }

    fn host_details(&self, ui: &mut Ui, host: &Host) -> Option<Action> {
        let palette = self.palette;
        let mut action = None;
        Frame::NONE
            .fill(palette.surface)
            .stroke(Stroke::new(1.0, palette.border))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::same(16))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(52.0), Sense::hover());
                    widgets::paint_avatar(ui.painter(), rect, &host.name);
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&host.name).size(18.0).strong());
                        ui.label(RichText::new(host.endpoint()).size(12.0).color(palette.dim));
                        ui.label(
                            RichText::new(format!("auth Â· {}", host.auth.label()))
                                .size(12.0)
                                .color(palette.dim),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Connect").clicked() {
                            action = Some(Action::Connect(host.name.clone()));
                        }
                        if ui.button("Edit").clicked() {
                            action = Some(Action::Edit(host.name.clone()));
                        }
                        if ui.button("Delete").clicked() {
                            action = Some(Action::Delete(host.name.clone()));
                        }
                        let star = if host.favorite { "â˜…" } else { "â˜†" };
                        if ui.button(star).clicked() {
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
            if ui.button("+").on_hover_text("New host").clicked() {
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
        let focus = std::mem::take(&mut self.focus_terminal);
        let mut reconnect = false;
        let mut close = false;
        let mut cancel = false;

        let theme = &self.theme;
        let Some(session) = self.sessions.get_mut(self.active) else {
            return;
        };

        match session.state.clone() {
            SessionState::Connected => {
                let font = FontId::monospace(font_size);
                let output =
                    terminal::show(ui, &mut session.emulator, theme, &palette, font, focus);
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
                    ui.add_space(ui.available_height() * 0.28);
                    ui.spinner();
                    ui.add_space(10.0);
                    ui.label(RichText::new(format!("Connecting to {}", session.name)).size(16.0));
                    ui.label(RichText::new(&session.endpoint).size(12.0).color(palette.dim));
                    ui.add_space(4.0);
                    let elapsed = (now - session.since).max(0.0);
                    ui.label(
                        RichText::new(format!("{} · {elapsed:.0}s", session.stage.label()))
                            .size(12.0)
                            .color(palette.accent),
                    );
                    ui.add_space(16.0);
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            }
            SessionState::Ended { reason, clean } => {
                let title = if clean { "Session closed" } else { "Session failed" };
                let color = if clean { palette.dim } else { palette.error };
                ui.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() * 0.28);
                    ui.label(RichText::new(title).size(20.0).strong().color(color));
                    ui.add_space(6.0);
                    ui.label(RichText::new(&reason).size(12.0).color(palette.dim));
                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        if ui.button("Reconnect").clicked() {
                            reconnect = true;
                        }
                        if ui.button("Close tab").clicked() {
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
            .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-18.0, -52.0))
            .order(egui::Order::Foreground)
            .interactable(true)
            .show(&ctx, |ui| {
                ui.vertical(|ui| {
                    for (index, toast) in self.toasts.iter().enumerate() {
                        let age = (now - toast.born) as f32;
                        let fade =
                            (1.0 - ((age - (TOAST_TTL as f32 - 1.0)) / 1.0)).clamp(0.25, 1.0);
                        let accent = match toast.kind {
                            ToastKind::Info => palette.accent,
                            ToastKind::Success => palette.success,
                            ToastKind::Error => palette.error,
                        };
                        let inner = Frame::NONE
                            .fill(palette.surface)
                            .stroke(Stroke::new(1.0, accent.gamma_multiply(fade)))
                            .corner_radius(CornerRadius::same(9))
                            .inner_margin(Margin::symmetric(12, 8))
                            .show(ui, |ui| {
                                ui.set_max_width(340.0);
                                ui.label(
                                    RichText::new(&toast.text)
                                        .size(13.0)
                                        .color(palette.fg.gamma_multiply(fade)),
                                );
                            });
                        if ui
                            .interact(
                                inner.response.rect,
                                Id::unique(("toast", index)),
                                Sense::click(),
                            )
                            .clicked()
                        {
                            dismiss = Some(index);
                        }
                    }
                });
            });

        if let Some(index) = dismiss {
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
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::same(18))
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
            .show(&ctx, |ui| {
                ui.set_width(430.0);
                ui.label(
                    RichText::new(if editor.original.is_some() { "Edit host" } else { "New host" })
                        .size(20.0)
                        .strong(),
                );
                ui.add_space(10.0);

                field(ui, &palette, "Name", &mut editor.name, "");
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(300.0);
                        field(ui, &palette, "Address", &mut editor.address, "example.com");
                    });
                    ui.vertical(|ui| {
                        field(ui, &palette, "Port", &mut editor.port, "22");
                    });
                });
                field(ui, &palette, "User", &mut editor.user, "root");

                ui.add_space(6.0);
                ui.label(RichText::new("Authentication").size(12.0).color(palette.dim));
                ui.horizontal(|ui| {
                    ui.radio_value(&mut editor.auth, AuthKind::Agent, "Agent");
                    ui.radio_value(&mut editor.auth, AuthKind::Key, "Key file");
                    ui.radio_value(&mut editor.auth, AuthKind::Password, "Password");
                });
                if editor.auth == AuthKind::Key {
                    field(ui, &palette, "Key path", &mut editor.key_path, "~/.ssh/id_ed25519");
                }

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.checkbox(&mut editor.favorite, "Favorite");
                    ui.add_space(12.0);
                    ui.label(RichText::new("Theme").size(12.0).color(palette.dim));
                    egui::ComboBox::from_id_salt("editor-theme")
                        .selected_text(
                            editor.theme.clone().unwrap_or_else(|| "global theme".to_owned()),
                        )
                        .show_ui(ui, |ui| {
                            if ui.selectable_label(editor.theme.is_none(), "global theme").clicked()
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
                    ui.add_space(8.0);
                    ui.colored_label(palette.error, error);
                }

                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        save = true;
                    }
                    if ui.button("Cancel").clicked() {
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
            .show(&ctx, |ui| {
                ui.set_width(320.0);
                ui.label(RichText::new("Delete host").size(20.0).strong());
                ui.add_space(8.0);
                ui.label(format!("Delete â€œ{name}â€? This cannot be undone."));
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    if ui.button("Delete").clicked() {
                        confirm = true;
                    }
                    if ui.button("Cancel").clicked() {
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
            .show(&ctx, |ui| {
                ui.set_width(360.0);
                ui.label(RichText::new(kind.title()).size(20.0).strong());
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!("{name} Â· {message}")).size(12.0).color(palette.dim),
                );
                ui.add_space(10.0);
                let field = ui.add(
                    TextEdit::singleline(&mut self.secret)
                        .password(true)
                        .hint_text("secret")
                        .desired_width(f32::INFINITY),
                );
                if self.secret_needs_focus {
                    field.request_focus();
                    self.secret_needs_focus = false;
                }
                if field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                    submit = true;
                }
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.button("Connect").clicked() {
                        submit = true;
                    }
                    if ui.button("Cancel").clicked() {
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

/// A labeled text field row.
fn field(ui: &mut Ui, palette: &Palette, label: &str, value: &mut String, hint: &str) {
    ui.label(RichText::new(label).size(12.0).color(palette.dim));
    ui.add(TextEdit::singleline(value).hint_text(hint).desired_width(f32::INFINITY));
    ui.add_space(4.0);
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
    let font = FontId::proportional(13.0);
    let text_width =
        ui.painter().layout_no_wrap(title.to_owned(), font.clone(), palette.fg).size().x;
    let width = 24.0 + text_width + 28.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::click());

    let background = if selected {
        palette.raised
    } else if response.hovered() {
        palette.surface
    } else {
        Color32::TRANSPARENT
    };
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(8), background);
    if selected {
        painter.rect_stroke(
            rect,
            CornerRadius::same(8),
            Stroke::new(1.0, palette.accent),
            egui::StrokeKind::Inside,
        );
    }
    painter.circle_filled(Pos2::new(rect.left() + 13.0, rect.center().y), 4.0, dot);
    painter.text(
        Pos2::new(rect.left() + 25.0, rect.center().y),
        Align2::LEFT_CENTER,
        title,
        font,
        palette.fg,
    );

    let close_rect =
        Rect::from_center_size(Pos2::new(rect.right() - 13.0, rect.center().y), Vec2::splat(18.0));
    let close_response = ui.interact(close_rect, Id::unique(("tab-close", title)), Sense::click());
    let close_color = if close_response.hovered() { palette.error } else { palette.dim };
    painter.text(
        close_rect.center(),
        Align2::CENTER_CENTER,
        "Ã—",
        FontId::proportional(14.0),
        close_color,
    );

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
