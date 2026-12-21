//! Terminal rendering, text selection, clipboard and the quick-access toolbar
//! for the desktop app.
//!
//! [`show`] lays out the toolbar above the visible `vt100` screen, paints the
//! grid (with selection and search highlights), handles mouse selection and
//! returns the bytes the user typed while the terminal was focused.
//!
//! Copy/paste is read from raw input events rather than egui's `TextEdit`
//! handling, so the exact combinations required by the spec behave the same on
//! every platform:
//!
//! | Combination | Behaviour |
//! |---|---|
//! | `Ctrl+C` with a selection | copy the selection, send nothing |
//! | `Ctrl+C` without a selection | no-op (no `SIGINT`) |
//! | `Ctrl+Shift+C` | always copy the selection |
//! | `Ctrl+V` / `Ctrl+Shift+V` | paste (bracketed when the remote asked) |

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Layout, Pos2, Rect, RichText, Sense,
    Stroke, Ui,
};
use zackssh::action::Action;
use zackssh::config::{MAX_TERMINAL_FONT_SIZE, MIN_TERMINAL_FONT_SIZE, Theme};
use zackssh::macros::{KeyCode, KeyEvent, KeyModifiers, MacroEngine};
use zackssh::term::{
    Match, Position, Selection, TerminalEmulator, all_text, find_all, line_selection,
    prepare_paste, selection_text, word_selection,
};

use crate::theme::{self, Palette, ansi};
use crate::widgets::{self, ButtonStyle, Icon};

/// The result of drawing one terminal frame.
#[derive(Default)]
pub struct TerminalOutput {
    /// Bytes to forward to the remote shell.
    pub input: Vec<u8>,
    /// A new PTY size `(columns, rows)` when the viewport changed.
    pub resize: Option<(u16, u16)>,
    /// Whether the terminal currently has keyboard focus.
    pub focused: bool,
    /// A new font size the user picked from the toolbar.
    pub font_changed: Option<f32>,
    /// The user asked to disconnect the session.
    pub disconnect: bool,
    /// The user asked to reconnect the session.
    pub reconnect: bool,
}

/// The subset of the system clipboard the terminal needs.
///
/// Abstracting it keeps the copy/paste logic testable without touching the real
/// clipboard.
pub trait ClipboardAccess {
    /// Read the clipboard's text, if any.
    fn get_text(&mut self) -> Option<String>;
    /// Replace the clipboard's text.
    fn set_text(&mut self, text: &str);
}

/// The real system clipboard, created lazily on first use.
#[derive(Default)]
pub struct SystemClipboard {
    inner: Option<arboard::Clipboard>,
    unavailable: bool,
}

impl SystemClipboard {
    /// Create an uninitialised clipboard handle.
    pub fn new() -> Self {
        Self::default()
    }

    fn ensure(&mut self) -> Option<&mut arboard::Clipboard> {
        if self.inner.is_none() && !self.unavailable {
            match arboard::Clipboard::new() {
                Ok(clipboard) => self.inner = Some(clipboard),
                Err(_) => self.unavailable = true,
            }
        }
        self.inner.as_mut()
    }
}

impl ClipboardAccess for SystemClipboard {
    fn get_text(&mut self) -> Option<String> {
        self.ensure()?.get_text().ok()
    }

    fn set_text(&mut self, text: &str) {
        if let Some(clipboard) = self.ensure() {
            let _ = clipboard.set_text(text.to_owned());
        }
    }
}

/// Geometry of the last painted grid, used to turn pointer positions into
/// cells.
#[derive(Clone, Copy)]
struct GridGeom {
    rect: Rect,
    cell_w: f32,
    cell_h: f32,
    cols: u16,
    rows: u16,
    top_line: usize,
}

/// The search bar's state.
#[derive(Default)]
struct SearchState {
    open: bool,
    query: String,
    matches: Vec<Match>,
    current: usize,
    /// The query changed and matches must be recomputed.
    dirty: bool,
    /// The text field should grab focus on the next frame.
    focus: bool,
}

/// Persistent per-session terminal UI state.
pub struct TerminalState {
    /// Live terminal font size in points.
    pub font_size: f32,
    selection: Option<Selection>,
    dragging: bool,
    search: SearchState,
}

impl TerminalState {
    /// Create state with the given starting font size.
    pub fn new(font_size: f32) -> Self {
        Self { font_size, selection: None, dragging: false, search: SearchState::default() }
    }

