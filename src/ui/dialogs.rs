//! Modal dialogs: help, host editor, delete confirmation, auth prompts and
//! the session-ended screen. Dialogs are drawn with ratatui's [`Block`] for
//! the frame and direct text drawing for the content.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::{Block, BorderType, Widget};

use crate::app::{App, AuthPromptState, EditField, HostEditState, Overlay, SessionEndedState};
use crate::config::Theme;
use crate::ssh::AuthPromptKind;
use crate::term::renderer::fill_style;

use super::{bold, dialog_bg, display_width, draw_str, tail_to_width, wrap_text};

const LABEL_WIDTH: u16 = 11;

/// Render `overlay` centered over `area`.
pub(crate) fn render(area: Rect, buf: &mut Buffer, app: &App, theme: &Theme, overlay: &Overlay) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    match overlay {
        Overlay::Help => render_help(area, buf, app, theme),
        Overlay::HostEdit(edit) => render_host_edit(area, buf, theme, edit),
        Overlay::ConfirmDelete { name } => render_confirm_delete(area, buf, theme, name),
        Overlay::AuthPrompt(prompt) => render_auth_prompt(area, buf, theme, prompt),
        Overlay::SessionEnded(state) => render_session_ended(area, buf, theme, state),
    }
}

// ----- geometry and shared helpers -----------------------------------------

fn max_box_width(area: Rect) -> u16 {
    let cap = if area.width > 4 { area.width - 4 } else { area.width };
    cap.max(1)
}

fn max_box_height(area: Rect) -> u16 {
    let cap = if area.height > 2 { area.height - 2 } else { area.height };
    cap.max(1)
}

fn box_width(area: Rect, desired: u16) -> u16 {
    desired.min(max_box_width(area)).max(1)
}

fn centered_rect(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    let x = area.x + (area.width - width) / 2;
    let y = area.y + (area.height - height) / 2;
    Rect::new(x, y, width, height)
}

/// Draw the bordered dialog box and return its inner area.
fn draw_box(
    area: Rect,
    buf: &mut Buffer,
    theme: &Theme,
    desired_width: u16,
    desired_height: u16,
    title: &str,
) -> Rect {
    let ui = &theme.ui;
    let surface = dialog_bg(ui);
    let width = box_width(area, desired_width);
    let height = desired_height.min(max_box_height(area)).max(1);
    let rect = centered_rect(area, width, height);
    let base = Style::default().fg(ui.fg).bg(surface);
    fill_style(rect, buf, base);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .title(format!(" {title} "))
        .title_style(bold(Style::default().fg(ui.accent).bg(surface)))
        .border_style(Style::default().fg(ui.border).bg(surface))
        .style(base);
    let inner = block.inner(rect);
    block.render(rect, buf);
    inner
}

/// A pre-styled, pre-wrapped dialog text row.
struct TextRow {
    text: String,
    color: Color,
    bold: bool,
}

impl TextRow {
    fn new(text: impl Into<String>, color: Color, bold: bool) -> Self {
        Self { text: text.into(), color, bold }
    }
}

fn draw_rows(buf: &mut Buffer, inner: Rect, theme: &Theme, rows: &[TextRow]) {
    for (index, row) in rows.iter().enumerate() {
        let Ok(offset) = u16::try_from(index) else {
            break;
        };
        if offset >= inner.height {
            break;
        }
        let mut style = Style::default().fg(row.color).bg(dialog_bg(&theme.ui));
        if row.bold {
            style = style.add_modifier(Modifier::BOLD);
        }
        draw_str(buf, inner.x, inner.y + offset, inner.width, &row.text, style);
    }
}

fn desired_height(rows: usize) -> u16 {
    u16::try_from(rows).unwrap_or(u16::MAX).saturating_add(2)
}

// ----- help ----------------------------------------------------------------

enum HelpKind {
    Heading,
    Text,
    Dim,
}

fn help_line(kind: HelpKind, text: impl Into<String>) -> (HelpKind, String) {
    (kind, text.into())
}

