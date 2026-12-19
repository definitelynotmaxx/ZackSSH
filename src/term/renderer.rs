//! Themed terminal rendering onto a ratatui buffer.
//!
//! `vt100` exposes every cell's symbol, attributes and colors; this module
//! walks the visible screen and paints it directly into the ratatui buffer.
//! Colors are mapped through the active [`Theme`] while drawing:
//!
//! * terminal default fg/bg become the theme's fg/bg,
//! * ANSI palette colors 0–15 become the theme palette,
//! * 256-color entries ≥ 16 and truecolor RGB values are written verbatim,
//! * the cursor is drawn with `theme.cursor` / `theme.bg`.
//!
//! (The `tui-term` widget was evaluated first, but its current release pins
//! `vt100` 0.16, which lacks public resize and scrollback-length APIs. The
//! renderer is therefore a small direct painter over `vt100` 0.18.)

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::Widget;

use crate::config::theme::{PALETTE_LEN, Theme};

use super::emulator::TerminalEmulator;

/// The symbol painted for a block cursor over an empty cell.
pub const CURSOR_SYMBOL: &str = "█";

/// Render `emulator` into `area` of `buf` using `theme`.
pub fn render_terminal(area: Rect, buf: &mut Buffer, emulator: &TerminalEmulator, theme: &Theme) {
    if area.width == 0 || area.height == 0 {
        return;
    }

    // Clear the whole area first with themed defaults so untouched cells have
    // the terminal background instead of leaking whatever was there before.
    let base = Style::default().fg(theme.fg).bg(theme.bg);
    for y in area.y..area.y.saturating_add(area.height) {
        for x in area.x..area.x.saturating_add(area.width) {
            if let Some(cell) = buf.cell_mut((x, y)) {
                cell.reset();
                cell.set_symbol(" ");
                cell.set_style(base);
            }
        }
    }

    let screen = emulator.screen();
    let rows = area.height.min(emulator.rows());
    let cols = area.width.min(emulator.cols());

    for row in 0..rows {
        for col in 0..cols {
            let Some(source) = screen.cell(row, col) else {
                continue;
            };
            let Some(target) = buf.cell_mut((area.x + col, area.y + row)) else {
                continue;
            };

            if source.has_contents() {
                target.set_symbol(source.contents());
            }

            let mut style = Style::default()
                .fg(map_color(source.fgcolor(), theme, theme.fg))
                .bg(map_color(source.bgcolor(), theme, theme.bg));
            if source.bold() {
                style = style.add_modifier(Modifier::BOLD);
            }
            if source.dim() {
                style = style.add_modifier(Modifier::DIM);
            }
            if source.italic() {
                style = style.add_modifier(Modifier::ITALIC);
            }
            if source.underline() {
                style = style.add_modifier(Modifier::UNDERLINED);
            }
            if source.inverse() {
                style = style.add_modifier(Modifier::REVERSED);
            }
            target.set_style(style);
        }
    }

    draw_cursor(area, buf, emulator, theme);
}

fn draw_cursor(area: Rect, buf: &mut Buffer, emulator: &TerminalEmulator, theme: &Theme) {
    let screen = emulator.screen();
    if screen.hide_cursor() {
        return;
    }

    // `vt100::Screen::cursor_position` is in drawing coordinates; the visible
    // position shifts down by the scrollback offset (same as tui-term does).
    let (draw_row, col) = screen.cursor_position();
    let scrollback = u16::try_from(screen.scrollback()).unwrap_or(u16::MAX);
    let row = draw_row.saturating_add(scrollback);
    if row >= area.height || col >= area.width {
        return;
    }

    let Some(source) = screen.cell(row, col) else {
        return;
    };
    let Some(target) = buf.cell_mut((area.x + col, area.y + row)) else {
        return;
    };

    if source.has_contents() {
        // Keep the glyph, invert it with the cursor colors.
        target.set_fg(theme.bg);
        target.set_bg(theme.cursor);
    } else {
        target.set_symbol(CURSOR_SYMBOL);
        target.set_fg(theme.cursor);
        target.set_bg(theme.bg);
    }
}

