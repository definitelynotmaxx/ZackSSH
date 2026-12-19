//! Host list start screen: title, search box, saved hosts and footer hints.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use crate::app::App;
use crate::config::{Host, Theme};
use crate::term::renderer::fill_style;

use super::{
    bold, display_width, draw_right, draw_segment, draw_str, draw_text_block, message_color,
};

const BASE_HINTS: &str = "Enter connect · n new · e edit · d delete · f favorite · / search · Alt+T theme · ? help · Alt+Q quit";
const SEARCH_HINTS: &str =
    "Type to filter · ↑/↓ move · Enter keep filter · Esc clear & close · Ctrl+U clear";

pub(crate) fn render(area: Rect, buf: &mut Buffer, app: &mut App, theme: &Theme) {
    let ui = &theme.ui;
    if area.width == 0 || area.height == 0 {
        return;
    }
    let bottom = area.y.saturating_add(area.height);

    // Row 0: product name on the left, active theme on the right.
    let y_title = area.y;
    let theme_label = format!("theme: {}", theme.name);
    let theme_width =
        u16::try_from(display_width(&theme_label)).unwrap_or(u16::MAX).min(area.width);
    let title_width = if area.width > theme_width + 1 { area.width - theme_width - 1 } else { 0 };
    draw_str(
        buf,
        area.x,
        y_title,
        title_width,
        "ZackSSH",
        bold(Style::default().fg(ui.accent).bg(ui.bg)),
    );
    draw_right(
        buf,
        area.x,
        y_title,
        area.width,
        &theme_label,
        Style::default().fg(ui.dim).bg(ui.bg),
    );

    let indices = app.filtered_hosts();

    // Row 1: search box and result counter.
    if area.height >= 2 {
        let y = area.y + 1;
        let counter = format!("{}/{} hosts", indices.len(), app.hosts.len());
        let counter_width =
            u16::try_from(display_width(&counter)).unwrap_or(u16::MAX).min(area.width);
        let left_width =
            if area.width > counter_width + 1 { area.width - counter_width - 1 } else { 0 };

        let mut x = area.x;
        let mut remaining = left_width;
        let slash_style = if app.search_focus {
            bold(Style::default().fg(ui.accent).bg(ui.bg))
        } else {
            Style::default().fg(ui.dim).bg(ui.bg)
        };
        draw_segment(buf, &mut x, &mut remaining, y, "/ ", slash_style);
        if app.host_query.is_empty() && !app.search_focus {
            draw_segment(
                buf,
                &mut x,
                &mut remaining,
                y,
                "Search hosts… (press /)",
                Style::default().fg(ui.dim).bg(ui.bg),
            );
        } else {
            draw_segment(
                buf,
                &mut x,
                &mut remaining,
                y,
                &app.host_query,
                Style::default().fg(ui.fg).bg(ui.bg),
            );
            if app.search_focus {
                draw_segment(
                    buf,
                    &mut x,
                    &mut remaining,
                    y,
                    "▏",
                    Style::default().fg(ui.accent).bg(ui.bg),
                );
            }
        }
        draw_right(buf, area.x, y, area.width, &counter, Style::default().fg(ui.dim).bg(ui.bg));
    }

    // Row 2: separator.
    if area.height >= 3 {
        let rule = "─".repeat(usize::from(area.width));
        draw_str(
            buf,
            area.x,
            area.y + 2,
            area.width,
            &rule,
            Style::default().fg(ui.border).bg(ui.bg),
        );
    }

    // Rows 3..bottom-1: host list. The last row is the footer.
    let footer_y = bottom.saturating_sub(1);
    let list_top = area.y.saturating_add(3);
    let list_height = if footer_y > list_top { usize::from(footer_y - list_top) } else { 0 };

    if list_height > 0 {
        if indices.is_empty() {
            let message = if app.hosts.is_empty() {
                "No hosts yet. Press 'n' to add your first host, or run `zack user@host`."
            } else {
                "No hosts match your search. Press Esc to clear the filter."
            };
            draw_text_block(
                buf,
                area.x,
                list_top,
                area.width,
                list_height,
                message,
                Style::default().fg(ui.dim).bg(ui.bg),
            );
        } else {
            // Keep the selected row inside the visible window.
            let count = indices.len();
            app.host_offset = app.host_offset.min(count - 1);
            if app.host_selection < app.host_offset {
                app.host_offset = app.host_selection;
            }
            if app.host_selection >= app.host_offset + list_height {
                app.host_offset = app.host_selection + 1 - list_height;
            }
            let end = (app.host_offset + list_height).min(count);
            for (row, index) in (app.host_offset..end).enumerate() {
                let Some(&host_index) = indices.get(index) else {
                    continue;
                };
                let Some(host) = app.hosts.hosts().get(host_index) else {
                    continue;
                };
                let y = list_top + row as u16;
                draw_host_row(buf, area, y, host, index == app.host_selection, theme);
            }
        }
    }

    // Footer: transient message when one is visible, otherwise key hints.
    if area.height >= 1 {
        let message = app.visible_message().cloned();
        if let Some(message) = message {
            fill_style(
                Rect::new(area.x, footer_y, area.width, 1),
                buf,
                Style::default().fg(ui.fg).bg(ui.bg),
            );
            draw_str(
                buf,
                area.x,
                footer_y,
                area.width,
                &message.text,
                bold(Style::default().fg(message_color(ui, message.kind)).bg(ui.bg)),
            );
        } else {
            let hints = if app.search_focus { SEARCH_HINTS } else { BASE_HINTS };
            draw_str(
                buf,
                area.x,
                footer_y,
                area.width,
                hints,
                Style::default().fg(ui.dim).bg(ui.bg),
            );
        }
    }
}

