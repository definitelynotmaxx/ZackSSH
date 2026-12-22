//! The registry of installed plugins.
//!
//! The registry is the host's record of *what is installed* and *what the user
//! granted*. It persists as `registry.toml` under the plugins data directory and
//! is the single source of truth the runtime consults before instantiating a
//! plugin: an entry that is disabled, or whose declared capabilities are not
//! fully granted, is never run.
//!
//! ## Update consent
//!
//! When a plugin is updated to a version that declares *new* capabilities, the
//! stale grants are pruned and the new capabilities are left ungranted — the
//! update is staged and [`PluginRegistry::stage_update`] reports the
//! capabilities the user must re-approve. Nothing is ever auto-granted.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::capability::{Capability, canonicalize};
use super::error::PluginError;
use super::manifest::{PluginManifest, validate_id};
use super::permissions::{GrantedCapabilities, consent_required, is_fully_granted};

/// One installed plugin: its manifest, the user's grant and its on/off state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstalledPlugin {
    /// The parsed manifest that was installed.
    pub manifest: PluginManifest,
    /// Capabilities the user has explicitly approved.
    #[serde(default)]
    pub granted: GrantedCapabilities,
    /// Whether the plugin is allowed to run at all.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// SHA-256 of the wasm module currently on disk (for the update hint and a
    /// tamper check on load).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_sha256: Option<String>,
    /// The repository the plugin was installed from, when it came from the
    /// store index (as opposed to a manual install).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_repo: Option<String>,
}

fn default_true() -> bool {
    true
}

impl InstalledPlugin {
    /// Build an entry from a manifest with an empty grant.
    pub fn new(manifest: PluginManifest) -> Self {
        Self {
            manifest,
            granted: GrantedCapabilities::new(),
            enabled: true,
            installed_sha256: None,
            source_repo: None,
        }
    }

    /// The plugin id.
    pub fn id(&self) -> &str {
        &self.manifest.id
    }

    /// The capabilities the manifest declares.
    pub fn capabilities(&self) -> &[Capability] {
        &self.manifest.capabilities
    }

    /// Whether every declared capability has been granted.
    pub fn is_fully_granted(&self) -> bool {
        is_fully_granted(&self.manifest.capabilities, &self.granted)
    }

    /// The declared capabilities the user has not yet granted.
    pub fn pending_consent(&self) -> Vec<Capability> {
        consent_required(&self.manifest.capabilities, &self.granted)
    }

    /// Whether the plugin may actually run right now (enabled *and* fully
    /// granted). This is the gate the runtime checks before instantiating it.
    pub fn is_runnable(&self) -> bool {
        self.enabled && self.is_fully_granted()
    }

    /// Grant one capability.
    pub fn grant(&mut self, cap: Capability) {
        self.granted.insert(cap);
    }

    /// Revoke one capability.
    pub fn revoke(&mut self, cap: Capability) -> bool {
        self.granted.remove(cap)
    }

    /// Replace the grant wholesale (used by the consent dialog after the user
    /// approves or edits the requested set).
    pub fn set_granted(&mut self, granted: GrantedCapabilities) {
        self.granted = granted;
    }
}

/// On-disk shape of `registry.toml`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RegistryFile {
    #[serde(default, rename = "plugin")]
    plugins: Vec<InstalledPlugin>,
}

/// The set of installed plugins.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PluginRegistry {
    plugins: Vec<InstalledPlugin>,
}

impl PluginRegistry {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Load `registry.toml`, returning an empty registry when the file does not
    /// exist yet.
    pub fn load(path: &Path) -> Result<Self, PluginError> {
        match std::fs::read_to_string(path) {
            Ok(source) => {
                let file: RegistryFile = toml::from_str(&source)
                    .map_err(|err| PluginError::Io(format!("invalid registry: {err}")))?;
                let mut registry = Self { plugins: file.plugins };
                registry.canonicalize();
                Ok(registry)
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::new()),
            Err(err) => Err(err.into()),
        }
    }

    /// Persist the registry atomically.
    pub fn save(&self, path: &Path) -> Result<(), PluginError> {
        let body = toml::to_string(&RegistryFile { plugins: self.plugins.clone() })
            .map_err(|err| PluginError::Io(format!("could not serialize registry: {err}")))?;
        write_atomic(path, &body)
    }

    /// Every entry, in install order.
    pub fn plugins(&self) -> &[InstalledPlugin] {
        &self.plugins
    }

    /// Number of installed plugins.
    pub fn len(&self) -> usize {
        self.plugins.len()
    }

