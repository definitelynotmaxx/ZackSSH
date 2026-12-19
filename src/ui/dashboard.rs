//! Termius-style home dashboard for the wide layout: host cards on the left
//! and a details panel for the selected host on the right.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::widgets::{Block, BorderType, Widget};

use crate::app::App;
use crate::config::{Host, Theme};
use crate::term::renderer::fill_style;

use super::{
    avatar_color, avatar_fg, bold, darken, display_width, draw_centered, draw_segment, draw_str,
    draw_text_block, initials, panel_bg, tint,
};

/// Horizontal padding around the dashboard content.
const PAD_X: u16 = 2;
/// Width of the host details panel.
const DETAILS_WIDTH: u16 = 34;
/// Gap between the card list and the details panel.
const DETAILS_GAP: u16 = 2;
/// Minimum cards width that still gets a details panel.
const DETAILS_MIN_WIDTH: u16 = 72;

pub(crate) fn render(area: Rect, buf: &mut Buffer, app: &App, theme: &Theme) {
    let ui = &theme.ui;
    if area.width == 0 || area.height == 0 {
        return;
    }
    fill_style(area, buf, Style::default().fg(ui.fg).bg(ui.bg));
    if area.width <= PAD_X * 2 || area.height <= 3 {
        draw_fallback(area, buf, app, theme);
        return;
    }

    let x = area.x + PAD_X;
    let y = area.y + 1;
    let width = area.width - PAD_X * 2;
    let height = area.height.saturating_sub(2);
    let bottom = y.saturating_add(height);
    let indices = app.filtered_hosts();

    // ----- header ----------------------------------------------------------
    let mut hx = x;
    let mut remaining = width;
    draw_segment(
        buf,
        &mut hx,
        &mut remaining,
        y,
        "Hosts",
        bold(Style::default().fg(ui.fg).bg(ui.bg)),
    );
    if !app.host_query.trim().is_empty() {
        draw_segment(
            buf,
            &mut hx,
            &mut remaining,
            y,
            "  / ",
            Style::default().fg(ui.dim).bg(ui.bg),
        );
        draw_segment(
            buf,
            &mut hx,
            &mut remaining,
            y,
            &app.host_query,
            bold(Style::default().fg(ui.accent).bg(ui.bg)),
        );
    }
    let counter = format!("{} of {} hosts", indices.len(), app.hosts.len());
    super::draw_right(
        buf,
        area.x + PAD_X,
        y,
        width,
        &counter,
        Style::default().fg(ui.dim).bg(ui.bg),
    );

    if height >= 2 {
        let subtitle = if app.search_focus {
            "Type to filter · ↑/↓ move · Enter keep filter · Esc clear & close"
        } else {
            "Select a host and press Enter to connect."
        };
        let subtitle_style =
            Style::default().fg(if app.search_focus { ui.accent } else { ui.dim }).bg(ui.bg);
        draw_str(buf, x, y + 1, width, subtitle, subtitle_style);
    }
    let _ = bottom;

    // ----- body ------------------------------------------------------------
    let body_y = y.saturating_add(3);
    if body_y >= bottom {
        return;
    }
    let body = Rect::new(x, body_y, width, bottom.saturating_sub(body_y));

    if app.hosts.is_empty() {
        draw_onboarding(body, buf, theme);
        return;
    }
    if indices.is_empty() {
        draw_no_matches(body, buf, theme);
        return;
    }

    let show_details = body.width >= DETAILS_MIN_WIDTH && body.height >= 10;
    let list_width = if show_details {
        body.width.saturating_sub(DETAILS_WIDTH + DETAILS_GAP)
    } else {
        body.width
    };
    if list_width < 20 || body.height < 2 {
        draw_fallback(area, buf, app, theme);
        return;
    }

    let list = Rect::new(body.x, body.y, list_width, body.height);
    draw_cards(list, buf, app, &indices, theme);

    if show_details {
        let details = Rect::new(
            body.x + list_width + DETAILS_GAP,
            body.y,
            DETAILS_WIDTH.min(body.width.saturating_sub(list_width + DETAILS_GAP)),
            body.height,
        );
        let selected =
            indices.get(app.host_selection).and_then(|&index| app.hosts.hosts().get(index));
        if let Some(host) = selected {
            draw_details(details, buf, app, host, theme);
        }
    }
}

/// Height of a single host card (two rows plus one row of spacing).
const CARD_STRIDE: u16 = 3;
/// Visible rows of one host card.
const CARD_HEIGHT: u16 = 2;

