//! Terminal rendering and keyboard input for the desktop app.
//!
//! [`show`] lays out the visible `vt100` screen into an egui area as a grid of
//! monospace text runs, paints the cursor and returns the bytes the user typed
//! while the terminal was focused.

use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, Ui};
use zackssh::config::Theme;
use zackssh::term::TerminalEmulator;

use crate::theme::{Palette, ansi};

/// The result of drawing one terminal frame.
pub struct TerminalOutput {
    /// Bytes to forward to the remote shell.
    pub input: Vec<u8>,
    /// A new PTY size `(columns, rows)` when the viewport changed.
    pub resize: Option<(u16, u16)>,
}

/// Draw `emulator` and collect input.
pub fn show(
    ui: &mut Ui,
    emulator: &mut TerminalEmulator,
    theme: &Theme,
    palette: &Palette,
    font: FontId,
    focus_request: bool,
) -> TerminalOutput {
    let ctx = ui.ctx().clone();
    let (cell_w, cell_h) = metrics(ui, &font);
    let available = ui.available_size();
    let cols = ((available.x / cell_w).floor() as i64).clamp(1, i64::from(u16::MAX)) as u16;
    let rows = ((available.y / cell_h).floor() as i64).clamp(1, i64::from(u16::MAX)) as u16;
    let size = egui::vec2(f32::from(cols) * cell_w, f32::from(rows) * cell_h);

    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    if focus_request || response.clicked() {
        response.request_focus();
    }

    let mut resize = None;
    if emulator.dimensions() != (cols, rows) {
        emulator.resize(rows, cols);
        resize = Some((cols, rows));
    }

    // Mouse-wheel scrollback.
    if response.hovered() {
        let delta = ctx.input(|i| i.smooth_scroll_delta.y);
        if delta > 0.5 {
            emulator.scroll_up(3);
        } else if delta < -0.5 {
            emulator.scroll_down(3);
        }
    }

    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::ZERO, palette.term_bg);
    draw_screen(&painter, rect, emulator, theme, palette, &font, cell_w, cell_h, cols, rows);
    draw_cursor(&painter, rect, emulator, palette, &font, cell_w, cell_h, cols, rows);

    if response.has_focus() {
        painter.rect_stroke(
            rect,
            CornerRadius::ZERO,
            Stroke::new(1.0, palette.accent),
            egui::StrokeKind::Inside,
        );
    }

    let input = if response.has_focus() { collect_input(&ctx, emulator) } else { Vec::new() };

    TerminalOutput { input, resize }
}

/// Monospace cell size in points, derived from the current font.
fn metrics(ui: &Ui, font: &FontId) -> (f32, f32) {
    let galley = ui.painter().layout_no_wrap("M".to_owned(), font.clone(), Color32::WHITE);
    let size = galley.size();
    (size.x.max(1.0), size.y.max(1.0))
}

/// A run of cells that share a style.
struct Run {
    start: u16,
    span: u16,
    text: String,
    fg: Color32,
    bg: Color32,
    underline: bool,
    dim: bool,
    active: bool,
}

impl Run {
    fn new() -> Self {
        Self {
            start: 0,
            span: 0,
            text: String::new(),
            fg: Color32::WHITE,
            bg: Color32::TRANSPARENT,
            underline: false,
            dim: false,
            active: false,
        }
    }