    /// The bytes the "Send Break" action sends: exactly `0x03` (`ETX`), no
    /// matter what is selected.
    pub fn break_bytes(&self) -> Vec<u8> {
        vec![0x03]
    }

    /// Copy the current selection; returns whether anything was copied.
    fn copy_selection(
        &self,
        emulator: &mut TerminalEmulator,
        clipboard: &mut dyn ClipboardAccess,
    ) -> bool {
        let Some(selection) = self.selection else {
            return false;
        };
        if selection.is_empty() {
            return false;
        }
        let text = selection_text(emulator, &selection);
        if text.is_empty() {
            return false;
        }
        clipboard.set_text(&text);
        true
    }

    /// The bytes to send for a paste, or `None` when the clipboard is empty.
    fn paste(
        &self,
        emulator: &mut TerminalEmulator,
        clipboard: &mut dyn ClipboardAccess,
    ) -> Option<Vec<u8>> {
        let text = clipboard.get_text()?;
        if text.is_empty() {
            return None;
        }
        Some(prepare_paste(&text, emulator.bracketed_paste()))
    }
}

/// Draw the toolbar and terminal grid, collect input and clipboard actions.
#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut Ui,
    state: &mut TerminalState,
    emulator: &mut TerminalEmulator,
    theme: &Theme,
    palette: &Palette,
    focus_request: bool,
    macros: &MacroEngine,
    clipboard: &mut dyn ClipboardAccess,
) -> TerminalOutput {
    let mut output = TerminalOutput::default();

    let actions = terminal_toolbar(ui, state, palette, true);
    if actions.paste
        && let Some(bytes) = state.paste(emulator, clipboard)
    {
        output.input.extend_from_slice(&bytes);
    }
    if actions.copy_all {
        let text = all_text(emulator);
        if !text.is_empty() {
            clipboard.set_text(&text);
        }
    }
    if actions.clear_scrollback {
        emulator.clear_scrollback();
        state.selection = None;
    }
    if actions.send_break {
        output.input.extend_from_slice(&state.break_bytes());
    }
    if actions.toggle_search {
        state.search.open = !state.search.open;
        if state.search.open {
            state.search.focus = true;
            state.search.dirty = true;
        }
    }
    if actions.font_delta != 0.0 {
        let new_size = (state.font_size + actions.font_delta)
            .clamp(MIN_TERMINAL_FONT_SIZE, MAX_TERMINAL_FONT_SIZE);
        if (new_size - state.font_size).abs() > f32::EPSILON {
            state.font_size = new_size;
            output.font_changed = Some(new_size);
        }
    }
    output.disconnect = actions.disconnect;
    output.reconnect = actions.reconnect;

    if state.search.open {
        ui.add_space(4.0);
        search_bar(ui, state, emulator, palette);
        ui.add_space(4.0);
    }

    let font = FontId::monospace(state.font_size);
    let (cell_w, cell_h) = metrics(ui, &font);
    let available = ui.available_size();
    let cols = ((available.x / cell_w).floor() as i64).clamp(1, i64::from(u16::MAX)) as u16;
    let rows = ((available.y / cell_h).floor() as i64).clamp(1, i64::from(u16::MAX)) as u16;
    let size = egui::vec2(f32::from(cols) * cell_w, f32::from(rows) * cell_h);

    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    if focus_request || response.clicked() {
        response.request_focus();
    }

    if emulator.dimensions() != (cols, rows) {
        emulator.resize(rows, cols);
        output.resize = Some((cols, rows));
    }

    // Mouse-wheel scrollback.
    if response.hovered() {
        let delta = ui.ctx().input(|i| i.smooth_scroll_delta.y);
        if delta > 0.5 {
            emulator.scroll_up(3);
        } else if delta < -0.5 {
            emulator.scroll_down(3);
        }
    }

    let mut geom = GridGeom { rect, cell_w, cell_h, cols, rows, top_line: emulator.top_line() };

    let pointer =
        response.interact_pointer_pos().or_else(|| ui.ctx().input(|i| i.pointer.latest_pos()));

    if response.drag_started()
        && let Some(pos) = pointer
    {
        let cell = position_at(&geom, pos);
        state.selection = Some(Selection::new(cell, cell));
        state.dragging = true;
    }

    if state.dragging
        && response.dragged()
        && let Some(pos) = pointer
    {
        // Auto-scroll while the pointer is held past the top or bottom.
        if pos.y < rect.top() {
            emulator.scroll_up(1);
        } else if pos.y > rect.bottom() {
            emulator.scroll_down(1);
        }
        geom.top_line = emulator.top_line();
        let cell = position_at(&geom, pos);
        if let Some(selection) = state.selection.as_mut() {
            selection.cursor = cell;
        }
    }

    if response.drag_stopped() {
        state.dragging = false;
    }

    if response.triple_clicked() {
        if let Some(pos) = pointer {
            let cell = position_at(&geom, pos);
            state.selection = Some(line_selection(emulator, cell.line));
        }
    } else if response.double_clicked() {
        if let Some(pos) = pointer {
            let cell = position_at(&geom, pos);
            state.selection = Some(word_selection(emulator, cell));
        }
    } else if response.clicked() && !state.dragging {
        state.selection = None;
    }

    let highlights = RowHighlights::build(&state.search, geom.top_line, rows);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::ZERO, palette.term_bg);
    draw_screen(
        &painter,
        rect,
        emulator,
        theme,
        palette,
        &font,
        cell_w,
        cell_h,
        cols,
        rows,
        geom.top_line,
        state.selection.as_ref(),
        &highlights,
    );
    draw_cursor(&painter, rect, emulator, palette, &font, cell_w, cell_h, cols, rows);

    if response.has_focus() {
        output.input.extend(collect_input(ui.ctx(), emulator, state, clipboard, macros));
    }
    if !output.input.is_empty() {
        emulator.scroll_to_bottom();
    }
    output.focused = response.has_focus();
    output
}

