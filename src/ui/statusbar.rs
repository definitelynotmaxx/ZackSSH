//! Status bar shown at the bottom of the terminal view (and of the main area
//! in the wide layout).

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};

use crate::app::{App, TerminalView};
use crate::config::Theme;
use crate::term::renderer::fill_style;

use super::{bold, chrome_bg, display_width, draw_segment, draw_str, message_color};

/// One right-aligned status bar item.
struct Item {
    text: String,
    fg: Color,
    bold: bool,
}

/// Render the status bar. `wide` selects the Termius-style leading state dot;
/// the compact layout keeps the original edge-to-edge layout so every column
/// is available for the session state and transient message.
pub(crate) fn render(
    area: Rect,
    buf: &mut Buffer,
    app: &App,
    view: &TerminalView,
    theme: &Theme,
    wide: bool,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let ui = &theme.ui;
    let bg = chrome_bg(ui);
    let y = area.y;
    let base = Style::default().fg(ui.fg).bg(bg);
    fill_style(Rect::new(area.x, y, area.width, 1), buf, base);

    // Left: status dot (wide layout), host name (accent, bold), endpoint
    // (dim), connection state.
    let (mut x, mut remaining) = if wide {
        (area.x.saturating_add(1), area.width.saturating_sub(1))
    } else {
        (area.x, area.width)
    };
    let (state, state_color) = connection_state(app, view, theme);
    if wide {
        draw_segment(buf, &mut x, &mut remaining, y, "● ", Style::default().fg(state_color).bg(bg));
    }
    draw_segment(
        buf,
        &mut x,
        &mut remaining,
        y,
        &view.config.name,
        bold(Style::default().fg(ui.accent).bg(bg)),
    );
    draw_segment(buf, &mut x, &mut remaining, y, " ", base);
    let endpoint = view.config.endpoint();
    draw_segment(buf, &mut x, &mut remaining, y, &endpoint, Style::default().fg(ui.dim).bg(bg));
    draw_segment(buf, &mut x, &mut remaining, y, " ", base);
    draw_segment(buf, &mut x, &mut remaining, y, &state, Style::default().fg(state_color).bg(bg));

    if remaining == 0 {
        return;
    }
    // One column of breathing room before the right-aligned section.
    draw_segment(buf, &mut x, &mut remaining, y, " ", base);
    if remaining == 0 {
        return;
    }
    draw_right_side(buf, x, y, remaining, &items(app, view, theme), theme);
}

fn connection_state(app: &App, view: &TerminalView, theme: &Theme) -> (String, Color) {
    if view.connected {
        ("connected".to_owned(), theme.ui.success)
    } else if app.session.is_some() {
        (format!("{}…", view.stage.label()), theme.ui.warning)
    } else {
        ("disconnected".to_owned(), theme.ui.error)
    }
}

fn items(app: &App, view: &TerminalView, theme: &Theme) -> Vec<Item> {
    let ui = &theme.ui;
    if let Some(message) = app.visible_message() {
        return vec![Item {
            text: message.text.clone(),
            fg: message_color(ui, message.kind),
            bold: true,
        }];
    }

    let mut out = Vec::new();
    out.push(Item { text: format!("theme: {}", theme.name), fg: ui.dim, bold: false });

    let offset = view.emulator.scroll_offset();
    if !view.emulator.alternate_screen() && offset > 0 {
        out.push(Item { text: format!("scrollback +{offset}"), fg: ui.accent, bold: false });
    }

    for binding in app.macros.bindings() {
        out.push(Item {
            text: format!("{} {}", binding.chord, binding.label),
            fg: ui.fg,
            bold: false,
        });
    }
    out
}

fn draw_right_side(buf: &mut Buffer, x: u16, y: u16, width: u16, items: &[Item], theme: &Theme) {
    if width == 0 || items.is_empty() {
        return;
    }
    let ui = &theme.ui;
    let bg = chrome_bg(ui);
    let separator = "  ";
    let separator_width = 2usize;
    let total: usize = items.iter().map(|item| display_width(&item.text)).sum::<usize>()
        + separator_width * items.len().saturating_sub(1);
    let total = u16::try_from(total).unwrap_or(u16::MAX);

    let sep_style = Style::default().fg(ui.dim).bg(bg);

    if total <= width {
        // Fits: align the whole group to the right edge of the available area.
        let mut cx = x + (width - total);
        for (index, item) in items.iter().enumerate() {
            if index > 0 {
                let used = draw_str(buf, cx, y, 2, separator, sep_style);
                cx = cx.saturating_add(used);
            }
            let style = if item.bold {
                bold(Style::default().fg(item.fg).bg(bg))
            } else {
                Style::default().fg(item.fg).bg(bg)
            };
            let used =
                draw_str(buf, cx, y, x.saturating_add(width).saturating_sub(cx), &item.text, style);
            cx = cx.saturating_add(used);
        }
    } else {
        // Too long: keep the leading items and clip the tail.
        let mut cx = x;
        let mut remaining = width;
        for (index, item) in items.iter().enumerate() {
            if index > 0 {
                let sep_used = draw_segment(buf, &mut cx, &mut remaining, y, separator, sep_style);
                if sep_used < 2 || remaining == 0 {
                    break;
                }
            }
            let style = if item.bold {
                bold(Style::default().fg(item.fg).bg(bg))
            } else {
                Style::default().fg(item.fg).bg(bg)
            };
            let needed = u16::try_from(display_width(&item.text)).unwrap_or(u16::MAX);
            let used = draw_segment(buf, &mut cx, &mut remaining, y, &item.text, style);
            if used < needed || remaining == 0 {
                break;
            }
        }
    }
}
