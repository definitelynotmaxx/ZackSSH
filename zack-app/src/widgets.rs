//! Small reusable widgets for the ZackSSH desktop UI.
//!
//! Every control is painted from shapes and bundled fonts instead of Unicode
//! glyphs, so the interface looks the same on every machine and never depends
//! on symbol coverage in the system fonts.

use eframe::egui::{
    Align2, Color32, CornerRadius, CursorIcon, Frame, Id, Margin, Painter, Pos2, Rect, Response,
    RichText, Sense, Shape, Stroke, StrokeKind, TextEdit, Ui, Vec2,
};
use zackssh::config::{AuthConfig, Host};

use crate::theme::{self, Metrics, Palette};

// -- Small helpers -----------------------------------------------------------

/// Linear blend between two colors; `t = 0` yields `a`, `t = 1` yields `b`.
fn blend(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let lerp = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color32::from_rgb(lerp(a.r(), b.r()), lerp(a.g(), b.g()), lerp(a.b(), b.b()))
}

/// A stable, pleasant accent color for a host, derived from its name.
pub fn avatar_color(seed: &str) -> Color32 {
    const COLORS: [Color32; 10] = [
        Color32::from_rgb(0x7a, 0xa2, 0xf7),
        Color32::from_rgb(0x8f, 0xd1, 0x8f),
        Color32::from_rgb(0xf5, 0xa6, 0x5e),
        Color32::from_rgb(0xd6, 0x7a, 0xd6),
        Color32::from_rgb(0x6f, 0xc9, 0xc9),
        Color32::from_rgb(0xe0, 0x7a, 0x8a),
        Color32::from_rgb(0xb0, 0x9a, 0xf0),
        Color32::from_rgb(0xe8, 0xc0, 0x6a),
        Color32::from_rgb(0x7a, 0xc0, 0xe8),
        Color32::from_rgb(0xa6, 0xd1, 0x8f),
    ];
    let mut hash: u32 = 2_166_136_261;
    for byte in seed.bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(16_777_619);
    }
    COLORS[(hash as usize) % COLORS.len()]
}

/// Up to two uppercase initials for a host name.
pub fn initials(name: &str) -> String {
    let mut out = String::new();
    for word in name.split_whitespace().take(2) {
        if let Some(ch) = word.chars().next() {
            out.extend(ch.to_uppercase());
        }
    }
    if out.is_empty() { name.chars().take(2).collect::<String>().to_uppercase() } else { out }
}

/// Short human label for a host's authentication method.
pub fn auth_label(host: &Host) -> &'static str {
    match host.auth {
        AuthConfig::Agent => "Agent",
        AuthConfig::Key { .. } => "Key file",
        AuthConfig::Password => "Password",
    }
}

/// The accent used for a host's authentication method.
pub fn auth_color(host: &Host, palette: &Palette) -> Color32 {
    match host.auth {
        AuthConfig::Agent => palette.success,
        AuthConfig::Key { .. } => palette.accent,
        AuthConfig::Password => palette.warning,
    }
}

/// A circular avatar with initials, exactly filling `rect`.
pub fn paint_avatar_round(painter: &Painter, rect: Rect, name: &str) {
    let color = avatar_color(name);
    painter.circle_filled(rect.center(), rect.width().min(rect.height()) * 0.5, color);
    let size = (rect.width() * 0.38).clamp(10.0, 40.0);
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        initials(name),
        theme::semibold(size),
        theme::on_color(color),
    );
}

/// The ZackSSH mark: an accent rounded square with a terminal prompt glyph.
pub fn paint_logo(painter: &Painter, rect: Rect, palette: &Palette) {
    let radius = CornerRadius::same((rect.width() * 0.28).round().clamp(5.0, 200.0) as u8);
    painter.rect_filled(rect, radius, palette.accent);
    paint_icon(painter, rect.shrink(rect.width() * 0.24), Icon::Terminal, palette.on_accent);
}

// -- Icons -------------------------------------------------------------------

/// Small vector icons drawn with the painter.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Plus,
    Minus,
    Close,
    Star,
    StarFilled,
    Terminal,
    Pencil,
    Trash,
    Enter,
    Gear,
    Server,
    Dots,
    Minimize,
    Maximize,
    Restore,
    Linux,
    Windows,
    Apple,
    Router,
    Database,
    Cloud,
    Globe,
    Copy,
    Paste,
    Search,
    Bolt,
    Plug,
    Eraser,
    ChevronUp,
    ChevronDown,
}

/// The ten points of a five-pointed star, clockwise from the top.
fn star_points(center: Pos2, outer: f32, inner: f32) -> Vec<Pos2> {
    (0..10)
        .map(|i| {
            let angle = -std::f32::consts::FRAC_PI_2 + (i as f32) * std::f32::consts::PI / 5.0;
            let radius = if i % 2 == 0 { outer } else { inner };
            Pos2::new(center.x + radius * angle.cos(), center.y + radius * angle.sin())
        })
        .collect()
}