fn draw_cards(area: Rect, buf: &mut Buffer, app: &App, indices: &[usize], theme: &Theme) {
    let capacity = usize::from((area.height + (CARD_STRIDE - CARD_HEIGHT)) / CARD_STRIDE).max(1);
    let offset = window_offset(app.host_selection, capacity, indices.len());
    let bottom = area.y.saturating_add(area.height);

    for (row, &host_index) in indices.iter().enumerate().skip(offset) {
        let Some(host) = app.hosts.hosts().get(host_index) else {
            continue;
        };
        let y = area.y.saturating_add(
            u16::try_from(row - offset).unwrap_or(u16::MAX).saturating_mul(CARD_STRIDE),
        );
        if y.saturating_add(CARD_HEIGHT) > bottom {
            break;
        }
        draw_card(area.x, y, area.width, buf, host, row == app.host_selection, theme);
    }
}

/// First visible row so `selected` stays inside a window of `capacity` rows.
fn window_offset(selected: usize, capacity: usize, total: usize) -> usize {
    if capacity == 0 || total <= capacity {
        return 0;
    }
    let max_offset = total - capacity;
    let offset = selected.saturating_sub(capacity.saturating_sub(1));
    offset.min(max_offset)
}

fn draw_card(
    x: u16,
    y: u16,
    width: u16,
    buf: &mut Buffer,
    host: &Host,
    selected: bool,
    theme: &Theme,
) {
    let ui = &theme.ui;
    let panel = panel_bg(ui);
    let bg = if selected { tint(panel, ui.accent, 0.20) } else { panel };
    let base = Style::default().fg(ui.fg).bg(bg);
    fill_style(Rect::new(x, y, width, CARD_HEIGHT), buf, base);

    let content_x = x.saturating_add(2);
    if selected {
        let bar = bold(Style::default().fg(ui.accent).bg(bg));
        draw_str(buf, x, y, 1, "▌", bar);
        draw_str(buf, x, y + 1, 1, "▌", bar);
    }

    // Avatar tile (2x2) with initials.
    let avatar = avatar_color(theme, &host.name);
    let avatar_fg = avatar_fg(avatar, theme);
    fill_style(
        Rect::new(content_x, y, 2, CARD_HEIGHT),
        buf,
        Style::default().fg(avatar_fg).bg(avatar),
    );
    let glyphs = initials(&host.name);
    let avatar_style = bold(Style::default().fg(avatar_fg).bg(avatar));
    draw_str(buf, content_x, y, 2, &glyphs, avatar_style);

    let text_x = content_x.saturating_add(4);
    let right = x.saturating_add(width).saturating_sub(2);
    if right <= text_x {
        return;
    }

    // Row 1: name, then right-aligned favorite star and auth badge.
    let mut cursor = right;
    if host.favorite {
        draw_str(buf, cursor.saturating_sub(1), y, 1, "★", Style::default().fg(ui.warning).bg(bg));
        cursor = cursor.saturating_sub(3);
    }
    let auth = host.auth.kind();
    let auth_width = u16::try_from(display_width(auth)).unwrap_or(u16::MAX);
    if cursor > text_x.saturating_add(auth_width + 1) {
        let auth_x = cursor.saturating_sub(auth_width);
        draw_str(
            buf,
            auth_x,
            y,
            auth_width,
            auth,
            Style::default().fg(if selected { ui.selection_fg } else { ui.accent }).bg(bg),
        );
        cursor = auth_x.saturating_sub(2);
    }
    let name_width = cursor.saturating_sub(text_x).saturating_add(1);
    if name_width > 0 && cursor > text_x {
        let name_style = if selected {
            bold(Style::default().fg(ui.selection_fg).bg(bg))
        } else {
            bold(Style::default().fg(ui.fg).bg(bg))
        };
        draw_str(buf, text_x, y, name_width, &host.name, name_style);
    }

    // Row 2: endpoint, then optional host theme chip on the right.
    let mut endpoint_end = right;
    if let Some(theme_id) = &host.theme {
        let chip = format!("theme: {theme_id}");
        let chip_width = u16::try_from(display_width(&chip)).unwrap_or(u16::MAX);
        if right.saturating_sub(chip_width) > text_x.saturating_add(8) {
            draw_str(
                buf,
                right.saturating_sub(chip_width),
                y + 1,
                chip_width,
                &chip,
                Style::default().fg(ui.dim).bg(bg),
            );
            endpoint_end = right.saturating_sub(chip_width).saturating_sub(2);
        }
    }
    let endpoint = host.endpoint();
    let endpoint_style = Style::default().fg(if selected { ui.fg } else { ui.dim }).bg(bg);
    draw_str(buf, text_x, y + 1, endpoint_end.saturating_sub(text_x), &endpoint, endpoint_style);
}

