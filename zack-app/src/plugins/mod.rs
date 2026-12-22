//! The plugin subsystem of the desktop app.
//!
//! * [`runtime`] — the wasmtime engine, host functions and resource limits.
//! * [`manager`] — the controller tying the registry, store index, verified
//!   downloads and the runtime together.
//! * [`ui`] — the Settings "Plugins" tab and the install-consent dialog.

pub mod manager;
pub mod runtime;
pub mod ui;

pub use manager::PluginManager;
pub use ui::PluginsUi;
