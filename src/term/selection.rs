//! Text selection, word/line selection and search over the terminal grid and
//! its scrollback.
//!
//! A [`Position`] addresses a cell by an *absolute line number* — `0` is the
//! oldest line still held in the scrollback ring — plus a column. Absolute
//! lines let a selection span the scrollback boundary without caring which
//! rows happen to be visible, and they survive scrolling while the selection is
//! being dragged.
//!
//! The helpers here operate on a [`TerminalEmulator`] so they can read any
//! line, visible or in the scrollback.

use super::emulator::TerminalEmulator;

/// A single cell addressed by absolute line and column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position {
    /// Absolute line number (`0` = oldest line still in the ring).
    pub line: usize,
    /// Column within the line.
    pub col: u16,
}

impl Position {
    /// Build a position.
    pub fn new(line: usize, col: u16) -> Self {
        Self { line, col }
    }
}

/// A linear selection from `anchor` to `cursor`; both cells are inclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    /// Where the drag started.
    pub anchor: Position,
    /// Where the drag currently is.
    pub cursor: Position,
}

impl Selection {
    /// Build a selection.
    pub fn new(anchor: Position, cursor: Position) -> Self {
        Self { anchor, cursor }
    }

    /// The earlier end of the selection.
    pub fn start(&self) -> Position {
        self.anchor.min(self.cursor)
    }

    /// The later end of the selection.
    pub fn end(&self) -> Position {
        self.anchor.max(self.cursor)
    }

    /// Whether the two endpoints coincide (nothing meaningful is selected).
    pub fn is_empty(&self) -> bool {
        self.anchor == self.cursor
    }

    /// Whether the cell at `(line, col)` falls inside the selection.
    pub fn contains(&self, line: usize, col: u16) -> bool {
        let position = Position::new(line, col);
        self.start() <= position && position <= self.end()
    }
}

/// One search hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Match {
    /// Absolute line the hit starts on.
    pub line: usize,
    /// First column of the hit.
    pub start: u16,
    /// Number of columns the hit spans.
    pub len: u16,
}

/// Append the cells of `cells[first..=last]` to `out`, trimming trailing
/// whitespace that belongs to this line only.
fn push_cells(out: &mut String, cells: &[String], first: u16, last: u16) {
    let start = usize::from(first).min(cells.len());
    let end = (usize::from(last) + 1).min(cells.len());
    if start >= end {
        return;
    }
    let before = out.len();
    for cell in &cells[start..end] {
        out.push_str(cell);
    }
    let trimmed = out[before..].trim_end();
    out.truncate(before + trimmed.len());
}

/// The text covered by `selection`, joining wrapped lines without a newline.
pub fn selection_text(emulator: &mut TerminalEmulator, selection: &Selection) -> String {
    let start = selection.start();
    let end = selection.end();
    let cols = emulator.cols();
    let mut out = String::new();
    for line in start.line..=end.line {
        let Some(cells) = emulator.line_cells(line) else {
            continue;
        };
        let first = if line == start.line { start.col } else { 0 };
        let last = if line == end.line { end.col } else { cols.saturating_sub(1) };
        push_cells(&mut out, &cells, first, last);
        if line != end.line && !emulator.line_wrapped(line) {
            out.push('\n');
        }
    }
    out
}

/// The entire buffer — scrollback plus visible screen — as text.
///
/// Trailing blank lines are removed and wrapped lines are joined seamlessly,
/// matching the copy rules for a normal selection.
pub fn all_text(emulator: &mut TerminalEmulator) -> String {
    let cols = emulator.cols();
    let total = emulator.total_lines();
    let mut out = String::with_capacity(total.saturating_mul(usize::from(cols) + 1));
    for line in 0..total {
        let Some(cells) = emulator.line_cells(line) else {
            continue;
        };
        push_cells(&mut out, &cells, 0, cols.saturating_sub(1));
        if line + 1 < total && !emulator.line_wrapped(line) {
            out.push('\n');
        }
    }
    while out.ends_with('\n') {
        out.pop();
    }
    out
}

/// A word character for the purpose of double-click selection.
fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

/// The characters of one line together with the column each came from.
fn line_chars(emulator: &mut TerminalEmulator, line: usize) -> (Vec<char>, Vec<u16>) {
    let Some(cells) = emulator.line_cells(line) else {
        return (Vec::new(), Vec::new());
    };
    let mut chars = Vec::new();
    let mut columns = Vec::new();
    for (col, cell) in cells.iter().enumerate() {
        for ch in cell.chars() {
            chars.push(ch);
            columns.push(col as u16);
        }
    }
    (chars, columns)
}

/// Select the word under `pos`; a double-click on punctuation or whitespace
/// selects the whole run of non-word characters instead.
pub fn word_selection(emulator: &mut TerminalEmulator, pos: Position) -> Selection {
    let (chars, columns) = line_chars(emulator, pos.line);
    if chars.is_empty() {
        return Selection::new(pos, pos);
    }
    let index = columns.iter().rposition(|&col| col <= pos.col).unwrap_or(0);
    let word = is_word_char(chars[index]);

    let mut low = index;
    while low > 0 && is_word_char(chars[low - 1]) == word {
        low -= 1;
    }
    let mut high = index;
    while high + 1 < chars.len() && is_word_char(chars[high + 1]) == word {
        high += 1;
    }
    Selection::new(Position::new(pos.line, columns[low]), Position::new(pos.line, columns[high]))
}

