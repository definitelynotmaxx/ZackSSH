//! Terminal view: the remote screen rendered through the active theme with a
//! connection notice while the session is being set up, plus the status bar.
//!
//! [`render`] is the compact layout (terminal over the full width, status bar
//! on the last row); [`render_content`] is shared with the wide layout, where
//! the sidebar, tab bar and status bar are laid out around the terminal.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::app::{App, TerminalView};
use crate::config::Theme;
use crate::ssh::SessionStage;
use crate::term::render_terminal;

use super::{bold, draw_centered, fill_style, statusbar};

pub(crate) fn render(area: Rect, buf: &mut Buffer, app: &App, theme: &Theme) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    // The last row belongs to the status bar.
    let term_height = area.height.saturating_sub(1);
    let term_area = Rect::new(area.x, area.y, area.width, term_height);
    let status_area = Rect::new(area.x, area.y + term_height, area.width, 1);

    let Some(view) = app.terminal.as_ref() else {
        fill_style(area, buf, Style::default().fg(theme.ui.fg).bg(theme.ui.bg));
        return;
    };

    if term_height > 0 {
        render_content(term_area, buf, app, view, theme);
    }
    statusbar::render(status_area, buf, app, view, theme, false);
}

/// Paint the terminal screen and (while connecting) the centred stage notice.
pub(crate) fn render_content(
    area: Rect,
    buf: &mut Buffer,
    app: &App,
    view: &TerminalView,
    theme: &Theme,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    render_terminal(area, buf, &view.emulator, theme);
    if !view.connected && app.session.is_some() {
        draw_notice(area, buf, view, theme);
    }
}

fn draw_notice(area: Rect, buf: &mut Buffer, view: &TerminalView, theme: &Theme) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let title = stage_title(view.stage);
    let endpoint = view.config.endpoint();
    let title_style = bold(Style::default().fg(theme.accent).bg(theme.bg));
    let endpoint_style = Style::default().fg(theme.fg).bg(theme.bg);

    if area.height >= 2 {
        let mid = area.y + area.height / 2;
        let title_y = if mid > area.y { mid - 1 } else { area.y };
        let endpoint_y = title_y.saturating_add(1).min(area.y + area.height - 1);
        draw_centered(buf, area.x, area.width, title_y, title, title_style);
        draw_centered(buf, area.x, area.width, endpoint_y, &endpoint, endpoint_style);
    } else {
        draw_centered(buf, area.x, area.width, area.y, title, title_style);
    }
}

fn stage_title(stage: SessionStage) -> &'static str {
    match stage {
        SessionStage::Connecting => "Connecting…",
        SessionStage::Authenticating => "Authenticating…",
        SessionStage::OpeningSession => "Opening shell…",
    }
}