/// Paint `icon` centered in `rect` (the icon scales with the rect size).
pub fn paint_icon(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let c = rect.center();
    let r = rect.width().min(rect.height()) * 0.5;
    let stroke = Stroke::new((r * 0.17).clamp(1.25, 2.1), color);
    let p = |x: f32, y: f32| Pos2::new(c.x + x * r, c.y + y * r);
    match icon {
        Icon::Plus => {
            painter.line_segment([p(-0.58, 0.0), p(0.58, 0.0)], stroke);
            painter.line_segment([p(0.0, -0.58), p(0.0, 0.58)], stroke);
        }
        Icon::Minus => {
            painter.line_segment([p(-0.58, 0.0), p(0.58, 0.0)], stroke);
        }
        Icon::Close => {
            painter.line_segment([p(-0.5, -0.5), p(0.5, 0.5)], stroke);
            painter.line_segment([p(0.5, -0.5), p(-0.5, 0.5)], stroke);
        }
        Icon::Star | Icon::StarFilled => {
            let points = star_points(c, r * 0.96, r * 0.43);
            if icon == Icon::StarFilled {
                let seam = Stroke::new(1.0, color);
                for i in 0..10 {
                    painter.add(Shape::convex_polygon(
                        vec![c, points[i], points[(i + 1) % 10]],
                        color,
                        seam,
                    ));
                }
            } else {
                painter.add(Shape::closed_line(points, stroke));
            }
        }
        Icon::Terminal => {
            painter.add(Shape::line(vec![p(-0.50, -0.40), p(-0.08, 0.0), p(-0.50, 0.40)], stroke));
            painter.line_segment([p(0.06, 0.40), p(0.54, 0.40)], stroke);
        }
        Icon::Pencil => {
            let body = Stroke::new((stroke.width + 0.5).max(1.6), color);
            painter.line_segment([p(-0.54, 0.54), p(0.40, -0.40)], body);
            painter.line_segment([p(0.22, -0.62), p(0.62, -0.22)], stroke);
            painter.line_segment([p(-0.68, 0.40), p(-0.40, 0.68)], stroke);
        }
        Icon::Trash => {
            painter.line_segment([p(-0.60, -0.42), p(0.60, -0.42)], stroke);
            painter.add(Shape::line(
                vec![p(-0.20, -0.42), p(-0.20, -0.64), p(0.20, -0.64), p(0.20, -0.42)],
                stroke,
            ));
            painter.add(Shape::line(
                vec![p(-0.44, -0.22), p(-0.36, 0.62), p(0.36, 0.62), p(0.44, -0.22)],
                stroke,
            ));
            let rib = Stroke::new(stroke.width * 0.8, color);
            painter.line_segment([p(-0.14, -0.04), p(-0.10, 0.40)], rib);
            painter.line_segment([p(0.14, -0.04), p(0.10, 0.40)], rib);
        }
        Icon::Enter => {
            painter.line_segment([p(0.58, -0.62), p(0.58, 0.62)], stroke);
            painter.line_segment([p(-0.62, 0.0), p(0.36, 0.0)], stroke);
            painter.add(Shape::line(vec![p(0.0, -0.38), p(0.40, 0.0), p(0.0, 0.38)], stroke));
        }
        Icon::Gear => {
            painter.circle_stroke(c, r * 0.34, stroke);
            for step in 0..8u8 {
                let angle = std::f32::consts::FRAC_PI_4 * f32::from(step);
                let (sin, cos) = angle.sin_cos();
                painter.line_segment(
                    [p(cos * 0.54, sin * 0.54), p(cos * 0.86, sin * 0.86)],
                    Stroke::new(stroke.width * 1.15, color),
                );
            }
        }
        Icon::Server => {
            let body = Rect::from_center_size(c, Vec2::splat(r * 1.24));
            painter.rect_stroke(
                body,
                CornerRadius::same((r * 0.18).round().max(2.0) as u8),
                stroke,
                StrokeKind::Inside,
            );
            painter.line_segment([p(-0.44, -0.18), p(0.44, -0.18)], stroke);
            painter.line_segment([p(-0.44, 0.18), p(0.44, 0.18)], stroke);
            painter.circle_filled(p(-0.30, -0.42), (r * 0.09).max(1.0), color);
            painter.circle_filled(p(-0.30, 0.42), (r * 0.09).max(1.0), color);
        }
        Icon::Dots => {
            for y in [-0.46, 0.0, 0.46] {
                painter.circle_filled(p(0.0, y), (r * 0.13).max(1.2), color);
            }
        }
        Icon::Minimize => {
            painter.line_segment([p(-0.5, 0.0), p(0.5, 0.0)], stroke);
        }
        Icon::Maximize => {
            let square = Rect::from_center_size(c, Vec2::splat(r * 1.05));
            painter.rect_stroke(square, CornerRadius::same(0), stroke, StrokeKind::Inside);
        }
        Icon::Restore => {
            let back = Rect::from_center_size(
                Pos2::new(c.x - r * 0.12, c.y - r * 0.12),
                Vec2::splat(r * 0.95),
            );
            let front = Rect::from_center_size(
                Pos2::new(c.x + r * 0.12, c.y + r * 0.12),
                Vec2::splat(r * 0.95),
            );
            painter.rect_stroke(back, CornerRadius::same(0), stroke, StrokeKind::Inside);
            painter.rect_stroke(front, CornerRadius::same(0), stroke, StrokeKind::Inside);
        }
        Icon::Windows => {
            let half = r * 0.40;
            let off = r * 0.50;
            for (dx, dy) in [(-off, -off), (off, -off), (-off, off), (off, off)] {
                let tile = Rect::from_min_max(p(dx - half, dy - half), p(dx + half, dy + half));
                painter.rect_filled(tile, CornerRadius::same(0), color);
            }
        }
        Icon::Apple => {
            painter.circle_filled(p(-0.24, 0.10), r * 0.56, color);
            painter.circle_filled(p(0.24, 0.10), r * 0.56, color);
            painter.circle_filled(p(0.0, 0.34), r * 0.52, color);
            painter.line_segment([p(0.0, -0.38), p(0.06, -0.66)], stroke);
            painter.circle_filled(p(0.26, -0.56), r * 0.15, color);
        }
        Icon::Linux => {
            painter.circle_filled(p(0.0, 0.20), r * 0.52, color);
            painter.circle_filled(p(0.0, -0.30), r * 0.33, color);
            painter.add(Shape::convex_polygon(
                vec![p(-0.24, -0.34), p(-0.56, -0.26), p(-0.24, -0.18)],
                color,
                Stroke::NONE,
            ));
            painter.circle_filled(p(-0.26, 0.66), r * 0.14, color);
            painter.circle_filled(p(0.26, 0.66), r * 0.14, color);
        }
        Icon::Router => {
            let body = Rect::from_min_max(p(-0.58, 0.06), p(0.58, 0.58));
            painter.rect_filled(body, CornerRadius::same((r * 0.12).round().max(1.0) as u8), color);
            painter.line_segment([p(-0.30, 0.06), p(-0.42, -0.52)], stroke);
            painter.line_segment([p(0.30, 0.06), p(0.42, -0.52)], stroke);
            painter.circle_filled(p(-0.42, -0.56), (r * 0.10).max(1.2), color);
            painter.circle_filled(p(0.42, -0.56), (r * 0.10).max(1.2), color);
        }
        Icon::Database => {
            let rr = 0.46;
            painter.circle_stroke(p(0.0, -0.30), r * rr, stroke);
            painter.line_segment([p(-rr, -0.30), p(-rr, 0.30)], stroke);
            painter.line_segment([p(rr, -0.30), p(rr, 0.30)], stroke);
            let arc: Vec<Pos2> = (0..=12)
                .map(|i| {
                    let t = std::f32::consts::PI * (i as f32) / 12.0;
                    p(rr * t.cos(), 0.30 + rr * t.sin())
                })
                .collect();
            painter.add(Shape::line(arc, stroke));
        }
        Icon::Cloud => {
            painter.circle_filled(p(-0.34, 0.10), r * 0.34, color);
            painter.circle_filled(p(0.0, -0.10), r * 0.44, color);
            painter.circle_filled(p(0.36, 0.10), r * 0.34, color);
            painter.rect_filled(
                Rect::from_min_max(p(-0.34, 0.06), p(0.36, 0.44)),
                CornerRadius::same(0),
                color,
            );
        }
        Icon::Globe => {
            painter.circle_stroke(c, r * 0.72, stroke);
            painter.line_segment([p(-0.72, 0.0), p(0.72, 0.0)], stroke);
            painter.line_segment([p(0.0, -0.72), p(0.0, 0.72)], stroke);
            for sign in [-1.0_f32, 1.0] {
                let meridian: Vec<Pos2> = (0..=12)
                    .map(|i| {
                        let t = 2.0 * std::f32::consts::PI * (i as f32) / 12.0;
                        p(sign * 0.34 * t.sin(), 0.72 * t.cos())
                    })
                    .collect();
                painter.add(Shape::line(meridian, stroke));
            }
        }
        Icon::Copy => {
            let back = Rect::from_min_max(p(-0.60, -0.60), p(0.28, 0.28));
            let front = Rect::from_min_max(p(-0.28, -0.28), p(0.60, 0.60));
            let radius = CornerRadius::same((r * 0.14).round().max(1.0) as u8);
            painter.rect_stroke(back, radius, stroke, StrokeKind::Inside);
            painter.rect_stroke(front, radius, stroke, StrokeKind::Inside);
        }
        Icon::Paste => {
            let body = Rect::from_min_max(p(-0.52, -0.34), p(0.52, 0.66));
            let radius = CornerRadius::same((r * 0.14).round().max(1.0) as u8);
            painter.rect_stroke(body, radius, stroke, StrokeKind::Inside);
            painter.line_segment([p(-0.52, -0.06), p(0.52, -0.06)], stroke);
            painter.line_segment([p(-0.24, -0.58), p(0.24, -0.58)], stroke);
            painter.line_segment([p(-0.24, -0.58), p(-0.24, -0.34)], stroke);
            painter.line_segment([p(0.24, -0.58), p(0.24, -0.34)], stroke);
        }
        Icon::Search => {
            painter.circle_stroke(p(-0.16, -0.16), r * 0.50, stroke);
            painter.line_segment([p(0.22, 0.22), p(0.64, 0.64)], stroke);
        }
        Icon::Bolt => {
            painter.add(Shape::convex_polygon(
                vec![
                    p(0.22, -0.72),
                    p(-0.42, 0.06),
                    p(-0.02, 0.06),
                    p(-0.22, 0.72),
                    p(0.44, -0.10),
                    p(0.04, -0.10),
                ],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Plug => {
            painter.circle_stroke(p(0.0, 0.06), r * 0.58, stroke);
            painter.line_segment([p(0.0, 0.06), p(0.0, -0.62)], stroke);
        }
        Icon::Eraser => {
            painter.add(Shape::closed_line(
                vec![p(-0.62, 0.30), p(0.02, -0.62), p(0.62, -0.16), p(-0.02, 0.62)],
                stroke,
            ));
            painter.line_segment([p(-0.32, 0.62), p(0.62, 0.62)], stroke);
        }
        Icon::ChevronUp => {
            painter.add(Shape::line(vec![p(-0.46, 0.22), p(0.0, -0.28), p(0.46, 0.22)], stroke));
        }
        Icon::ChevronDown => {
            painter.add(Shape::line(vec![p(-0.46, -0.22), p(0.0, 0.28), p(0.46, -0.22)], stroke));
        }
    }
}

// -- Buttons -----------------------------------------------------------------

/// Visual weight of a [`button`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonStyle {
    /// Solid accent fill; one per view for the main action.
    Primary,
    /// Outlined surface; supporting actions.
    Secondary,
    /// No fill until hovered; low-emphasis actions and toolbar icons.
    Ghost,
    /// Solid error fill; destructive confirmation.
    Danger,
}

struct ButtonSpec<'a> {
    label: Option<&'a str>,
    icon: Option<Icon>,
    style: ButtonStyle,
    width: Option<f32>,
    height: f32,
    icon_size: f32,
    font_size: f32,
}

impl<'a> ButtonSpec<'a> {
    fn text(label: &'a str, style: ButtonStyle) -> Self {
        Self {
            label: Some(label),
            icon: None,
            style,
            width: None,
            height: Metrics::CONTROL_HEIGHT,
            icon_size: 14.0,
            font_size: 13.0,
        }
    }

    fn icon(icon: Icon, style: ButtonStyle) -> Self {
        Self {
            label: None,
            icon: Some(icon),
            style,
            width: None,
            height: 30.0,
            icon_size: 16.0,
            font_size: 13.0,
        }
    }
}

struct ButtonPaint {
    fill: Color32,
    hover: Color32,
    press: Color32,
    stroke: Color32,
    hover_stroke: Color32,
    fg: Color32,
    hover_fg: Color32,
    ring: bool,
}

fn button_paint(style: ButtonStyle, palette: &Palette) -> ButtonPaint {
    match style {
        ButtonStyle::Primary => ButtonPaint {
            fill: palette.accent,
            hover: palette.accent_hover,
            press: palette.accent_press,
            stroke: Color32::TRANSPARENT,
            hover_stroke: Color32::TRANSPARENT,
            fg: palette.on_accent,
            hover_fg: palette.on_accent,
            ring: false,
        },
        ButtonStyle::Secondary => ButtonPaint {
            fill: palette.surface,
            hover: palette.raised,
            press: palette.raised,
            stroke: palette.border,
            hover_stroke: palette.border_strong,
            fg: palette.fg,
            hover_fg: palette.fg,
            ring: true,
        },
        ButtonStyle::Ghost => ButtonPaint {
            fill: Color32::TRANSPARENT,
            hover: palette.raised,
            press: palette.surface,
            stroke: Color32::TRANSPARENT,
            hover_stroke: Color32::TRANSPARENT,
            fg: palette.dim,
            hover_fg: palette.fg,
            ring: true,
        },
        ButtonStyle::Danger => ButtonPaint {
            fill: palette.error,
            hover: blend(palette.error, Color32::WHITE, 0.14),
            press: blend(palette.error, Color32::BLACK, 0.12),
            stroke: Color32::TRANSPARENT,
            hover_stroke: Color32::TRANSPARENT,
            fg: theme::on_color(palette.error),
            hover_fg: theme::on_color(palette.error),
            ring: false,
        },
    }
}

fn draw_button(ui: &mut Ui, spec: ButtonSpec<'_>, palette: &Palette) -> Response {
    let font = theme::medium(spec.font_size);
    let text_size = spec.label.map(|label| {
        ui.painter().layout_no_wrap(label.to_owned(), font.clone(), palette.fg).size()
    });
    let gap = 7.0;
    let content_width = match (spec.label.is_some(), spec.icon.is_some()) {
        (true, true) => text_size.map_or(0.0, |s| s.x) + gap + spec.icon_size,
        (true, false) => text_size.map_or(0.0, |s| s.x),
        (false, _) => spec.icon_size,
    };
    let width = spec.width.unwrap_or(if spec.label.is_some() {
        (content_width + 28.0).max(spec.height)
    } else {
        spec.height
    });
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, spec.height), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);

    let colors = button_paint(spec.style, palette);
    let pressed = response.is_pointer_button_down_on();
    let fill = if pressed {
        colors.press
    } else if response.hovered() {
        colors.hover
    } else {
        colors.fill
    };
    let stroke_color = if response.hovered() { colors.hover_stroke } else { colors.stroke };
    let fg = if response.hovered() || pressed || response.has_focus() {
        colors.hover_fg
    } else {
        colors.fg
    };

    let painter = ui.painter();
    let radius = CornerRadius::same(Metrics::RADIUS);
    if fill != Color32::TRANSPARENT {
        painter.rect_filled(rect, radius, fill);
    }
    if stroke_color != Color32::TRANSPARENT {
        painter.rect_stroke(rect, radius, Stroke::new(1.0, stroke_color), StrokeKind::Inside);
    }
    if colors.ring && response.has_focus() {
        painter.rect_stroke(rect, radius, Stroke::new(1.0, palette.accent), StrokeKind::Inside);
    }

    let center = rect.center();
    let mut x = center.x - content_width * 0.5;
    if let Some(icon) = spec.icon {
        let icon_rect = Rect::from_center_size(
            Pos2::new(x + spec.icon_size * 0.5, center.y),
            Vec2::splat(spec.icon_size),
        );
        paint_icon(painter, icon_rect, icon, fg);
        x += spec.icon_size;
        if spec.label.is_some() {
            x += gap;
        }
    }
    if let Some(label) = spec.label {
        painter.text(Pos2::new(x, center.y), Align2::LEFT_CENTER, label, font, fg);
    }
    response
}

