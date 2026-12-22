//! The WASM plugin subsystem.
//!
//! ZackSSH plugins are sandboxed WebAssembly modules (run by the desktop crate
//! through `wasmtime`). This module is the *pure, testable* half of the feature:
//! it parses manifests, models the capability catalog and the user's grants,
//! enforces resource-limit bookkeeping, keeps each plugin's isolated storage,
//! reads the reviewed store index, and downloads + verifies plugin binaries. It
//! deliberately has no dependency on a GUI toolkit or on `wasmtime`, so it can
//! be unit-tested without a window or an engine.
//!
//! ## The pieces
//!
//! * [`capability`] — the fixed catalog, risk tiers and the exfiltration check.
//! * [`manifest`] — `plugin.toml` parsing and validation (including the
//!   reserved `pricing` field).
//! * [`permissions`] — the user-granted capability set and the runtime
//!   enforcement chokepoint ([`permissions::GrantedCapabilities::require`]).
//! * [`limits`] — fuel / memory / timeout / storage limits and the overrun
//!   tracker that disables a misbehaving plugin.
//! * [`storage`] — the per-plugin isolated key-value store.
//! * [`index`] — the human-reviewed store index (`plugins.json`).
//! * [`install`] — SHA-256-verified download and atomic install.
//! * [`registry`] — what is installed and what the user granted.
//!
//! ## Trust model
//!
//! A manifest is data, never a grant: it only says what a plugin *may* ask for.
//! Access is decided by [`permissions::GrantedCapabilities`], checked at the
//! boundary of every capability-guarded host function, so a plugin that widens
//! its manifest in an update gains nothing until the user re-approves it (see
//! [`registry::PluginRegistry::stage_update`]).

pub mod capability;
pub mod error;
pub mod index;
pub mod install;
pub mod limits;
pub mod manifest;
pub mod permissions;
pub mod registry;
pub mod storage;

use std::path::{Path, PathBuf};

pub use capability::{
    Capability, EXFILTRATION_WARNING, Risk, canonicalize, highest_risk, is_exfiltration_risk,
};
pub use error::PluginError;
pub use index::{
    DEFAULT_WASM_ASSET, PluginIndex, PluginIndexEntry, update_available, validate_sha256,
};
pub use install::{
    InstallProgress, download_verified, install_wasm, remove_plugin_dir, sha256_hex, verify_sha256,
};
pub use limits::{
    DEFAULT_CALL_TIMEOUT, DEFAULT_FUEL, DEFAULT_MAX_OVERRUNS, DEFAULT_MEMORY_BYTES,
    DEFAULT_STORAGE_BYTES, DisableReason, OverrunTracker, PluginLimits,
};
pub use manifest::{PluginManifest, Pricing, validate_id};
pub use permissions::{GrantedCapabilities, consent_required, is_fully_granted};
pub use registry::{InstalledPlugin, PluginRegistry};
pub use storage::PluginStorage;

/// The default URL of the store index.
///
/// It points at the raw `plugins.json` in the dedicated, human-reviewed
/// `zackssh-plugins-index` repository. Overridable in tests and for forks.
pub const DEFAULT_INDEX_URL: &str =
    "https://raw.githubusercontent.com/definitelynotmaxx/zackssh-plugins-index/main/plugins.json";

/// The plugin-related paths inside the application's config directory.
///
/// ```text
/// <config>/plugins/
///   registry.toml        # installed plugins + grants
///   <plugin-id>/         # one directory per installed plugin
///     plugin.toml        #   its manifest
///     plugin.wasm        #   its module
///   data/<plugin-id>/    #   the isolated storage:plugin store
/// ```
#[derive(Debug, Clone)]
pub struct PluginPaths {
    root: PathBuf,
}

impl PluginPaths {
    /// Derive the plugin paths from the application config directory.
    pub fn new(config_dir: &Path) -> Self {
        Self { root: config_dir.join("plugins") }
    }

    /// The plugins root directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `registry.toml`.
    pub fn registry_file(&self) -> PathBuf {
        self.root.join("registry.toml")
    }

    /// The directory of one installed plugin.
    pub fn plugin_dir(&self, id: &str) -> PathBuf {
        self.root.join(id)
    }

    /// The root of the isolated `storage:plugin` stores.
    pub fn data_root(&self) -> PathBuf {
        self.root.join("data")
    }

    /// Create the root and data directories if needed.
    pub fn ensure_dirs(&self) -> Result<(), PluginError> {
        std::fs::create_dir_all(self.data_root())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_paths_are_laid_out_under_the_config_dir() {
        let paths = PluginPaths::new(Path::new("/cfg"));
        assert!(paths.root().ends_with("plugins"));
        assert!(paths.registry_file().ends_with("registry.toml"));
        assert!(paths.plugin_dir("com.example.a").ends_with("com.example.a"));
        assert!(paths.data_root().ends_with("data"));
    }

    #[test]
    fn ensure_dirs_creates_the_data_root() {
        let dir = tempfile::tempdir().unwrap();
        let paths = PluginPaths::new(dir.path());
        paths.ensure_dirs().unwrap();
        assert!(paths.data_root().is_dir());
    }

    #[test]
    fn catalog_is_reexported_and_has_the_documented_size() {
        // The catalog is fixed at ten capabilities; this guards against an
        // accidental addition/removal that would change the wire format.
        assert_eq!(Capability::ALL.len(), 10);
    }
}
