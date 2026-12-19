//! Small reusable widgets for the ZackSSH desktop UI.

use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Pos2, Response, Sense, Ui, Vec2};
use zackssh::config::Host;

use crate::theme::Palette;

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

/// A round avatar with initials, centered on `rect`.
pub fn paint_avatar(painter: &egui::Painter, rect: egui::Rect, name: &str) {
    painter.circle_filled(rect.center(), rect.width() / 2.0, avatar_color(name));
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        initials(name),
        FontId::proportional(rect.width() * 0.42),
        Color32::WHITE,
    );
}

/// A sidebar row for one host. Returns its click response.
pub fn host_row(ui: &mut Ui, host: &Host, palette: &Palette, selected: bool) -> Response {
    let size = egui::vec2(ui.available_width(), 46.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let bg = if selected {
        palette.selection_bg
    } else if response.hovered() {
        palette.raised
    } else {
        Color32::TRANSPARENT
    };
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(8), bg);

    let avatar = egui::Rect::from_center_size(
        Pos2::new(rect.left() + 24.0, rect.center().y),
        Vec2::splat(28.0),
    );
    paint_avatar(painter, avatar, &host.name);

    let text_left = rect.left() + 46.0;
    painter.text(
        Pos2::new(text_left, rect.center().y - 8.0),
        Align2::LEFT_CENTER,
        &host.name,
        FontId::proportional(14.0),
        palette.fg,
    );
    painter.text(
        Pos2::new(text_left, rect.center().y + 9.0),
        Align2::LEFT_CENTER,
        host.endpoint(),
        FontId::proportional(11.0),
        palette.dim,
    );

    if host.favorite {
        painter.text(
            Pos2::new(rect.right() - 14.0, rect.center().y),
            Align2::CENTER_CENTER,
            "★",
            FontId::proportional(13.0),
            palette.warning,
        );
    }
    response
}

/// A host card for the dashboard grid. Returns its click response.
pub fn host_card(ui: &mut Ui, host: &Host, palette: &Palette, selected: bool) -> Response {
    let size = egui::vec2(210.0, 96.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let bg = if selected {
        palette.selection_bg
    } else if response.hovered() {
        palette.raised
    } else {
        palette.surface
    };
    let border = if selected { palette.accent } else { palette.border };
    let painter = ui.painter();
    painter.rect(
        rect,
        CornerRadius::same(10),
        bg,
        egui::Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );

    let avatar = egui::Rect::from_center_size(
        Pos2::new(rect.left() + 30.0, rect.top() + 30.0),
        Vec2::splat(36.0),
    );
    paint_avatar(painter, avatar, &host.name);

    painter.text(
        Pos2::new(rect.left() + 56.0, rect.top() + 22.0),
        Align2::LEFT_CENTER,
        &host.name,
        FontId::proportional(14.0),
        palette.fg,
    );
    painter.text(
        Pos2::new(rect.left() + 56.0, rect.top() + 40.0),
        Align2::LEFT_CENTER,
        host.endpoint(),
        FontId::proportional(11.0),
        palette.dim,
    );
    painter.text(
        Pos2::new(rect.left() + 14.0, rect.bottom() - 18.0),
        Align2::LEFT_CENTER,
        format!("auth · {}", host.auth.label()),
        FontId::proportional(11.0),
        palette.dim,
    );

    if host.favorite {
        painter.text(
            Pos2::new(rect.right() - 16.0, rect.top() + 16.0),
            Align2::CENTER_CENTER,
            "★",
            FontId::proportional(13.0),
            palette.warning,
        );
    }
    if response.hovered() {
        painter.text(
            Pos2::new(rect.right() - 16.0, rect.bottom() - 16.0),
            Align2::RIGHT_CENTER,
            "Connect ↵",
            FontId::proportional(11.0),
            palette.accent,
        );
    }
    response
}