/// A text button sized to its label.
pub fn button(ui: &mut Ui, label: &str, style: ButtonStyle, palette: &Palette) -> Response {
    draw_button(ui, ButtonSpec::text(label, style), palette)
}

/// A text button with a leading icon.
pub fn button_with_icon(
    ui: &mut Ui,
    label: &str,
    icon: Icon,
    style: ButtonStyle,
    palette: &Palette,
) -> Response {
    let mut spec = ButtonSpec::text(label, style);
    spec.icon = Some(icon);
    draw_button(ui, spec, palette)
}

/// A button stretched to `width`; `icon` is optional.
pub fn button_sized(
    ui: &mut Ui,
    label: &str,
    icon: Option<Icon>,
    style: ButtonStyle,
    palette: &Palette,
    width: Option<f32>,
    height: f32,
) -> Response {
    let mut spec = ButtonSpec::text(label, style);
    spec.icon = icon;
    spec.width = width;
    spec.height = height;
    draw_button(ui, spec, palette)
}

/// A square icon-only button, optionally with a tooltip.
pub fn icon_button(ui: &mut Ui, icon: Icon, style: ButtonStyle, palette: &Palette) -> Response {
    draw_button(ui, ButtonSpec::icon(icon, style), palette)
}

/// An icon-only button with a tooltip label.
pub fn icon_button_tip(
    ui: &mut Ui,
    icon: Icon,
    tip: &str,
    style: ButtonStyle,
    palette: &Palette,
) -> Response {
    icon_button(ui, icon, style, palette).on_hover_text(tip)
}

