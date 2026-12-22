//! The plugin store index (`plugins.json`).
//!
//! The index lives in a separate, human-reviewed repository
//! (`zackssh-plugins-index`) and is the only source of truth the app trusts for
//! *what exists* and *what its checksum is*. New plugins and updates reach it
//! only through a pull request that a maintainer reviews and merges by hand —
//! see the review note below.
//!
//! ```json
//! { "plugins": [
//!   { "id": "com.example.cool-plugin", "name": "Cool Plugin",
//!     "repo_url": "https://github.com/example/zackssh-plugin-cool",
//!     "latest_version": "1.0.0", "capabilities": ["hosts:read"],
//!     "sha256": "<64 lowercase hex>", "author": "Example Author" }
//! ] }
//! ```
//!
//! ## Review process (human, outside this code)
//!
//! Every change to the index — a new plugin or a version bump — must arrive as a
//! pull request against `zackssh-plugins-index`. A maintainer reviews the diff
//! and, crucially, the pinned `sha256`: the checksum is what binds a version to
//! the exact bytes the app will install, so it must be recomputed from the
//! plugin's GitHub release and confirmed to match the review of the source.
//! Nothing is merged until that review passes. This code cannot enforce a human
//! process; it only *consumes* the reviewed result and re-checks the hash at
//! install time.

use semver::Version;
use serde::{Deserialize, Serialize};

use super::capability::{Capability, canonicalize};
use super::error::PluginError;
use super::manifest::validate_id;

/// The wasm asset name expected inside each plugin's GitHub release.
pub const DEFAULT_WASM_ASSET: &str = "plugin.wasm";

/// One plugin listed in the index.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginIndexEntry {
    /// Reverse-DNS plugin id (matches the manifest's `id`).
    pub id: String,
    /// Display name.
    pub name: String,
    /// Repository the release is downloaded from, e.g.
    /// `https://github.com/example/zackssh-plugin-cool`.
    pub repo_url: String,
    /// The newest published version.
    pub latest_version: String,
    /// Capabilities the version declares (mirrors the manifest, for badges).
    pub capabilities: Vec<Capability>,
    /// SHA-256 of the release's wasm asset, lowercase hex.
    pub sha256: String,
    /// Author or maintainer.
    pub author: String,
}

impl PluginIndexEntry {
    /// The parsed `latest_version`.
    pub fn latest(&self) -> Result<Version, PluginError> {
        Version::parse(self.latest_version.trim()).map_err(|err| {
            PluginError::Index(format!(
                "plugin {:?} has an invalid latest_version {:?}: {err}",
                self.id, self.latest_version
            ))
        })
    }

    /// The direct download URL of the wasm asset for this version.
    ///
    /// Derived from `repo_url` and `latest_version`, following GitHub's release
    /// asset convention (`/releases/download/v<version>/<asset>`).
    pub fn wasm_download_url(&self) -> String {
        format!(
            "{}/releases/download/v{}/{}",
            self.repo_url.trim_end_matches('/'),
            self.latest_version.trim(),
            DEFAULT_WASM_ASSET
        )
    }

    /// The release page URL (for a "view source" link and the changelog).
    pub fn release_url(&self) -> String {
        format!(
            "{}/releases/tag/v{}",
            self.repo_url.trim_end_matches('/'),
            self.latest_version.trim()
        )
    }

    fn validate(&self) -> Result<(), PluginError> {
        validate_id(&self.id)?;
        if self.name.trim().is_empty() {
            return Err(PluginError::Index(format!("plugin {:?} has an empty name", self.id)));
        }
        if self.author.trim().is_empty() {
            return Err(PluginError::Index(format!("plugin {:?} has no author", self.id)));
        }
        if !(self.repo_url.starts_with("https://") || self.repo_url.starts_with("http://")) {
            return Err(PluginError::Index(format!(
                "plugin {:?} has a repo_url that is not an http(s) URL",
                self.id
            )));
        }
        self.latest()?;
        validate_sha256(&self.sha256)?;
        Ok(())
    }
}

/// The whole `plugins.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginIndex {
    /// Every listed plugin.
    #[serde(default)]
    pub plugins: Vec<PluginIndexEntry>,
}

impl PluginIndex {
    /// Parse and validate `plugins.json`.
    pub fn parse(source: &str) -> Result<Self, PluginError> {
        let mut index: Self = serde_json::from_str(source)
            .map_err(|err| PluginError::Index(format!("invalid plugins.json: {err}")))?;
        for entry in &mut index.plugins {
            canonicalize(&mut entry.capabilities);
            entry.validate()?;
        }
        // Duplicate ids would make the store ambiguous.
        for (i, entry) in index.plugins.iter().enumerate() {
            if index.plugins.iter().skip(i + 1).any(|other| other.id == entry.id) {
                return Err(PluginError::Index(format!("duplicate plugin id {:?}", entry.id)));
            }
        }
        Ok(index)
    }

