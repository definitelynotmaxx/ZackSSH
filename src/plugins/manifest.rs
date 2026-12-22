//! The plugin manifest (`plugin.toml`).
//!
//! ```toml
//! id = "com.example.cool-plugin"
//! name = "Cool Plugin"
//! version = "1.0.0"
//! author = "..."
//! description = "..."
//! min_host_version = "0.5.0"
//! wasm_entry = "plugin.wasm"
//! icon = "icon.png"
//! capabilities = ["hosts:read", "clipboard:write"]
//! # pricing is reserved; `"free"` is the only value accepted today.
//! pricing = "free"
//! ```
//!
//! The manifest is data only — it is *not* trusted. Declaring a capability here
//! only means the plugin may ask for it; the user still has to grant it, and the
//! runtime enforces the granted set.

use std::path::{Path, PathBuf};

use semver::Version;
use serde::{Deserialize, Serialize};

use super::capability::{Capability, canonicalize};
use super::error::PluginError;

/// Longest accepted plugin id.
pub const MAX_ID_LEN: usize = 128;
/// Longest accepted plugin display name.
pub const MAX_NAME_LEN: usize = 64;

/// Reserved pricing model.
///
/// Only [`Pricing::Free`] exists today. The field is in the manifest from the
/// start so that introducing paid plugins later is additive, not a breaking
/// change to the manifest format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Pricing {
    /// The only model currently accepted.
    #[default]
    Free,
}

/// A parsed `plugin.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginManifest {
    /// Reverse-DNS identifier, e.g. `com.example.cool-plugin`.
    pub id: String,
    /// Human-readable name shown in the UI.
    pub name: String,
    /// Plugin version (semantic version).
    pub version: String,
    /// Author or maintainer.
    pub author: String,
    /// One-line summary.
    pub description: String,
    /// Minimum host version the plugin supports.
    pub min_host_version: String,
    /// Relative path to the WebAssembly module inside the plugin directory.
    pub wasm_entry: String,
    /// Optional relative path to an icon inside the plugin directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Capabilities the plugin may ask the user to grant.
    #[serde(default)]
    pub capabilities: Vec<Capability>,
    /// Reserved; defaults to `"free"`.
    #[serde(default)]
    pub pricing: Pricing,
}

impl PluginManifest {
    /// Parse and validate a manifest against `host_version`.
    pub fn parse(source: &str, host_version: &Version) -> Result<Self, PluginError> {
        let mut manifest: Self = toml::from_str(source)
            .map_err(|err| PluginError::Manifest(format!("invalid plugin.toml: {err}")))?;
        canonicalize(&mut manifest.capabilities);
        manifest.validate(host_version)?;
        Ok(manifest)
    }

    /// Load and validate `plugin.toml` from disk.
    pub fn load(path: &Path, host_version: &Version) -> Result<Self, PluginError> {
        let source = std::fs::read_to_string(path)?;
        Self::parse(&source, host_version)
    }

    /// Validate every field. `host_version` is the running host.
    pub fn validate(&self, host_version: &Version) -> Result<(), PluginError> {
        validate_id(&self.id)?;

        if self.name.trim().is_empty() {
            return Err(PluginError::Manifest("`name` must not be empty".to_owned()));
        }
        if self.name.chars().count() > MAX_NAME_LEN {
            return Err(PluginError::Manifest(format!(
                "`name` must be at most {MAX_NAME_LEN} characters"
            )));
        }
        if self.name.chars().any(char::is_control) {
            return Err(PluginError::Manifest(
                "`name` must not contain control characters".to_owned(),
            ));
        }
        if self.author.trim().is_empty() {
            return Err(PluginError::Manifest("`author` must not be empty".to_owned()));
        }
        if self.description.trim().is_empty() {
            return Err(PluginError::Manifest("`description` must not be empty".to_owned()));
        }
        if self.description.chars().any(char::is_control) {
            return Err(PluginError::Manifest(
                "`description` must not contain control characters".to_owned(),
            ));
        }

        let version = self.parsed_version()?;
        let required = self.parsed_min_host_version()?;
        if &required > host_version {
            return Err(PluginError::HostTooOld {
                required: required.to_string(),
                host: host_version.to_string(),
            });
        }
        // A sanity bound so a nonsense version does not overflow comparisons.
        if version.major > 9999 {
            return Err(PluginError::Manifest(format!("implausible plugin version {version}")));
        }

        validate_relative_path(&self.wasm_entry, "wasm_entry")?;
        if !self.wasm_entry.ends_with(".wasm") {
            return Err(PluginError::Manifest(
                "`wasm_entry` must point at a `.wasm` file".to_owned(),
            ));
        }
        if let Some(icon) = &self.icon {
            validate_relative_path(icon, "icon")?;
        }

        // `deny_unknown_fields` already rejects unknown keys; re-parse the
        // capability list defensively so duplicates are collapsed.
        if self.capabilities.len() > Capability::ALL.len() {
            return Err(PluginError::Manifest(
                "`capabilities` contains more entries than exist in the catalog".to_owned(),
            ));
        }

        Ok(())
    }

