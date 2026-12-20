//! The ZackSSH desktop dashboard: host management, settings and Ready mode.
//!
//! The dashboard is a host manager; it never opens SSH sessions itself.
//! Double-clicking a host (or picking one from the tray menu) launches a
//! dedicated terminal process with `--connect <HOST>`, so every terminal is an
//! independent window that starts connecting immediately.
//!
//! All chrome is painted with the tokens from [`crate::theme`], and every icon
//! comes from [`crate::widgets::paint_icon`], so no Unicode symbol or emoji is
//! required.

use std::path::PathBuf;
use std::process::Command as ProcessCommand;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, Frame, Id, Layout, Margin, Pos2, Rect,
    RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2,
};
use zackssh::config::{
    AuthConfig, ConfigPaths, Host, HostStore, MAX_TERMINAL_FONT_SIZE, MIN_TERMINAL_FONT_SIZE,
    Settings, Theme, ThemeStore,
};

use crate::theme::{self, Metrics, Palette};
use crate::tray::{self, Tray, TrayCommand};
use crate::widgets::{self, ButtonStyle, Icon};

/// How long a toast stays on screen, in seconds.
const TOAST_TTL: f64 = 4.5;

/// Sidebar width in points.
const SIDEBAR_WIDTH: f32 = 252.0;

/// Gap between host cards in the grid.
const CARD_GAP: f32 = 14.0;

/// Minimum host card width before the grid drops a column.
const CARD_MIN_WIDTH: f32 = 300.0;

/// Host card height.
const CARD_HEIGHT: f32 = 128.0;

/// Everything the entry point preloads before the dashboard window is created.
pub struct DashboardInit {
    pub paths: ConfigPaths,
    pub settings: Settings,
    pub hosts: Result<HostStore, String>,
    pub config_dir: Option<PathBuf>,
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

/// The settings dialog's working copy.
struct SettingsDraft {
    theme: String,
    font_size: f32,
    ready_mode: bool,
    autostart: bool,
    error: Option<String>,
}

/// The dashboard application.
pub struct ZackApp {
    ctx: egui::Context,
    paths: ConfigPaths,
    settings: Settings,
    hosts: HostStore,
    themes: ThemeStore,
    theme: Theme,
    palette: Palette,

    search: String,
    filter: HostFilter,
    selected: Option<String>,

    editor: Option<EditorState>,
    confirm_delete: Option<String>,
    settings_draft: Option<SettingsDraft>,
    preview_theme: Option<String>,

    toasts: Vec<Toast>,
    action: Option<Action>,

    tray: Option<Tray>,
    tray_dirty: bool,
    tray_attempted: bool,
    quitting: bool,
    config_dir: Option<PathBuf>,
    started: Instant,
}

impl ZackApp {
    /// Build the dashboard from state preloaded by the entry point.
    pub fn new(cc: &eframe::CreationContext<'_>, init: DashboardInit) -> anyhow::Result<Self> {
        let DashboardInit { paths, settings, hosts, config_dir } = init;
        let themes = ThemeStore::load(&paths.themes_dir());
        let theme = themes.resolve(Some(&settings.theme)).clone();
        theme::install_fonts(&cc.egui_ctx);
        let palette = theme::install(&cc.egui_ctx, &theme);

        let mut app = Self {
            ctx: cc.egui_ctx.clone(),
            paths,
            settings,
            hosts: HostStore::default(),
            themes,
            theme,
            palette,
            search: String::new(),
            filter: HostFilter::All,
            selected: None,
            editor: None,
            confirm_delete: None,
            settings_draft: None,
            preview_theme: None,
            toasts: Vec::new(),
            action: None,
            tray: None,
            tray_dirty: false,
            tray_attempted: false,
            quitting: false,
            config_dir,
            started: Instant::now(),
        };

        match hosts {
            Ok(store) => app.hosts = store,
            Err(err) => app.toast(format!("Could not load hosts: {err}"), ToastKind::Error),
        }
        app.sync_tray(true);
        Ok(app)
    }

    // -- Ready mode and tray ----------------------------------------------