/// Select the whole of absolute line `line`.
pub fn line_selection(emulator: &TerminalEmulator, line: usize) -> Selection {
    let last = emulator.cols().saturating_sub(1);
    Selection::new(Position::new(line, 0), Position::new(line, last))
}

/// Fold a character to a single lowercase character for case-insensitive
/// search; characters whose lowercase form is multi-character keep their first
/// mapping.
fn fold(ch: char) -> char {
    ch.to_lowercase().next().unwrap_or(ch)
}

/// Find every case-insensitive occurrence of `needle` in the whole buffer.
///
/// Hits are returned top to bottom, left to right.
pub fn find_all(emulator: &mut TerminalEmulator, needle: &str) -> Vec<Match> {
    let mut hits = Vec::new();
    let needle: Vec<char> = needle.chars().map(fold).collect();
    if needle.is_empty() {
        return hits;
    }
    let total = emulator.total_lines();
    for line in 0..total {
        let (chars, columns) = line_chars(emulator, line);
        if chars.len() < needle.len() {
            continue;
        }
        let folded: Vec<char> = chars.iter().copied().map(fold).collect();
        for start in 0..=(folded.len() - needle.len()) {
            if folded[start..start + needle.len()] == needle[..] {
                let first = columns[start];
                let last = columns[start + needle.len() - 1];
                hits.push(Match { line, start: first, len: last - first + 1 });
            }
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn emulator(rows: u16, cols: u16, stream: &str) -> TerminalEmulator {
        let mut emu = TerminalEmulator::new(rows, cols);
        emu.process(stream.as_bytes());
        emu
    }

    #[test]
    fn selection_across_scrollback_boundary_joins_correctly() {
        // Two rows, so every new line pushes the previous ones to scrollback.
        let mut emu = emulator(2, 10, "");
        for i in 0..6 {
            emu.process(format!("line{i}\r\n").as_bytes());
        }
        assert!(emu.scrollback_len() >= 3, "history must have accumulated");

        // Select from the oldest visible line's first column down to the last
        // line's end. The whole buffer is 6 lines of "lineN" (5 chars each).
        let start = Position::new(0, 0);
        let end = Position::new(emu.total_lines() - 1, 9);
        let text = selection_text(&mut emu, &Selection::new(start, end));
        assert_eq!(text.trim_end(), "line0\nline1\nline2\nline3\nline4\nline5");
    }

    #[test]
    fn wrapped_lines_are_joined_without_a_newline() {
        // A 4-column screen: "abcdefgh" wraps into "abcd" + "efgh".
        let mut emu = emulator(4, 4, "");
        emu.process(b"abcdefgh");
        assert!(emu.line_wrapped(0), "the first physical line must be wrapped");
        let selection = Selection::new(Position::new(0, 0), Position::new(1, 3));
        assert_eq!(selection_text(&mut emu, &selection), "abcdefgh");
    }

    #[test]
    fn non_wrapped_lines_keep_a_newline() {
        let mut emu = emulator(4, 10, "");
        emu.process(b"abc\r\ndef");
        let selection = Selection::new(Position::new(0, 0), Position::new(1, 9));
        assert_eq!(selection_text(&mut emu, &selection), "abc\ndef");
    }

    #[test]
    fn word_selection_selects_the_word_under_the_pointer() {
        let mut emu = emulator(2, 20, "");
        emu.process(b"hello world");
        let selection = word_selection(&mut emu, Position::new(0, 7));
        assert_eq!(selection.start().col, 6);
        assert_eq!(selection.end().col, 10);
        assert_eq!(selection_text(&mut emu, &selection), "world");

        // Double-clicking whitespace selects the whitespace run.
        let selection = word_selection(&mut emu, Position::new(0, 5));
        assert_eq!(selection_text(&mut emu, &selection), "");
    }

    #[test]
    fn line_selection_covers_the_line() {
        let mut emu = emulator(2, 10, "");
        emu.process(b"row");
        let selection = line_selection(&emu, 0);
        assert_eq!(selection_text(&mut emu, &selection), "row");
    }

    #[test]
    fn find_all_is_case_insensitive() {
        let mut emu = emulator(3, 20, "");
        emu.process(b"Foo bar foo\nbarfoo");
        let hits = find_all(&mut emu, "foo");
        assert_eq!(hits.len(), 3);
        assert_eq!(hits[0], Match { line: 0, start: 0, len: 3 });
        assert_eq!(hits[1], Match { line: 0, start: 8, len: 3 });
        assert_eq!(hits[2].line, 1);
    }

    #[test]
    fn all_text_includes_scrollback_and_trims_blank_tail() {
        let mut emu = emulator(2, 10, "");
        for i in 0..5 {
            emu.process(format!("l{i}\r\n").as_bytes());
        }
        let text = all_text(&mut emu);
        assert!(text.starts_with("l0\nl1"), "{text:?}");
        assert!(text.contains("l4"), "{text:?}");
        assert!(!text.ends_with('\n'));
    }
}
