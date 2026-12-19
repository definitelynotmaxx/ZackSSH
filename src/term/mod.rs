//! Terminal emulation and rendering.
//!
//! * [`emulator::TerminalEmulator`] wraps `vt100` (parser + screen +
//!   scrollback ring).
//! * [`renderer::render_terminal`] paints the screen into a ratatui buffer
//!   and maps colors through the active theme.

pub mod emulator;
pub mod renderer;

pub use emulator::{SCROLLBACK_LINES, TerminalEmulator};
pub use renderer::{fill_style, render_terminal};