    /// Find an entry by id.
    pub fn find(&self, id: &str) -> Option<&PluginIndexEntry> {
        self.plugins.iter().find(|entry| entry.id == id)
    }

    /// Number of listed plugins.
    pub fn len(&self) -> usize {
        self.plugins.len()
    }

    /// Whether the index is empty.
    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }

    /// Entries whose id or name contains `query` (case-insensitive), in index
    /// order. An empty query matches everything.
    pub fn search(&self, query: &str) -> Vec<&PluginIndexEntry> {
        let needle = query.trim().to_lowercase();
        self.plugins
            .iter()
            .filter(|entry| {
                needle.is_empty()
                    || entry.id.to_lowercase().contains(&needle)
                    || entry.name.to_lowercase().contains(&needle)
            })
            .collect()
    }
}

/// Whether the index offers a newer version than `installed`.
pub fn update_available(
    installed: &Version,
    entry: &PluginIndexEntry,
) -> Result<bool, PluginError> {
    Ok(entry.latest()? > *installed)
}

/// Validate a SHA-256 hex string: exactly 64 lowercase hex characters.
pub fn validate_sha256(value: &str) -> Result<(), PluginError> {
    let trimmed = value.trim();
    if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(PluginError::Index(format!("sha256 must be 64 hex characters, got {value:?}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const INDEX: &str = r#"
{
  "plugins": [
    {
      "id": "com.example.cool-plugin",
      "name": "Cool Plugin",
      "repo_url": "https://github.com/example/zackssh-plugin-cool",
      "latest_version": "1.2.0",
      "capabilities": ["hosts:read", "clipboard:write"],
      "sha256": "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
      "author": "Example Author"
    },
    {
      "id": "com.example.risky",
      "name": "Risky Plugin",
      "repo_url": "https://github.com/example/zackssh-plugin-risky",
      "latest_version": "0.1.0",
      "capabilities": ["secrets:read", "network:http"],
      "sha256": "0000000000000000000000000000000000000000000000000000000000000000",
      "author": "Someone"
    }
  ]
}
"#;

    #[test]
    fn parses_and_derives_urls() {
        let index = PluginIndex::parse(INDEX).unwrap();
        assert_eq!(index.len(), 2);
        let entry = index.find("com.example.cool-plugin").unwrap();
        assert_eq!(entry.latest().unwrap(), Version::new(1, 2, 0));
        assert_eq!(
            entry.wasm_download_url(),
            "https://github.com/example/zackssh-plugin-cool/releases/download/v1.2.0/plugin.wasm"
        );
        assert_eq!(
            entry.release_url(),
            "https://github.com/example/zackssh-plugin-cool/releases/tag/v1.2.0"
        );
    }

    #[test]
    fn search_matches_id_and_name() {
        let index = PluginIndex::parse(INDEX).unwrap();
        assert_eq!(index.search("").len(), 2);
        assert_eq!(index.search("RISKY").len(), 1);
        assert_eq!(index.search("cool").len(), 1);
        assert_eq!(index.search("nope").len(), 0);
    }

    #[test]
    fn update_available_uses_semver() {
        let index = PluginIndex::parse(INDEX).unwrap();
        let entry = index.find("com.example.cool-plugin").unwrap();
        assert!(update_available(&Version::new(1, 0, 0), entry).unwrap());
        assert!(!update_available(&Version::new(1, 2, 0), entry).unwrap());
        assert!(!update_available(&Version::new(2, 0, 0), entry).unwrap());
    }

    #[test]
    fn rejects_bad_entries() {
        // Bad checksum.
        let bad_hash = INDEX.replace(
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            "not-a-hash",
        );
        assert!(PluginIndex::parse(&bad_hash).is_err());

        // Bad id.
        let bad_id = INDEX.replace("com.example.cool-plugin", "CoolPlugin");
        assert!(PluginIndex::parse(&bad_id).is_err());

        // Non-http repo url.
        let bad_url = INDEX.replace("https://github.com/example/zackssh-plugin-cool", "ftp://x");
        assert!(PluginIndex::parse(&bad_url).is_err());

        // Unknown capability.
        let bad_cap = INDEX.replace("\"hosts:read\", \"clipboard:write\"", "\"fs:read\"");
        assert!(PluginIndex::parse(&bad_cap).is_err());
    }

    #[test]
    fn rejects_duplicate_ids() {
        let dup = r#"{"plugins":[
            {"id":"com.a.b","name":"A","repo_url":"https://x/y","latest_version":"1.0.0","capabilities":[],"sha256":"0000000000000000000000000000000000000000000000000000000000000000","author":"x"},
            {"id":"com.a.b","name":"A again","repo_url":"https://x/z","latest_version":"2.0.0","capabilities":[],"sha256":"0000000000000000000000000000000000000000000000000000000000000000","author":"x"}
        ]}"#;
        assert!(PluginIndex::parse(dup).is_err());
    }
}
