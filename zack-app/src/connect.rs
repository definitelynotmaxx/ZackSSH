//! The dedicated terminal window for one host.
//!
//! Each terminal window is its own OS process, started by the dashboard or the
//! tray menu with `--connect <HOST>`. The constructor installs the theme and
//! spawns the SSH session right away, so the connection is already being
//! negotiated while the first frame is being laid out.

use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Frame, Id, Layout, Margin, Rect, RichText, Sense,
    Stroke, StrokeKind, Ui, UiBuilder, Vec2,
};
use zackssh::config::{
    Host, MAX_TERMINAL_FONT_SIZE, MIN_TERMINAL_FONT_SIZE, Settings, Theme, ThemeStore,
};
use zackssh::ssh::SessionConfig;

use crate::session::{AppSession, Bridge, SessionState};
use crate::terminal;
use crate::theme::{self, Metrics, Palette};
use crate::widgets::{self, ButtonStyle, Icon};

/// PTY size requested before the first frame measures the real viewport.
const DEFAULT_COLS: u16 = 100;
const DEFAULT_ROWS: u16 = 30;

/// State preloaded by the entry point before the terminal window is created.
pub struct ConnectInit {
    pub settings: Settings,
    pub themes: ThemeStore,
    pub host: Result<Host, String>,
}

/// Deferred action produced while drawing one frame.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TermAction {
    None,
    Reconnect,
    Cancel,
    Close,
}

/// A terminal window bound to a single host.
pub struct ConnectApp {
    ctx: egui::Context,
    theme: Theme,
    palette: Palette,
    font_size: f32,
    bridge: Option<Bridge>,
    session: Option<AppSession>,
    host_error: Option<String>,
    host_name: String,
    next_id: u64,
    secret: String,
    secret_needs_focus: bool,
    focus_terminal: bool,
    started: Instant,
}

impl ConnectApp {
    /// Build the terminal window and start connecting immediately.
    pub fn new(cc: &eframe::CreationContext<'_>, init: ConnectInit) -> anyhow::Result<Self> {
        let ConnectInit { settings, themes, host } = init;
        let theme = match &host {
            Ok(host) => {
                let id = host.theme.as_deref().unwrap_or(settings.theme.as_str());
                themes.resolve(Some(id)).clone()
            }
            Err(_) => themes.resolve(Some(&settings.theme)).clone(),
        };
        theme::install_fonts(&cc.egui_ctx);
        let palette = theme::install(&cc.egui_ctx, &theme);
        let font_size =
            settings.terminal_font_size.clamp(MIN_TERMINAL_FONT_SIZE, MAX_TERMINAL_FONT_SIZE);

        let started = Instant::now();
        let mut bridge = None;
        let mut session = None;
        let mut host_error = None;
        let mut host_name = String::new();

        match host {
            Ok(host) => {
                host_name = host.name.clone();
                match Bridge::new(&cc.egui_ctx) {
                    Ok(b) => {
                        let config = SessionConfig::from_host(&host);
                        let handle = b.spawn(1, &config, DEFAULT_COLS, DEFAULT_ROWS);
                        let since = started.elapsed().as_secs_f64();
                        session = Some(AppSession::new(
                            1,
                            &config,
                            DEFAULT_COLS,
                            DEFAULT_ROWS,
                            since,
                            handle,
                        ));
                        bridge = Some(b);
                    }
                    Err(err) => {
                        host_error = Some(format!("Could not start the network runtime: {err}"));
                    }
                }
            }
            Err(message) => host_error = Some(message),
        }

        Ok(Self {
            ctx: cc.egui_ctx.clone(),
            theme,
            palette,
            font_size,
            bridge,
            session,
            host_error,
            host_name,
            next_id: 2,
            secret: String::new(),
            secret_needs_focus: false,
            focus_terminal: true,
            started,
        })
    }

    // -- session lifecycle ------------------------------------------------