/// Actions produced by the toolbar for the caller to apply.
#[derive(Default)]
struct ToolbarActions {
    paste: bool,
    copy_all: bool,
    clear_scrollback: bool,
    send_break: bool,
    toggle_search: bool,
    font_delta: f32,
    disconnect: bool,
    reconnect: bool,
}

/// The quick-access button strip drawn above the terminal grid.
///
/// Kept separate from the grid rendering so it can be tested and extended
/// independently (session logging, SFTP shortcuts, …).
fn terminal_toolbar(
    ui: &mut Ui,
    state: &mut TerminalState,
    palette: &Palette,
    connected: bool,
) -> ToolbarActions {
    let mut actions = ToolbarActions::default();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if widgets::icon_button_tip(ui, Icon::Paste, "Paste (Ctrl+V)", ButtonStyle::Ghost, palette)
            .clicked()
        {
            actions.paste = true;
        }
        if widgets::icon_button_tip(
            ui,
            Icon::Copy,
            "Copy entire terminal",
            ButtonStyle::Ghost,
            palette,
        )
        .clicked()
        {
            actions.copy_all = true;
        }
        if widgets::icon_button_tip(
            ui,
            Icon::Eraser,
            "Clear scrollback",
            ButtonStyle::Ghost,
            palette,
        )
        .clicked()
        {
            actions.clear_scrollback = true;
        }
        if widgets::icon_button_tip(
            ui,
            Icon::Bolt,
            "Send Break (interrupt)",
            ButtonStyle::Ghost,
            palette,
        )
        .clicked()
        {
            actions.send_break = true;
        }
        if widgets::icon_button_tip(ui, Icon::Search, "Find", ButtonStyle::Ghost, palette).clicked()
        {
            actions.toggle_search = true;
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let (icon, tip) =
                if connected { (Icon::Plug, "Disconnect") } else { (Icon::Plug, "Reconnect") };
            let response = widgets::icon_button_tip(ui, icon, tip, ButtonStyle::Ghost, palette);
            if response.clicked() {
                if connected {
                    actions.disconnect = true;
                } else {
                    actions.reconnect = true;
                }
            }
            ui.add_space(6.0);
            if widgets::icon_button_tip(ui, Icon::Plus, "Larger font", ButtonStyle::Ghost, palette)
                .clicked()
            {
                actions.font_delta = 1.0;
            }
            if widgets::icon_button_tip(
                ui,
                Icon::Minus,
                "Smaller font",
                ButtonStyle::Ghost,
                palette,
            )
            .clicked()
            {
                actions.font_delta = -1.0;
            }
        });
    });
    let _ = state;
    actions
}

