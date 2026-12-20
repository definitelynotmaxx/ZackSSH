//! Bridges the ZackSSH terminal theme onto egui.
//!
//! The terminal palette lives in [`zackssh::config::Theme`] as ratatui colors.
//! This module converts those colors to [`egui::Color32`], derives a small set
//! of surface colors (cards, inputs, borders, hover) from the theme background,
//! registers the bundled Inter font and installs the result as the egui
//! [`egui::Visuals`].
//!
//! Everything the desktop UI paints uses the tokens in [`Palette`] plus the
//! radii and spacing in [`Metrics`], so the app switches themes consistently.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Mesh, Painter,
    Pos2, Rect, Shadow, Shape, Stroke, TextStyle, Visuals, vec2,
};
use zackssh::config::Theme;

/// Bundled Inter (SIL Open Font License, see `assets/fonts/OFL.txt`).
const INTER_REGULAR: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
const INTER_MEDIUM: &[u8] = include_bytes!("../assets/fonts/Inter-Medium.ttf");
const INTER_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Inter-SemiBold.ttf");

/// Font family name for the semibold cut (headings and prominent labels).
const SEMIBOLD: &str = "Inter SemiBold";
/// Font family name for the medium cut (buttons, host names, pills).
const MEDIUM: &str = "Inter Medium";

/// The 16 ANSI base colors, used for [`ratatui::style::Color::Indexed`] values
/// below 16 when a theme does not provide them.
const ANSI_BASE: [(u8, u8, u8); 16] = [
    (0x1b, 0x1e, 0x2b),
    (0xf0, 0x71, 0x78),
    (0xc3, 0xe8, 0x8d),
    (0xff, 0xcb, 0x6b),
    (0x82, 0xaa, 0xff),
    (0xc7, 0x92, 0xea),
    (0x89, 0xdd, 0xff),
    (0xd8, 0xde, 0xe9),
    (0x3b, 0x40, 0x55),
    (0xff, 0x8b, 0x92),
    (0xd5, 0xf0, 0xa3),
    (0xff, 0xe0, 0xa3),
    (0x9b, 0xb8, 0xff),
    (0xdb, 0xb3, 0xf5),
    (0xa6, 0xe9, 0xff),
    (0xff, 0xff, 0xff),
];

/// Shared corner radii (egui corners are integer pixels).
pub struct Metrics;

impl Metrics {
    pub const RADIUS_SM: u8 = 6;
    pub const RADIUS: u8 = 8;
    pub const RADIUS_LG: u8 = 12;
    pub const CONTROL_HEIGHT: f32 = 34.0;
}

// -- Fonts -------------------------------------------------------------------

/// Regular proportional face.
pub fn regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

/// Medium weight, for buttons, host names and small labels.
pub fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(MEDIUM.into()))
}

/// Semibold weight, for headings and titles.
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

/// Monospace face, used for endpoints and the terminal.
pub fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}

/// Register the bundled Inter cuts as the default proportional family plus two
/// named weight families. Call once at startup before [`install`].
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert("inter".to_owned(), Arc::new(FontData::from_static(INTER_REGULAR)));
    fonts
        .font_data
        .insert("inter-medium".to_owned(), Arc::new(FontData::from_static(INTER_MEDIUM)));
    fonts
        .font_data
        .insert("inter-semibold".to_owned(), Arc::new(FontData::from_static(INTER_SEMIBOLD)));

    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    proportional.insert(0, "inter".to_owned());
    let fallbacks: Vec<String> =
        proportional.iter().filter(|name| name.as_str() != "inter").cloned().collect();

    let mut medium = vec!["inter-medium".to_owned()];
    medium.extend(fallbacks.iter().cloned());
    fonts.families.insert(FontFamily::Name(MEDIUM.into()), medium);

    let mut semibold = vec!["inter-semibold".to_owned()];
    semibold.extend(fallbacks);
    fonts.families.insert(FontFamily::Name(SEMIBOLD.into()), semibold);

    ctx.set_fonts(fonts);
}

// -- Color conversion --------------------------------------------------------