// -- Text input --------------------------------------------------------------

/// A styled single-line text field filling the available width.
pub fn text_edit(ui: &mut Ui, value: &mut String, hint: &str, palette: &Palette) -> Response {
    styled_field(ui, None, palette, |ui| {
        ui.add(
            TextEdit::singleline(value)
                .frame(Frame::NONE)
                .hint_text(RichText::new(hint).color(palette.faint))
                .text_color(palette.fg)
                .font(theme::regular(13.5))
                .desired_width(f32::INFINITY),
        )
    })
}

/// A styled password field filling the available width.
pub fn password_edit(ui: &mut Ui, value: &mut String, hint: &str, palette: &Palette) -> Response {
    styled_field(ui, None, palette, |ui| {
        ui.add(
            TextEdit::singleline(value)
                .password(true)
                .frame(Frame::NONE)
                .hint_text(RichText::new(hint).color(palette.faint))
                .text_color(palette.fg)
                .font(theme::regular(13.5))
                .desired_width(f32::INFINITY),
        )
    })
}

fn styled_field(
    ui: &mut Ui,
    icon: Option<Icon>,
    palette: &Palette,
    content: impl FnOnce(&mut Ui) -> Response,
) -> Response {
    let radius = CornerRadius::same(Metrics::RADIUS);
    let out = Frame::NONE
        .fill(palette.input)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(radius)
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            if let Some(icon) = icon {
                ui.spacing_mut().item_spacing.x = 7.0;
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                    paint_icon(ui.painter(), rect, icon, palette.faint);
                    content(ui)
                })
                .inner
            } else {
                content(ui)
            }
        });

    let response = out.inner;
    let hovered = out.response.hovered();
    if response.has_focus() {
        ui.painter().rect_stroke(
            out.response.rect,
            radius,
            Stroke::new(1.0, palette.accent),
            StrokeKind::Inside,
        );
    } else if hovered {
        ui.painter().rect_stroke(
            out.response.rect,
            radius,
            Stroke::new(1.0, palette.border_strong),
            StrokeKind::Inside,
        );
    }
    response
}

