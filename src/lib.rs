//! ZackSSH — a fast, minimal SSH client TUI with programmable hotkey macros.
//!
//! The crate is split into small modules so that later features (plugins,
//! SFTP, split views, mouse support, sync) can be added without rewriting the
//! core:
//!
//! * [`action`] — the central [`Action`](action::Action) vocabulary.
//! * [`config`] — hosts, macros, themes and settings (TOML).
//! * [`macros`] — hotkey macro engine, key chords and key encoding.
//! * [`plugins`] — the sandboxed WASM plugin subsystem (manifests, capabilities,
//!   limits, isolated storage, the store index and verified installs).
//! * [`ssh`] — connection, auth chain and PTY session tasks.
//! * [`secrets`] — encrypted-at-rest storage for saved passwords.
//! * [`term`] — terminal emulator wrapper and ratatui renderer.
//! * [`ui`] — host list, terminal view, status bar and dialogs.
//! * [`updater`] — release check, verified download and self-replace.
//! * [`app`] — application state and the decoupled event loop.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

pub mod action;
pub mod app;
pub mod config;
pub mod logging;
pub mod macros;
pub mod plugins;
pub mod secrets;
pub mod ssh;
pub mod term;
pub mod ui;
pub mod updater;
pub mod zackkey;