    fn reset(&mut self) {
        self.text.clear();
        self.span = 0;
        self.active = false;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_screen(
    painter: &egui::Painter,
    origin: Rect,
    emulator: &TerminalEmulator,
    theme: &Theme,
    palette: &Palette,
    font: &FontId,
    cell_w: f32,
    cell_h: f32,
    cols: u16,
    rows: u16,
) {
    let screen = emulator.screen();
    let mut run = Run::new();
    let mut y = origin.top();

    for row in 0..rows {
        run.reset();
        for col in 0..cols {
            let Some(cell) = screen.cell(row, col) else {
                continue;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            let fg = ansi(theme, cell.fgcolor(), palette.term_fg);
            let bg = ansi(theme, cell.bgcolor(), palette.term_bg);
            let underline = cell.underline();
            let dim = cell.dim();

            let same = run.active
                && run.fg == fg
                && run.bg == bg
                && run.underline == underline
                && run.dim == dim;
            if run.active && !same {
                flush(painter, origin, y, cell_w, cell_h, font, palette.term_bg, &run);
                run.reset();
            }
            if !run.active {
                run.start = col;
                run.fg = fg;
                run.bg = bg;
                run.underline = underline;
                run.dim = dim;
                run.active = true;
            }
            if cell.has_contents() {
                run.text.push_str(cell.contents());
            } else {
                run.text.push(' ');
            }
            run.span += if cell.is_wide() { 2 } else { 1 };
        }
        flush(painter, origin, y, cell_w, cell_h, font, palette.term_bg, &run);
        y += cell_h;
    }
}

#[allow(clippy::too_many_arguments)]
fn flush(
    painter: &egui::Painter,
    origin: Rect,
    y: f32,
    cell_w: f32,
    cell_h: f32,
    font: &FontId,
    default_bg: Color32,
    run: &Run,
) {
    if !run.active || run.text.is_empty() {
        return;
    }
    let x = origin.left() + f32::from(run.start) * cell_w;
    let width = f32::from(run.span) * cell_w;
    let rect = Rect::from_min_size(Pos2::new(x, y), egui::vec2(width, cell_h));

    if run.bg != default_bg {
        painter.rect_filled(rect, CornerRadius::ZERO, run.bg);
    }

    let fg = if run.dim { run.fg.gamma_multiply(0.6) } else { run.fg };
    if !run.text.trim().is_empty() {
        painter.text(Pos2::new(x, y), Align2::LEFT_TOP, &run.text, font.clone(), fg);
    }
    if run.underline {
        let line_y = y + cell_h - 1.0;
        painter.line_segment(
            [Pos2::new(x, line_y), Pos2::new(x + width, line_y)],
            Stroke::new(1.0, fg),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_cursor(
    painter: &egui::Painter,
    origin: Rect,
    emulator: &TerminalEmulator,
    palette: &Palette,
    font: &FontId,
    cell_w: f32,
    cell_h: f32,
    cols: u16,
    rows: u16,
) {
    let screen = emulator.screen();
    if screen.hide_cursor() {
        return;
    }
    let (draw_row, col) = screen.cursor_position();
    let scrollback = u16::try_from(screen.scrollback()).unwrap_or(u16::MAX);
    let row = draw_row.saturating_add(scrollback);
    if row >= rows || col >= cols {
        return;
    }

    let x = origin.left() + f32::from(col) * cell_w;
    let y = origin.top() + f32::from(row) * cell_h;
    let rect = Rect::from_min_size(Pos2::new(x, y), egui::vec2(cell_w, cell_h));
    painter.rect_filled(rect, CornerRadius::ZERO, palette.cursor);
    if let Some(cell) = screen.cell(row, col)
        && cell.has_contents()
    {
        painter.text(
            Pos2::new(x, y),
            Align2::LEFT_TOP,
            cell.contents(),
            font.clone(),
            palette.term_bg,
        );
    }
}

/// Drain key/text/paste events and encode them for the remote PTY.
fn collect_input(ctx: &egui::Context, emulator: &mut TerminalEmulator) -> Vec<u8> {
    let events = ctx.input_mut(|input| {
        let mut taken = Vec::new();
        input.events.retain(|event| match event {
            egui::Event::Text(_) | egui::Event::Paste(_) | egui::Event::Key { .. } => {
                taken.push(event.clone());
                false
            }
            _ => true,
        });
        taken
    });

    let mut bytes = Vec::new();
    for event in events {
        match event {
            egui::Event::Text(text) | egui::Event::Paste(text) => {
                bytes.extend_from_slice(text.as_bytes());
            }
            egui::Event::Key { key, pressed: true, modifiers, .. } => {
                if let Some(seq) = encode_key(key, modifiers) {
                    bytes.extend_from_slice(&seq);
                }
            }
            _ => {}
        }
    }
    if !bytes.is_empty() {
        emulator.scroll_to_bottom();
    }
    bytes
}

/// Encode a key press as the escape sequence a terminal expects, or `None` for
/// plain printable keys (those arrive as [`egui::Event::Text`]).
pub fn encode_key(key: egui::Key, modifiers: egui::Modifiers) -> Option<Vec<u8>> {
    use egui::Key;
    let ctrl = modifiers.ctrl || modifiers.command;
    let shift = modifiers.shift;
    let alt = modifiers.alt;

    let mut seq: Vec<u8> = match key {
        Key::Enter => b"\r".to_vec(),
        Key::Tab => {
            if shift {
                b"\x1b[Z".to_vec()
            } else {
                b"\t".to_vec()
            }
        }
        Key::Backspace => vec![0x7f],
        Key::Escape => vec![0x1b],
        Key::ArrowUp => b"\x1b[A".to_vec(),
        Key::ArrowDown => b"\x1b[B".to_vec(),
        Key::ArrowRight => b"\x1b[C".to_vec(),
        Key::ArrowLeft => b"\x1b[D".to_vec(),
        Key::Home => b"\x1b[H".to_vec(),
        Key::End => b"\x1b[F".to_vec(),
        Key::Insert => b"\x1b[2~".to_vec(),
        Key::Delete => b"\x1b[3~".to_vec(),
        Key::PageUp => b"\x1b[5~".to_vec(),
        Key::PageDown => b"\x1b[6~".to_vec(),
        Key::F1 => b"\x1bOP".to_vec(),
        Key::F2 => b"\x1bOQ".to_vec(),
        Key::F3 => b"\x1bOR".to_vec(),
        Key::F4 => b"\x1bOS".to_vec(),
        Key::F5 => b"\x1b[15~".to_vec(),
        Key::F6 => b"\x1b[17~".to_vec(),
        Key::F7 => b"\x1b[18~".to_vec(),
        Key::F8 => b"\x1b[19~".to_vec(),
        Key::F9 => b"\x1b[20~".to_vec(),
        Key::F10 => b"\x1b[21~".to_vec(),
        Key::F11 => b"\x1b[23~".to_vec(),
        Key::F12 => b"\x1b[24~".to_vec(),
        Key::Space if ctrl => vec![0x00],
        _ if ctrl => vec![control_byte(key)?],
        _ => return None,
    };
    if alt {
        seq.insert(0, 0x1b);
    }
    Some(seq)
}

/// The control byte for `Ctrl` + a key, e.g. `Ctrl+C` -> `0x03`.
fn control_byte(key: egui::Key) -> Option<u8> {
    use egui::Key;
    let value = match key {
        Key::A => 0x01,
        Key::B => 0x02,
        Key::C => 0x03,
        Key::D => 0x04,
        Key::E => 0x05,
        Key::F => 0x06,
        Key::G => 0x07,
        Key::H => 0x08,
        Key::I => 0x09,
        Key::J => 0x0a,
        Key::K => 0x0b,
        Key::L => 0x0c,
        Key::M => 0x0d,
        Key::N => 0x0e,
        Key::O => 0x0f,
        Key::P => 0x10,
        Key::Q => 0x11,
        Key::R => 0x12,
        Key::S => 0x13,
        Key::T => 0x14,
        Key::U => 0x15,
        Key::V => 0x16,
        Key::W => 0x17,
        Key::X => 0x18,
        Key::Y => 0x19,
        Key::Z => 0x1a,
        Key::OpenBracket => 0x1b,
        Key::Backslash => 0x1c,
        Key::CloseBracket => 0x1d,
        _ => return None,
    };
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_letters_map_to_control_bytes() {
        let none = egui::Modifiers::CTRL;
        assert_eq!(encode_key(egui::Key::C, none), Some(vec![0x03]));
        assert_eq!(encode_key(egui::Key::D, none), Some(vec![0x04]));
    }

    #[test]
    fn special_keys_have_escape_sequences() {
        assert_eq!(encode_key(egui::Key::Enter, egui::Modifiers::NONE), Some(b"\r".to_vec()));
        assert_eq!(encode_key(egui::Key::ArrowUp, egui::Modifiers::NONE), Some(b"\x1b[A".to_vec()));
        assert_eq!(encode_key(egui::Key::Backspace, egui::Modifiers::NONE), Some(vec![0x7f]));
    }

    #[test]
    fn plain_letters_are_left_to_text_events() {
        assert_eq!(encode_key(egui::Key::A, egui::Modifiers::NONE), None);
    }

    #[test]
    fn alt_prefixes_escape() {
        let alt = egui::Modifiers::ALT;
        assert_eq!(encode_key(egui::Key::Enter, alt), Some(b"\x1b\r".to_vec()));
    }
}
