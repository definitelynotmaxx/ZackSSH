//! UI rendering: host list, terminal view, status bar and modal dialogs.
//!
//! Everything is painted directly into the ratatui [`Buffer`] with a handful
//! of small text helpers ([`draw_str`], [`draw_right`], [`wrap_text`], …).
//! Each frame resolves the active theme once and passes it down; all chrome
//! colors come from `theme.ui`, terminal content colors from the terminal
//! palette in [`crate::term::renderer`].

pub mod dialogs;
pub mod hostlist;
pub mod statusbar;
pub mod terminal;

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier, Style};
use unicode_width::UnicodeWidthChar;

use crate::app::{App, MessageKind, Mode};
use crate::config::UiTheme;
use crate::term::renderer::fill_style;

/// Paint the whole frame for `app`.
pub fn draw(frame: &mut Frame<'_>, app: &mut App) {
    let area = frame.area();
    let theme = app.theme().clone();

    {
        let buf = frame.buffer_mut();
        let base = Style::default().fg(theme.ui.fg).bg(theme.ui.bg);
        fill_style(area, buf, base);
        match app.mode {
            Mode::HostList => hostlist::render(area, buf, app, &theme),
            Mode::Terminal => terminal::render(area, buf, app, &theme),
        }
    }

    // The overlay is cloned so the dialogs can read `app` immutably while
    // painting into the frame buffer.
    if let Some(overlay) = app.overlay.clone() {
        let buf = frame.buffer_mut();
        dialogs::render(area, buf, app, &theme, &overlay);
    }
}

/// Color used for each status message kind.
pub(crate) fn message_color(ui: &UiTheme, kind: MessageKind) -> Color {
    match kind {
        MessageKind::Info => ui.accent,
        MessageKind::Success => ui.success,
        MessageKind::Warning => ui.warning,
        MessageKind::Error => ui.error,
    }
}

fn clean_char(ch: char) -> char {
    if ch.is_control() { ' ' } else { ch }
}

/// Display width of single-line text (control characters count as one space).
pub(crate) fn display_width(text: &str) -> usize {
    text.chars()
        .map(|ch| if ch.is_control() { 1 } else { UnicodeWidthChar::width(ch).unwrap_or(0) })
        .sum()
}