    fn pump(&mut self) {
        let Some(bridge) = self.bridge.as_mut() else {
            return;
        };
        let Some(session) = self.session.as_mut() else {
            return;
        };
        while let Some((id, event)) = bridge.try_recv() {
            if id != session.id {
                continue;
            }
            let was_pending = session.is_pending();
            session.apply(event);
            if matches!(session.state, SessionState::Awaiting(_)) {
                self.secret_needs_focus = true;
            }
            if was_pending && matches!(session.state, SessionState::Connected) {
                self.focus_terminal = true;
            }
        }
    }

    fn reconnect(&mut self) {
        let Some(old) = self.session.as_ref() else {
            return;
        };
        let config = old.config.clone();
        let (cols, rows) = old.size;
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let Some(bridge) = self.bridge.as_ref() else {
            return;
        };
        let handle = bridge.spawn(id, &config, cols, rows);
        let since = self.started.elapsed().as_secs_f64();
        let fresh = AppSession::new(id, &config, cols, rows, since, handle);
        if let Some(old) = self.session.replace(fresh) {
            old.handle.disconnect();
        }
        self.host_error = None;
        self.focus_terminal = true;
    }

    fn active_prompt(&self) -> Option<(zackssh::ssh::AuthPromptKind, String, String)> {
        let session = self.session.as_ref()?;
        match &session.state {
            SessionState::Awaiting(prompt) => {
                Some((prompt.kind, prompt.message.clone(), session.name.clone()))
            }
            _ => None,
        }
    }

    fn submit_secret(&mut self) {
        let secret = std::mem::take(&mut self.secret);
        if let Some(session) = self.session.as_mut() {
            session.handle.secret(secret);
        }
        self.secret_needs_focus = false;
    }

    fn cancel_secret(&mut self) {
        self.secret.clear();
        self.secret_needs_focus = false;
        if let Some(session) = self.session.as_mut() {
            session.handle.cancel();
        }
    }

    // -- layout -----------------------------------------------------------

