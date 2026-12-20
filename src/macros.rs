//! Hotkey macro engine and key handling helpers.
//!
//! * [`KeyChord`] parses crossterm-compatible key strings (`"F3"`,
//!   `"Ctrl+Shift+R"`, `"Alt+1"`) and normalizes [`KeyEvent`]s so both can be
//!   compared reliably.
//! * [`MacroEngine`] maps chords to [`Action`]s. It is consulted *before* a key
//!   is forwarded to the shell.
//! * [`app_shortcut`] maps the built-in Alt-based shortcuts to actions.
//! * [`encode_key`] turns key events into the byte sequences an xterm-style
//!   PTY expects.

use std::collections::HashMap;
use std::fmt;

use crossterm::event::KeyEventKind;
pub use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use thiserror::Error;

use crate::action::Action;
use crate::config::macros::{MacroActionConfig, MacrosFile};

const MODIFIER_MASK: KeyModifiers = KeyModifiers::CONTROL
    .union(KeyModifiers::ALT)
    .union(KeyModifiers::SHIFT)
    .union(KeyModifiers::SUPER);

/// An error produced while parsing a key string from `macros.toml`.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum KeyParseError {
    #[error("key must not be empty")]
    Empty,
    #[error("unknown modifier {0:?}")]
    UnknownModifier(String),
    #[error("unknown key name {0:?}")]
    UnknownKey(String),
}

/// A normalized key press: key code plus the four modifiers ZackSSH cares
/// about (Ctrl, Alt, Shift, Super). Event kind and keyboard state are ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyChord {
    code: KeyCode,
    modifiers: KeyModifiers,
}

impl KeyChord {
    /// Parse a crossterm-style key string.
    ///
    /// Supported modifiers: `Ctrl` (alias `Control`), `Alt` (aliases `Option`,
    /// `Opt`, `Meta`), `Shift`, `Super` (aliases `Cmd`, `Command`, `Win`).
    /// Supported keys: `F1`–`F12`, single characters, `Space`, `Enter`
    /// (`Return`), `Esc` (`Escape`), `Tab`, `BackTab`, `Backspace`, `Delete`
    /// (`Del`), `Insert` (`Ins`), `Home`, `End`, `PageUp` (`PgUp`),
    /// `PageDown` (`PgDn`) and the four arrow keys (`Up`, `Down`, `Left`,
    /// `Right`).
    ///
    /// Case follows crossterm's conventions: an uppercase letter implies
    /// `Shift`, so `"Ctrl+Shift+R"` and `"Ctrl+R"` are the same chord while
    /// `"Ctrl+r"` is a different one. For non-letter characters `Shift` is
    /// folded into the character itself (`"Alt+!"`).
    pub fn parse(input: &str) -> Result<Self, KeyParseError> {
        let text = input.trim();
        if text.is_empty() {
            return Err(KeyParseError::Empty);
        }

        let (modifiers_part, key_part) = split_chord(text)?;

        let mut modifiers = KeyModifiers::empty();
        if !modifiers_part.is_empty() {
            for raw in modifiers_part.split('+') {
                let name = raw.trim();
                if name.is_empty() {
                    return Err(KeyParseError::UnknownModifier(raw.to_owned()));
                }
                modifiers.insert(parse_modifier(name)?);
            }
        }

        let key_name = key_part.trim();
        if key_name.is_empty() {
            return Err(KeyParseError::UnknownKey(text.to_owned()));
        }
        let code = parse_key_name(key_name, modifiers.contains(KeyModifiers::SHIFT))?;
        Ok(Self::normalize(code, modifiers))
    }

    /// Build a normalized chord from a crossterm key event.
    pub fn from_event(event: &KeyEvent) -> Self {
        let mut chord = Self::normalize(event.code, event.modifiers);
        if chord.code == KeyCode::Tab && chord.modifiers.contains(KeyModifiers::SHIFT) {
            chord.code = KeyCode::BackTab;
        }
        chord
    }