/// Convert a ratatui color into an egui color.
pub fn color(value: ratatui::style::Color) -> Color32 {
    use ratatui::style::Color as C;
    match value {
        C::Reset => Color32::from_gray(0x80),
        C::Black => Color32::from_rgb(0x00, 0x00, 0x00),
        C::Red => Color32::from_rgb(0xcd, 0x31, 0x31),
        C::Green => Color32::from_rgb(0x0d, 0xbc, 0x79),
        C::Yellow => Color32::from_rgb(0xe5, 0xc0, 0x7b),
        C::Blue => Color32::from_rgb(0x24, 0x7a, 0xf0),
        C::Magenta => Color32::from_rgb(0xbc, 0x3f, 0xbc),
        C::Cyan => Color32::from_rgb(0x11, 0xa8, 0xcd),
        C::Gray => Color32::from_rgb(0xcc, 0xcc, 0xcc),
        C::DarkGray => Color32::from_rgb(0x66, 0x66, 0x66),
        C::LightRed => Color32::from_rgb(0xf1, 0x4c, 0x4c),
        C::LightGreen => Color32::from_rgb(0x2e, 0xcc, 0x71),
        C::LightYellow => Color32::from_rgb(0xf5, 0xd0, 0x8b),
        C::LightBlue => Color32::from_rgb(0x5b, 0x9d, 0xf5),
        C::LightMagenta => Color32::from_rgb(0xd6, 0x6b, 0xd6),
        C::LightCyan => Color32::from_rgb(0x48, 0xd1, 0xe0),
        C::White => Color32::from_rgb(0xff, 0xff, 0xff),
        C::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
        C::Indexed(index) => indexed(index),
    }
}

/// The xterm 256-color palette entry for `index`.
fn indexed(index: u8) -> Color32 {
    if index < 16 {
        let (r, g, b) = ANSI_BASE[usize::from(index)];
        return Color32::from_rgb(r, g, b);
    }
    if index < 232 {
        let value = u16::from(index) - 16;
        let r = (value / 36) as u8;
        let g = ((value % 36) / 6) as u8;
        let b = (value % 6) as u8;
        let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
        return Color32::from_rgb(level(r), level(g), level(b));
    }
    let gray = 8 + (index - 232) * 10;
    Color32::from_rgb(gray, gray, gray)
}

/// Map a `vt100` terminal color through the active theme.
pub fn ansi(theme: &Theme, value: vt100::Color, default: Color32) -> Color32 {
    match value {
        vt100::Color::Default => default,
        vt100::Color::Idx(index) => {
            let slot = usize::from(index);
            if slot < theme.palette.len() { color(theme.palette[slot]) } else { indexed(index) }
        }
        vt100::Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
    }
}

/// Linear blend between two colors; `t = 0` yields `a`, `t = 1` yields `b`.
fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let lerp = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color32::from_rgb(lerp(a.r(), b.r()), lerp(a.g(), b.g()), lerp(a.b(), b.b()))
}

/// Perceptual luminance of a color in `0.0..=1.0`.
fn luminance(c: Color32) -> f32 {
    (0.2126 * f32::from(c.r()) + 0.7152 * f32::from(c.g()) + 0.0722 * f32::from(c.b())) / 255.0
}

/// A readable foreground color (near black or white) for text on `background`.
pub fn on_color(background: Color32) -> Color32 {
    if luminance(background) > 0.52 {
        Color32::from_rgb(0x12, 0x15, 0x20)
    } else {
        Color32::from_rgb(0xff, 0xff, 0xff)
    }
}

/// Whether a background is dark enough to need light content.
pub fn is_dark(background: Color32) -> bool {
    luminance(background) < 0.5
}

// -- Palette -----------------------------------------------------------------