/// A small uppercase heading above a group of rows or cards.
pub fn section_label(ui: &mut Ui, text: &str, palette: &Palette) {
    ui.label(RichText::new(text).font(theme::medium(10.5)).color(palette.faint));
}

/// A segmented picker. Returns `true` when the selection changed.
pub fn segmented<T: Copy + PartialEq>(
    ui: &mut Ui,
    value: &mut T,
    options: &[(T, &str)],
    palette: &Palette,
) -> bool {
    let mut changed = false;
    Frame::NONE
        .fill(palette.input)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(CornerRadius::same(Metrics::RADIUS))
        .inner_margin(Margin::same(3))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            ui.horizontal(|ui| {
                let count = options.len() as f32;
                let usable = ui.available_width() - 3.0 * (count - 1.0);
                let width = (usable / count).max(48.0);
                for (option, label) in options {
                    let selected = *value == *option;
                    let (rect, response) =
                        ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::click());
                    let response = response.on_hover_cursor(CursorIcon::PointingHand);
                    let painter = ui.painter();
                    let radius = CornerRadius::same(Metrics::RADIUS_SM);
                    if selected {
                        painter.rect(
                            rect,
                            radius,
                            palette.accent_soft,
                            Stroke::new(1.0, palette.accent),
                            StrokeKind::Inside,
                        );
                    } else if response.hovered() {
                        painter.rect_filled(rect, radius, palette.raised);
                    }
                    let fg = if selected { palette.fg } else { palette.dim };
                    let font = if selected { theme::medium(12.5) } else { theme::regular(12.5) };
                    painter.text(rect.center(), Align2::CENTER_CENTER, *label, font, fg);
                    if response.clicked() && !selected {
                        *value = *option;
                        changed = true;
                    }
                }
            });
        });
    changed
}