    fn normalize(code: KeyCode, modifiers: KeyModifiers) -> Self {
        let mut modifiers = modifiers & MODIFIER_MASK;
        let mut code = code;

        match code {
            KeyCode::Char(c) if c.is_ascii_alphabetic() => {
                if c.is_ascii_uppercase() {
                    modifiers.insert(KeyModifiers::SHIFT);
                } else if modifiers.contains(KeyModifiers::SHIFT) {
                    code = KeyCode::Char(c.to_ascii_uppercase());
                }
            }
            KeyCode::Char(_) => {
                // Shift is already encoded in the produced character.
                modifiers.remove(KeyModifiers::SHIFT);
            }
            KeyCode::BackTab => {
                modifiers.insert(KeyModifiers::SHIFT);
            }
            _ => {}
        }

        Self { code, modifiers }
    }

    /// The normalized key code.
    pub fn code(&self) -> KeyCode {
        self.code
    }

    /// The normalized modifiers.
    pub fn modifiers(&self) -> KeyModifiers {
        self.modifiers
    }
}

impl fmt::Display for KeyChord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first = true;
        for (flag, label) in [
            (KeyModifiers::CONTROL, "Ctrl"),
            (KeyModifiers::ALT, "Alt"),
            (KeyModifiers::SHIFT, "Shift"),
            (KeyModifiers::SUPER, "Super"),
        ] {
            if self.modifiers.contains(flag) {
                if !first {
                    f.write_str("+")?;
                }
                f.write_str(label)?;
                first = false;
            }
        }

        if let KeyCode::Char(c) = self.code {
            if !first {
                f.write_str("+")?;
            }
            return write!(f, "{c}");
        }

        let name = match self.code {
            KeyCode::F(n) => format!("F{n}"),
            KeyCode::Enter => "Enter".to_owned(),
            KeyCode::Esc => "Esc".to_owned(),
            KeyCode::Tab => "Tab".to_owned(),
            KeyCode::BackTab => "BackTab".to_owned(),
            KeyCode::Backspace => "Backspace".to_owned(),
            KeyCode::Delete => "Delete".to_owned(),
            KeyCode::Insert => "Insert".to_owned(),
            KeyCode::Home => "Home".to_owned(),
            KeyCode::End => "End".to_owned(),
            KeyCode::PageUp => "PageUp".to_owned(),
            KeyCode::PageDown => "PageDown".to_owned(),
            KeyCode::Up => "Up".to_owned(),
            KeyCode::Down => "Down".to_owned(),
            KeyCode::Left => "Left".to_owned(),
            KeyCode::Right => "Right".to_owned(),
            KeyCode::Null => "Null".to_owned(),
            other => format!("{other:?}"),
        };
        if !first {
            f.write_str("+")?;
        }
        f.write_str(&name)
    }
}

fn split_chord(text: &str) -> Result<(&str, &str), KeyParseError> {
    // "Ctrl++" means Ctrl plus the '+' key.
    if let Some(prefix) = text.strip_suffix("++")
        && !prefix.is_empty()
    {
        return Ok((prefix, "+"));
    }
    match text.rsplit_once('+') {
        Some((left, right)) if !left.is_empty() && !right.is_empty() => Ok((left, right)),
        Some((left, right)) if left.is_empty() && right.is_empty() && text == "+" => Ok(("", "+")),
        Some(_) => Err(KeyParseError::UnknownKey(text.to_owned())),
        None => Ok(("", text)),
    }
}

fn parse_modifier(name: &str) -> Result<KeyModifiers, KeyParseError> {
    match name.to_ascii_lowercase().as_str() {
        "ctrl" | "control" => Ok(KeyModifiers::CONTROL),
        "alt" | "option" | "opt" | "meta" => Ok(KeyModifiers::ALT),
        "shift" => Ok(KeyModifiers::SHIFT),
        "super" | "cmd" | "command" | "win" | "windows" => Ok(KeyModifiers::SUPER),
        _ => Err(KeyParseError::UnknownModifier(name.to_owned())),
    }
}

fn parse_key_name(name: &str, shift: bool) -> Result<KeyCode, KeyParseError> {
    let lower = name.to_ascii_lowercase();
    let code = match lower.as_str() {
        "enter" | "return" => KeyCode::Enter,
        "esc" | "escape" => KeyCode::Esc,
        "tab" => {
            if shift {
                KeyCode::BackTab
            } else {
                KeyCode::Tab
            }
        }
        "backtab" | "back-tab" => KeyCode::BackTab,
        "backspace" | "bs" => KeyCode::Backspace,
        "delete" | "del" => KeyCode::Delete,
        "insert" | "ins" => KeyCode::Insert,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" | "pgup" => KeyCode::PageUp,
        "pagedown" | "pgdn" => KeyCode::PageDown,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "space" | "spacebar" => KeyCode::Char(' '),
        _ => {
            if let Some(digits) = lower.strip_prefix('f')
                && let Ok(number) = digits.parse::<u8>()
                && (1..=12).contains(&number)
                && !digits.starts_with('0')
            {
                return Ok(KeyCode::F(number));
            }
            let mut chars = name.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => KeyCode::Char(c),
                _ => return Err(KeyParseError::UnknownKey(name.to_owned())),
            }
        }
    };
    Ok(code)
}