    /// The parsed `version`.
    pub fn parsed_version(&self) -> Result<Version, PluginError> {
        Version::parse(self.version.trim()).map_err(|err| {
            PluginError::Manifest(format!("`version` {:?} is not semver: {err}", self.version))
        })
    }

    /// The parsed `min_host_version`.
    pub fn parsed_min_host_version(&self) -> Result<Version, PluginError> {
        Version::parse(self.min_host_version.trim()).map_err(|err| {
            PluginError::Manifest(format!(
                "`min_host_version` {:?} is not semver: {err}",
                self.min_host_version
            ))
        })
    }

    /// The directory name derived from the id (the id is already safe, but this
    /// keeps the mapping in one place).
    pub fn directory_name(&self) -> String {
        self.id.clone()
    }

    /// The absolute path of the wasm entry inside `plugin_dir`.
    pub fn wasm_path(&self, plugin_dir: &Path) -> PathBuf {
        plugin_dir.join(&self.wasm_entry)
    }

    /// The absolute path of the icon inside `plugin_dir`, when present.
    pub fn icon_path(&self, plugin_dir: &Path) -> Option<PathBuf> {
        self.icon.as_ref().map(|icon| plugin_dir.join(icon))
    }
}

/// Validate a plugin id: a lowercase reverse-DNS identifier.
pub fn validate_id(id: &str) -> Result<(), PluginError> {
    if id.is_empty() || id.len() > MAX_ID_LEN {
        return Err(PluginError::InvalidId(id.to_owned()));
    }
    let mut labels = id.split('.');
    let mut labels_seen = 0usize;
    for label in &mut labels {
        labels_seen += 1;
        if label.is_empty() || label.len() > 63 {
            return Err(PluginError::InvalidId(id.to_owned()));
        }
        if !label.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
            return Err(PluginError::InvalidId(id.to_owned()));
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err(PluginError::InvalidId(id.to_owned()));
        }
    }
    if labels_seen < 2 {
        return Err(PluginError::InvalidId(id.to_owned()));
    }
    Ok(())
}