/// The search field, its navigation buttons and the match counter.
fn search_bar(
    ui: &mut Ui,
    state: &mut TerminalState,
    emulator: &mut TerminalEmulator,
    palette: &Palette,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let response =
            widgets::text_edit(ui, &mut state.search.query, "Find in terminal…", palette);
        if state.search.focus {
            response.request_focus();
            state.search.focus = false;
        }
        if response.changed() {
            state.search.dirty = true;
        }

        let total = state.search.matches.len();
        let label = if total == 0 {
            "0/0".to_owned()
        } else {
            format!("{}/{}", state.search.current + 1, total)
        };
        ui.label(RichText::new(label).font(theme::mono(11.5)).color(palette.dim));

        if widgets::icon_button_tip(
            ui,
            Icon::ChevronUp,
            "Previous match",
            ButtonStyle::Ghost,
            palette,
        )
        .clicked()
        {
            search_step(state, emulator, -1);
        }
        if widgets::icon_button_tip(
            ui,
            Icon::ChevronDown,
            "Next match",
            ButtonStyle::Ghost,
            palette,
        )
        .clicked()
        {
            search_step(state, emulator, 1);
        }
        if widgets::icon_button_tip(ui, Icon::Close, "Close search", ButtonStyle::Ghost, palette)
            .clicked()
        {
            state.search.open = false;
            state.selection = None;
        }

        if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            let step = if ui.input(|i| i.modifiers.shift) { -1 } else { 1 };
            search_step(state, emulator, step);
        }
    });

    if state.search.dirty {
        state.search.matches = find_all(emulator, &state.search.query);
        state.search.current = 0;
        state.search.dirty = false;
        scroll_to_match(emulator, &state.search);
    }
}

/// Move the current search hit by `delta`, wrapping around.
fn search_step(state: &mut TerminalState, emulator: &mut TerminalEmulator, delta: isize) {
    let total = state.search.matches.len();
    if total == 0 {
        return;
    }
    let total_i = total as isize;
    let next = (state.search.current as isize + delta).rem_euclid(total_i);
    state.search.current = next as usize;
    scroll_to_match(emulator, &state.search);
}

/// Scroll so the current hit is visible.
fn scroll_to_match(emulator: &mut TerminalEmulator, search: &SearchState) {
    let Some(hit) = search.matches.get(search.current) else {
        return;
    };
    let offset = emulator.scrollback_len().saturating_sub(hit.line);
    emulator.set_scroll_offset(offset);
}

/// Per-visible-row search highlight spans.
struct RowHighlights {
    /// One entry per visible row: `(start, end_exclusive, is_current)`.
    rows: Vec<Vec<(u16, u16, bool)>>,
}

impl RowHighlights {
    fn build(search: &SearchState, top_line: usize, rows: u16) -> Self {
        let mut out = vec![Vec::new(); usize::from(rows)];
        if search.matches.is_empty() {
            return Self { rows: out };
        }
        for (index, hit) in search.matches.iter().enumerate() {
            if hit.line < top_line {
                continue;
            }
            let row = hit.line - top_line;
            if row >= out.len() {
                continue;
            }
            let current = index == search.current;
            out[row].push((hit.start, hit.start.saturating_add(hit.len), current));
        }
        Self { rows: out }
    }

    /// Whether column `col` of visible `row` is highlighted, and whether it is
    /// the current hit.
    fn span_at(&self, row: u16, col: u16) -> Option<bool> {
        let spans = self.rows.get(usize::from(row))?;
        spans
            .iter()
            .find(|(start, end, _)| col >= *start && col < *end)
            .map(|(_, _, current)| *current)
    }
}

