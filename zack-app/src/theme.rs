//! Bridges the ZackSSH terminal theme onto egui.
//!
//! The terminal palette lives in [`zackssh::config::Theme`] as ratatui colors.
//! This module converts those colors to [`egui::Color32`], derives a small set
//! of surface colors (cards, borders, hover) from the theme background, and
//! installs the result as the egui [`egui::Visuals`].

use eframe::egui::{self, Color32, CornerRadius, Stroke, Visuals};
use zackssh::config::Theme;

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

/// A resolved set of colors for the whole app chrome.
#[derive(Clone, Copy)]
pub struct Palette {
    /// The window / panel background.
    pub bg: Color32,
    /// Slightly raised background for cards and sidebars.
    pub surface: Color32,
    /// Even more raised background, for hovered rows.
    pub raised: Color32,
    pub fg: Color32,
    pub dim: Color32,
    pub accent: Color32,
    pub border: Color32,
    pub selection_bg: Color32,
    pub selection_fg: Color32,
    pub error: Color32,
    pub success: Color32,
    pub warning: Color32,
    /// Whether the theme is a dark theme.
    pub dark: bool,
    /// The terminal canvas colors.
    pub term_bg: Color32,
    pub term_fg: Color32,
    pub cursor: Color32,
}

impl Palette {
    /// Derive a palette from a theme.
    pub fn from_theme(theme: &Theme) -> Self {
        let bg = color(theme.ui.bg);
        let dark = luminance(bg) < 0.5;
        let towards = if dark { Color32::WHITE } else { Color32::BLACK };
        let surface = mix(bg, towards, 0.04);
        let raised = mix(bg, towards, 0.09);
        Self {
            bg,
            surface,
            raised,
            fg: color(theme.ui.fg),
            dim: color(theme.ui.dim),
            accent: color(theme.ui.accent),
            border: color(theme.ui.border),
            selection_bg: color(theme.ui.selection_bg),
            selection_fg: color(theme.ui.selection_fg),
            error: color(theme.ui.error),
            success: color(theme.ui.success),
            warning: color(theme.ui.warning),
            dark,
            term_bg: color(theme.bg),
            term_fg: color(theme.fg),
            cursor: color(theme.cursor),
        }
    }
}

/// Install `palette` as the global egui visuals and return it.
pub fn install(ctx: &egui::Context, theme: &Theme) -> Palette {
    let palette = Palette::from_theme(theme);

    let mut visuals = if palette.dark { Visuals::dark() } else { Visuals::light() };
    visuals.dark_mode = palette.dark;
    visuals.panel_fill = palette.bg;
    visuals.window_fill = palette.surface;
    visuals.extreme_bg_color = palette.term_bg;
    visuals.faint_bg_color = palette.surface;
    visuals.override_text_color = Some(palette.fg);
    visuals.hyperlink_color = palette.accent;
    visuals.selection.bg_fill = palette.selection_bg;
    visuals.selection.stroke = Stroke::new(1.0, palette.selection_fg);
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.menu_corner_radius = CornerRadius::same(10);
    visuals.window_stroke = Stroke::new(1.0, palette.border);

    let radius = CornerRadius::same(8);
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
    widgets.hovered.bg_stroke = Stroke::new(1.0, palette.accent);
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
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.interact_size = egui::vec2(26.0, 24.0);
        style.spacing.scroll.bar_width = 10.0;
    });

    palette
}
