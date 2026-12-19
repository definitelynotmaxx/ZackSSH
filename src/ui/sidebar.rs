//! Termius-style host sidebar for the wide layout.
//!
//! The sidebar is always visible on wide terminals: in the host list it is the
//! primary navigation (search, favorites, all hosts, new-host button), and in
//! a terminal session it stays as context, marking the connected host.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::app::App;
use crate::config::{Host, Theme};
use crate::term::renderer::fill_style;

use super::{
    avatar_color, avatar_fg, bold, darken, display_width, draw_segment, draw_str, draw_text_block,
    initials, input_bg, sidebar_bg, tint,
};

/// One line of the sidebar list.
enum Entry<'a> {
    /// Section heading with an item count.
    Header(&'static str, usize),
    /// Blank separator row.
    Spacer,
    /// A host and its position in the filtered list.
    Host(&'a Host, usize),
}

impl Entry<'_> {
    fn height(&self) -> usize {
        match self {
            Self::Header(..) | Self::Spacer => 1,
            Self::Host(..) => 2,
        }
    }
}

/// Render the sidebar and the divider column to its right.
pub(crate) fn render(
    area: Rect,
    divider: Rect,
    buf: &mut Buffer,
    app: &App,
    theme: &Theme,
    connected: Option<&str>,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let ui = &theme.ui;
    let sb_bg = sidebar_bg(ui);
    fill_style(area, buf, Style::default().fg(ui.fg).bg(sb_bg));

    // Divider column between the sidebar and the main area.
    if divider.width > 0 && divider.height > 0 {
        fill_style(divider, buf, Style::default().fg(ui.border).bg(sb_bg));
        let bottom = divider.y.saturating_add(divider.height);
        for row_y in divider.y..bottom {
            draw_str(
                buf,
                divider.x,
                row_y,
                divider.width,
                "│",
                Style::default().fg(ui.border).bg(sb_bg),
            );
        }
    }

    let x = area.x;
    let y = area.y;
    let w = area.width;
    let h = area.height;
    let bottom = y.saturating_add(h);

    draw_brand(area, buf, theme);
    draw_search(area, buf, app, theme);

    // Footer rows are pinned to the bottom: rule, theme, new-host action.
    let content_top = y.saturating_add(4).min(bottom);
    let footer_top = bottom.saturating_sub(3).max(content_top);
    let content_height = usize::from(footer_top.saturating_sub(content_top));

    if content_height > 0 {
        draw_list(
            Rect::new(x, content_top, w, u16::try_from(content_height).unwrap_or(u16::MAX)),
            buf,
            app,
            theme,
            connected,
        );
    }
    draw_footer(Rect::new(x, footer_top, w, bottom.saturating_sub(footer_top)), buf, theme);
}

fn draw_brand(area: Rect, buf: &mut Buffer, theme: &Theme) {
    let ui = &theme.ui;
    let sb_bg = sidebar_bg(ui);
    let right = area.x.saturating_add(area.width);
    let left = area.x.saturating_add(2);
    if area.width <= 4 {
        return;
    }
    let version = "v0.1";
    let version_width = u16::try_from(display_width(version)).unwrap_or(u16::MAX);
    let text_width = right.saturating_sub(left).saturating_sub(version_width + 1);
    let mut x = left;
    let mut remaining = text_width.min(right);
    draw_segment(
        buf,
        &mut x,
        &mut remaining,
        area.y,
        "◆",
        bold(Style::default().fg(ui.accent).bg(sb_bg)),
    );
    draw_segment(buf, &mut x, &mut remaining, area.y, " ", Style::default().fg(ui.fg).bg(sb_bg));
    draw_segment(
        buf,
        &mut x,
        &mut remaining,
        area.y,
        "ZackSSH",
        bold(Style::default().fg(ui.fg).bg(sb_bg)),
    );
    super::draw_right(
        buf,
        area.x,
        area.y,
        area.width.saturating_sub(2),
        version,
        Style::default().fg(ui.dim).bg(sb_bg),
    );
}

