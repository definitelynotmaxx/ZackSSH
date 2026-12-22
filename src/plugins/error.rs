//! Errors raised by the plugin subsystem.
//!
//! Every variant is a plain, user-facing message so the settings UI can show it
//! verbatim. The variants are kept separate (rather than a single `String`) so
//! the runtime can react differently to, say, a missing capability versus a
//! checksum mismatch.

use thiserror::Error;

use super::capability::Capability;

/// Everything that can go wrong loading, installing or running a plugin.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum PluginError {
    /// The manifest is syntactically valid TOML but fails validation.
    #[error("invalid plugin manifest: {0}")]
    Manifest(String),
    /// A capability string is not part of the host's fixed catalog.
    #[error("unknown capability {0:?}")]
    UnknownCapability(String),
    /// The plugin needs a newer host than the one running.
    #[error("plugin needs host version {required} or newer, but this host is {host}")]
    HostTooOld {
        /// `min_host_version` from the manifest.
        required: String,
        /// The running host version.
        host: String,
    },
    /// A capability-guarded host function was called without the capability.
    ///
    /// This is the *runtime* check: it fires even when the manifest declares
    /// the capability, as long as the user has not granted it.
    #[error("plugin is not allowed to use capability {0}")]
    CapabilityDenied(Capability),
    /// No installed plugin matches the id.
    #[error("plugin {0:?} is not installed")]
    NotInstalled(String),
    /// The downloaded artefact does not match the checksum pinned in the index.
    #[error("checksum mismatch: expected {expected}, got {actual}")]
    ChecksumMismatch {
        /// SHA-256 pinned in the index.
        expected: String,
        /// SHA-256 of the bytes actually received.
        actual: String,
    },
    /// A `storage:plugin` write would exceed the per-plugin quota.
    #[error("plugin storage is full ({used} of {limit} bytes used)")]
    StorageQuota {
        /// Bytes currently stored.
        used: u64,
        /// The configured quota in bytes.
        limit: u64,
    },
    /// The request could not be made (offline, DNS, TLS, timeout, ...).
    #[error("network error: {0}")]
    Network(String),
    /// The server answered with an unexpected status code.
    #[error("the server returned HTTP {status}")]
    Http {
        /// The HTTP status code.
        status: i32,
    },
    /// A filesystem operation failed.
    #[error("I/O error: {0}")]
    Io(String),
    /// A plugin id is not a valid reverse-DNS identifier.
    #[error("invalid plugin id {0:?}")]
    InvalidId(String),
    /// The plugin index (`plugins.json`) is malformed.
    #[error("invalid plugin index: {0}")]
    Index(String),
    /// A resource limit was hit (fuel, memory or wall-clock time).
    #[error("plugin resource limit exceeded: {0}")]
    LimitExceeded(String),
    /// The WebAssembly module could not be instantiated or failed while running.
    #[error("plugin error: {0}")]
    Wasm(String),
}

impl From<std::io::Error> for PluginError {
    fn from(err: std::io::Error) -> Self {
        PluginError::Io(err.to_string())
    }
}