fn help_content(app: &App) -> Vec<(HelpKind, String)> {
    let mut lines = vec![
        help_line(HelpKind::Heading, "Host list"),
        help_line(HelpKind::Text, "  / search · ↑/↓/PgUp/PgDn/Home/End move · Enter connect"),
        help_line(HelpKind::Text, "  n new · e edit · d delete · f favorite · ? help"),
        help_line(
            HelpKind::Text,
            "  Alt+T cycle theme · Alt+C host list · Alt+Q quit · Ctrl+C quit",
        ),
        help_line(HelpKind::Heading, "Terminal"),
        help_line(HelpKind::Text, "  Keys are forwarded to the shell, including Ctrl+S / Ctrl+Q."),
        help_line(HelpKind::Text, "  Macros run before forwarding:"),
    ];
    if app.macros.is_empty() {
        lines.push(help_line(HelpKind::Dim, "    (no macros configured)"));
    } else {
        for binding in app.macros.bindings() {
            lines.push(help_line(
                HelpKind::Dim,
                format!("    {}  {}", binding.chord, binding.label),
            ));
        }
    }
    lines.extend([
        help_line(HelpKind::Text, "  Alt+T cycle theme · Alt+C host list · Alt+Q quit"),
        help_line(HelpKind::Heading, "Scrollback (5000 lines)"),
        help_line(
            HelpKind::Text,
            "  Shift+PgUp / Shift+PgDn page · Shift+Home top · Shift+End live",
        ),
        help_line(HelpKind::Text, "  Typing any key returns to the live view."),
        help_line(HelpKind::Heading, "Prompts"),
        help_line(
            HelpKind::Text,
            "  Enter submit · Esc cancel (passphrase skips key; password aborts)",
        ),
        help_line(HelpKind::Dim, "  Esc / Enter / ? / q close this help"),
    ]);
    lines
}

fn render_help(area: Rect, buf: &mut Buffer, app: &App, theme: &Theme) {
    let ui = &theme.ui;
    let width = box_width(area, 76);
    let inner_width = usize::from(width.saturating_sub(2)).max(1);

    let mut rows: Vec<TextRow> = Vec::new();
    for (kind, text) in help_content(app) {
        let (color, is_bold) = match kind {
            HelpKind::Heading => (ui.accent, true),
            HelpKind::Text => (ui.fg, false),
            HelpKind::Dim => (ui.dim, false),
        };
        for line in wrap_text(&text, inner_width) {
            rows.push(TextRow::new(line, color, is_bold));
        }
    }

    let inner = draw_box(area, buf, theme, 76, desired_height(rows.len()), "Help");
    draw_rows(buf, inner, theme, &rows);
}

// ----- host editor ---------------------------------------------------------

enum EditRow {
    Field(EditField),
    Blank,
    Error(String),
    Hint(String),
}

fn field_value(edit: &HostEditState, field: EditField) -> String {
    match field {
        EditField::Name => edit.name.clone(),
        EditField::Address => edit.address.clone(),
        EditField::Port => edit.port.clone(),
        EditField::User => edit.user.clone(),
        EditField::Auth => edit.auth.kind().to_owned(),
        EditField::KeyPath => match &edit.auth {
            crate::config::AuthConfig::Key { path } => path.clone(),
            _ => String::new(),
        },
        EditField::Theme => {
            if edit.theme.is_empty() {
                "(global default)".to_owned()
            } else {
                edit.theme.clone()
            }
        }
        EditField::Favorite => {
            if edit.favorite {
                "yes".to_owned()
            } else {
                "no".to_owned()
            }
        }
    }
}

fn field_focus_hint(field: EditField) -> Option<&'static str> {
    match field {
        EditField::Auth => Some("Space / ← → cycles agent · key · password"),
        EditField::Theme => Some("Space / ← → cycles, or type a theme id"),
        EditField::Favorite => Some("Space toggles"),
        _ => None,
    }
}