// ----- details panel --------------------------------------------------------

fn draw_details(area: Rect, buf: &mut Buffer, app: &App, host: &Host, theme: &Theme) {
    let ui = &theme.ui;
    let panel = panel_bg(ui);
    let base = Style::default().fg(ui.fg).bg(panel);
    fill_style(area, buf, base);

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .title(" Host ")
        .title_style(bold(Style::default().fg(ui.accent).bg(panel)))
        .border_style(Style::default().fg(ui.border).bg(panel))
        .style(base);
    let inner = block.inner(area);
    block.render(area, buf);
    if inner.width < 8 || inner.height < 4 {
        return;
    }
    draw_details_content(inner, buf, app, host, theme);
}

fn draw_details_content(inner: Rect, buf: &mut Buffer, app: &App, host: &Host, theme: &Theme) {
    let ui = &theme.ui;
    let panel = panel_bg(ui);
    let left = inner.x;
    let right = inner.x.saturating_add(inner.width);
    let bottom = inner.y.saturating_add(inner.height);
    let mut y = inner.y;

    // Header: avatar tile, name and endpoint.
    let avatar = avatar_color(theme, &host.name);
    let avatar_fg = avatar_fg(avatar, theme);
    fill_style(
        Rect::new(left, y, 2, 2.min(inner.height)),
        buf,
        Style::default().fg(avatar_fg).bg(avatar),
    );
    draw_str(
        buf,
        left,
        y,
        2,
        &initials(&host.name),
        bold(Style::default().fg(avatar_fg).bg(avatar)),
    );
    let name_x = left.saturating_add(4);
    let name_width = right.saturating_sub(name_x);
    if name_width > 0 {
        draw_str(
            buf,
            name_x,
            y,
            name_width,
            &host.name,
            bold(Style::default().fg(ui.fg).bg(panel)),
        );
        if y + 1 < bottom {
            draw_str(
                buf,
                name_x,
                y + 1,
                name_width,
                &host.endpoint(),
                Style::default().fg(ui.dim).bg(panel),
            );
        }
    }
    y = y.saturating_add(2);
    if y >= bottom {
        return;
    }

    // Thin rule.
    let rule = "─".repeat(usize::from(inner.width));
    draw_str(buf, left, y, inner.width, &rule, Style::default().fg(ui.border).bg(panel));
    y = y.saturating_add(1);

    let label_width: u16 = 9;
    let value_x = left.saturating_add(label_width);
    let value_width = right.saturating_sub(value_x);
    let label_style = Style::default().fg(ui.dim).bg(panel);
    let value_style = Style::default().fg(ui.fg).bg(panel);
    let accent_style = bold(Style::default().fg(ui.accent).bg(panel));

    let global_name = app
        .themes
        .get(&app.settings.theme)
        .map(|resolved| resolved.name.clone())
        .unwrap_or_else(|| app.settings.theme.clone());
    let theme_value = match &host.theme {
        Some(id) => id.clone(),
        None => format!("Global ({global_name})"),
    };
    let rows: [(&str, String, Style); 5] = [
        ("Address", host.address.clone(), value_style),
        ("User", host.user.clone(), value_style),
        ("Port", host.port.to_string(), value_style),
        ("Auth", host.auth.label(), accent_style),
        ("Theme", theme_value, value_style),
    ];

    // Reserve space for the footer (button + hints) so the detail rows clip
    // first when the panel is short.
    let footer_rows: u16 = 5;
    let rows_bottom = bottom.saturating_sub(footer_rows);
    for (label, value, style) in rows {
        if y >= rows_bottom || value_width == 0 {
            break;
        }
        draw_str(buf, left, y, label_width.min(inner.width), label, label_style);
        draw_str(buf, value_x, y, value_width, &value, style);
        y = y.saturating_add(1);
    }
    if y < rows_bottom && value_width > 0 {
        let (fav_text, fav_style) = if host.favorite {
            ("★ Yes", bold(Style::default().fg(ui.warning).bg(panel)))
        } else {
            ("No", label_style)
        };
        draw_str(buf, left, y, label_width.min(inner.width), "Favorite", label_style);
        draw_str(buf, value_x, y, value_width, fav_text, fav_style);
    }

    // Footer: connect pill and shortcut hints, pinned to the bottom.
    let connect = "  Enter  Connect  ";
    let connect_bg = if app.mode == crate::app::Mode::HostList { ui.accent } else { ui.border };
    let connect_fg = darken(ui.bg, 0.45);
    let connect_width = u16::try_from(display_width(connect)).unwrap_or(u16::MAX).min(inner.width);
    let hints: [&str; 2] = ["e edit · d delete · f favorite", "n new · / search · ? help"];
    let hint_height = u16::try_from(hints.len()).unwrap_or(2);
    let button_y = bottom.saturating_sub(1 + hint_height + 1);
    if button_y >= y && button_y < bottom {
        fill_style(
            Rect::new(left, button_y, connect_width, 1),
            buf,
            Style::default().fg(connect_fg).bg(connect_bg),
        );
        draw_str(
            buf,
            left,
            button_y,
            connect_width,
            connect,
            bold(Style::default().fg(connect_fg).bg(connect_bg)),
        );
        let hint_style = Style::default().fg(ui.dim).bg(panel);
        let mut hy = button_y.saturating_add(2);
        for hint in hints {
            if hy >= bottom {
                break;
            }
            draw_str(buf, left, hy, inner.width, hint, hint_style);
            hy = hy.saturating_add(1);
        }
    }
}