/// Map a `vt100` color to a ratatui color, substituting the theme palette for
/// default and ANSI 16-color values.
pub(crate) fn map_color(color: vt100::Color, theme: &Theme, default: Color) -> Color {
    match color {
        vt100::Color::Default => default,
        vt100::Color::Idx(index) => {
            let slot = usize::from(index);
            if slot < PALETTE_LEN && slot < theme.palette.len() {
                theme.palette[slot]
            } else {
                Color::Indexed(index)
            }
        }
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

/// Fill `area` with blank cells styled using `style`. Convenience for UI code
/// that wants a solid themed panel.
pub fn fill_style(area: Rect, buf: &mut Buffer, style: Style) {
    use ratatui::widgets::Clear;
    Clear.render(area, buf);
    for y in area.y..area.y.saturating_add(area.height) {
        for x in area.x..area.x.saturating_add(area.width) {
            if let Some(cell) = buf.cell_mut((x, y)) {
                cell.set_symbol(" ");
                cell.set_style(style);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::theme::ThemeStore;

    fn render(stream: &str, width: u16, height: u16) -> (Buffer, Theme) {
        let theme = ThemeStore::builtin().resolve(Some("dracula")).clone();
        let mut emulator = TerminalEmulator::new(height, width);
        emulator.process(stream.as_bytes());
        let area = Rect::new(0, 0, width, height);
        let mut buf = Buffer::empty(area);
        render_terminal(area, &mut buf, &emulator, &theme);
        (buf, theme)
    }

    fn row_text(buf: &Buffer, row: u16, width: u16) -> String {
        (0..width).map(|x| buf[(x, row)].symbol()).collect::<String>().trim_end().to_owned()
    }

    #[test]
    fn default_colors_use_theme_fg_and_bg() {
        let (buf, theme) = render("hi\x1b[?25l", 6, 2);
        assert_eq!(row_text(&buf, 0, 6), "hi");
        let cell = &buf[(0, 0)];
        assert_eq!(cell.fg, theme.fg);
        assert_eq!(cell.bg, theme.bg);
        assert!(buf.content().iter().all(|c| c.fg == theme.fg && c.bg == theme.bg));
    }

    #[test]
    fn sixteen_color_cells_are_remapped_to_theme_palette() {
        let (buf, theme) = render("\x1b[31mR\x1b[42mG\x1b[94;103mB", 6, 1);
        assert_eq!(buf[(0, 0)].fg, theme.palette[1]);
        assert_eq!(buf[(0, 0)].bg, theme.bg);
        assert_eq!(buf[(1, 0)].fg, theme.palette[1], "fg stays red until changed");
        assert_eq!(buf[(1, 0)].bg, theme.palette[2]);
        assert_eq!(buf[(2, 0)].fg, theme.palette[12]);
        assert_eq!(buf[(2, 0)].bg, theme.palette[11]);
    }

    #[test]
    fn explicit_256_and_truecolor_are_preserved() {
        let (buf, _) = render("\x1b[38;5;196mX\x1b[48;2;1;2;3mY\x1b[38;5;3mZ", 6, 1);
        assert_eq!(buf[(0, 0)].fg, Color::Indexed(196));
        assert_eq!(buf[(1, 0)].fg, Color::Indexed(196));
        assert_eq!(buf[(1, 0)].bg, Color::Rgb(1, 2, 3));
        // Indexed colors below 16 are always interpreted through the theme.
        let theme = ThemeStore::builtin().resolve(Some("dracula")).clone();
        assert_eq!(buf[(2, 0)].fg, theme.palette[3]);
    }

    #[test]
    fn modifiers_survive_and_blank_cursor_is_drawn() {
        let (buf, theme) = render("\x1b[1;4mB\x1b[0m", 6, 2);
        assert!(buf[(0, 0)].modifier.contains(Modifier::BOLD));
        assert!(buf[(0, 0)].modifier.contains(Modifier::UNDERLINED));

        // Cursor sits at column 1 on row 0 (after "B"), an empty cell.
        let cursor = &buf[(1, 0)];
        assert_eq!(cursor.symbol(), CURSOR_SYMBOL);
        assert_eq!(cursor.fg, theme.cursor);
        assert_eq!(cursor.bg, theme.bg);
    }

    #[test]
    fn cursor_over_text_inverts_the_cell() {
        let (buf, theme) = render("X\x1b[1D", 4, 1);
        let cursor = &buf[(0, 0)];
        assert_eq!(cursor.symbol(), "X");
        assert_eq!(cursor.fg, theme.bg);
        assert_eq!(cursor.bg, theme.cursor);
    }

    #[test]
    fn hidden_cursor_is_not_drawn() {
        let (buf, theme) = render("hi\x1b[?25l", 4, 1);
        let cell = &buf[(2, 0)];
        assert_eq!(cell.symbol(), " ");
        assert_eq!(cell.fg, theme.fg);
        assert_eq!(cell.bg, theme.bg);
    }

    #[test]
    fn scrolling_back_shows_history_and_hides_cursor() {
        let mut emulator = TerminalEmulator::new(3, 12);
        for i in 0..8 {
            emulator.process(format!("line {i}\r\n").as_bytes());
        }
        let theme = ThemeStore::builtin().resolve(None).clone();
        let area = Rect::new(0, 0, 12, 3);
        let mut buf = Buffer::empty(area);
        render_terminal(area, &mut buf, &emulator, &theme);
        assert_eq!(row_text(&buf, 0, 12), "line 6");
        assert_eq!(row_text(&buf, 1, 12), "line 7");
        assert_eq!(row_text(&buf, 2, 12), CURSOR_SYMBOL, "live cursor at the bottom");

        emulator.scroll_up(2);
        let mut buf = Buffer::empty(area);
        render_terminal(area, &mut buf, &emulator, &theme);
        assert_eq!(row_text(&buf, 0, 12), "line 4");
        assert_eq!(row_text(&buf, 1, 12), "line 5");
        assert_eq!(row_text(&buf, 2, 12), "line 6");
        let cursor_cells = buf
            .content()
            .iter()
            .filter(|c| c.symbol() == CURSOR_SYMBOL || (c.fg == theme.bg && c.bg == theme.cursor))
            .count();
        assert_eq!(cursor_cells, 0, "off-screen cursor should not be painted");
    }

    #[test]
    fn renders_into_an_offset_area_only() {
        let theme = ThemeStore::builtin().resolve(None).clone();
        let mut emulator = TerminalEmulator::new(2, 5);
        emulator.process(b"hello");
        let area = Rect::new(2, 1, 5, 2);
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 4));
        render_terminal(area, &mut buf, &emulator, &theme);
        assert_eq!(row_text(&buf, 1, 10), "  hello");
        assert_eq!(buf[(0, 0)].symbol(), " ");
        assert_eq!(buf[(0, 0)].fg, Color::Reset);
        assert_eq!(buf[(0, 0)].bg, Color::Reset);
    }
}