fn render_host_edit(area: Rect, buf: &mut Buffer, theme: &Theme, edit: &HostEditState) {
    let ui = &theme.ui;
    let desired_width: u16 = 68;
    let width = box_width(area, desired_width);
    let inner_width = usize::from(width.saturating_sub(2)).max(1);

    let mut rows: Vec<EditRow> = edit.fields().into_iter().map(EditRow::Field).collect();
    if let Some(error) = &edit.error {
        rows.push(EditRow::Blank);
        for line in wrap_text(error, inner_width) {
            rows.push(EditRow::Error(line));
        }
    }
    rows.push(EditRow::Blank);
    let hint = "Tab / ↑ ↓ move · ← → / Space change · Enter save · Esc cancel";
    for line in wrap_text(hint, inner_width) {
        rows.push(EditRow::Hint(line));
    }

    let inner = draw_box(area, buf, theme, desired_width, desired_height(rows.len()), edit.title());
    let surface = dialog_bg(ui);
    for (index, row) in rows.iter().enumerate() {
        let Ok(offset) = u16::try_from(index) else {
            break;
        };
        if offset >= inner.height {
            break;
        }
        let y = inner.y + offset;
        match row {
            EditRow::Field(field) => draw_edit_field(buf, inner, y, theme, edit, *field),
            EditRow::Blank => {}
            EditRow::Error(line) => {
                let style = bold(Style::default().fg(ui.error).bg(surface));
                draw_str(buf, inner.x, y, inner.width, line, style);
            }
            EditRow::Hint(line) => {
                draw_str(
                    buf,
                    inner.x,
                    y,
                    inner.width,
                    line,
                    Style::default().fg(ui.dim).bg(surface),
                );
            }
        }
    }
}

fn draw_edit_field(
    buf: &mut Buffer,
    inner: Rect,
    y: u16,
    theme: &Theme,
    edit: &HostEditState,
    field: EditField,
) {
    let ui = &theme.ui;
    let focused = edit.field == field;
    let row_bg = if focused { ui.selection_bg } else { dialog_bg(ui) };
    let row_fg = if focused { ui.selection_fg } else { ui.fg };
    if focused {
        fill_style(
            Rect::new(inner.x, y, inner.width, 1),
            buf,
            Style::default().fg(row_fg).bg(row_bg),
        );
    }

    let label_style = if focused {
        bold(Style::default().fg(row_fg).bg(row_bg))
    } else {
        Style::default().fg(ui.dim).bg(row_bg)
    };
    let label_width = LABEL_WIDTH.min(inner.width);
    draw_str(buf, inner.x, y, label_width, field.label(), label_style);
    if inner.width <= label_width {
        return;
    }

    let mut x = inner.x + label_width;
    let mut remaining = inner.width - label_width;
    let value_bg = row_bg;
    let value_fg = row_fg;
    let value = field_value(edit, field);

    // Build the value text. In a focused text field, cut from the left so
    // the caret after the value always stays visible.
    let shown_value = if focused && field.is_text() {
        let budget = usize::from(remaining.saturating_sub(1));
        if display_width(&value) > budget { tail_to_width(&value, budget) } else { value.clone() }
    } else {
        value.clone()
    };

    let mut value_style = Style::default().fg(value_fg).bg(value_bg);
    if !field.is_text() && focused {
        value_style = value_style.add_modifier(Modifier::BOLD);
    }
    let used = draw_str(buf, x, y, remaining, &shown_value, value_style);
    x = x.saturating_add(used);
    remaining = remaining.saturating_sub(used);

    if focused && field.is_text() && remaining > 0 {
        let caret_style = bold(Style::default().fg(ui.accent).bg(value_bg));
        let caret = draw_str(buf, x, y, remaining, "▏", caret_style);
        x = x.saturating_add(caret);
        remaining = remaining.saturating_sub(caret);
    }

    if focused
        && let Some(hint) = field_focus_hint(field)
        && remaining > 2
    {
        let gap = draw_str(buf, x, y, 2, "  ", value_style);
        x = x.saturating_add(gap);
        remaining = remaining.saturating_sub(gap);
        let hint_style = Style::default().fg(value_fg).bg(value_bg);
        draw_str(buf, x, y, remaining, hint, hint_style);
    }
}

