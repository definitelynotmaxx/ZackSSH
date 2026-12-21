//! Terminal emulator on top of `vt100`.
//!
//! The emulator owns a [`vt100::Parser`] with a bounded scrollback ring
//! (5000 lines) and exposes the small surface the UI needs: feeding bytes,
//! resizing, and scrolling through the scrollback. `vt100` handles the full
//! escape-sequence repertoire (C0 controls, SGR 16/256/truecolor,
//! bold/underline/reverse, cursor movement, ED/EL, alternate screen, scroll
//! regions, …) so ZackSSH does not need a hand-written grid.

use std::num::NonZeroU16;

use super::bracketed_paste::BracketedPaste;

/// Maximum number of lines kept in the scrollback ring.
pub const SCROLLBACK_LINES: usize = 5000;

fn rows_nonzero(rows: u16) -> NonZeroU16 {
    NonZeroU16::new(rows.max(1)).unwrap_or(NonZeroU16::MIN)
}

/// A terminal screen plus its scrollback history.
pub struct TerminalEmulator {
    parser: vt100::Parser,
    rows: u16,
    cols: u16,
    /// Tracks the remote's bracketed-paste mode.
    bracketed: BracketedPaste,
}

impl TerminalEmulator {
    /// Create an emulator with the given dimensions. Dimensions are clamped
    /// to at least 1x1 because terminals cannot be zero-sized.
    pub fn new(rows: u16, cols: u16) -> Self {
        let rows = rows.max(1);
        let cols = cols.max(1);
        let parser = vt100::Parser::new(rows_nonzero(rows), rows_nonzero(cols), SCROLLBACK_LINES);
        Self { parser, rows, cols, bracketed: BracketedPaste::new() }
    }

    /// Feed raw bytes from the SSH channel into the emulator.
    pub fn process(&mut self, bytes: &[u8]) {
        self.bracketed.feed(bytes);
        self.parser.process(bytes);
    }

    /// Whether the remote shell enabled bracketed paste.
    pub fn bracketed_paste(&self) -> bool {
        self.bracketed.is_active()
    }

    /// Current dimensions as `(rows, cols)`.
    pub fn dimensions(&self) -> (u16, u16) {
        (self.rows, self.cols)
    }

    /// Current number of rows.
    pub fn rows(&self) -> u16 {
        self.rows
    }

    /// Current number of columns.
    pub fn cols(&self) -> u16 {
        self.cols
    }

    /// Resize the screen. The scrollback offset resets to the live view,
    /// matching xterm behaviour.
    pub fn resize(&mut self, rows: u16, cols: u16) {
        let rows = rows.max(1);
        let cols = cols.max(1);
        if rows == self.rows && cols == self.cols {
            return;
        }
        self.rows = rows;
        self.cols = cols;
        self.parser.set_size(rows_nonzero(rows), rows_nonzero(cols));
    }

    /// The underlying screen with the scrollback offset applied. This is
    /// what the renderer draws and what tests inspect.
    pub fn screen(&self) -> &vt100::Screen {
        self.parser.screen()
    }

    /// Number of lines currently held in the scrollback ring.
    pub fn scrollback_len(&self) -> usize {
        self.parser.screen().scrollback_len()
    }

    /// How many rows the view is scrolled back from the live output.
    pub fn scroll_offset(&self) -> usize {
        self.parser.screen().scrollback()
    }

    /// Largest meaningful scrollback offset (one row per stored line).
    pub fn max_scroll_offset(&self) -> usize {
        self.scrollback_len()
    }

    /// Whether the view is showing live output at the bottom.
    pub fn is_at_bottom(&self) -> bool {
        self.scroll_offset() == 0
    }

    /// Whether the alternate screen is active. Scrollback is not available
    /// in that mode, so the UI hides its scrollback indicator.
    pub fn alternate_screen(&self) -> bool {
        self.parser.screen().alternate_screen()
    }

    /// Scroll back by `lines` rows, saturating at the oldest history line.
    pub fn scroll_up(&mut self, lines: usize) {
        let target = self.scroll_offset().saturating_add(lines);
        self.set_scroll_offset(target);
    }