/// Truncate `text` to at most `max_width` display columns. Control characters
/// are replaced with spaces, and truncated text ends with an ellipsis.
pub(crate) fn truncate_to_width(text: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    let cleaned: String = text.chars().map(clean_char).collect();
    if display_width(&cleaned) <= max_width {
        return cleaned;
    }
    let budget = max_width.saturating_sub(1);
    let mut out = String::new();
    let mut used = 0usize;
    for ch in cleaned.chars() {
        let w = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + w > budget {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push('…');
    out
}

/// Truncate `text` from the left so the tail fits in `max_width` columns,
/// prefixing an ellipsis when anything was cut. Used for focused text fields
/// so the caret at the end of the value stays visible.
pub(crate) fn tail_to_width(text: &str, max_width: usize) -> String {
    let cleaned: String = text.chars().map(clean_char).collect();
    if display_width(&cleaned) <= max_width {
        return cleaned;
    }
    if max_width <= 1 {
        return if max_width == 0 { String::new() } else { "…".to_owned() };
    }
    let budget = max_width - 1;
    let mut kept: Vec<char> = Vec::new();
    let mut used = 0usize;
    for ch in cleaned.chars().rev() {
        let w = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + w > budget {
            break;
        }
        kept.push(ch);
        used += w;
    }
    let mut out = String::from("…");
    out.extend(kept.iter().rev());
    out
}

/// Draw `text` at `(x, y)`, clipped to `max_width` columns and to the buffer.
/// Returns the number of columns the drawn text occupies.
pub(crate) fn draw_str(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    max_width: u16,
    text: &str,
    style: Style,
) -> u16 {
    if max_width == 0 {
        return 0;
    }
    let area = *buf.area();
    let right = area.x.saturating_add(area.width);
    let bottom = area.y.saturating_add(area.height);
    if x < area.x || x >= right || y < area.y || y >= bottom {
        return 0;
    }
    let avail = max_width.min(right - x);
    let clipped = truncate_to_width(text, usize::from(avail));
    let width = u16::try_from(display_width(&clipped)).unwrap_or(u16::MAX).min(avail);
    if width == 0 {
        return 0;
    }
    buf.set_stringn(x, y, &clipped, usize::from(avail), style);
    width
}

/// Draw `text` right-aligned within `[x, x + width)` on row `y`.
pub(crate) fn draw_right(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    width: u16,
    text: &str,
    style: Style,
) -> u16 {
    if width == 0 {
        return 0;
    }
    let clipped = truncate_to_width(text, usize::from(width));
    let w = u16::try_from(display_width(&clipped)).unwrap_or(u16::MAX).min(width);
    if w == 0 {
        return 0;
    }
    let start = x.saturating_add(width.saturating_sub(w));
    draw_str(buf, start, y, w, &clipped, style)
}

/// Draw `text` horizontally centered within `[x, x + width)` on row `y`.
pub(crate) fn draw_centered(
    buf: &mut Buffer,
    x: u16,
    width: u16,
    y: u16,
    text: &str,
    style: Style,
) -> u16 {
    if width == 0 {
        return 0;
    }
    let clipped = truncate_to_width(text, usize::from(width));
    let w = u16::try_from(display_width(&clipped)).unwrap_or(u16::MAX).min(width);
    if w == 0 {
        return 0;
    }
    let start = x.saturating_add(width.saturating_sub(w) / 2);
    draw_str(buf, start, y, w, &clipped, style)
}

/// Draw a text segment at `*x` inside a shrinking budget. Advances `*x` and
/// decreases `*remaining` by the columns used.
pub(crate) fn draw_segment(
    buf: &mut Buffer,
    x: &mut u16,
    remaining: &mut u16,
    y: u16,
    text: &str,
    style: Style,
) -> u16 {
    if *remaining == 0 || text.is_empty() {
        return 0;
    }
    let used = draw_str(buf, *x, y, *remaining, text, style);
    *x = (*x).saturating_add(used);
    *remaining = remaining.saturating_sub(used);
    used
}

/// Draw wrapped text starting at `(x, y)` inside `width` columns, showing at
/// most `max_lines` lines. Returns the number of lines drawn.
pub(crate) fn draw_text_block(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    width: u16,
    max_lines: usize,
    text: &str,
    style: Style,
) -> usize {
    if width == 0 || max_lines == 0 {
        return 0;
    }
    let lines = wrap_text(text, usize::from(width));
    let mut drawn = 0usize;
    for (i, line) in lines.into_iter().take(max_lines).enumerate() {
        let offset = u16::try_from(i).unwrap_or(u16::MAX);
        let row = y.saturating_add(offset);
        draw_str(buf, x, row, width, &line, style);
        drawn += 1;
    }
    drawn
}

/// Word-wrap `text` to `max_width` columns. Explicit newlines start new
/// lines, leading indentation of each source line is kept (including on
/// wrapped continuation lines when there is enough room), and words longer
/// than the line are hard-broken.
pub(crate) fn wrap_text(text: &str, max_width: usize) -> Vec<String> {
    let width = max_width.max(1);
    let mut out = Vec::new();
    for raw in text.split('\n') {
        let cleaned: String =
            raw.chars().map(|ch| if ch == '\t' { ' ' } else { clean_char(ch) }).collect();
        let trimmed = cleaned.trim_end();
        if trimmed.trim().is_empty() {
            out.push(String::new());
            continue;
        }
        let indent_len = trimmed.chars().take_while(|&ch| ch == ' ').count();
        let indent: String = trimmed.chars().take(indent_len).collect();
        let (first_prefix, cont_prefix) = if indent_len + 10 <= width {
            (indent.clone(), indent)
        } else {
            (String::new(), String::new())
        };
        let mut line = first_prefix;
        let mut line_width = display_width(&line);
        let mut has_word = false;
        for word in trimmed.split_whitespace() {
            push_wrapped_word(
                word,
                width,
                &cont_prefix,
                &mut line,
                &mut line_width,
                &mut has_word,
                &mut out,
            );
        }
        out.push(line);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

fn push_wrapped_word(
    word: &str,
    width: usize,
    prefix: &str,
    line: &mut String,
    line_width: &mut usize,
    has_word: &mut bool,
    out: &mut Vec<String>,
) {
    let word_width = display_width(word);
    let prefix_width = display_width(prefix);
    if *has_word {
        if *line_width + 1 + word_width <= width {
            line.push(' ');
            line.push_str(word);
            *line_width += 1 + word_width;
            return;
        }
        out.push(std::mem::take(line));
        *line = prefix.to_owned();
        *line_width = prefix_width;
        *has_word = false;
    }
    if word_width <= width.saturating_sub(*line_width) {
        line.push_str(word);
        *line_width += word_width;
        *has_word = true;
        return;
    }
    // The word does not fit on a fresh line: hard-break it by character.
    for ch in word.chars() {
        let ch_width = UnicodeWidthChar::width(ch).unwrap_or(0);
        if *line_width + ch_width > width && (*has_word || *line_width > prefix_width) {
            out.push(std::mem::take(line));
            *line = prefix.to_owned();
            *line_width = prefix_width;
            *has_word = false;
        }
        line.push(ch);
        *line_width += ch_width;
        *has_word = true;
    }
}

/// Style for a base panel background.
pub(crate) fn base_style(ui: &UiTheme) -> Style {
    Style::default().fg(ui.fg).bg(ui.bg)
}

/// Bold modifier convenience.
pub(crate) fn bold(style: Style) -> Style {
    style.add_modifier(Modifier::BOLD)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_width_handles_ascii_wide_and_control_chars() {
        assert_eq!(display_width(""), 0);
        assert_eq!(display_width("abc"), 3);
        assert_eq!(display_width("a界b"), 4);
        assert_eq!(display_width("界界"), 4);
        assert_eq!(display_width("█"), 1);
        assert_eq!(display_width("★"), 1);
        assert_eq!(display_width("\t"), 1, "control characters count as one column");
    }

    #[test]
    fn truncate_to_width_adds_ellipsis_and_replaces_controls() {
        assert_eq!(truncate_to_width("hello", 10), "hello");
        assert_eq!(truncate_to_width("hello", 5), "hello");
        assert_eq!(truncate_to_width("hello", 4), "hel…");
        assert_eq!(truncate_to_width("hello", 2), "h…");
        assert_eq!(truncate_to_width("hello", 1), "…");
        assert_eq!(truncate_to_width("hello", 0), "");
        assert_eq!(truncate_to_width("a\tb", 10), "a b");
        assert_eq!(truncate_to_width("a\nb", 10), "a b");
        // Wide characters are only kept when they fit entirely.
        assert_eq!(truncate_to_width("界界界", 5), "界界…");
        assert_eq!(truncate_to_width("界界界", 4), "界…");
        assert_eq!(truncate_to_width("界界界", 2), "…");
        assert!(display_width(&truncate_to_width("界界界", 4)) <= 4);
    }

    #[test]
    fn tail_to_width_keeps_the_end_visible() {
        assert_eq!(tail_to_width("hello", 10), "hello");
        assert_eq!(tail_to_width("hello", 5), "hello");
        assert_eq!(tail_to_width("hello", 4), "…llo");
        assert_eq!(tail_to_width("hello", 3), "…lo");
        assert_eq!(tail_to_width("hello", 2), "…o");
        assert_eq!(tail_to_width("hello", 1), "…");
        assert_eq!(tail_to_width("hello", 0), "");
        assert_eq!(tail_to_width("ab\tcd", 10), "ab cd");
        assert_eq!(tail_to_width("a界b", 4), "a界b");
        assert_eq!(tail_to_width("a界b", 3), "…b");
        assert!(display_width(&tail_to_width("a界b", 3)) <= 3);
        // The caret after a truncated value still fits in the budget.
        for width in 1..12 {
            assert!(display_width(&tail_to_width("~/.ssh/id_ed25519", width)) <= width);
        }
    }

    #[test]
    fn wrap_text_wraps_words_indentation_and_long_tokens() {
        assert_eq!(wrap_text("hello world", 20), vec!["hello world"]);
        assert_eq!(wrap_text("hello world", 11), vec!["hello world"]);
        assert_eq!(wrap_text("hello world", 8), vec!["hello", "world"]);
        assert_eq!(wrap_text("a b c d", 3), vec!["a b", "c d"]);
        assert_eq!(wrap_text("", 10), vec![""]);
        assert_eq!(wrap_text("a\n\nb", 10), vec!["a", "", "b"]);
        assert_eq!(wrap_text("a\tb", 10), vec!["a b"]);
        assert_eq!(wrap_text("a  b   c", 10), vec!["a b c"]);
    }

    #[test]
    fn wrap_text_preserves_indentation_when_wide_enough() {
        assert_eq!(
            wrap_text("  indented line that wraps", 12),
            vec!["  indented", "  line that", "  wraps"]
        );
        // Too narrow for the indent: it is dropped and long words hard-break.
        assert_eq!(wrap_text("  indented", 6), vec!["indent", "ed"]);
        assert_eq!(wrap_text("abcdefgh", 3), vec!["abc", "def", "gh"]);
        assert_eq!(wrap_text("ab", 0), vec!["a", "b"]);
        assert_eq!(wrap_text("界界界界界", 4), vec!["界界", "界界", "界"]);
    }
}