// ----- empty states ---------------------------------------------------------

fn draw_onboarding(area: Rect, buf: &mut Buffer, theme: &Theme) {
    let ui = &theme.ui;
    let lines: [(&str, Color, bool); 6] = [
        ("◆", ui.accent, true),
        ("ZackSSH", ui.fg, true),
        ("A fast, minimal SSH client with programmable hotkey macros.", ui.dim, false),
        ("", ui.dim, false),
        ("No hosts yet. Press n to add your first host, or run `zack user@host`.", ui.fg, false),
        ("n New host  ·  Alt+T Theme  ·  ? Help", ui.dim, false),
    ];
    let total = u16::try_from(lines.len()).unwrap_or(u16::MAX);
    let top = area.y.saturating_add(area.height.saturating_sub(total) / 2);
    let mut y = top;
    for (text, color, is_bold) in lines {
        if y >= area.y.saturating_add(area.height) {
            break;
        }
        if !text.is_empty() {
            let style = if is_bold {
                bold(Style::default().fg(color).bg(ui.bg))
            } else {
                Style::default().fg(color).bg(ui.bg)
            };
            draw_centered(buf, area.x, area.width, y, text, style);
        }
        y = y.saturating_add(1);
    }
}

fn draw_no_matches(area: Rect, buf: &mut Buffer, theme: &Theme) {
    let ui = &theme.ui;
    let lines: [(&str, Color, bool); 2] = [
        ("No hosts match your search.", ui.fg, true),
        ("Press Esc to clear the filter.", ui.dim, false),
    ];
    let top = area.y.saturating_add(area.height.saturating_sub(3) / 2);
    for (offset, (text, color, is_bold)) in lines.into_iter().enumerate() {
        let y = top.saturating_add(u16::try_from(offset).unwrap_or(0));
        if y >= area.y.saturating_add(area.height) {
            break;
        }
        let style = if is_bold {
            bold(Style::default().fg(color).bg(ui.bg))
        } else {
            Style::default().fg(color).bg(ui.bg)
        };
        draw_centered(buf, area.x, area.width, y, text, style);
    }
}

/// Very small wide areas (or narrow card lists) fall back to a plain list.
fn draw_fallback(area: Rect, buf: &mut Buffer, app: &App, theme: &Theme) {
    let ui = &theme.ui;
    let indices = app.filtered_hosts();
    if indices.is_empty() {
        let message = if app.hosts.is_empty() {
            "No hosts yet. Press n to add one."
        } else {
            "No hosts match your search."
        };
        draw_text_block(
            buf,
            area.x,
            area.y,
            area.width,
            usize::from(area.height),
            message,
            Style::default().fg(ui.dim).bg(ui.bg),
        );
        return;
    }
    let offset = window_offset(app.host_selection, usize::from(area.height), indices.len());
    for (row, &index) in indices.iter().enumerate().skip(offset) {
        let Some(host) = app.hosts.hosts().get(index) else {
            continue;
        };
        let Ok(row) = u16::try_from(row - offset) else {
            break;
        };
        if row >= area.height {
            break;
        }
        let y = area.y + row;
        let is_selected = indices.get(app.host_selection) == Some(&index);
        let bg = if is_selected { tint(ui.bg, ui.accent, 0.20) } else { ui.bg };
        fill_style(Rect::new(area.x, y, area.width, 1), buf, Style::default().fg(ui.fg).bg(bg));
        let style = if is_selected {
            bold(Style::default().fg(ui.selection_fg).bg(bg))
        } else {
            Style::default().fg(ui.fg).bg(bg)
        };
        let line = format!("{}  {}", host.name, host.endpoint());
        draw_str(buf, area.x + 1, y, area.width.saturating_sub(1), &line, style);
    }
}