/// Convert a pointer position into an absolute-line cell.
fn position_at(geom: &GridGeom, pos: Pos2) -> Position {
    let col = ((pos.x - geom.rect.left()) / geom.cell_w).floor();
    let row = ((pos.y - geom.rect.top()) / geom.cell_h).floor();
    let col = col.clamp(0.0, f32::from(geom.cols.saturating_sub(1))) as u16;
    let row = row.clamp(0.0, f32::from(geom.rows.saturating_sub(1))) as u16;
    Position::new(geom.top_line + usize::from(row), col)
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
    top_line: usize,
    selection: Option<&Selection>,
    highlights: &RowHighlights,
) {
    let screen = emulator.screen();
    let mut run = Run::new();
    let mut y = origin.top();

    for row in 0..rows {
        run.reset();
        let abs_line = top_line + usize::from(row);
        for col in 0..cols {
            let Some(cell) = screen.cell(row, col) else {
                continue;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            let mut fg = ansi(theme, cell.fgcolor(), palette.term_fg);
            let mut bg = ansi(theme, cell.bgcolor(), palette.term_bg);
            let underline = cell.underline();
            let dim = cell.dim();

            let selected = selection.is_some_and(|sel| sel.contains(abs_line, col));
            if selected {
                std::mem::swap(&mut fg, &mut bg);
            } else {
                match highlights.span_at(row, col) {
                    Some(true) => {
                        fg = palette.term_bg;
                        bg = palette.accent;
                    }
                    Some(false) => bg = palette.accent_soft,
                    None => {}
                }
            }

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

/// Drain key/text/copy/paste events and encode them for the remote PTY.
fn collect_input(
    ctx: &egui::Context,
    emulator: &mut TerminalEmulator,
    state: &mut TerminalState,
    clipboard: &mut dyn ClipboardAccess,
    macros: &MacroEngine,
) -> Vec<u8> {
    let events = ctx.input_mut(|input| {
        let mut taken = Vec::new();
        input.events.retain(|event| match event {
            egui::Event::Text(_)
            | egui::Event::Paste(_)
            | egui::Event::Copy
            | egui::Event::Key { .. } => {
                taken.push(event.clone());
                false
            }
            _ => true,
        });
        taken
    });
    process_events(events, emulator, state, clipboard, macros)
}

/// Turn a batch of input events into remote bytes and clipboard actions.
///
/// Separated from [`collect_input`] so the behaviour can be unit-tested with
/// constructed events.
fn process_events(
    events: Vec<egui::Event>,
    emulator: &mut TerminalEmulator,
    state: &mut TerminalState,
    clipboard: &mut dyn ClipboardAccess,
    macros: &MacroEngine,
) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut swallow_text: Option<char> = None;

    for event in events {
        match event {
            egui::Event::Text(text) => {
                if let Some(expected) = swallow_text.take()
                    && text.chars().count() == 1
                    && text.chars().next().is_some_and(|c| c.to_ascii_lowercase() == expected)
                {
                    continue;
                }
                bytes.extend_from_slice(text.as_bytes());
            }
            egui::Event::Paste(text) => {
                swallow_text = None;
                bytes.extend_from_slice(&prepare_paste(&text, emulator.bracketed_paste()));
            }
            egui::Event::Copy => {
                swallow_text = None;
                state.copy_selection(emulator, clipboard);
            }
            egui::Event::Key { key, pressed: true, modifiers, .. } => {
                swallow_text = None;
                if modifiers.ctrl || modifiers.command {
                    match key {
                        // Copy is a no-op when nothing is selected; never emit ETX.
                        egui::Key::C => {
                            state.copy_selection(emulator, clipboard);
                            continue;
                        }
                        egui::Key::V => {
                            if let Some(pasted) = state.paste(emulator, clipboard) {
                                bytes.extend_from_slice(&pasted);
                            }
                            continue;
                        }
                        _ => {}
                    }
                }
                if let Some(macro_event) = macro_event(key, modifiers)
                    && let Some(actions) = macros.resolve(&macro_event)
                {
                    for action in actions {
                        if let Action::Send { text, newline } = action {
                            bytes.extend_from_slice(text.as_bytes());
                            if *newline {
                                bytes.push(b'\r');
                            }
                        }
                    }
                    if !modifiers.ctrl
                        && !modifiers.alt
                        && !modifiers.command
                        && let Some(ch) = printable_key(key)
                    {
                        swallow_text = Some(ch.to_ascii_lowercase());
                    } else {
                        swallow_text = None;
                    }
                    continue;
                }
                if let Some(seq) = encode_key(key, modifiers) {
                    bytes.extend_from_slice(&seq);
                }
            }
            _ => {}
        }
    }
    bytes
}

/// Single printable character produced by a key name, used to swallow the
/// matching text event when a macro intercepts a printable key.
fn printable_key(key: egui::Key) -> Option<char> {
    let mut chars = key.name().chars();
    match (chars.next(), chars.next()) {
        (Some(ch), None) if ch.is_ascii_alphanumeric() => Some(ch),
        _ => None,
    }
}

/// Translate an egui key press into the crossterm event shape used by
/// `macros.toml` key chords.
fn macro_event(key: egui::Key, modifiers: egui::Modifiers) -> Option<KeyEvent> {
    let name = key.name();
    let code = match name {
        "Down" => KeyCode::Down,
        "Left" => KeyCode::Left,
        "Right" => KeyCode::Right,
        "Up" => KeyCode::Up,
        "Escape" => KeyCode::Esc,
        "Tab" => KeyCode::Tab,
        "Backspace" => KeyCode::Backspace,
        "Enter" => KeyCode::Enter,
        "Insert" => KeyCode::Insert,
        "Delete" => KeyCode::Delete,
        "Home" => KeyCode::Home,
        "End" => KeyCode::End,
        "PageUp" => KeyCode::PageUp,
        "PageDown" => KeyCode::PageDown,
        "Space" => KeyCode::Char(' '),
        "Minus" => KeyCode::Char('-'),
        "Period" => KeyCode::Char('.'),
        "Plus" => KeyCode::Char('+'),
        "Equals" => KeyCode::Char('='),
        "Semicolon" => KeyCode::Char(';'),
        "Backslash" => KeyCode::Char('\\'),
        "Slash" => KeyCode::Char('/'),
        "Pipe" => KeyCode::Char('|'),
        "Questionmark" => KeyCode::Char('?'),
        "Exclamationmark" => KeyCode::Char('!'),
        "OpenBracket" => KeyCode::Char('['),
        "CloseBracket" => KeyCode::Char(']'),
        "Backtick" => KeyCode::Char('`'),
        "Quote" => KeyCode::Char('\''),
        "Comma" => KeyCode::Char(','),
        "Colon" => KeyCode::Char(':'),
        "OpenCurlyBracket" => KeyCode::Char('{'),
        "CloseCurlyBracket" => KeyCode::Char('}'),
        other => {
            if let Some(digits) = other.strip_prefix('F')
                && let Ok(number) = digits.parse::<u8>()
                && (1..=12).contains(&number)
            {
                KeyCode::F(number)
            } else {
                let mut chars = other.chars();
                match (chars.next(), chars.next()) {
                    (Some(ch), None) if ch.is_ascii_alphanumeric() => {
                        KeyCode::Char(ch.to_ascii_lowercase())
                    }
                    _ => return None,
                }
            }
        }
    };

    let mut mods = KeyModifiers::empty();
    if modifiers.ctrl {
        mods.insert(KeyModifiers::CONTROL);
    }
    if modifiers.alt {
        mods.insert(KeyModifiers::ALT);
    }
    if modifiers.shift {
        mods.insert(KeyModifiers::SHIFT);
    }
    if modifiers.command && !modifiers.ctrl {
        mods.insert(KeyModifiers::SUPER);
    }
    Some(KeyEvent::new(code, mods))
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

    /// An in-memory clipboard for tests.
    #[derive(Default)]
    struct TestClipboard {
        text: Option<String>,
        writes: usize,
    }

    impl ClipboardAccess for TestClipboard {
        fn get_text(&mut self) -> Option<String> {
            self.text.clone()
        }
        fn set_text(&mut self, text: &str) {
            self.text = Some(text.to_owned());
            self.writes += 1;
        }
    }

    fn key_event(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    fn emulator_with(rows: u16, cols: u16, text: &str) -> TerminalEmulator {
        let mut emu = TerminalEmulator::new(rows, cols);
        emu.process(text.as_bytes());
        emu
    }

    fn select_first_line(state: &mut TerminalState, emu: &mut TerminalEmulator) {
        state.selection = Some(Selection::new(Position::new(0, 0), Position::new(0, 20)));
        let _ = emu;
    }

    #[test]
    fn ctrl_c_with_selection_copies_and_sends_nothing() {
        let mut emu = emulator_with(4, 20, "hello world\r\n");
        let mut state = TerminalState::new(14.0);
        select_first_line(&mut state, &mut emu);
        let mut clipboard = TestClipboard::default();
        let macros = MacroEngine::default();

        let bytes =
            process_events(vec![egui::Event::Copy], &mut emu, &mut state, &mut clipboard, &macros);
        assert!(bytes.is_empty(), "nothing may be sent on copy");
        assert_eq!(clipboard.text.as_deref(), Some("hello world"));
        assert_eq!(clipboard.writes, 1);

        // The Key-based form behaves identically.
        let mut clipboard = TestClipboard::default();
        let bytes = process_events(
            vec![key_event(egui::Key::C, egui::Modifiers::CTRL)],
            &mut emu,
            &mut state,
            &mut clipboard,
            &macros,
        );
        assert!(bytes.is_empty());
        assert_eq!(clipboard.text.as_deref(), Some("hello world"));
    }

    #[test]
    fn ctrl_c_without_selection_is_a_pure_noop() {
        let mut emu = emulator_with(4, 20, "hello\r\n");
        let mut state = TerminalState::new(14.0);
        let mut clipboard = TestClipboard::default();
        let macros = MacroEngine::default();

        let bytes = process_events(
            vec![egui::Event::Copy, key_event(egui::Key::C, egui::Modifiers::CTRL)],
            &mut emu,
            &mut state,
            &mut clipboard,
            &macros,
        );
        assert!(bytes.is_empty(), "Ctrl+C must never emit ETX (0x03)");
        assert_eq!(clipboard.writes, 0);
    }

    #[test]
    fn ctrl_shift_c_copies_regardless_of_focus() {
        let mut emu = emulator_with(4, 20, "abc def\r\n");
        let mut state = TerminalState::new(14.0);
        state.selection = Some(Selection::new(Position::new(0, 0), Position::new(0, 6)));
        let mut clipboard = TestClipboard::default();
        let macros = MacroEngine::default();

        let mut modifiers = egui::Modifiers::CTRL;
        modifiers.shift = true;
        let bytes = process_events(
            vec![key_event(egui::Key::C, modifiers)],
            &mut emu,
            &mut state,
            &mut clipboard,
            &macros,
        );
        assert!(bytes.is_empty());
        assert_eq!(clipboard.text.as_deref(), Some("abc def"));
    }

    #[test]
    fn ctrl_v_pastes_clipboard_without_bracketed_wrapping() {
        let mut emu = emulator_with(4, 20, "");
        let mut state = TerminalState::new(14.0);
        let mut clipboard = TestClipboard { text: Some("hi\r\nthere".to_owned()), writes: 0 };
        let macros = MacroEngine::default();

        let bytes = process_events(
            vec![key_event(egui::Key::V, egui::Modifiers::CTRL)],
            &mut emu,
            &mut state,
            &mut clipboard,
            &macros,
        );
        assert_eq!(bytes, b"hi\nthere".to_vec(), "newlines normalise, no wrapper");
    }

    #[test]
    fn ctrl_v_wraps_when_bracketed_paste_is_active() {
        let mut emu = emulator_with(4, 20, "");
        emu.process(b"\x1b[?2004h");
        let mut state = TerminalState::new(14.0);
        let mut clipboard = TestClipboard { text: Some("x".to_owned()), writes: 0 };
        let macros = MacroEngine::default();

        let bytes = process_events(
            vec![key_event(egui::Key::V, egui::Modifiers::CTRL)],
            &mut emu,
            &mut state,
            &mut clipboard,
            &macros,
        );
        assert_eq!(bytes, b"\x1b[200~x\x1b[201~".to_vec());
    }

    #[test]
    fn empty_clipboard_paste_is_ignored() {
        let mut emu = emulator_with(4, 20, "");
        let mut state = TerminalState::new(14.0);
        let mut clipboard = TestClipboard::default();
        let macros = MacroEngine::default();

        let bytes = process_events(
            vec![key_event(egui::Key::V, egui::Modifiers::CTRL)],
            &mut emu,
            &mut state,
            &mut clipboard,
            &macros,
        );
        assert!(bytes.is_empty());
    }

    #[test]
    fn break_sends_exactly_etx_with_or_without_selection() {
        let state = TerminalState::new(14.0);
        assert_eq!(state.break_bytes(), vec![0x03]);

        let mut selected = TerminalState::new(14.0);
        selected.selection = Some(Selection::new(Position::new(0, 0), Position::new(0, 5)));
        assert_eq!(selected.break_bytes(), vec![0x03]);
    }

    #[test]
    fn plain_letters_still_reach_the_shell() {
        let mut emu = emulator_with(4, 20, "");
        let mut state = TerminalState::new(14.0);
        let mut clipboard = TestClipboard::default();
        let macros = MacroEngine::default();

        let bytes = process_events(
            vec![egui::Event::Text("a".to_owned())],
            &mut emu,
            &mut state,
            &mut clipboard,
            &macros,
        );
        assert_eq!(bytes, b"a".to_vec());
    }

    #[test]
    fn ctrl_letters_other_than_c_and_v_still_encode() {
        let none = egui::Modifiers::CTRL;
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