fn is_key_press(event: &KeyEvent) -> bool {
    matches!(event.kind, KeyEventKind::Press | KeyEventKind::Repeat)
}

/// An error produced while compiling `macros.toml` into a [`MacroEngine`].
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum MacroError {
    #[error("macro #{index}: key {key:?} is invalid: {reason}")]
    InvalidKey { index: usize, key: String, reason: String },
    #[error("macro #{index}: key {key:?} is already bound by macro #{first}")]
    DuplicateKey { index: usize, key: String, first: usize },
}

/// A compiled macro binding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacroBinding {
    pub chord: KeyChord,
    pub label: String,
    pub actions: Vec<Action>,
}

/// Maps key chords to macro actions.
#[derive(Debug, Clone, Default)]
pub struct MacroEngine {
    bindings: Vec<MacroBinding>,
    index: HashMap<KeyChord, usize>,
}

impl MacroEngine {
    /// Compile a parsed `macros.toml`. The first duplicate binding wins and
    /// later duplicates are rejected with [`MacroError::DuplicateKey`].
    pub fn from_file(file: &MacrosFile) -> Result<Self, MacroError> {
        let mut engine = Self::default();
        for (position, entry) in file.macros.iter().enumerate() {
            let number = position + 1;
            let chord = KeyChord::parse(&entry.key).map_err(|err| MacroError::InvalidKey {
                index: number,
                key: entry.key.clone(),
                reason: err.to_string(),
            })?;
            if let Some(&first) = engine.index.get(&chord) {
                return Err(MacroError::DuplicateKey {
                    index: number,
                    key: chord.to_string(),
                    first: first + 1,
                });
            }

            let actions: Vec<Action> = entry
                .actions
                .iter()
                .map(|action| match action {
                    MacroActionConfig::Send { text, newline } => {
                        Action::Send { text: text.clone(), newline: *newline }
                    }
                })
                .collect();

            let label = if entry.label.trim().is_empty() {
                default_label(&actions, &chord)
            } else {
                entry.label.trim().to_owned()
            };

            let slot = engine.bindings.len();
            engine.bindings.push(MacroBinding { chord, label, actions });
            engine.index.insert(chord, slot);
        }
        Ok(engine)
    }

    /// Parse and compile `macros.toml` source in one step.
    pub fn from_toml(source: &str) -> Result<Self, String> {
        let file = MacrosFile::from_toml(source)?;
        Self::from_file(&file).map_err(|err| err.to_string())
    }

    /// Built-in default bindings (F1 git status, F2 history, F3 clear).
    pub fn with_defaults() -> Self {
        Self::from_toml(crate::config::macros::DEFAULT_MACROS_TOML).unwrap_or_default()
    }

    /// The compiled bindings in file order.
    pub fn bindings(&self) -> &[MacroBinding] {
        &self.bindings
    }

    /// Whether any macros are configured.
    pub fn is_empty(&self) -> bool {
        self.bindings.is_empty()
    }

    /// Return the actions bound to `event`, if any. Release events never
    /// trigger macros.
    pub fn resolve(&self, event: &KeyEvent) -> Option<&[Action]> {
        if !is_key_press(event) {
            return None;
        }
        let chord = KeyChord::from_event(event);
        self.index
            .get(&chord)
            .and_then(|&slot| self.bindings.get(slot))
            .map(|binding| binding.actions.as_slice())
    }

    /// Build an engine from pre-compiled bindings (used by tests to exercise
    /// action kinds that `macros.toml` cannot express yet).
    #[cfg(test)]
    pub(crate) fn from_bindings(bindings: Vec<MacroBinding>) -> Self {
        let mut engine = Self::default();
        for binding in bindings {
            let slot = engine.bindings.len();
            engine.index.insert(binding.chord, slot);
            engine.bindings.push(binding);
        }
        engine
    }
}

