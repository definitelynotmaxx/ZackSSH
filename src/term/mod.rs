//! Terminal emulation and rendering.
//!
//! * [`emulator::TerminalEmulator`] wraps `vt100` (parser + screen +
//!   scrollback ring).
//! * [`bracketed_paste`] scans the remote stream for the bracketed-paste mode.
//! * [`selection`] addresses cells by absolute line for text selection, word
//!   selection and search.
//! * [`renderer::render_terminal`] paints the screen into a ratatui buffer
//!   and maps colors through the active theme.

pub mod bracketed_paste;
pub mod emulator;
pub mod renderer;
pub mod selection;

pub use bracketed_paste::{BracketedPaste, prepare_paste};
pub use emulator::{SCROLLBACK_LINES, TerminalEmulator};
pub use renderer::{fill_style, render_terminal};
pub use selection::{
    Match, Position, Selection, all_text, find_all, line_selection, selection_text, word_selection,
};