/// A resolved set of colors for the whole app chrome.
#[derive(Clone, Copy)]
pub struct Palette {
    /// Whether the theme is a dark theme.
    pub dark: bool,
    /// The main content background.
    pub bg: Color32,
    /// The sidebar / status bar background.
    pub sidebar: Color32,
    /// Raised cards and panels.
    pub surface: Color32,
    /// Hovered rows, secondary button hover.
    pub raised: Color32,
    /// Text field and segmented control background.
    pub input: Color32,
    /// Hairline borders.
    pub border: Color32,
    /// Borders on emphasized, hovered or selected elements.
    pub border_strong: Color32,
    /// Primary text.
    pub fg: Color32,
    /// Secondary text, readable but quiet.
    pub dim: Color32,
    /// Tertiary text and icons (hints, placeholders).
    pub faint: Color32,
    /// The single accent color.
    pub accent: Color32,
    /// Accent under the pointer.
    pub accent_hover: Color32,
    /// Accent while pressed.
    pub accent_press: Color32,
    /// Text and icons drawn on top of the accent fill.
    pub on_accent: Color32,
    /// Tinted background for selected rows, chips and active tabs.
    pub accent_soft: Color32,
    pub selection_bg: Color32,
    pub selection_fg: Color32,
    pub error: Color32,
    pub success: Color32,
    pub warning: Color32,
    /// Tinted background for error callouts.
    pub error_soft: Color32,
    /// The terminal canvas colors.
    pub term_bg: Color32,
    pub term_fg: Color32,
    pub cursor: Color32,
}

impl Palette {
    /// Derive a palette from a theme.
    pub fn from_theme(theme: &Theme) -> Self {
        let bg = color(theme.ui.bg);
        let dark = is_dark(bg);
        let towards_light = if dark { Color32::WHITE } else { Color32::BLACK };
        let towards_dark = if dark { Color32::BLACK } else { Color32::WHITE };

        let surface = mix(bg, towards_light, if dark { 0.075 } else { 0.05 });
        let raised = mix(bg, towards_light, if dark { 0.15 } else { 0.10 });
        let sidebar = mix(bg, towards_dark, if dark { 0.40 } else { 0.045 });
        let input = mix(bg, towards_dark, if dark { 0.30 } else { 0.025 });

        let fg = color(theme.ui.fg);
        let raw_dim = color(theme.ui.dim);
        let dim = mix(raw_dim, fg, 0.45);
        let accent = color(theme.ui.accent);
        let error = color(theme.ui.error);
        let warning = color(theme.ui.warning);
        let border = mix(color(theme.ui.border), fg, 0.18);

        Self {
            dark,
            bg,
            sidebar,
            surface,
            raised,
            input,
            border,
            border_strong: mix(border, fg, 0.32),
            fg,
            dim,
            faint: mix(raw_dim, fg, 0.08),
            accent,
            accent_hover: mix(accent, Color32::WHITE, 0.18),
            accent_press: mix(accent, Color32::BLACK, 0.16),
            on_accent: on_color(accent),
            accent_soft: mix(surface, accent, if dark { 0.28 } else { 0.16 }),
            selection_bg: color(theme.ui.selection_bg),
            selection_fg: color(theme.ui.selection_fg),
            error,
            success: color(theme.ui.success),
            warning,
            error_soft: mix(surface, error, 0.24),
            term_bg: color(theme.bg),
            term_fg: color(theme.fg),
            cursor: color(theme.cursor),
        }
    }
}

/// Paint the dashboard backdrop: the base fill plus a soft accent glow in the
/// top-right corner. Call with the full central-panel rect, margins included.
pub fn paint_background(painter: &Painter, rect: Rect, palette: &Palette) {
    painter.rect_filled(rect, CornerRadius::ZERO, palette.bg);

    let mut mesh = Mesh::default();
    let top_right = mix(palette.bg, palette.accent, if palette.dark { 0.10 } else { 0.05 });
    let bottom_right = mix(palette.bg, palette.accent, if palette.dark { 0.035 } else { 0.02 });
    mesh.colored_vertex(rect.left_top(), palette.bg);
    mesh.colored_vertex(rect.right_top(), top_right);
    mesh.colored_vertex(rect.right_bottom(), bottom_right);
    mesh.colored_vertex(rect.left_bottom(), palette.bg);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(Shape::mesh(mesh));

    let center = Pos2::new(rect.right() - rect.width() * 0.16, rect.top() + rect.height() * 0.02);
    let radius = rect.width().max(rect.height()) * 0.62;
    let alpha = if palette.dark { 3 } else { 2 };
    let glow = Color32::from_rgba_unmultiplied(
        palette.accent.r(),
        palette.accent.g(),
        palette.accent.b(),
        alpha,
    );
    for step in 0..12u8 {
        let scale = 0.30 + 0.70 * (f32::from(step) / 12.0);
        painter.circle_filled(center, radius * scale, glow);
    }
}

