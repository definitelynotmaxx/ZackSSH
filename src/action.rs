//! The central action vocabulary of ZackSSH.
//!
//! Every key-triggered effect — whether it comes from a user-defined hotkey
//! macro or from a built-in shortcut — is expressed as an [`Action`] and
//! dispatched by the application. Future features (plugins, split views, SFTP)
//! can extend this enum without touching the event loop or the input layer.

/// Something the application can do in response to a key press.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Type `text` into the remote session. When `newline` is `true`, a
    /// carriage return (`\r`) is appended so the shell executes the command.
    Send { text: String, newline: bool },
    /// Leave ZackSSH (Alt+Q).
    Quit,
    /// Leave the terminal and return to the host list (Alt+C).
    ShowHosts,
    /// Switch to the next available theme (Alt+T).
    CycleTheme,
    /// Scroll the terminal scrollback one page up (Shift+PageUp).
    ScrollPageUp,
    /// Scroll the terminal scrollback one page down (Shift+PageDown).
    ScrollPageDown,
    /// Jump to the oldest line in the scrollback (Shift+Home).
    ScrollTop,
    /// Jump back to the live terminal output (Shift+End).
    ScrollBottom,
}