    /// Whether nothing is installed.
    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }

    /// Find an entry by id.
    pub fn get(&self, id: &str) -> Option<&InstalledPlugin> {
        self.plugins.iter().find(|plugin| plugin.id() == id)
    }

    /// Find an entry by id, mutably.
    pub fn get_mut(&mut self, id: &str) -> Option<&mut InstalledPlugin> {
        self.plugins.iter_mut().find(|plugin| plugin.id() == id)
    }

    /// Whether a plugin is installed.
    pub fn contains(&self, id: &str) -> bool {
        self.get(id).is_some()
    }

    /// Insert or replace an entry (used on install and on update completion).
    pub fn put(&mut self, plugin: InstalledPlugin) {
        match self.plugins.iter_mut().find(|existing| existing.id() == plugin.id()) {
            Some(existing) => *existing = plugin,
            None => self.plugins.push(plugin),
        }
        self.canonicalize();
    }

    /// Remove an entry, returning it when it existed.
    pub fn remove(&mut self, id: &str) -> Option<InstalledPlugin> {
        let index = self.plugins.iter().position(|plugin| plugin.id() == id)?;
        Some(self.plugins.remove(index))
    }

    /// Enable or disable a plugin, returning whether the id was found.
    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> bool {
        match self.get_mut(id) {
            Some(plugin) => {
                plugin.enabled = enabled;
                true
            }
            None => false,
        }
    }

    /// Grant a capability to an installed plugin.
    pub fn grant(&mut self, id: &str, cap: Capability) -> Result<(), PluginError> {
        let plugin = self.get_mut(id).ok_or_else(|| PluginError::NotInstalled(id.to_owned()))?;
        plugin.grant(cap);
        Ok(())
    }

    /// The plugins that are enabled and fully granted — the set the runtime may
    /// load.
    pub fn runnable(&self) -> impl Iterator<Item = &InstalledPlugin> {
        self.plugins.iter().filter(|plugin| plugin.is_runnable())
    }

    /// Stage an update: adopt `new_manifest` for `id`, pruning grants the new
    /// version no longer declares, and return the capabilities that now need
    /// fresh consent.
    ///
    /// This is the core of the "new capability in an update triggers re-consent"
    /// requirement: existing grants are kept for capabilities that persist,
    /// dropped for ones the update removed, and *never* extended for new ones.
    pub fn stage_update(
        &mut self,
        id: &str,
        new_manifest: PluginManifest,
    ) -> Result<Vec<Capability>, PluginError> {
        if new_manifest.id != id {
            return Err(PluginError::Manifest(format!(
                "manifest id {:?} does not match update target {id:?}",
                new_manifest.id
            )));
        }
        let plugin = self.get_mut(id).ok_or_else(|| PluginError::NotInstalled(id.to_owned()))?;
        // Keep only grants the new version still declares.
        plugin.granted = plugin.granted.intersect(&new_manifest.capabilities);
        plugin.manifest = new_manifest;
        Ok(plugin.pending_consent())
    }

    /// Re-validate and sort every entry: capabilities canonicalised, duplicate
    /// ids dropped (keeping the first), and entries ordered by id for stable
    /// output.
    fn canonicalize(&mut self) {
        for plugin in &mut self.plugins {
            canonicalize(&mut plugin.manifest.capabilities);
        }
        let mut seen = std::collections::BTreeSet::new();
        self.plugins.retain(|plugin| seen.insert(plugin.id().to_owned()));
        self.plugins.sort_by(|a, b| a.id().cmp(b.id()));
    }

    /// Validate that every entry is internally consistent (used on load).
    pub fn validate(&self, host_version: &semver::Version) -> Result<(), PluginError> {
        for plugin in &self.plugins {
            validate_id(plugin.id())?;
            plugin.manifest.validate(host_version)?;
        }
        Ok(())
    }
}