/// Install `palette` as the global egui visuals and return it.
///
/// Also (re)applies the typographic scale and spacing tokens so every theme
/// switch lands on the same layout metrics.
pub fn install(ctx: &egui::Context, theme: &Theme) -> Palette {
    let palette = Palette::from_theme(theme);

    let mut visuals = if palette.dark { Visuals::dark() } else { Visuals::light() };
    visuals.dark_mode = palette.dark;
    visuals.panel_fill = palette.bg;
    visuals.window_fill = palette.surface;
    visuals.extreme_bg_color = palette.input;
    visuals.faint_bg_color = palette.surface;
    visuals.override_text_color = Some(palette.fg);
    visuals.hyperlink_color = palette.accent;
    visuals.warn_fg_color = palette.warning;
    visuals.error_fg_color = palette.error;
    visuals.selection.bg_fill = palette.selection_bg;
    visuals.selection.stroke = Stroke::new(1.0, palette.selection_fg);
    visuals.window_corner_radius = CornerRadius::same(Metrics::RADIUS_LG);
    visuals.menu_corner_radius = CornerRadius::same(Metrics::RADIUS);
    visuals.window_stroke = Stroke::new(1.0, palette.border);
    visuals.window_shadow =
        Shadow { offset: [0, 10], blur: 28, spread: 0, color: Color32::from_black_alpha(90) };
    visuals.popup_shadow =
        Shadow { offset: [0, 4], blur: 14, spread: 0, color: Color32::from_black_alpha(80) };

    let radius = CornerRadius::same(Metrics::RADIUS);
    let widgets = &mut visuals.widgets;
    widgets.noninteractive.bg_fill = palette.surface;
    widgets.noninteractive.weak_bg_fill = palette.surface;
    widgets.noninteractive.bg_stroke = Stroke::new(1.0, palette.border);
    widgets.noninteractive.fg_stroke = Stroke::new(1.0, palette.fg);
    widgets.noninteractive.corner_radius = radius;

    widgets.inactive.bg_fill = palette.surface;
    widgets.inactive.weak_bg_fill = palette.surface;
    widgets.inactive.bg_stroke = Stroke::new(1.0, palette.border);
    widgets.inactive.fg_stroke = Stroke::new(1.0, palette.fg);
    widgets.inactive.corner_radius = radius;

    widgets.hovered.bg_fill = palette.raised;
    widgets.hovered.weak_bg_fill = palette.raised;
    widgets.hovered.bg_stroke = Stroke::new(1.0, palette.border_strong);
    widgets.hovered.fg_stroke = Stroke::new(1.0, palette.fg);
    widgets.hovered.corner_radius = radius;

    widgets.active.bg_fill = palette.selection_bg;
    widgets.active.weak_bg_fill = palette.selection_bg;
    widgets.active.bg_stroke = Stroke::new(1.0, palette.accent);
    widgets.active.fg_stroke = Stroke::new(1.0, palette.selection_fg);
    widgets.active.corner_radius = radius;

    widgets.open.bg_fill = palette.raised;
    widgets.open.weak_bg_fill = palette.raised;
    widgets.open.bg_stroke = Stroke::new(1.0, palette.border);
    widgets.open.fg_stroke = Stroke::new(1.0, palette.fg);
    widgets.open.corner_radius = radius;

    ctx.set_visuals(visuals);
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Heading, semibold(22.0)),
            (TextStyle::Body, regular(14.0)),
            (TextStyle::Button, medium(13.0)),
            (TextStyle::Small, regular(11.5)),
            (TextStyle::Monospace, mono(13.0)),
        ]
        .into_iter()
        .collect();
        style.spacing.item_spacing = vec2(8.0, 8.0);
        style.spacing.button_padding = vec2(12.0, 6.0);
        style.spacing.interact_size = vec2(32.0, 30.0);
        style.spacing.combo_width = 170.0;
        style.spacing.scroll.bar_width = 8.0;
        style.spacing.scroll.floating = true;
    });

    palette
}