fn draw_host_row(buf: &mut Buffer, area: Rect, y: u16, host: &Host, selected: bool, theme: &Theme) {
    let ui = &theme.ui;
    let row_bg = if selected { ui.selection_bg } else { ui.bg };
    let row_fg = if selected { ui.selection_fg } else { ui.fg };
    let row_style = if selected {
        bold(Style::default().fg(row_fg).bg(row_bg))
    } else {
        Style::default().fg(row_fg).bg(row_bg)
    };
    fill_style(Rect::new(area.x, y, area.width, 1), buf, row_style);

    let mut x = area.x;
    let mut remaining = area.width;

    // Favorite marker and a two-column gutter so names line up.
    if host.favorite {
        let star_fg = if selected { ui.selection_fg } else { ui.warning };
        draw_segment(
            buf,
            &mut x,
            &mut remaining,
            y,
            "★ ",
            Style::default().fg(star_fg).bg(row_bg).add_modifier(Modifier::BOLD),
        );
    } else {
        draw_segment(buf, &mut x, &mut remaining, y, "  ", row_style);
    }

    draw_segment(buf, &mut x, &mut remaining, y, &host.name, row_style);
    draw_segment(buf, &mut x, &mut remaining, y, "  ", row_style);

    let endpoint = format!("{}@{}:{}", host.user, host.address, host.port);
    let endpoint_style =
        Style::default().fg(if selected { ui.selection_fg } else { ui.dim }).bg(row_bg);
    draw_segment(buf, &mut x, &mut remaining, y, &endpoint, endpoint_style);
    draw_segment(buf, &mut x, &mut remaining, y, "  ", row_style);

    let auth = format!("[{}]", host.auth.label());
    let auth_fg = if selected { ui.selection_fg } else { ui.accent };
    draw_segment(buf, &mut x, &mut remaining, y, &auth, Style::default().fg(auth_fg).bg(row_bg));

    if let Some(theme_id) = &host.theme {
        let suffix = format!("  ·  theme: {theme_id}");
        let theme_fg = if selected { ui.selection_fg } else { ui.dim };
        draw_segment(
            buf,
            &mut x,
            &mut remaining,
            y,
            &suffix,
            Style::default().fg(theme_fg).bg(row_bg),
        );
    }
}