// ----- delete confirmation -------------------------------------------------

fn render_confirm_delete(area: Rect, buf: &mut Buffer, theme: &Theme, name: &str) {
    let ui = &theme.ui;
    let desired_width: u16 = 56;
    let width = box_width(area, desired_width);
    let inner_width = usize::from(width.saturating_sub(2)).max(1);

    let mut rows: Vec<TextRow> = Vec::new();
    for line in wrap_text(&format!("Delete host \"{name}\"?"), inner_width) {
        rows.push(TextRow::new(line, ui.fg, true));
    }
    for line in
        wrap_text("This removes it from hosts.toml on disk. It cannot be undone.", inner_width)
    {
        rows.push(TextRow::new(line, ui.dim, false));
    }
    rows.push(TextRow::new(String::new(), ui.fg, false));
    rows.push(TextRow::new("[y] Delete    [n] Cancel    (Esc cancels)", ui.fg, false));

    let inner =
        draw_box(area, buf, theme, desired_width, desired_height(rows.len()), "Delete host");
    draw_rows(buf, inner, theme, &rows);
}

// ----- auth prompt ---------------------------------------------------------

fn render_auth_prompt(area: Rect, buf: &mut Buffer, theme: &Theme, prompt: &AuthPromptState) {
    let ui = &theme.ui;
    let desired_width: u16 = 62;
    let width = box_width(area, desired_width);
    let inner_width = usize::from(width.saturating_sub(2)).max(1);

    let mut rows: Vec<TextRow> = Vec::new();
    rows.push(TextRow::new(format!("{}@{}", prompt.user, prompt.host), ui.dim, false));
    rows.push(TextRow::new(String::new(), ui.fg, false));
    for line in wrap_text(&prompt.message, inner_width) {
        rows.push(TextRow::new(line, ui.fg, false));
    }
    rows.push(TextRow::new(String::new(), ui.fg, false));
    // Secrets are never shown; each entered character becomes one `*`.
    let stars = "*".repeat(prompt.input.chars().count());
    rows.push(TextRow::new(format!("Secret: {stars}▏"), ui.fg, true));
    rows.push(TextRow::new(String::new(), ui.fg, false));
    let hint = match prompt.kind {
        AuthPromptKind::Passphrase => "Enter submit · Esc skip this key",
        AuthPromptKind::Password => "Enter submit · Esc abort authentication",
    };
    for line in wrap_text(hint, inner_width) {
        rows.push(TextRow::new(line, ui.dim, false));
    }

    let inner =
        draw_box(area, buf, theme, desired_width, desired_height(rows.len()), prompt.kind.title());
    draw_rows(buf, inner, theme, &rows);
}

// ----- session ended -------------------------------------------------------

fn render_session_ended(area: Rect, buf: &mut Buffer, theme: &Theme, state: &SessionEndedState) {
    let ui = &theme.ui;
    let desired_width: u16 = 64;
    let width = box_width(area, desired_width);
    let inner_width = usize::from(width.saturating_sub(2)).max(1);

    let message_color = if state.clean { ui.success } else { ui.error };
    let mut rows: Vec<TextRow> = Vec::new();
    for line in wrap_text(&state.message, inner_width) {
        rows.push(TextRow::new(line, message_color, true));
    }
    rows.push(TextRow::new(String::new(), ui.fg, false));
    for line in wrap_text(&format!("Endpoint: {}", state.endpoint), inner_width) {
        rows.push(TextRow::new(line, ui.dim, false));
    }
    rows.push(TextRow::new(String::new(), ui.fg, false));
    rows.push(TextRow::new("[R] Reconnect   [H] Host list   [Q] Quit", ui.fg, true));
    rows.push(TextRow::new("Esc returns to the host list.", ui.dim, false));

    let inner = draw_box(area, buf, theme, desired_width, desired_height(rows.len()), state.title);
    draw_rows(buf, inner, theme, &rows);
}