    /// Scroll forward (toward live output) by `lines` rows.
    pub fn scroll_down(&mut self, lines: usize) {
        let target = self.scroll_offset().saturating_sub(lines);
        self.set_scroll_offset(target);
    }

    /// Scroll back one page (a screen height minus one overlapping line).
    pub fn scroll_page_up(&mut self) {
        self.scroll_up(self.page_lines());
    }

    /// Scroll forward one page.
    pub fn scroll_page_down(&mut self) {
        self.scroll_down(self.page_lines());
    }

    /// Jump to the oldest line in the scrollback.
    pub fn scroll_to_top(&mut self) {
        let max = self.max_scroll_offset();
        self.set_scroll_offset(max);
    }

    /// Jump back to the live output.
    pub fn scroll_to_bottom(&mut self) {
        self.set_scroll_offset(0);
    }

    /// Apply an absolute scrollback offset, clamped to the ring length.
    pub fn set_scroll_offset(&mut self, offset: usize) {
        let clamped = offset.min(self.max_scroll_offset());
        self.parser.screen_mut().set_scrollback(clamped);
    }

    /// Total addressable lines: the scrollback history plus the visible screen.
    pub fn total_lines(&self) -> usize {
        self.scrollback_len() + usize::from(self.rows)
    }

    /// The absolute line currently shown at visible row 0.
    pub fn top_line(&self) -> usize {
        self.scrollback_len().saturating_sub(self.scroll_offset())
    }

    /// Run `f` with the view scrolled so that absolute line `line` is visible,
    /// restoring the previous offset afterwards. Returns `None` when `line`
    /// is outside the addressable range.
    fn with_line<R>(&mut self, line: usize, f: impl FnOnce(&vt100::Screen, u16) -> R) -> Option<R> {
        let scrollback = self.scrollback_len();
        let (offset, row) = if line >= scrollback {
            (0usize, line - scrollback)
        } else {
            (scrollback - line, 0usize)
        };
        if row >= usize::from(self.rows) {
            return None;
        }
        let previous = self.scroll_offset();
        self.parser.screen_mut().set_scrollback(offset);
        let result = f(self.parser.screen(), row as u16);
        self.parser.screen_mut().set_scrollback(previous);
        Some(result)
    }

    /// The contents of absolute line `line`, as one string per column. Empty
    /// cells become a single space; wide-character continuations become empty.
    pub fn line_cells(&mut self, line: usize) -> Option<Vec<String>> {
        let cols = self.cols;
        self.with_line(line, |screen, row| {
            (0..cols)
                .map(|col| match screen.cell(row, col) {
                    Some(cell) if cell.is_wide_continuation() => String::new(),
                    Some(cell) if cell.has_contents() => cell.contents().to_owned(),
                    _ => " ".to_owned(),
                })
                .collect()
        })
    }

    /// Whether absolute line `line` continues onto the following line.
    pub fn line_wrapped(&mut self, line: usize) -> bool {
        self.with_line(line, |screen, row| screen.row_wrapped(row)).unwrap_or(false)
    }

    /// Drop the scrollback history while keeping the visible screen.
    ///
    /// `vt100` has no clear-scrollback API, so the visible screen is reproduced
    /// through a fresh parser.
    pub fn clear_scrollback(&mut self) {
        let contents = self.parser.screen().contents_formatted();
        let mut parser =
            vt100::Parser::new(rows_nonzero(self.rows), rows_nonzero(self.cols), SCROLLBACK_LINES);
        parser.process(contents.as_bytes());
        self.parser = parser;
    }

