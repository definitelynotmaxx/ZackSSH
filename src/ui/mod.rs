//! UI rendering: host list, terminal view, status bar and modal dialogs.
//!
//! Everything is painted directly into the ratatui [`Buffer`] with a handful
//! of small text helpers ([`draw_str`], [`draw_right`], [`wrap_text`], …).
//! Each frame resolves the active theme once and passes it down; all chrome
//! colors come from `theme.ui`, terminal content colors from the terminal
//! palette in [`crate::term::renderer`].

pub mod dashboard;
pub mod dialogs;
pub mod hostlist;
pub mod layout;
pub mod sidebar;
pub mod statusbar;
pub mod tabbar;
pub mod terminal;

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use unicode_width::UnicodeWidthChar;

use crate::app::{App, MessageKind, Mode};
use crate::config::{Theme, UiTheme};
use crate::term::renderer::fill_style;

/// Paint the whole frame for `app`.
///
/// Wide terminals get the Termius-style shell (sidebar, tab bar, dashboard or
/// terminal, status bar); narrower ones fall back to the compact full-width
/// views. Overlays are painted on top after dimming the backdrop.
pub fn draw(frame: &mut Frame<'_>, app: &mut App) {
    let area = frame.area();
    let theme = app.theme().clone();

    {
        let buf = frame.buffer_mut();
        let base = Style::default().fg(theme.ui.fg).bg(theme.ui.bg);
        fill_style(area, buf, base);
        if layout::is_wide(area.width) {
            render_wide(area, buf, app, &theme);
        } else {
            match app.mode {
                Mode::HostList => hostlist::render(area, buf, app, &theme),
                Mode::Terminal => terminal::render(area, buf, app, &theme),
            }
        }
    }

    // The overlay is cloned so the dialogs can read `app` immutably while
    // painting into the frame buffer.
    if let Some(overlay) = app.overlay.clone() {
        let buf = frame.buffer_mut();
        dim_backdrop(area, buf);
        dialogs::render(area, buf, app, &theme, &overlay);
    }
}

/// Wide layout: sidebar + divider on the left, tab bar, content and status
/// bar on the right.
fn render_wide(area: Rect, buf: &mut Buffer, app: &App, theme: &Theme) {
    let regions = layout::wide_layout(area);
    let connected = app.terminal.as_ref().map(|view| view.config.name.as_str());
    sidebar::render(regions.sidebar, regions.divider, buf, app, theme, connected);
    tabbar::render(regions.tab_bar, buf, app, theme);
    match app.mode {
        Mode::HostList => dashboard::render(regions.content, buf, app, theme),
        Mode::Terminal => match app.terminal.as_ref() {
            Some(view) => {
                terminal::render_content(regions.content, buf, app, view, theme);
                statusbar::render(regions.status_bar, buf, app, view, theme, true);
            }
            None => fill_style(regions.content, buf, base_style(&theme.ui)),
        },
    }
}