    fn show_window(&mut self) {
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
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

        for command in tray::poll() {
            match command {
                TrayCommand::Open => self.show_window(),
                TrayCommand::Settings => {
                    self.show_window();
                    self.open_settings();
                }
                TrayCommand::Connect(name) => self.launch_terminal(&name),
                TrayCommand::Quit => {
                    self.quitting = true;
                    self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        self.sync_tray(false);
    }

    /// Launch a separate terminal process for the named host.
    fn launch_terminal(&mut self, name: &str) {
        if self.hosts.get(name).is_none() {
            self.toast(format!("Host \"{name}\" no longer exists"), ToastKind::Error);
            return;
        }
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(err) => {
                self.toast(
                    format!("Could not locate the ZackSSH executable: {err}"),
                    ToastKind::Error,
                );
                return;
            }
        };
        let mut command = ProcessCommand::new(exe);
        if let Some(dir) = &self.config_dir {
            command.arg("--config-dir").arg(dir);
        }
        command.arg("--connect").arg(name);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        if let Err(err) = command.spawn() {
            self.toast(format!("Could not open a terminal for {name}: {err}"), ToastKind::Error);
        }
    }

    // -- event handling ---------------------------------------------------

    fn dispatch(&mut self, action: Action) {
        match action {
            Action::Select(name) => self.selected = Some(name),
            Action::Connect(name) => self.launch_terminal(&name),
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
            Action::OpenSettings => self.open_settings(),
        }
    }

    fn open_settings(&mut self) {
        self.preview_theme = None;
        self.settings_draft = Some(SettingsDraft {
            theme: self.settings.theme.clone(),
            font_size: self.settings.terminal_font_size,
            ready_mode: self.settings.ready_mode && tray::SUPPORTED,
            autostart: self.settings.autostart && tray::SUPPORTED,
            error: None,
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

        let previous = self.settings.clone();
        if (draft.autostart || previous.autostart)
            && let Err(message) = crate::autostart::apply(draft.autostart)
        {
            self.settings_draft = Some(SettingsDraft { error: Some(message), ..draft });
            return;
        }

        self.settings.theme = draft.theme;
        self.settings.terminal_font_size =
            draft.font_size.clamp(MIN_TERMINAL_FONT_SIZE, MAX_TERMINAL_FONT_SIZE);
        self.settings.ready_mode = draft.ready_mode && tray::SUPPORTED;
        self.settings.autostart = draft.autostart && self.settings.ready_mode;

        if let Err(err) = self.settings.save(&self.paths.settings_file()) {
            self.settings = previous;
            let _ = crate::autostart::apply(self.settings.autostart);
            self.settings_draft = Some(SettingsDraft {
                theme: self.settings.theme.clone(),
                font_size: self.settings.terminal_font_size,
                ready_mode: self.settings.ready_mode,
                autostart: self.settings.autostart,
                error: Some(format!("Could not save settings: {err}")),
            });
            return;
        }

        let theme = self.themes.resolve(Some(&self.settings.theme)).clone();
        self.theme = theme;
        self.palette = theme::install(&self.ctx, &self.theme);
        self.preview_theme = None;
        self.sync_tray(true);
        self.toast("Settings saved", ToastKind::Success);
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

    // -- layout -----------------------------------------------------------

    fn layout(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        egui::Panel::left("zack-sidebar")
            .exact_size(SIDEBAR_WIDTH)
            .frame(Frame::NONE.fill(palette.sidebar).inner_margin(Margin::symmetric(12, 14)))
            .show(ui, |ui| self.sidebar(ui));

        egui::Panel::bottom("zack-status")
            .exact_size(34.0)
            .frame(Frame::NONE.fill(palette.sidebar).inner_margin(Margin::symmetric(16, 4)))
            .show(ui, |ui| self.status_bar(ui));

        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(palette.bg).inner_margin(Margin::symmetric(26, 20)))
            .show(ui, |ui| {
                theme::paint_background(
                    ui.painter(),
                    ui.max_rect().expand2(Vec2::new(26.0, 20.0)),
                    &palette,
                );
                self.dashboard(ui);
            });
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let full = ui.available_rect_before_wrap();
        let footer_height = 42.0;
        let body_bottom = (full.bottom() - footer_height).max(full.top());
        let body_rect = Rect::from_min_max(full.min, Pos2::new(full.right(), body_bottom));
        let footer_rect = Rect::from_min_max(Pos2::new(full.left(), body_bottom), full.max);
        let mut action = None;

        ui.scope_builder(
            UiBuilder::new().max_rect(body_rect).layout(Layout::top_down(Align::Min)),
            |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 9.0;
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
                    widgets::paint_logo(ui.painter(), rect, &palette);
                    ui.label(
                        RichText::new("ZackSSH").font(theme::semibold(16.0)).color(palette.fg),
                    );
                });
                ui.add_space(6.0);
                widgets::search_field(ui, &mut self.search, "Search hosts", &palette);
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
                ui.add_space(4.0);

                let entries: Vec<Host> = self
                    .hosts
                    .search(&self.search)
                    .into_iter()
                    .filter_map(|index| self.hosts.hosts().get(index).cloned())
                    .collect();
                let searching = !self.search.trim().is_empty();
                if entries.is_empty() {
                    let text = if searching {
                        "No hosts match your search."
                    } else {
                        "No hosts yet. Add your server above."
                    };
                    ui.add_space(4.0);
                    ui.label(RichText::new(text).font(theme::regular(12.0)).color(palette.dim));
                } else {
                    let favorites: Vec<&Host> =
                        entries.iter().filter(|host| host.favorite).collect();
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
                            ui.add_space(10.0);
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
            },
        );

        let ready_mode = self.settings.ready_mode && tray::SUPPORTED;
        ui.scope_builder(
            UiBuilder::new().max_rect(footer_rect).layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.painter().hline(
                    footer_rect.x_range(),
                    footer_rect.top() + 0.5,
                    Stroke::new(1.0, palette.border),
                );
                let (rect, _) = ui.allocate_exact_size(Vec2::new(8.0, 16.0), Sense::hover());
                let dot = if ready_mode { palette.success } else { palette.faint };
                ui.painter().circle_filled(rect.center(), 3.5, dot);
                let label = if ready_mode { "Ready" } else { "Ready mode off" };
                ui.label(RichText::new(label).font(theme::regular(11.5)).color(palette.dim));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::icon_button_tip(
                        ui,
                        Icon::Gear,
                        "Settings",
                        ButtonStyle::Ghost,
                        &palette,
                    )
                    .clicked()
                    {
                        action = Some(Action::OpenSettings);
                    }
                });
            },
        );