fn default_label(actions: &[Action], chord: &KeyChord) -> String {
    let Some(Action::Send { text, .. }) = actions.first() else {
        return chord.to_string();
    };
    let compact: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.is_empty() {
        return chord.to_string();
    }
    let mut label: String = compact.chars().take(22).collect();
    if compact.chars().count() > 22 {
        label.push('…');
    }
    label
}

/// Map a built-in application shortcut to its [`Action`].
///
/// * `Alt+Q` — quit
/// * `Alt+C` — back to the host list
/// * `Alt+T` — cycle theme
/// * `Shift+PageUp` / `Shift+PageDown` — scroll the terminal scrollback
/// * `Shift+Home` / `Shift+End` — jump to the top / bottom of the scrollback
///
/// All application-level shortcuts live under Alt or Shift so that function
/// keys and Ctrl combinations (including XON/XOFF, Ctrl+S / Ctrl+Q) stay
/// available to macros and the remote shell.
pub fn app_shortcut(event: &KeyEvent) -> Option<Action> {
    if !is_key_press(event) {
        return None;
    }
    let modifiers = event.modifiers & MODIFIER_MASK;
    match event.code {
        KeyCode::Char(c) if modifiers == KeyModifiers::ALT => match c.to_ascii_lowercase() {
            'q' => Some(Action::Quit),
            'c' => Some(Action::ShowHosts),
            't' => Some(Action::CycleTheme),
            _ => None,
        },
        KeyCode::PageUp if modifiers == KeyModifiers::SHIFT => Some(Action::ScrollPageUp),
        KeyCode::PageDown if modifiers == KeyModifiers::SHIFT => Some(Action::ScrollPageDown),
        KeyCode::Home if modifiers == KeyModifiers::SHIFT => Some(Action::ScrollTop),
        KeyCode::End if modifiers == KeyModifiers::SHIFT => Some(Action::ScrollBottom),
        _ => None,
    }
}