    fn page_lines(&self) -> usize {
        usize::from(self.rows.saturating_sub(1)).max(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn emulator(rows: u16, cols: u16, stream: &str) -> TerminalEmulator {
        let mut emu = TerminalEmulator::new(rows, cols);
        emu.process(stream.as_bytes());
        emu
    }

    fn line(emu: &TerminalEmulator, row: u16) -> String {
        let mut out = String::new();
        for col in 0..emu.cols() {
            if let Some(cell) = emu.screen().cell(row, col) {
                let contents = cell.contents();
                if contents.is_empty() {
                    out.push(' ');
                } else {
                    out.push_str(contents);
                }
            }
        }
        out.trim_end().to_owned()
    }

    #[test]
    fn plain_text_and_cursor_movement() {
        let emu = emulator(4, 20, "hello\r\nworld");
        assert_eq!(line(&emu, 0), "hello");
        assert_eq!(line(&emu, 1), "world");
        assert_eq!(emu.screen().cursor_position(), (1, 5));

        // CUP, CUU, CUD, CUF, CUB.
        let emu = emulator(4, 20, "a\x1b[2;3Hb\x1b[1Ac\x1b[2Bd\x1b[2Ce\x1b[1Df");
        assert_eq!(line(&emu, 0), "a  c");
        assert_eq!(line(&emu, 1), "  b");
        assert_eq!(line(&emu, 2), "    d  f");
        assert_eq!(line(&emu, 3), "");
    }

    #[test]
    fn sgr_attributes_and_colors_are_tracked() {
        let emu = emulator(
            2,
            20,
            "\x1b[1;4;31mred\x1b[0m \x1b[38;5;196mbright\x1b[0m \x1b[38;2;1;2;3mrgb\x1b[0m",
        );
        let red = emu.screen().cell(0, 0).expect("cell");
        assert!(red.bold());
        assert!(red.underline());
        assert_eq!(red.fgcolor(), vt100::Color::Idx(1));
        assert_eq!(red.bgcolor(), vt100::Color::Default);

        let bright = emu.screen().cell(0, 4).expect("cell");
        assert_eq!(bright.fgcolor(), vt100::Color::Idx(196));

        let rgb = emu.screen().cell(0, 11).expect("cell");
        assert_eq!(rgb.fgcolor(), vt100::Color::Rgb(1, 2, 3));

        let emu = emulator(1, 10, "\x1b[7;94;103mX");
        let cell = emu.screen().cell(0, 0).expect("cell");
        assert!(cell.inverse());
        assert_eq!(cell.fgcolor(), vt100::Color::Idx(12));
        assert_eq!(cell.bgcolor(), vt100::Color::Idx(11));
    }

    #[test]
    fn erase_display_and_line() {
        // ED 2 clears the whole screen; EL 2 clears the current line.
        let emu = emulator(3, 10, "abc\r\ndef\r\nghi\x1b[2J");
        assert_eq!(line(&emu, 0), "");
        assert_eq!(line(&emu, 2), "");

        // EL 0 clears from the cursor to the end of the line.
        let emu = emulator(2, 10, "hello\x1b[1;2H\x1b[K\r\nworld");
        assert_eq!(line(&emu, 0), "h");
        assert_eq!(line(&emu, 1), "world");

        // EL 1 clears from the start of the line through the cursor.
        let emu = emulator(2, 10, "hello\x1b[1;3H\x1b[1K");
        assert_eq!(line(&emu, 0), "   lo");

        // EL 2 clears the whole line.
        let emu = emulator(2, 10, "hello\r\nworld\x1b[2;3H\x1b[2K");
        assert_eq!(line(&emu, 0), "hello");
        assert_eq!(line(&emu, 1), "");
    }

    #[test]
    fn alternate_screen_switches_and_restores() {
        let mut emu = emulator(3, 10, "main\r\nscreen");
        assert!(!emu.alternate_screen());
        emu.process(b"\x1b[?1049h\x1b[Halt");
        assert!(emu.alternate_screen());
        assert_eq!(line(&emu, 0), "alt");
        emu.process(b"\x1b[?1049l");
        assert!(!emu.alternate_screen());
        assert_eq!(line(&emu, 0), "main");
        assert_eq!(line(&emu, 1), "screen");
    }

    #[test]
    fn scrollback_ring_is_bounded_and_scrollable() {
        let mut emu = emulator(3, 20, "");
        for i in 0..(SCROLLBACK_LINES + 50) {
            emu.process(format!("line {i}\r\n").as_bytes());
        }
        assert_eq!(emu.scrollback_len(), SCROLLBACK_LINES);
        assert!(emu.is_at_bottom());

        emu.scroll_up(10);
        assert_eq!(emu.scroll_offset(), 10);
        assert!(!emu.is_at_bottom());

        emu.scroll_to_top();
        assert_eq!(emu.scroll_offset(), SCROLLBACK_LINES);
        // The topmost stored line is line 48: lines 0..47 fell out of the ring.
        assert_eq!(emu.scrollback_len(), SCROLLBACK_LINES);
        assert_eq!(line(&emu, 0), "line 48");

        emu.scroll_to_bottom();
        assert_eq!(emu.scroll_offset(), 0);
        assert_eq!(line(&emu, 1), "line 5049");

        emu.scroll_page_up();
        let page = usize::from(emu.rows() - 1);
        assert_eq!(emu.scroll_offset(), page);
        emu.scroll_page_up();
        assert_eq!(emu.scroll_offset(), page * 2);
        emu.scroll_page_down();
        assert_eq!(emu.scroll_offset(), page);

        emu.scroll_up(usize::MAX);
        assert_eq!(emu.scroll_offset(), SCROLLBACK_LINES, "scrolling clamps at the top");
        emu.scroll_down(usize::MAX);
        assert_eq!(emu.scroll_offset(), 0, "scrolling clamps at the bottom");
    }

    #[test]
    fn scroll_regions_keep_prompt_fixed() {
        // Two-line scroll region in the middle of a 5-row screen.
        let mut emu = emulator(5, 20, "");
        emu.process(b"header\r\nl1\r\nl2\r\nl3\r\nfooter");
        emu.process(b"\x1b[2;4r\x1b[4;1Hx\r\ny\r\nz");
        assert_eq!(line(&emu, 0), "header");
        assert_eq!(line(&emu, 4), "footer");
        assert_eq!(line(&emu, 1), "x3");
        assert_eq!(line(&emu, 2), "y");
        assert_eq!(line(&emu, 3), "z");
    }

    #[test]
    fn clear_scrollback_keeps_the_visible_screen() {
        let mut emu = emulator(3, 20, "");
        for i in 0..10 {
            emu.process(format!("row {i}\r\n").as_bytes());
        }
        assert!(emu.scrollback_len() > 0);
        let before = emu.screen().contents();

        emu.clear_scrollback();
        assert_eq!(emu.scrollback_len(), 0);
        assert_eq!(emu.scroll_offset(), 0);
        assert_eq!(emu.screen().contents(), before, "the visible screen is preserved");
    }

    #[test]
    fn total_lines_covers_scrollback_and_screen() {
        let mut emu = emulator(3, 10, "");
        for i in 0..6 {
            emu.process(format!("l{i}\r\n").as_bytes());
        }
        assert!(emu.total_lines() > usize::from(emu.rows()), "history adds lines");
        // Absolute line 0 is the oldest stored line and can be read back.
        assert_eq!(
            emu.line_cells(0).map(|c| c.join("").trim_end().to_owned()).as_deref(),
            Some("l0")
        );
    }

    #[test]
    fn resize_updates_dimensions_and_clamps_scrollback() {
        let mut emu = TerminalEmulator::new(0, 0);
        assert_eq!(emu.dimensions(), (1, 1));
        emu.resize(10, 40);
        assert_eq!(emu.dimensions(), (10, 40));
        // The visible coordinate helper must not panic off-screen.
        assert_eq!(emu.screen().cursor_position(), (0, 0));

        let mut emu = emulator(4, 20, "");
        for i in 0..20 {
            emu.process(format!("row {i}\r\n").as_bytes());
        }
        let before = emu.scrollback_len();
        emu.scroll_up(3);
        assert_eq!(emu.scroll_offset(), 3);
        emu.resize(6, 30);
        assert_eq!(emu.dimensions(), (6, 30));
        assert_eq!(emu.scroll_offset(), 0, "resize returns to live view");
        assert!(emu.scrollback_len() <= before);
        assert_eq!(line(&emu, emu.rows() - 2), "row 19");
    }
}