/// Write `content` to `path` atomically (temp file + rename).
fn write_atomic(path: &Path, content: &str) -> Result<(), PluginError> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut tmp = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    tmp.push(".tmp");
    let tmp_path: PathBuf = path.with_file_name(tmp);
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp_path)?;
        file.write_all(content.as_bytes())?;
        file.flush()?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(err) = result {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err.into());
    }
    if let Err(err) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use semver::Version;

    use super::super::manifest::Pricing;

    fn manifest(id: &str, caps: &[Capability]) -> PluginManifest {
        PluginManifest {
            id: id.to_owned(),
            name: "Test".to_owned(),
            version: "1.0.0".to_owned(),
            author: "A".to_owned(),
            description: "d".to_owned(),
            min_host_version: "0.1.0".to_owned(),
            wasm_entry: "plugin.wasm".to_owned(),
            icon: None,
            capabilities: caps.to_vec(),
            pricing: Pricing::Free,
        }
    }

    #[test]
    fn put_get_remove_roundtrip() {
        let mut registry = PluginRegistry::new();
        registry.put(InstalledPlugin::new(manifest("com.example.a", &[Capability::HostsRead])));
        assert!(registry.contains("com.example.a"));
        assert_eq!(registry.len(), 1);

        // put replaces rather than duplicating.
        registry.put(InstalledPlugin::new(manifest("com.example.a", &[Capability::HostsWrite])));
        assert_eq!(registry.len(), 1);
        assert_eq!(
            registry.get("com.example.a").unwrap().capabilities(),
            &[Capability::HostsWrite]
        );

        assert!(registry.remove("com.example.a").is_some());
        assert!(registry.is_empty());
        assert!(registry.remove("com.example.a").is_none());
    }

    #[test]
    fn runnable_requires_enabled_and_fully_granted() {
        let mut registry = PluginRegistry::new();
        let mut plugin = InstalledPlugin::new(manifest("com.example.a", &[Capability::HostsRead]));
        // No grant yet: not runnable even though enabled.
        assert!(!plugin.is_runnable());
        assert_eq!(plugin.pending_consent(), vec![Capability::HostsRead]);
        plugin.grant(Capability::HostsRead);
        assert!(plugin.is_runnable());

        // Disabling removes it from the runnable set even when fully granted.
        registry.put(plugin);
        assert_eq!(registry.runnable().count(), 1);
        assert!(registry.set_enabled("com.example.a", false));
        assert_eq!(registry.runnable().count(), 0);
        assert!(!registry.set_enabled("com.example.missing", false));
    }

    #[test]
    fn update_with_new_capability_needs_fresh_consent() {
        let mut registry = PluginRegistry::new();
        let mut plugin = InstalledPlugin::new(manifest(
            "com.example.a",
            &[Capability::HostsRead, Capability::ClipboardWrite],
        ));
        plugin.grant(Capability::HostsRead);
        plugin.grant(Capability::ClipboardWrite);
        registry.put(plugin);
        assert!(registry.get("com.example.a").unwrap().is_fully_granted());

        // v2 adds secrets:read and drops clipboard:write.
        let needed = registry
            .stage_update(
                "com.example.a",
                manifest("com.example.a", &[Capability::HostsRead, Capability::SecretsRead]),
            )
            .unwrap();

        // The new capability needs consent; the dropped one is pruned.
        assert_eq!(needed, vec![Capability::SecretsRead]);
        let plugin = registry.get("com.example.a").unwrap();
        assert!(plugin.granted.allows(Capability::HostsRead));
        assert!(!plugin.granted.allows(Capability::ClipboardWrite));
        assert!(!plugin.granted.allows(Capability::SecretsRead));
        // Not runnable until the user approves the new capability.
        assert!(!plugin.is_runnable());

        registry.grant("com.example.a", Capability::SecretsRead).unwrap();
        assert!(registry.get("com.example.a").unwrap().is_runnable());
    }

    #[test]
    fn stage_update_rejects_mismatched_or_missing_id() {
        let mut registry = PluginRegistry::new();
        registry.put(InstalledPlugin::new(manifest("com.example.a", &[])));
        assert!(registry.stage_update("com.example.a", manifest("com.example.b", &[])).is_err());
        assert!(
            registry
                .stage_update("com.example.missing", manifest("com.example.missing", &[]))
                .is_err()
        );
    }

    #[test]
    fn persists_and_reloads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("registry.toml");

        let mut registry = PluginRegistry::new();
        let mut plugin = InstalledPlugin::new(manifest("com.example.a", &[Capability::HostsRead]));
        plugin.grant(Capability::HostsRead);
        plugin.installed_sha256 = Some("ab".repeat(32));
        plugin.source_repo = Some("https://github.com/example/a".to_owned());
        registry.put(plugin);
        registry.put(InstalledPlugin::new(manifest("com.example.b", &[Capability::SecretsRead])));
        registry.save(&path).unwrap();

        let loaded = PluginRegistry::load(&path).unwrap();
        assert_eq!(loaded.len(), 2);
        let a = loaded.get("com.example.a").unwrap();
        assert!(a.granted.allows(Capability::HostsRead));
        assert_eq!(a.installed_sha256.as_deref(), Some("ab".repeat(32).as_str()));
        assert_eq!(a.source_repo.as_deref(), Some("https://github.com/example/a"));
        // b was never granted anything, so it is not runnable.
        assert!(!loaded.get("com.example.b").unwrap().is_runnable());
    }

    #[test]
    fn loading_a_missing_file_yields_empty_registry() {
        let dir = tempfile::tempdir().unwrap();
        let registry = PluginRegistry::load(&dir.path().join("nope.toml")).unwrap();
        assert!(registry.is_empty());
    }

    #[test]
    fn validate_checks_manifests() {
        let mut registry = PluginRegistry::new();
        registry.put(InstalledPlugin::new(manifest("com.example.a", &[Capability::HostsRead])));
        assert!(registry.validate(&Version::new(0, 1, 0)).is_ok());
        // A host older than the manifest requires is rejected.
        assert!(registry.validate(&Version::new(0, 0, 1)).is_err());
    }
}