// -- Toggles and pills -------------------------------------------------------

/// A compact switch. Returns `true` when the user flipped it.
pub fn toggle(ui: &mut Ui, value: &mut bool, enabled: bool, palette: &Palette) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(40.0, 22.0), Sense::click());
    let response =
        if enabled { response.on_hover_cursor(CursorIcon::PointingHand) } else { response };
    let mut changed = false;
    if enabled && response.clicked() {
        *value = !*value;
        changed = true;
    }

    let on = *value && enabled;
    let radius = CornerRadius::same(11);
    let fill = if on {
        palette.accent
    } else if enabled {
        palette.raised
    } else {
        palette.input
    };
    let stroke = if on {
        palette.accent
    } else if enabled {
        palette.border_strong
    } else {
        palette.border
    };
    let painter = ui.painter();
    painter.rect(rect, radius, fill, Stroke::new(1.0, stroke), StrokeKind::Inside);
    if response.has_focus() {
        painter.rect_stroke(rect, radius, Stroke::new(1.0, palette.accent), StrokeKind::Inside);
    }
    let knob_x = if on { rect.right() - 11.0 } else { rect.left() + 11.0 };
    let knob = if !enabled {
        palette.border_strong
    } else if on {
        Color32::WHITE
    } else {
        palette.faint
    };
    painter.circle_filled(Pos2::new(knob_x, rect.center().y), 8.0, knob);
    changed
}

/// Width a status pill needs for `text`.
pub fn status_pill_width(painter: &Painter, text: &str) -> f32 {
    painter.layout_no_wrap(text.to_owned(), theme::medium(11.0), Color32::WHITE).size().x + 34.0
}