    fn top_bar(&mut self, ui: &mut Ui) -> TermAction {
        let palette = self.palette;
        let mut action = TermAction::None;
        let ended = self
            .session
            .as_ref()
            .is_some_and(|session| matches!(session.state, SessionState::Ended { .. }));
        let buttons_width = if ended { 190.0 } else { 0.0 };
        let left_width = (ui.available_width() - buttons_width).max(120.0);

        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.allocate_ui_with_layout(
                Vec2::new(left_width, 30.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    let (avatar, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
                    if self.host_name.is_empty() {
                        widgets::paint_logo(ui.painter(), avatar, &palette);
                    } else {
                        widgets::paint_avatar_round(ui.painter(), avatar, &self.host_name);
                    }
                    let title =
                        if self.host_name.is_empty() { "ZackSSH" } else { self.host_name.as_str() };
                    ui.add(
                        egui::Label::new(
                            RichText::new(title).font(theme::medium(13.5)).color(palette.fg),
                        )
                        .truncate(),
                    );
                },
            );

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if ended {
                    if widgets::button_sized(
                        ui,
                        "Close",
                        None,
                        ButtonStyle::Secondary,
                        &palette,
                        None,
                        28.0,
                    )
                    .clicked()
                    {
                        action = TermAction::Close;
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
                        action = TermAction::Reconnect;
                    }
                }

                let (dot, label) = self.status();
                let width = widgets::status_pill_width(ui.painter(), &label);
                let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 24.0), Sense::hover());
                widgets::draw_status_pill(ui.painter(), rect, &label, dot, &palette);
            });
        });
        action
    }

    fn status(&self) -> (Color32, String) {
        let palette = self.palette;
        if self.host_error.is_some() {
            return (palette.error, "Unavailable".to_owned());
        }
        match self.session.as_ref().map(|session| &session.state) {
            Some(SessionState::Connecting) => (palette.warning, "Connecting".to_owned()),
            Some(SessionState::Awaiting(_)) => (palette.warning, "Secret needed".to_owned()),
            Some(SessionState::Connected) => (palette.success, "Connected".to_owned()),
            Some(SessionState::Ended { clean: true, .. }) => (palette.dim, "Closed".to_owned()),
            Some(SessionState::Ended { clean: false, .. }) => {
                (palette.error, "Disconnected".to_owned())
            }
            None => (palette.faint, "Ready".to_owned()),
        }
    }

    fn terminal_area(&mut self, ui: &mut Ui) -> TermAction {
        let palette = self.palette;
        let font_size = self.font_size;
        let now = self.started.elapsed().as_secs_f64();

        if self.session.is_none() {
            let message =
                self.host_error.clone().unwrap_or_else(|| "The host could not be loaded.".into());
            let mut close = false;
            center_card(ui, |ui| {
                ui.label(
                    RichText::new("Host unavailable")
                        .font(theme::semibold(18.0))
                        .color(palette.error),
                );
                ui.add_space(4.0);
                ui.label(RichText::new(message).font(theme::regular(12.5)).color(palette.dim));
                ui.add_space(16.0);
                if widgets::button(ui, "Close window", ButtonStyle::Secondary, &palette).clicked() {
                    close = true;
                }
            });
            return if close { TermAction::Close } else { TermAction::None };
        }

        let theme = &self.theme;
        let Some(session) = self.session.as_mut() else {
            return TermAction::None;
        };
        let mut action = TermAction::None;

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
                let mut cancel = false;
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
                        cancel = true;
                    }
                });
                if cancel {
                    action = TermAction::Cancel;
                }
            }
            SessionState::Ended { reason, clean } => {
                let (title, tint, icon, icon_color) = if clean {
                    ("Session closed", palette.surface, Icon::Terminal, palette.dim)
                } else {
                    ("Connection failed", palette.error_soft, Icon::Close, palette.error)
                };
                let mut reconnect = false;
                let mut close = false;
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
                            reconnect = true;
                        }
                        if widgets::button(ui, "Close window", ButtonStyle::Secondary, &palette)
                            .clicked()
                        {
                            close = true;
                        }
                    });
                });
                if reconnect {
                    action = TermAction::Reconnect;
                } else if close {
                    action = TermAction::Close;
                }
            }
        }
        action
    }

    fn secret_modal(&mut self) {
        let Some((kind, message, name)) = self.active_prompt() else {
            return;
        };
        let ctx = self.ctx.clone();
        let palette = self.palette;
        let mut submit = false;
        let mut cancel = false;

        let frame = Frame::NONE
            .fill(palette.surface)
            .stroke(Stroke::new(1.0, palette.border))
            .corner_radius(CornerRadius::same(14))
            .inner_margin(Margin::same(20))
            .shadow(egui::Shadow {
                offset: [0, 12],
                blur: 32,
                spread: 0,
                color: Color32::from_black_alpha(110),
            });

        let response = egui::Modal::new(Id::unique("zack-secret"))
            .frame(frame)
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
}

impl eframe::App for ConnectApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.pump();
        if ctx.input(|input| input.viewport().close_requested())
            && let Some(session) = self.session.as_ref()
        {
            session.handle.disconnect();
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let palette = self.palette;
        let mut action = TermAction::None;

        let top = egui::Panel::top("zack-term-top")
            .exact_size(44.0)
            .frame(Frame::NONE.fill(palette.sidebar).inner_margin(Margin::symmetric(12, 7)))
            .show(ui, |ui| self.top_bar(ui));
        ui.painter().hline(
            top.response.rect.x_range(),
            top.response.rect.bottom(),
            Stroke::new(1.0, palette.border),
        );

        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(palette.bg).inner_margin(Margin::symmetric(12, 10)))
            .show(ui, |ui| {
                action = self.terminal_area(ui);
            });

        self.secret_modal();

        match action {
            TermAction::Reconnect => self.reconnect(),
            TermAction::Cancel => {
                if let Some(session) = self.session.as_ref() {
                    session.handle.cancel();
                }
            }
            TermAction::Close => {
                self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            TermAction::None => {}
        }

        if self.session.as_ref().is_some_and(AppSession::is_pending) {
            self.ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}

/// Center a small column of content in the available area.
fn center_card(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.26).clamp(20.0, 160.0));
        content(ui);
    });
}