fn draw_search(area: Rect, buf: &mut Buffer, app: &App, theme: &Theme) {
    let ui = &theme.ui;
    if area.width < 4 || area.height < 3 {
        return;
    }
    let box_rect = Rect::new(area.x + 1, area.y + 2, area.width - 2, 1);
    let bg = input_bg(ui);
    fill_style(box_rect, buf, Style::default().fg(ui.fg).bg(bg));

    let y = box_rect.y;
    let mut x = box_rect.x + 1;
    let mut remaining = box_rect.width.saturating_sub(2);
    draw_segment(buf, &mut x, &mut remaining, y, "/", bold(Style::default().fg(ui.accent).bg(bg)));
    draw_segment(buf, &mut x, &mut remaining, y, " ", Style::default().fg(ui.fg).bg(bg));

    if app.host_query.is_empty() {
        draw_segment(
            buf,
            &mut x,
            &mut remaining,
            y,
            "Search hosts…",
            Style::default().fg(ui.dim).bg(bg),
        );
    } else {
        draw_segment(
            buf,
            &mut x,
            &mut remaining,
            y,
            &app.host_query,
            Style::default().fg(ui.fg).bg(bg),
        );
    }
    if app.search_focus {
        draw_segment(buf, &mut x, &mut remaining, y, "▏", Style::default().fg(ui.accent).bg(bg));
    }
}

fn build_entries(app: &App) -> Vec<Entry<'_>> {
    let indices = app.filtered_hosts();
    let hosts = app.hosts.hosts();
    let mut entries = Vec::new();
    let query_active = !app.host_query.trim().is_empty();

    if query_active {
        entries.push(Entry::Header("RESULTS", indices.len()));
        for (position, &index) in indices.iter().enumerate() {
            if let Some(host) = hosts.get(index) {
                entries.push(Entry::Host(host, position));
            }
        }
        return entries;
    }

    let favorites: Vec<(usize, &Host)> = indices
        .iter()
        .enumerate()
        .filter_map(|(position, &index)| {
            let host = hosts.get(index)?;
            host.favorite.then_some((position, host))
        })
        .collect();
    let others: Vec<(usize, &Host)> = indices
        .iter()
        .enumerate()
        .filter_map(|(position, &index)| {
            let host = hosts.get(index)?;
            (!host.favorite).then_some((position, host))
        })
        .collect();

    if !favorites.is_empty() {
        entries.push(Entry::Header("FAVORITES", favorites.len()));
        for (position, host) in favorites {
            entries.push(Entry::Host(host, position));
        }
    }
    if !others.is_empty() {
        if !entries.is_empty() {
            entries.push(Entry::Spacer);
        }
        entries.push(Entry::Header("HOSTS", others.len()));
        for (position, host) in others {
            entries.push(Entry::Host(host, position));
        }
    }
    entries
}

fn draw_list(area: Rect, buf: &mut Buffer, app: &App, theme: &Theme, connected: Option<&str>) {
    if app.hosts.is_empty() {
        draw_empty_state(
            area,
            buf,
            theme,
            "No hosts yet.",
            &["Press n to add your first host, or run `zack user@host`."],
        );
        return;
    }
    let entries = build_entries(app);
    if entries.iter().all(|entry| !matches!(entry, Entry::Host(..))) {
        draw_empty_state(
            area,
            buf,
            theme,
            "No hosts match your search.",
            &["Press Esc to clear the filter."],
        );
        return;
    }

    let height = usize::from(area.height);
    let selected_entry = entries
        .iter()
        .position(
            |entry| matches!(entry, Entry::Host(_, position) if *position == app.host_selection),
        )
        .unwrap_or(0);

    // Pick the first entry to draw so the selected host is always visible.
    let mut start = 0usize;
    loop {
        let mut used = 0usize;
        let mut end = start;
        let mut selected_visible = false;
        while end < entries.len() {
            let entry_height = entries[end].height();
            if used + entry_height > height {
                break;
            }
            if end == selected_entry {
                selected_visible = true;
            }
            used += entry_height;
            end += 1;
        }
        if selected_visible || start >= selected_entry || end == start {
            break;
        }
        start += 1;
    }

    let mut y = area.y;
    let limit = area.y.saturating_add(area.height);
    for entry in &entries[start..] {
        let entry_height = u16::try_from(entry.height()).unwrap_or(u16::MAX);
        if y.saturating_add(entry_height) > limit {
            break;
        }
        match entry {
            Entry::Header(title, count) => {
                draw_header(area.x, y, area.width, buf, title, *count, theme);
                y = y.saturating_add(1);
            }
            Entry::Spacer => {
                y = y.saturating_add(1);
            }
            Entry::Host(host, position) => {
                let is_connected = connected.is_some_and(|name| name == host.name);
                draw_host(
                    area.x,
                    y,
                    area.width,
                    buf,
                    host,
                    *position == app.host_selection,
                    is_connected,
                    theme,
                );
                y = y.saturating_add(2);
            }
        }
    }
}