/// A tinted pill with a status dot and a short label.
pub fn draw_status_pill(
    painter: &Painter,
    rect: Rect,
    text: &str,
    dot: Color32,
    palette: &Palette,
) {
    let fill = blend(palette.surface, dot, 0.14);
    let stroke = blend(palette.border, dot, 0.38);
    painter.rect(
        rect,
        CornerRadius::same((rect.height() * 0.5).round() as u8),
        fill,
        Stroke::new(1.0, stroke),
        StrokeKind::Inside,
    );
    painter.circle_filled(Pos2::new(rect.left() + 15.0, rect.center().y), 3.5, dot);
    painter.text(
        Pos2::new(rect.left() + 24.0, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        theme::medium(11.0),
        blend(dot, palette.fg, 0.35),
    );
}

/// A filter pill for the host grid, e.g. `All (4)`.
pub fn filter_chip(
    ui: &mut Ui,
    label: &str,
    count: usize,
    dot: Color32,
    selected: bool,
    palette: &Palette,
) -> Response {
    let text = format!("{label} ({count})");
    let font = theme::medium(12.0);
    let text_width = ui.painter().layout_no_wrap(text.clone(), font.clone(), palette.fg).size().x;
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(text_width + 44.0, 32.0), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);

    let painter = ui.painter();
    let radius = CornerRadius::same(16);
    let fill = if selected {
        palette.accent_soft
    } else if response.hovered() {
        palette.raised
    } else {
        palette.surface
    };
    let stroke = if selected { palette.accent } else { palette.border };
    painter.rect(rect, radius, fill, Stroke::new(1.0, stroke), StrokeKind::Inside);
    painter.circle_filled(Pos2::new(rect.left() + 16.0, rect.center().y), 3.5, dot);
    painter.text(
        Pos2::new(rect.left() + 25.0, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        font,
        if selected { palette.fg } else { palette.dim },
    );
    response
}

/// A small selectable pill without a count, e.g. for picking an icon kind.
pub fn chip(ui: &mut Ui, label: &str, selected: bool, palette: &Palette) -> Response {
    let font = theme::medium(12.0);
    let text_width =
        ui.painter().layout_no_wrap(label.to_owned(), font.clone(), palette.fg).size().x;
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(text_width + 24.0, 28.0), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    let painter = ui.painter();
    let fill = if selected {
        palette.accent_soft
    } else if response.hovered() {
        palette.raised
    } else {
        palette.surface
    };
    let stroke = if selected { palette.accent } else { palette.border };
    painter.rect(rect, CornerRadius::same(14), fill, Stroke::new(1.0, stroke), StrokeKind::Inside);
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        font,
        if selected { palette.fg } else { palette.dim },
    );
    response
}

/// A row in a context menu. Returns `true` when clicked.
pub fn menu_item(
    ui: &mut Ui,
    label: &str,
    icon: Option<Icon>,
    danger: bool,
    palette: &Palette,
) -> bool {
    let width = ui.available_width().max(180.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 30.0), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);

    let painter = ui.painter();
    if response.hovered() {
        let fill = if danger { palette.error_soft } else { palette.raised };
        painter.rect_filled(rect, CornerRadius::same(Metrics::RADIUS_SM), fill);
    }
    let color = if danger {
        palette.error
    } else if response.hovered() {
        palette.fg
    } else {
        palette.dim
    };
    if let Some(icon) = icon {
        paint_icon(
            painter,
            Rect::from_center_size(
                Pos2::new(rect.left() + 17.0, rect.center().y),
                Vec2::splat(14.0),
            ),
            icon,
            color,
        );
    }
    painter.text(
        Pos2::new(rect.left() + 32.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        theme::regular(12.5),
        color,
    );
    response.clicked()
}

// -- Host widgets ------------------------------------------------------------

/// A sidebar row for one host. Returns its click response.
pub fn host_row(
    ui: &mut Ui,
    host: &Host,
    palette: &Palette,
    selected: bool,
    icons: &crate::hosticon::HostIcons,
) -> Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 48.0), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);

    let bg = if selected {
        palette.accent_soft
    } else if response.hovered() {
        palette.raised
    } else {
        Color32::TRANSPARENT
    };
    let painter = ui.painter();
    let radius = CornerRadius::same(Metrics::RADIUS);
    if bg != Color32::TRANSPARENT {
        painter.rect_filled(rect, radius, bg);
    }
    if selected {
        let bar = Rect::from_min_size(
            Pos2::new(rect.left(), rect.top() + 12.0),
            Vec2::new(3.0, rect.height() - 24.0),
        );
        painter.rect_filled(bar, CornerRadius::same(2), palette.accent);
    }

    let avatar =
        Rect::from_center_size(Pos2::new(rect.left() + 28.0, rect.center().y), Vec2::splat(30.0));
    icons.paint(painter, avatar, host, palette);

    let text_left = rect.left() + 52.0;
    let text_right = rect.right() - if host.favorite { 30.0 } else { 12.0 };
    let clip = Rect::from_min_max(
        Pos2::new(text_left, rect.top()),
        Pos2::new(text_right.max(text_left + 20.0), rect.bottom()),
    );
    let content = painter.with_clip_rect(clip);
    content.text(
        Pos2::new(text_left, rect.center().y - 8.0),
        Align2::LEFT_CENTER,
        &host.name,
        theme::medium(13.0),
        palette.fg,
    );
    content.text(
        Pos2::new(text_left, rect.center().y + 9.0),
        Align2::LEFT_CENTER,
        host.endpoint(),
        theme::regular(11.0),
        palette.dim,
    );

    if host.favorite {
        let star = Rect::from_center_size(
            Pos2::new(rect.right() - 18.0, rect.center().y),
            Vec2::splat(13.0),
        );
        paint_icon(painter, star, Icon::StarFilled, palette.warning);
    }
    response
}

