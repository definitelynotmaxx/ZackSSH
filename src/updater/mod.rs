//! In-app update support: version check, verified download and self-replace.
//!
//! The module is deliberately split into small, mostly pure sub-modules so the
//! update logic can be unit- and integration-tested without an egui context or a
//! running window:
//!
//! * [`check`] — queries the GitHub *latest release* API and compares versions.
//! * [`download`] — streams a release asset into the temp directory with
//!   progress reporting.
//! * [`verify`] — checks an Ed25519 signature against the embedded public key.
//! * [`apply`] — backs up, swaps and restarts the running executable, and
//!   enforces the data-directory write invariant.
//!
//! The egui rendering lives in the desktop crate (`zack-app`) so that the
//! update *logic* here never depends on a GUI toolkit.
//!
//! ## Hard invariant
//!
//! Nothing in this module may ever write inside the application's data
//! directory (where hosts, keys, passwords and settings live). All writes go
//! through a [`apply::WriteScope`], which rejects any path outside the install
//! directory or the temp directory. See [`apply::WriteScope::allow`].

pub mod apply;
pub mod check;
pub mod download;
pub mod verify;

pub use semver::Version;
use serde::Deserialize;
use thiserror::Error;

pub use apply::WriteScope;
pub use check::{is_newer, offers_update, parse_version, should_offer};
pub use download::{DownloadProgress, download};
pub use verify::{UPDATE_PUBKEY, verify_bytes, verify_file, verify_with_embedded};
/// Default GitHub owner that hosts ZackSSH releases.
pub const DEFAULT_OWNER: &str = "definitelynotmaxx";
/// Default GitHub repository that hosts ZackSSH releases.
pub const DEFAULT_REPO: &str = "ZackSSH";

/// `User-Agent` sent with every GitHub request (the API rejects requests
/// without one).
pub const USER_AGENT: &str = concat!("ZackSSH-Updater/", env!("CARGO_PKG_VERSION"));

/// Everything the updater needs to know about where it lives and what it is.
#[derive(Debug, Clone)]
pub struct UpdateConfig {
    /// GitHub repository owner, e.g. `definitelynotmaxx`.
    pub owner: String,
    /// GitHub repository name, e.g. `ZackSSH`.
    pub repo: String,
    /// The version of the currently running build (from `CARGO_PKG_VERSION`).
    pub current_version: Version,
    /// Whether pre-release tags should be offered as updates.
    pub include_prereleases: bool,
}

impl UpdateConfig {
    /// Build a config for the default repository and the given current version.
    pub fn new(current_version: Version) -> Self {
        Self {
            owner: DEFAULT_OWNER.to_owned(),
            repo: DEFAULT_REPO.to_owned(),
            current_version,
            include_prereleases: false,
        }
    }

    /// The `releases/latest` API endpoint for this repository.
    pub fn api_url(&self) -> String {
        format!("https://api.github.com/repos/{}/{}/releases/latest", self.owner, self.repo)
    }
}

/// A single downloadable file attached to a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    /// File name, e.g. `zackssh-x86_64-pc-windows-msvc.exe`.
    pub name: String,
    /// Direct download URL (`browser_download_url`).
    pub url: String,
    /// Reported size in bytes (`0` when unknown).
    pub size: u64,
}

/// A release returned by the GitHub API, reduced to what the updater needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    /// Parsed semantic version of `tag_name`.
    pub version: Version,
    /// Raw tag name, e.g. `v0.17.0`.
    pub tag: String,
    /// Human readable release title.
    pub title: String,
    /// Markdown release notes (`body`).
    pub notes: String,
    /// Browser URL of the release page.
    pub url: String,
    /// Whether GitHub marks the release as a pre-release.
    pub prerelease: bool,
    /// Attached assets.
    pub assets: Vec<Asset>,
}

impl ReleaseInfo {
    /// Look up an asset by its exact file name.
    pub fn asset_named(&self, name: &str) -> Option<&Asset> {
        self.assets.iter().find(|asset| asset.name == name)
    }

    /// The `"<binary>.sig"` signature asset that accompanies `binary`.
    pub fn signature_asset(&self, binary: &Asset) -> Option<&Asset> {
        self.asset_named(&format!("{}.sig", binary.name))
    }

    /// The first binary asset matching one of `candidates`, in priority order.
    pub fn select_binary(&self, candidates: &[String]) -> Option<&Asset> {
        for candidate in candidates {
            if let Some(asset) = self.asset_named(candidate) {
                return Some(asset);
            }
        }
        // Fallback: the first non-signature asset that looks like a binary.
        self.assets
            .iter()
            .find(|asset| !asset.name.ends_with(".sig") && asset.name.contains(".exe"))
    }
}

/// Every way the updater can fail. Network and rate-limit failures are kept
/// distinct so the UI can stay silent on the former (a check failure is not
/// worth interrupting the user) and explain the latter.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum UpdateError {
    /// The request could not be made (offline, DNS, TLS, timeout, ...).
    #[error("network error: {0}")]
    Network(String),
    /// The server answered with an unexpected status code.
    #[error("the update server returned HTTP {status}")]
    Http { status: i32 },
    /// The server is rate limiting the client.
    #[error("the update server is rate limiting requests (HTTP {status})")]
    RateLimited { status: i32 },
    /// The response body could not be parsed.
    #[error("could not parse the update response: {0}")]
    Parse(String),
    /// No download matching this platform was found in the release.
    #[error("no compatible download was found in the release")]
    NoAsset,
    /// The downloaded bytes did not match the release signature.
    #[error("the downloaded update could not be verified: {0}")]
    Verify(String),
    /// A filesystem operation failed.
    #[error("I/O error: {0}")]
    Io(String),
    /// The download stopped before `Content-Length` bytes were received.
    #[error("the download is incomplete: received {received} of {total} bytes")]
    Incomplete { received: u64, total: u64 },
    /// The update could not be applied to the running executable.
    #[error("the update could not be applied: {0}")]
    Apply(String),
    /// A write was attempted inside the protected data directory.
    #[error("refusing to write inside the application data directory: {0}")]
    DataDirViolation(String),
}

impl From<std::io::Error> for UpdateError {
    fn from(err: std::io::Error) -> Self {
        UpdateError::Io(err.to_string())
    }
}

/// Raw shape of the subset of the GitHub release JSON we care about.
#[derive(Debug, Deserialize)]
pub(crate) struct RawRelease {
    #[serde(default)]
    pub tag_name: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub assets: Vec<RawAsset>,
}

/// Raw shape of a release asset.
#[derive(Debug, Deserialize)]
pub(crate) struct RawAsset {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
}

/// The version of the library crate, parsed from `CARGO_PKG_VERSION`.
///
/// The desktop app uses its *own* `CARGO_PKG_VERSION`; this helper exists for
/// tests and for callers that want the library version.
pub fn crate_version() -> Version {
    // `CARGO_PKG_VERSION` is always valid semver for our own manifest.
    Version::parse(env!("CARGO_PKG_VERSION")).unwrap_or_else(|_| Version::new(0, 0, 0))
}