/// Validate that `path` is a safe relative path with no traversal or drive
/// prefix, so it can be joined onto a plugin directory.
fn validate_relative_path(path: &str, field: &str) -> Result<(), PluginError> {
    if path.trim().is_empty() {
        return Err(PluginError::Manifest(format!("`{field}` must not be empty")));
    }
    if path.contains('\\') {
        return Err(PluginError::Manifest(format!("`{field}` must use `/` separators")));
    }
    if path.starts_with('/') || path.contains(':') {
        return Err(PluginError::Manifest(format!("`{field}` must be a relative path")));
    }
    for component in path.split('/') {
        if component.is_empty() || component == "." || component == ".." {
            return Err(PluginError::Manifest(format!(
                "`{field}` must not contain empty or `..` path segments"
            )));
        }
        if component.chars().any(char::is_control) {
            return Err(PluginError::Manifest(format!(
                "`{field}` must not contain control characters"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host() -> Version {
        Version::new(0, 5, 0)
    }

    const GOOD: &str = r#"
id = "com.example.cool-plugin"
name = "Cool Plugin"
version = "1.0.0"
author = "Example Author"
description = "Does something cool."
min_host_version = "0.5.0"
wasm_entry = "plugin.wasm"
icon = "icon.png"
capabilities = ["hosts:read", "clipboard:write"]
"#;

    #[test]
    fn parses_documented_example() {
        let manifest = PluginManifest::parse(GOOD, &host()).unwrap();
        assert_eq!(manifest.id, "com.example.cool-plugin");
        assert_eq!(manifest.name, "Cool Plugin");
        assert_eq!(manifest.parsed_version().unwrap(), Version::new(1, 0, 0));
        assert_eq!(manifest.pricing, Pricing::Free);
        assert_eq!(manifest.capabilities, vec![Capability::HostsRead, Capability::ClipboardWrite]);
        assert_eq!(manifest.wasm_entry, "plugin.wasm");
        assert_eq!(manifest.icon.as_deref(), Some("icon.png"));
    }

    #[test]
    fn pricing_defaults_to_free_and_rejects_others() {
        // Absent pricing defaults to free.
        let manifest = PluginManifest::parse(GOOD, &host()).unwrap();
        assert_eq!(manifest.pricing, Pricing::Free);

        // Explicitly free is fine.
        let with_free = format!("{GOOD}\npricing = \"free\"\n");
        assert!(PluginManifest::parse(&with_free, &host()).is_ok());

        // Anything else is rejected by the format itself.
        let paid = format!("{GOOD}\npricing = \"paid\"\n");
        let err = PluginManifest::parse(&paid, &host()).unwrap_err();
        assert!(err.to_string().contains("paid"), "{err}");
    }

    #[test]
    fn rejects_unknown_fields() {
        let bad = format!("{GOOD}\nsurprise = true\n");
        let err = PluginManifest::parse(&bad, &host()).unwrap_err();
        assert!(
            err.to_string().contains("surprise") || err.to_string().contains("unknown"),
            "{err}"
        );
    }

    #[test]
    fn enforces_min_host_version() {
        let manifest = PluginManifest::parse(GOOD, &host()).unwrap();
        // Exactly the required version is fine...
        assert!(manifest.validate(&Version::new(0, 5, 0)).is_ok());
        // ...newer host is fine...
        assert!(manifest.validate(&Version::new(1, 0, 0)).is_ok());
        // ...older host is rejected with a clear error.
        let err = manifest.validate(&Version::new(0, 4, 9)).unwrap_err();
        assert!(matches!(err, PluginError::HostTooOld { .. }), "{err}");
    }

    #[test]
    fn rejects_bad_ids() {
        for bad in [
            "cool-plugin",        // single label
            "Com.Example",        // uppercase
            "com..example",       // empty label
            "com.example.",       // trailing dot
            ".com.example",       // leading dot
            "com.example_plugin", // underscore
            "com.example-",       // trailing hyphen
            "",                   // empty
        ] {
            let source = GOOD.replace("com.example.cool-plugin", bad);
            let err = PluginManifest::parse(&source, &host()).unwrap_err();
            assert!(matches!(err, PluginError::InvalidId(_)), "id {bad:?} -> {err}");
        }
    }

    #[test]
    fn rejects_unsafe_paths() {
        for bad in ["../evil.wasm", "/abs/plugin.wasm", "a/../b.wasm", "c:\\plugin.wasm"] {
            let source = GOOD.replace("plugin.wasm", bad);
            assert!(PluginManifest::parse(&source, &host()).is_err(), "path {bad:?}");
        }
        // Non-wasm entry.
        let source = GOOD.replace("plugin.wasm", "plugin.txt");
        assert!(PluginManifest::parse(&source, &host()).is_err());
        // Nested but safe is allowed.
        let source = GOOD.replace("plugin.wasm", "bin/plugin.wasm");
        assert!(PluginManifest::parse(&source, &host()).is_ok());
    }

    #[test]
    fn rejects_bad_versions_and_empty_fields() {
        let bad_version = GOOD.replace("version = \"1.0.0\"", "version = \"one\"");
        assert!(PluginManifest::parse(&bad_version, &host()).is_err());

        let bad_min = GOOD.replace("min_host_version = \"0.5.0\"", "min_host_version = \"x\"");
        assert!(PluginManifest::parse(&bad_min, &host()).is_err());

        let empty_name = GOOD.replace("name = \"Cool Plugin\"", "name = \"  \"");
        assert!(PluginManifest::parse(&empty_name, &host()).is_err());

        let empty_author = GOOD.replace("author = \"Example Author\"", "author = \"\"");
        assert!(PluginManifest::parse(&empty_author, &host()).is_err());
    }

    #[test]
    fn duplicate_capabilities_are_collapsed() {
        let source = GOOD.replace(
            "capabilities = [\"hosts:read\", \"clipboard:write\"]",
            "capabilities = [\"hosts:read\", \"hosts:read\", \"clipboard:write\"]",
        );
        let manifest = PluginManifest::parse(&source, &host()).unwrap();
        assert_eq!(manifest.capabilities, vec![Capability::HostsRead, Capability::ClipboardWrite]);
    }

    #[test]
    fn roundtrips_through_toml() {
        let manifest = PluginManifest::parse(GOOD, &host()).unwrap();
        let text = toml::to_string(&manifest).unwrap();
        let again: PluginManifest = toml::from_str(&text).unwrap();
        assert_eq!(again, manifest);
    }
}