fn draw_header(
    x: u16,
    y: u16,
    width: u16,
    buf: &mut Buffer,
    title: &str,
    count: usize,
    theme: &Theme,
) {
    if width < 6 {
        return;
    }
    let ui = &theme.ui;
    let sb_bg = sidebar_bg(ui);
    let accent = ui.accent;
    let dim_style = Style::default().fg(ui.dim).bg(sb_bg);
    let label = format!(" {title}");
    let mut cx = x.saturating_add(1);
    let mut remaining = width.saturating_sub(2);
    draw_segment(
        buf,
        &mut cx,
        &mut remaining,
        y,
        &label,
        bold(Style::default().fg(accent).bg(sb_bg)),
    );
    let count_text = count.to_string();
    let count_width = u16::try_from(display_width(&count_text)).unwrap_or(u16::MAX);
    let pad = remaining.saturating_sub(count_width);
    draw_str(buf, cx.saturating_add(pad), y, count_width, &count_text, dim_style);
}

fn draw_empty_state(area: Rect, buf: &mut Buffer, theme: &Theme, title: &str, lines: &[&str]) {
    let ui = &theme.ui;
    let sb_bg = sidebar_bg(ui);
    let x = area.x.saturating_add(2);
    let width = area.width.saturating_sub(4);
    if width == 0 || area.height == 0 {
        return;
    }
    let mut y = area.y.saturating_add(1);
    let title_style = bold(Style::default().fg(ui.fg).bg(sb_bg));
    let dim_style = Style::default().fg(ui.dim).bg(sb_bg);

    let drawn = draw_text_block(buf, x, y, width, usize::from(area.height), title, title_style);
    let Ok(drawn) = u16::try_from(drawn) else {
        return;
    };
    y = y.saturating_add(drawn).saturating_add(1);
    for line in lines {
        let left = area.y.saturating_add(area.height).saturating_sub(y);
        if left == 0 {
            break;
        }
        let drawn = draw_text_block(buf, x, y, width, usize::from(left), line, dim_style);
        let Ok(drawn) = u16::try_from(drawn) else {
            break;
        };
        y = y.saturating_add(drawn);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_host(
    x: u16,
    y: u16,
    width: u16,
    buf: &mut Buffer,
    host: &Host,
    selected: bool,
    connected: bool,
    theme: &Theme,
) {
    let ui = &theme.ui;
    let sb_bg = sidebar_bg(ui);
    let row_bg = if selected { tint(sb_bg, ui.accent, 0.22) } else { sb_bg };
    let row_style = Style::default().fg(ui.fg).bg(row_bg);
    fill_style(Rect::new(x, y, width, 2), buf, row_style);

    // Accent bar on the selected row.
    if selected {
        let bar = bold(Style::default().fg(ui.accent).bg(row_bg));
        draw_str(buf, x, y, 1, "▌", bar);
        draw_str(buf, x, y + 1, 1, "▌", bar);
    }

    // Colored avatar tile with the host's initials.
    let avatar = avatar_color(theme, &host.name);
    let avatar_fg = avatar_fg(avatar, theme);
    let avatar_style = bold(Style::default().fg(avatar_fg).bg(avatar));
    fill_style(
        Rect::new(x.saturating_add(2), y, 2, 1),
        buf,
        Style::default().fg(avatar_fg).bg(avatar),
    );
    let initials = initials(&host.name);
    if initials.chars().count() <= 1 {
        draw_str(buf, x + 3, y, 1, &initials, avatar_style);
    } else {
        draw_str(buf, x + 2, y, 2, &initials, avatar_style);
    }

    // Right-side icons: star for favorites, green dot for the live session.
    let icon_col = x.saturating_add(width).saturating_sub(2);
    let mut icon_cursor = icon_col;
    if host.favorite && width > 7 {
        draw_str(buf, icon_cursor, y, 1, "★", Style::default().fg(ui.warning).bg(row_bg));
        icon_cursor = icon_cursor.saturating_sub(2);
    }
    if connected && width > 7 {
        draw_str(buf, icon_cursor, y, 1, "●", Style::default().fg(ui.success).bg(row_bg));
        icon_cursor = icon_cursor.saturating_sub(2);
    }

    // Name on the first row.
    let name_x = x.saturating_add(5);
    let name_end = icon_cursor.min(icon_col).saturating_add(1);
    let name_width = name_end.saturating_sub(name_x);
    let name_style = if selected {
        bold(Style::default().fg(ui.selection_fg).bg(row_bg))
    } else {
        bold(Style::default().fg(ui.fg).bg(row_bg))
    };
    if name_width > 0 {
        draw_str(buf, name_x, y, name_width, &host.name, name_style);
    }

    // Endpoint on the second row.
    if width > 7 {
        let endpoint = host.endpoint();
        let endpoint_style = Style::default().fg(if selected { ui.fg } else { ui.dim }).bg(row_bg);
        draw_str(
            buf,
            name_x,
            y + 1,
            x.saturating_add(width - 2).saturating_sub(name_x),
            &endpoint,
            endpoint_style,
        );
    }
}

fn draw_footer(area: Rect, buf: &mut Buffer, theme: &Theme) {
    if area.height == 0 || area.width < 4 {
        return;
    }
    let ui = &theme.ui;
    let sb_bg = sidebar_bg(ui);
    let right = area.x.saturating_add(area.width).saturating_sub(1);

    // Row 0 of the footer: thin rule.
    let rule_width = area.width.saturating_sub(2);
    if rule_width > 0 {
        let rule = "─".repeat(usize::from(rule_width));
        draw_str(
            buf,
            area.x + 1,
            area.y,
            rule_width,
            &rule,
            Style::default().fg(ui.border).bg(sb_bg),
        );
    }

    // Row 1: active theme and its shortcut.
    if area.height >= 2 {
        let y = area.y + 1;
        let mut x = area.x.saturating_add(2);
        let mut remaining = area.width.saturating_sub(4);
        draw_segment(
            buf,
            &mut x,
            &mut remaining,
            y,
            "Theme ",
            Style::default().fg(ui.dim).bg(sb_bg),
        );
        let key = "Alt+T";
        let key_width = u16::try_from(display_width(key)).unwrap_or(u16::MAX);
        let name_width = remaining.saturating_sub(key_width + 1);
        let mut name_x = x;
        let mut name_remaining = name_width;
        draw_segment(
            buf,
            &mut name_x,
            &mut name_remaining,
            y,
            &theme.name,
            Style::default().fg(ui.fg).bg(sb_bg),
        );
        let key_x = right.saturating_sub(key_width);
        draw_str(buf, key_x, y, key_width, key, Style::default().fg(ui.accent).bg(sb_bg));
    }

    // Last row: primary action pill and help shortcut.
    if area.height >= 3 {
        let y = area.y + 2;
        let pill_bg = ui.accent;
        let pill_fg = darken(ui.bg, 0.45);
        let pill = " n  New host ";
        let pill_width = u16::try_from(display_width(pill)).unwrap_or(u16::MAX);
        let pill_x = area.x.saturating_add(2);
        let avail = area.x.saturating_add(area.width).saturating_sub(2).saturating_sub(pill_x);
        if avail > 0 {
            let w = pill_width.min(avail);
            fill_style(Rect::new(pill_x, y, w, 1), buf, Style::default().fg(pill_fg).bg(pill_bg));
            draw_str(buf, pill_x, y, w, pill, bold(Style::default().fg(pill_fg).bg(pill_bg)));
            let help = "? Help";
            let help_width = u16::try_from(display_width(help)).unwrap_or(u16::MAX);
            let help_x = right.saturating_sub(help_width);
            if help_x > pill_x.saturating_add(w) {
                draw_str(buf, help_x, y, help_width, help, Style::default().fg(ui.dim).bg(sb_bg));
            }
        }
    }
}