        if action.is_some() {
            self.action = action;
        }
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        let palette = self.palette;
        let ready_mode = self.settings.ready_mode && tray::SUPPORTED;
        let host_count = self.hosts.hosts().len();
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let (rect, _) = ui.allocate_exact_size(Vec2::new(8.0, 16.0), Sense::hover());
            let dot = if ready_mode { palette.success } else { palette.faint };
            ui.painter().circle_filled(rect.center(), 3.5, dot);
            let label = if ready_mode { "Ready - tray menu active" } else { "Ready" };
            ui.label(RichText::new(label).font(theme::regular(11.5)).color(palette.dim));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let hosts = if host_count == 1 {
                    "1 host".to_owned()
                } else {
                    format!("{host_count} hosts")
                };
                ui.label(RichText::new(hosts).font(theme::regular(11.0)).color(palette.faint));
                ui.add_space(8.0);
                ui.label(
                    RichText::new("Double-click a host to open a terminal")
                        .font(theme::regular(11.0))
                        .color(palette.faint),
                );
            });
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
                ui.label(
                    RichText::new("Manage and view your connected devices")
                        .font(theme::regular(12.5))
                        .color(palette.dim),
                );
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
            .search(&self.search)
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

        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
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
                        egui::Popup::menu(&card.menu).frame(menu_frame).width(190.0).show(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            if widgets::menu_item(
                                ui,
                                "Open terminal",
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
                            if widgets::menu_item(ui, fav_label, Some(fav_icon), false, &palette) {
                                popup_action = Some(Action::ToggleFavorite(host.name.clone()));
                                ui.close();
                            }
                            let width = ui.available_width();
                            let (divider, _) =
                                ui.allocate_exact_size(Vec2::new(width, 9.0), Sense::hover());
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
                        });
                    }
                });
            }
        });

        if popup_action.is_some() {
            action = popup_action;
        }
        if action.is_some() {
            self.action = action;
        }
    }

    fn empty_state(&mut self, ui: &mut Ui, palette: &Palette) {
        let searching = !self.search.trim().is_empty();
        let filtered = self.filter != HostFilter::All;
        let mut clear_search = false;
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
            let (title, subtitle) = if searching {
                ("No matching hosts", "Try a different name, address or user.")
            } else if filtered {
                ("Nothing in this view", "Switch filters or add a new host.")
            } else {
                ("No hosts yet", "Add your first server and open it with a double-click.")
            };
            ui.label(RichText::new(title).font(theme::semibold(20.0)).color(palette.fg));
            ui.add_space(3.0);
            ui.label(RichText::new(subtitle).font(theme::regular(12.5)).color(palette.dim));
            ui.add_space(16.0);
            if searching {
                if widgets::button(ui, "Clear search", ButtonStyle::Secondary, palette).clicked() {
                    clear_search = true;
                }
            } else if filtered {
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

        if clear_search {
            self.search.clear();
        }
        if show_all {
            self.filter = HostFilter::All;
        }
        if add_host {
            self.action = Some(Action::NewHost);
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
        let mut save = false;
        let mut cancel = false;
        let mut chosen_theme = None;

        let response = egui::Modal::new(Id::unique("zack-settings"))
            .frame(Self::modal_frame(&palette))
            .backdrop_color(Color32::from_black_alpha(130))
            .show(&ctx, |ui| {
                ui.set_width(520.0);
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
                ui.label(RichText::new("Settings").font(theme::semibold(20.0)).color(palette.fg));
                ui.label(
                    RichText::new("Personalise ZackSSH and how it starts.")
                        .font(theme::regular(12.0))
                        .color(palette.dim),
                );
                ui.add_space(8.0);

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
                            "Colors for the app and new terminal windows.",
                            &palette,
                            |ui| {
                                egui::ComboBox::from_id_salt("settings-theme")
                                    .selected_text(
                                        RichText::new(theme_name(&theme_options, &draft.theme))
                                            .font(theme::regular(12.5))
                                            .color(palette.fg),
                                    )
                                    .width(190.0)
                                    .show_ui(ui, |ui| {
                                        for (id, name) in &theme_options {
                                            if ui
                                                .selectable_label(*id == draft.theme, name)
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
                            "Point size used in terminal windows.",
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
                                    draft.font_size =
                                        (draft.font_size + 1.0).min(MAX_TERMINAL_FONT_SIZE);
                                }
                                ui.add_sized(
                                    [42.0, 30.0],
                                    egui::Label::new(
                                        RichText::new(format!("{:.0}", draft.font_size))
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
                                    draft.font_size =
                                        (draft.font_size - 1.0).max(MIN_TERMINAL_FONT_SIZE);
                                }
                            },
                        );
                    });
                ui.add_space(10.0);

                widgets::section_label(ui, "READY MODE", &palette);
                Frame::NONE
                    .fill(palette.bg)
                    .stroke(Stroke::new(1.0, palette.border))
                    .corner_radius(CornerRadius::same(Metrics::RADIUS_LG))
                    .inner_margin(Margin::same(14))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(8.0, 10.0);
                        let ready_description = if tray_supported {
                            "Keep ZackSSH in the system tray after the window is closed and open hosts from the tray menu."
                        } else {
                            "Only available on Windows."
                        };
                        setting_row(
                            ui,
                            "Ready mode",
                            ready_description,
                            &palette,
                            |ui| {
                                if widgets::toggle(
                                    ui,
                                    &mut draft.ready_mode,
                                    tray_supported,
                                    &palette,
                                ) && !draft.ready_mode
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
                                let enabled = draft.ready_mode && autostart_supported;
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
                        ui.vertical(|ui| {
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
                        });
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
}

impl eframe::App for ZackApp {
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.logic_impl();
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.layout(ui);
        self.draw_toasts();
        self.draw_modals();
        if let Some(action) = self.action.take() {
            self.dispatch(action);
        }
        if !self.toasts.is_empty() {
            self.ctx.request_repaint_after(Duration::from_millis(100));
        }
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

/// Resolve a theme id to its display name.
fn theme_name(options: &[(String, String)], id: &str) -> String {
    options
        .iter()
        .find(|(option_id, _)| option_id == id)
        .map(|(_, name)| name.clone())
        .unwrap_or_else(|| id.to_owned())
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