/// Dim everything painted so far (the scrim behind a modal dialog).
fn dim_backdrop(area: Rect, buf: &mut Buffer) {
    let right = area.x.saturating_add(area.width);
    let bottom = area.y.saturating_add(area.height);
    for y in area.y..bottom {
        for x in area.x..right {
            if let Some(cell) = buf.cell_mut((x, y)) {
                cell.modifier |= Modifier::DIM;
            }
        }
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

// ----- derived colors and avatar helpers -----------------------------------

/// Linear blend of two colors (`t = 0` is `a`, `t = 1` is `b`). Colors that
/// are not RGB (not produced by the theme parser) are returned unchanged.
pub(crate) fn mix(a: Color, b: Color, t: f32) -> Color {
    match (a, b) {
        (Color::Rgb(ar, ag, ab), Color::Rgb(br, bg, bb)) => {
            let t = t.clamp(0.0, 1.0);
            let channel = |x: u8, y: u8| -> u8 {
                let value = f32::from(x) + (f32::from(y) - f32::from(x)) * t;
                (value.round() as i32).clamp(0, 255) as u8
            };
            Color::Rgb(channel(ar, br), channel(ag, bg), channel(ab, bb))
        }
        _ => a,
    }
}

/// Mix `color` toward black.
pub(crate) fn darken(color: Color, amount: f32) -> Color {
    mix(color, Color::Rgb(0, 0, 0), amount)
}

/// Mix `color` toward white.
pub(crate) fn lighten(color: Color, amount: f32) -> Color {
    mix(color, Color::Rgb(255, 255, 255), amount)
}

/// Sidebar background (darker than the page).
pub(crate) fn sidebar_bg(ui: &UiTheme) -> Color {
    darken(ui.bg, 0.30)
}

/// Tab-bar / chrome background (slightly darker than the page).
pub(crate) fn chrome_bg(ui: &UiTheme) -> Color {
    darken(ui.bg, 0.18)
}

/// Raised card / panel background.
pub(crate) fn panel_bg(ui: &UiTheme) -> Color {
    lighten(ui.bg, 0.05)
}

/// Dialog surface background.
pub(crate) fn dialog_bg(ui: &UiTheme) -> Color {
    lighten(ui.bg, 0.035)
}

/// Text-field background inside the sidebar.
pub(crate) fn input_bg(ui: &UiTheme) -> Color {
    lighten(sidebar_bg(ui), 0.09)
}

/// Selected-row background on a given surface: the surface tinted with accent.
pub(crate) fn tint(base: Color, accent: Color, amount: f32) -> Color {
    mix(base, accent, amount)
}

/// Deterministic accent color for a host avatar, picked from the theme.
pub(crate) fn avatar_color(theme: &Theme, seed: &str) -> Color {
    let ui = &theme.ui;
    let palette = &theme.palette;
    let options = [
        ui.accent,
        ui.success,
        ui.warning,
        ui.error,
        palette.get(4).copied().unwrap_or(ui.accent),
        palette.get(5).copied().unwrap_or(ui.accent),
        palette.get(6).copied().unwrap_or(ui.accent),
        palette.get(3).copied().unwrap_or(ui.accent),
        palette.get(2).copied().unwrap_or(ui.accent),
        palette.get(12).copied().unwrap_or(ui.accent),
        palette.get(13).copied().unwrap_or(ui.accent),
    ];
    let mut hash: u32 = 2_166_136_261;
    for byte in seed.bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(16_777_619);
    }
    options[(hash as usize) % options.len()]
}

/// Readable foreground color on top of an avatar tile.
pub(crate) fn avatar_fg(bg: Color, theme: &Theme) -> Color {
    match bg {
        Color::Rgb(r, g, b) => {
            let luminance =
                (0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b)) / 255.0;
            if luminance > 0.6 { darken(theme.ui.bg, 0.55) } else { Color::Rgb(255, 255, 255) }
        }
        _ => theme.ui.bg,
    }
}

/// One or two uppercase initials for a host avatar (e.g. `prod-web-1` → `PW`).
pub(crate) fn initials(name: &str) -> String {
    let mut out = String::new();
    for word in name.split(|c: char| !c.is_alphanumeric()) {
        if let Some(ch) = word.chars().next() {
            out.extend(ch.to_uppercase());
            if out.chars().count() >= 2 {
                break;
            }
        }
    }
    if out.is_empty()
        && let Some(ch) = name.chars().find(|c| c.is_alphanumeric())
    {
        out.extend(ch.to_uppercase());
    }
    out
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

    #[test]
    fn colors_blend_and_initials_are_derived() {
        let black = Color::Rgb(0, 0, 0);
        let white = Color::Rgb(255, 255, 255);
        assert_eq!(mix(black, white, 0.0), black);
        assert_eq!(mix(black, white, 1.0), white);
        assert_eq!(mix(black, white, 0.5), Color::Rgb(128, 128, 128));
        assert_eq!(mix(black, white, 5.0), white, "t is clamped");
        assert_eq!(mix(Color::Reset, white, 0.5), Color::Reset, "non-RGB passes through");
        assert_eq!(darken(white, 1.0), black);
        assert_eq!(lighten(black, 1.0), white);

        let theme = crate::config::ThemeStore::builtin().resolve(None).clone();
        let ui = &theme.ui;
        assert_eq!(sidebar_bg(ui), darken(ui.bg, 0.30));
        let a = avatar_color(&theme, "prod-web-1");
        assert_eq!(a, avatar_color(&theme, "prod-web-1"), "avatar colors are deterministic");
        assert!(matches!(a, Color::Rgb(..)));
        assert_ne!(avatar_fg(a, &theme), a);

        assert_eq!(initials("prod-web-1"), "PW");
        assert_eq!(initials("homelab"), "H");
        assert_eq!(initials("nas"), "N");
        assert_eq!(initials(""), "");
        assert_eq!(initials("---"), "");
    }

    #[test]
    fn ui_glyphs_are_single_column() {
        // Layout math assumes every decorative glyph used by the chrome is
        // exactly one column wide.
        for glyph in ["◆", "★", "●", "▌", "│", "─", "╭", "╮", "╰", "╯", "▏", "…", "·", "↑", "↓"]
        {
            assert_eq!(display_width(glyph), 1, "glyph {glyph:?} must be one column");
        }
    }
}