/// The interactive parts of a host card, in addition to the card itself.
pub struct CardResult {
    /// Clicking or double-clicking the card body.
    pub response: Response,
    /// The favorite-star button.
    pub favorite: Response,
    /// The overflow menu button (attach a popup to it).
    pub menu: Response,
}

/// A host card for the dashboard grid.
pub fn host_card(
    ui: &mut Ui,
    host: &Host,
    palette: &Palette,
    selected: bool,
    size: Vec2,
    icons: &crate::hosticon::HostIcons,
) -> CardResult {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);

    let hovered = response.hovered();
    let bg = if selected {
        blend(palette.surface, palette.accent, if palette.dark { 0.10 } else { 0.06 })
    } else if hovered {
        palette.raised
    } else {
        palette.surface
    };
    let border = if selected {
        palette.accent
    } else if hovered {
        palette.border_strong
    } else {
        palette.border
    };
    let border_width = if selected { 1.5 } else { 1.0 };
    let painter = ui.painter();
    painter.rect(
        rect,
        CornerRadius::same(Metrics::RADIUS_LG),
        bg,
        Stroke::new(border_width, border),
        StrokeKind::Inside,
    );

    let avatar =
        Rect::from_min_size(Pos2::new(rect.left() + 18.0, rect.top() + 18.0), Vec2::splat(40.0));
    icons.paint(painter, avatar, host, palette);

    // Authentication pill in the top-right corner.
    let auth = auth_color(host, palette);
    let auth_text = auth_label(host);
    let pill_width =
        painter.layout_no_wrap(auth_text.to_owned(), theme::medium(10.5), palette.fg).size().x
            + 32.0;
    let pill = Rect::from_min_size(
        Pos2::new(rect.right() - 18.0 - pill_width, rect.top() + 18.0),
        Vec2::new(pill_width, 22.0),
    );
    painter.rect(
        pill,
        CornerRadius::same(11),
        blend(palette.surface, auth, 0.14),
        Stroke::new(1.0, blend(palette.border, auth, 0.35)),
        StrokeKind::Inside,
    );
    painter.circle_filled(Pos2::new(pill.left() + 12.0, pill.center().y), 3.0, auth);
    painter.text(
        Pos2::new(pill.left() + 20.0, pill.center().y),
        Align2::LEFT_CENTER,
        auth_text,
        theme::medium(10.5),
        blend(auth, palette.fg, 0.35),
    );

    let text_left = rect.left() + 70.0;
    let text_right = (pill.left() - 8.0).max(text_left + 40.0);
    let clip = Rect::from_min_max(
        Pos2::new(text_left, rect.top() + 12.0),
        Pos2::new(text_right, rect.top() + 66.0),
    );
    let content = painter.with_clip_rect(clip);
    content.text(
        Pos2::new(text_left, rect.top() + 32.0),
        Align2::LEFT_CENTER,
        &host.name,
        theme::semibold(16.5),
        palette.fg,
    );
    content.text(
        Pos2::new(text_left, rect.top() + 53.0),
        Align2::LEFT_CENTER,
        host.endpoint(),
        theme::mono(11.5),
        palette.dim,
    );

    // Hairline above the footer.
    let divider_y = rect.bottom() - 40.0;
    painter.line_segment(
        [Pos2::new(rect.left() + 18.0, divider_y), Pos2::new(rect.right() - 18.0, divider_y)],
        Stroke::new(1.0, palette.border),
    );

    let star_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 31.0, rect.bottom() - 20.0),
        Vec2::splat(26.0),
    );
    let favorite = ui
        .interact(star_rect, Id::unique(("host-card-star", host.name.as_str())), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let menu_rect = Rect::from_center_size(
        Pos2::new(rect.right() - 31.0, rect.bottom() - 20.0),
        Vec2::splat(26.0),
    );
    let menu = ui
        .interact(menu_rect, Id::unique(("host-card-menu", host.name.as_str())), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);

    let painter = ui.painter();
    let small_radius = CornerRadius::same(Metrics::RADIUS_SM);
    if favorite.hovered() {
        painter.rect_filled(star_rect, small_radius, palette.raised);
    }
    if menu.hovered() {
        painter.rect_filled(menu_rect, small_radius, palette.raised);
    }
    let star_color = if host.favorite { palette.warning } else { palette.faint };
    paint_icon(
        painter,
        Rect::from_center_size(star_rect.center(), Vec2::splat(13.0)),
        if host.favorite { Icon::StarFilled } else { Icon::Star },
        star_color,
    );
    paint_icon(
        painter,
        Rect::from_center_size(menu_rect.center(), Vec2::splat(14.0)),
        Icon::Dots,
        if menu.hovered() { palette.fg } else { palette.dim },
    );

    CardResult { response, favorite, menu }
}