/// Encode a key event as the bytes an xterm-compatible PTY expects.
///
/// Returns `None` for events that have no terminal encoding (key releases,
/// lock keys, Super combos, media keys) so callers know to drop them.
pub fn encode_key(event: &KeyEvent) -> Option<Vec<u8>> {
    if !is_key_press(event) {
        return None;
    }
    let modifiers = event.modifiers & MODIFIER_MASK;
    if modifiers.contains(KeyModifiers::SUPER) {
        return None;
    }
    let ctrl = modifiers.contains(KeyModifiers::CONTROL);
    let alt = modifiers.contains(KeyModifiers::ALT);
    let shift = modifiers.contains(KeyModifiers::SHIFT);

    match event.code {
        KeyCode::Char(c) => {
            let mut bytes = Vec::with_capacity(4);
            if ctrl {
                if let Some(control) = control_byte(c) {
                    bytes.push(control);
                } else {
                    let mut buf = [0u8; 4];
                    bytes.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                }
            } else {
                let mut buf = [0u8; 4];
                bytes.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
            if alt {
                bytes.insert(0, 0x1b);
            }
            Some(bytes)
        }
        KeyCode::Enter => Some(with_alt(b"\r".to_vec(), alt)),
        KeyCode::Tab => {
            Some(if shift { b"\x1b[Z".to_vec() } else { with_alt(b"\t".to_vec(), alt) })
        }
        KeyCode::BackTab => Some(b"\x1b[Z".to_vec()),
        KeyCode::Backspace => Some(with_alt(vec![0x7f], alt)),
        KeyCode::Esc => Some(with_alt(vec![0x1b], alt)),
        KeyCode::Up => Some(cursor_key(b'A', modifiers)),
        KeyCode::Down => Some(cursor_key(b'B', modifiers)),
        KeyCode::Right => Some(cursor_key(b'C', modifiers)),
        KeyCode::Left => Some(cursor_key(b'D', modifiers)),
        KeyCode::Home => Some(cursor_key(b'H', modifiers)),
        KeyCode::End => Some(cursor_key(b'F', modifiers)),
        KeyCode::Insert => Some(tilde_key(2, modifiers)),
        KeyCode::Delete => Some(tilde_key(3, modifiers)),
        KeyCode::PageUp => Some(tilde_key(5, modifiers)),
        KeyCode::PageDown => Some(tilde_key(6, modifiers)),
        KeyCode::F(n) => function_key(n, modifiers),
        _ => None,
    }
}

fn with_alt(mut bytes: Vec<u8>, alt: bool) -> Vec<u8> {
    if alt {
        bytes.insert(0, 0x1b);
    }
    bytes
}

fn modifier_param(modifiers: KeyModifiers) -> u8 {
    let mut value = 1u8;
    if modifiers.contains(KeyModifiers::SHIFT) {
        value += 1;
    }
    if modifiers.contains(KeyModifiers::ALT) {
        value += 2;
    }
    if modifiers.contains(KeyModifiers::CONTROL) {
        value += 4;
    }
    value
}

fn cursor_key(final_byte: u8, modifiers: KeyModifiers) -> Vec<u8> {
    let param = modifier_param(modifiers);
    if param == 1 {
        vec![0x1b, b'[', final_byte]
    } else {
        format!("\x1b[1;{param}").into_bytes().into_iter().chain([final_byte]).collect()
    }
}

fn tilde_key(number: u8, modifiers: KeyModifiers) -> Vec<u8> {
    let param = modifier_param(modifiers);
    if param == 1 {
        format!("\x1b[{number}~").into_bytes()
    } else {
        format!("\x1b[{number};{param}~").into_bytes()
    }
}

fn function_key(n: u8, modifiers: KeyModifiers) -> Option<Vec<u8>> {
    let param = modifier_param(modifiers);
    let final_byte = match n {
        1 => Some(b'P'),
        2 => Some(b'Q'),
        3 => Some(b'R'),
        4 => Some(b'S'),
        _ => None,
    };
    if let Some(final_byte) = final_byte {
        return Some(if param == 1 {
            vec![0x1b, b'O', final_byte]
        } else {
            format!("\x1bO1;{param}").into_bytes().into_iter().chain([final_byte]).collect()
        });
    }
    let number = match n {
        5 => 15,
        6 => 17,
        7 => 18,
        8 => 19,
        9 => 20,
        10 => 21,
        11 => 23,
        12 => 24,
        _ => return None,
    };
    Some(tilde_key(number, modifiers))
}

fn control_byte(c: char) -> Option<u8> {
    match c.to_ascii_lowercase() {
        'a'..='z' => Some(c.to_ascii_lowercase() as u8 - b'a' + 1),
        '@' | ' ' | '2' => Some(0x00),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '-' | '7' => Some(0x1f),
        '?' | '8' => Some(0x7f),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    fn press(code: KeyCode, modifiers: KeyModifiers) -> KeyChord {
        KeyChord::from_event(&key(code, modifiers))
    }

    #[test]
    fn parses_documented_key_strings() {
        assert_eq!(KeyChord::parse("F3").unwrap().to_string(), "F3");
        assert_eq!(KeyChord::parse(" f12 ").unwrap().to_string(), "F12");
        assert_eq!(
            KeyChord::parse("Ctrl+Shift+R").unwrap(),
            press(KeyCode::Char('R'), KeyModifiers::CONTROL | KeyModifiers::SHIFT)
        );
        assert_eq!(KeyChord::parse("Alt+1").unwrap(), press(KeyCode::Char('1'), KeyModifiers::ALT));
        assert_eq!(
            KeyChord::parse("Ctrl+Alt+Delete").unwrap(),
            press(KeyCode::Delete, KeyModifiers::CONTROL | KeyModifiers::ALT)
        );
        assert_eq!(KeyChord::parse("Alt+1").unwrap().to_string(), "Alt+1");
        assert_eq!(KeyChord::parse("Ctrl+Shift+r").unwrap().to_string(), "Ctrl+Shift+R");
        assert_eq!(KeyChord::parse("Ctrl+r").unwrap().to_string(), "Ctrl+r");
        assert_eq!(KeyChord::parse("Shift+Tab").unwrap().to_string(), "Shift+BackTab");
        assert_eq!(
            KeyChord::parse("Shift+Tab").unwrap(),
            press(KeyCode::BackTab, KeyModifiers::SHIFT)
        );
        assert_eq!(
            KeyChord::parse("Alt+Space").unwrap(),
            press(KeyCode::Char(' '), KeyModifiers::ALT)
        );
        assert_eq!(KeyChord::parse("ctrl+pgup").unwrap().to_string(), "Ctrl+PageUp");
        assert_eq!(KeyChord::parse("Control+Return").unwrap().to_string(), "Ctrl+Enter");
        assert_eq!(KeyChord::parse("Option+x").unwrap().to_string(), "Alt+x");
        assert_eq!(KeyChord::parse("Super+k").unwrap().to_string(), "Super+k");
    }

    #[test]
    fn parses_plus_and_punctuation_keys() {
        let plus = KeyChord::parse("Ctrl++").unwrap();
        assert_eq!(plus.code(), KeyCode::Char('+'));
        assert_eq!(plus.modifiers(), KeyModifiers::CONTROL);
        assert_eq!(
            press(KeyCode::Char('+'), KeyModifiers::CONTROL | KeyModifiers::SHIFT),
            plus,
            "Shift is folded into non-letter characters"
        );
        assert_eq!(KeyChord::parse("+").unwrap().code(), KeyCode::Char('+'));
        assert_eq!(
            KeyChord::parse("Alt+!").unwrap(),
            press(KeyCode::Char('!'), KeyModifiers::SHIFT | KeyModifiers::ALT)
        );
    }

    #[test]
    fn rejects_malformed_key_strings() {
        for bad in ["", "   ", "Ctrl+", "Ctrl+Nope", "NotAKey", "F13", "F0", "Hyper+A", "Ctrl+A+B"]
        {
            assert!(KeyChord::parse(bad).is_err(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn uppercase_letters_imply_shift_like_crossterm() {
        assert_eq!(
            press(KeyCode::Char('R'), KeyModifiers::NONE),
            press(KeyCode::Char('r'), KeyModifiers::SHIFT)
        );
        assert_eq!(
            KeyChord::parse("Ctrl+R").unwrap(),
            press(KeyCode::Char('r'), KeyModifiers::CONTROL | KeyModifiers::SHIFT)
        );
    }

    #[test]
    fn release_events_do_not_match() {
        let release =
            KeyEvent::new_with_kind(KeyCode::F(3), KeyModifiers::NONE, KeyEventKind::Release);
        assert!(MacroEngine::with_defaults().resolve(&release).is_none());
        assert!(app_shortcut(&release).is_none());
        assert!(encode_key(&release).is_none());
    }

    #[test]
    fn default_macros_bind_f1_f2_f3() {
        let engine = MacroEngine::with_defaults();
        assert_eq!(engine.bindings().len(), 3);

        let f3 = engine.resolve(&key(KeyCode::F(3), KeyModifiers::NONE)).unwrap();
        assert_eq!(
            f3,
            [Action::Send { text: "clear".into(), newline: true }],
            "F3 must send clear + Enter"
        );
        assert_eq!(
            engine.resolve(&key(KeyCode::F(1), KeyModifiers::NONE)).unwrap(),
            [Action::Send { text: "git status --short --branch".into(), newline: true }]
        );
        assert_eq!(
            engine.resolve(&key(KeyCode::F(2), KeyModifiers::NONE)).unwrap(),
            [Action::Send { text: "history | tail -20".into(), newline: true }]
        );
        assert!(engine.resolve(&key(KeyCode::F(4), KeyModifiers::NONE)).is_none());
        assert_eq!(engine.bindings()[2].label, "clear");
    }

    #[test]
    fn parses_example_macro_config() {
        let engine = MacroEngine::from_toml(
            r#"
[[macros]]
key = "F5"
label = "deploy check"
actions = [
  { type = "send", text = "systemctl status nginx", newline = true },
]

[[macros]]
key = "Ctrl+Shift+R"
actions = [ { type = "send", text = "echo reload" } ]

[[macros]]
key = "Alt+1"
label = "one"
actions = []
"#,
        )
        .unwrap();
        let f5 = engine.resolve(&key(KeyCode::F(5), KeyModifiers::NONE)).unwrap();
        assert_eq!(f5, [Action::Send { text: "systemctl status nginx".into(), newline: true }]);
        let chord = press(KeyCode::Char('R'), KeyModifiers::CONTROL | KeyModifiers::SHIFT);
        assert_eq!(
            engine
                .resolve(&key(KeyCode::Char('R'), KeyModifiers::CONTROL | KeyModifiers::SHIFT))
                .unwrap(),
            [Action::Send { text: "echo reload".into(), newline: false }]
        );
        assert!(
            engine.resolve(&key(KeyCode::Char('r'), KeyModifiers::CONTROL)).is_none(),
            "Ctrl+r without Shift must not trigger the Ctrl+Shift+R macro"
        );
        assert_eq!(engine.resolve(&key(KeyCode::Char('1'), KeyModifiers::ALT)).unwrap(), []);
        assert_eq!(engine.bindings()[1].label, "echo reload", "label defaults to first send text");
        assert_eq!(chord.to_string(), "Ctrl+Shift+R");
    }

    #[test]
    fn compile_errors_report_index_and_key() {
        let err = MacroEngine::from_toml("[[macros]]\nkey = \"Nope\"\nactions = []\n").unwrap_err();
        assert!(err.contains("macro #1") && err.contains("Nope"), "{err}");

        let err = MacroEngine::from_toml(
            "[[macros]]\nkey = \"F3\"\nactions = []\n\n[[macros]]\nkey = \"F3\"\nactions = []\n",
        )
        .unwrap_err();
        assert!(err.contains("macro #2") && err.contains("macro #1"), "{err}");
    }

    #[test]
    fn app_shortcuts_use_alt_and_shift() {
        assert_eq!(app_shortcut(&key(KeyCode::Char('q'), KeyModifiers::ALT)), Some(Action::Quit));
        assert_eq!(
            app_shortcut(&key(KeyCode::Char('c'), KeyModifiers::ALT)),
            Some(Action::ShowHosts)
        );
        assert_eq!(
            app_shortcut(&key(KeyCode::Char('t'), KeyModifiers::ALT)),
            Some(Action::CycleTheme)
        );
        assert_eq!(app_shortcut(&key(KeyCode::Char('Q'), KeyModifiers::ALT)), Some(Action::Quit));
        assert_eq!(
            app_shortcut(&key(KeyCode::PageUp, KeyModifiers::SHIFT)),
            Some(Action::ScrollPageUp)
        );
        assert_eq!(
            app_shortcut(&key(KeyCode::PageDown, KeyModifiers::SHIFT)),
            Some(Action::ScrollPageDown)
        );
        assert_eq!(app_shortcut(&key(KeyCode::Home, KeyModifiers::SHIFT)), Some(Action::ScrollTop));
        assert_eq!(
            app_shortcut(&key(KeyCode::End, KeyModifiers::SHIFT)),
            Some(Action::ScrollBottom)
        );

        // No Alt: plain letters and Ctrl/Shift combos are never app shortcuts.
        assert_eq!(app_shortcut(&key(KeyCode::Char('q'), KeyModifiers::NONE)), None);
        assert_eq!(app_shortcut(&key(KeyCode::Char('c'), KeyModifiers::CONTROL)), None);
        assert_eq!(app_shortcut(&key(KeyCode::Char('s'), KeyModifiers::CONTROL)), None);
        assert_eq!(app_shortcut(&key(KeyCode::Char('q'), KeyModifiers::CONTROL)), None);
        assert_eq!(app_shortcut(&key(KeyCode::F(3), KeyModifiers::NONE)), None);
        assert_eq!(app_shortcut(&key(KeyCode::PageUp, KeyModifiers::NONE)), None);
    }

    #[test]
    fn encodes_basic_characters_and_control_codes() {
        assert_eq!(encode_key(&key(KeyCode::Char('a'), KeyModifiers::NONE)).unwrap(), b"a");
        assert_eq!(
            encode_key(&key(KeyCode::Char('ü'), KeyModifiers::NONE)).unwrap(),
            "ü".as_bytes()
        );
        assert_eq!(encode_key(&key(KeyCode::Enter, KeyModifiers::NONE)).unwrap(), b"\r");
        assert_eq!(encode_key(&key(KeyCode::Tab, KeyModifiers::NONE)).unwrap(), b"\t");
        assert_eq!(encode_key(&key(KeyCode::Backspace, KeyModifiers::NONE)).unwrap(), [0x7f]);
        assert_eq!(encode_key(&key(KeyCode::Esc, KeyModifiers::NONE)).unwrap(), [0x1b]);

        assert_eq!(encode_key(&key(KeyCode::Char('c'), KeyModifiers::CONTROL)).unwrap(), [0x03]);
        assert_eq!(encode_key(&key(KeyCode::Char('d'), KeyModifiers::CONTROL)).unwrap(), [0x04]);
        assert_eq!(encode_key(&key(KeyCode::Char(' '), KeyModifiers::CONTROL)).unwrap(), [0x00]);
        assert_eq!(encode_key(&key(KeyCode::Char('?'), KeyModifiers::CONTROL)).unwrap(), [0x7f]);
        assert_eq!(encode_key(&key(KeyCode::Char('['), KeyModifiers::CONTROL)).unwrap(), [0x1b]);
        assert_eq!(
            encode_key(&key(KeyCode::Char('c'), KeyModifiers::CONTROL | KeyModifiers::SHIFT))
                .unwrap(),
            [0x03]
        );

        assert_eq!(encode_key(&key(KeyCode::Char('x'), KeyModifiers::ALT)).unwrap(), [0x1b, b'x']);
        assert_eq!(
            encode_key(&key(KeyCode::Char('x'), KeyModifiers::ALT | KeyModifiers::CONTROL))
                .unwrap(),
            [0x1b, 0x18]
        );
        assert_eq!(encode_key(&key(KeyCode::Enter, KeyModifiers::ALT)).unwrap(), b"\x1b\r");
        assert_eq!(encode_key(&key(KeyCode::BackTab, KeyModifiers::SHIFT)).unwrap(), b"\x1b[Z");
        assert_eq!(encode_key(&key(KeyCode::Char('s'), KeyModifiers::SUPER)), None);
    }

    #[test]
    fn encodes_special_keys_with_xterm_sequences() {
        let none = KeyModifiers::NONE;
        assert_eq!(encode_key(&key(KeyCode::Up, none)).unwrap(), b"\x1b[A");
        assert_eq!(encode_key(&key(KeyCode::Down, none)).unwrap(), b"\x1b[B");
        assert_eq!(encode_key(&key(KeyCode::Right, none)).unwrap(), b"\x1b[C");
        assert_eq!(encode_key(&key(KeyCode::Left, none)).unwrap(), b"\x1b[D");
        assert_eq!(encode_key(&key(KeyCode::Home, none)).unwrap(), b"\x1b[H");
        assert_eq!(encode_key(&key(KeyCode::End, none)).unwrap(), b"\x1b[F");
        assert_eq!(encode_key(&key(KeyCode::PageUp, none)).unwrap(), b"\x1b[5~");
        assert_eq!(encode_key(&key(KeyCode::PageDown, none)).unwrap(), b"\x1b[6~");
        assert_eq!(encode_key(&key(KeyCode::Insert, none)).unwrap(), b"\x1b[2~");
        assert_eq!(encode_key(&key(KeyCode::Delete, none)).unwrap(), b"\x1b[3~");

        assert_eq!(encode_key(&key(KeyCode::F(1), none)).unwrap(), b"\x1bOP");
        assert_eq!(encode_key(&key(KeyCode::F(4), none)).unwrap(), b"\x1bOS");
        assert_eq!(encode_key(&key(KeyCode::F(5), none)).unwrap(), b"\x1b[15~");
        assert_eq!(encode_key(&key(KeyCode::F(10), none)).unwrap(), b"\x1b[21~");
        assert_eq!(encode_key(&key(KeyCode::F(12), none)).unwrap(), b"\x1b[24~");

        // xterm modifier parameters: 2=Shift, 3=Alt, 5=Ctrl, 6=Ctrl+Shift.
        assert_eq!(encode_key(&key(KeyCode::Up, KeyModifiers::SHIFT)).unwrap(), b"\x1b[1;2A");
        assert_eq!(encode_key(&key(KeyCode::Left, KeyModifiers::CONTROL)).unwrap(), b"\x1b[1;5D");
        assert_eq!(encode_key(&key(KeyCode::Right, KeyModifiers::ALT)).unwrap(), b"\x1b[1;3C");
        assert_eq!(encode_key(&key(KeyCode::F(3), KeyModifiers::SHIFT)).unwrap(), b"\x1bO1;2R");
        assert_eq!(encode_key(&key(KeyCode::F(5), KeyModifiers::CONTROL)).unwrap(), b"\x1b[15;5~");
        assert_eq!(encode_key(&key(KeyCode::Delete, KeyModifiers::SHIFT)).unwrap(), b"\x1b[3;2~");

        assert_eq!(encode_key(&key(KeyCode::CapsLock, none)), None);
        assert_eq!(encode_key(&key(KeyCode::Null, none)), None);
    }
}
