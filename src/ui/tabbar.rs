//! Termius-style tab bar at the top of the wide layout's main area.
//!
//! The active view is shown as a filled accent pill: `Home` while the host
//! dashboard is open, or the session tab while connected. Inactive tabs sit
//! quietly on the chrome background.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::app::{App, Mode};
use crate::config::Theme;
use crate::term::renderer::fill_style;

use super::{bold, chrome_bg, darken, display_width, draw_str};

pub(crate) fn render(area: Rect, buf: &mut Buffer, app: &App, theme: &Theme) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let ui = &theme.ui;
    let bg = chrome_bg(ui);
    fill_style(area, buf, Style::default().fg(ui.fg).bg(bg));

    let y = area.y;
    let left = area.x.saturating_add(1);
    let right = area.x.saturating_add(area.width).saturating_sub(1);
    if right <= left {
        return;
    }
    let mut remaining = right.saturating_sub(left);

    // Right-aligned shortcuts; the tabs get whatever space is left.
    let hint = match app.mode {
        Mode::HostList => "Alt+T theme · ? help · Alt+Q quit",
        Mode::Terminal => "Alt+C hosts · Alt+Q quit",
    };
    let hint_width = u16::try_from(display_width(hint)).unwrap_or(u16::MAX);
    if hint_width.saturating_add(2) <= remaining && area.width >= 50 {
        let hint_x = right.saturating_sub(hint_width);
        draw_str(buf, hint_x, y, hint_width, hint, Style::default().fg(ui.dim).bg(bg));
        remaining = remaining.saturating_sub(hint_width.saturating_add(2));
    }

    let mut x = left;
    let home_active = app.mode == Mode::HostList;
    let home = " Home ";
    let used = draw_tab(buf, x, y, remaining, home, home_active, theme);
    x = x.saturating_add(used);
    remaining = remaining.saturating_sub(used);

    if let Some(view) = app.terminal.as_ref() {
        let active = app.mode == Mode::Terminal;
        let label = format!(" ● {} ", view.config.name);
        let _ = draw_tab(buf, x, y, remaining, &label, active, theme);
    }
}

/// Draw one tab pill starting at `x`; returns the columns used.
fn draw_tab(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    max_width: u16,
    text: &str,
    active: bool,
    theme: &Theme,
) -> u16 {
    let ui = &theme.ui;
    let used = u16::try_from(display_width(text)).unwrap_or(u16::MAX).min(max_width);
    if used == 0 {
        return 0;
    }
    let (bg, fg) = if active { (ui.accent, darken(ui.bg, 0.45)) } else { (chrome_bg(ui), ui.dim) };
    fill_style(Rect::new(x, y, used, 1), buf, Style::default().fg(fg).bg(bg));
    let style =
        if active { bold(Style::default().fg(fg).bg(bg)) } else { Style::default().fg(fg).bg(bg) };
    draw_str(buf, x, y, used, text, style);
    used
}
