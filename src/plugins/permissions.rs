//! User-granted capabilities and the runtime enforcement check.
//!
//! The manifest says what a plugin *may* ask for; this module models what the
//! user actually approved. Every capability-guarded host function calls
//! [`GrantedCapabilities::require`] at call time, so a plugin that declares
//! `secrets:read` in its manifest but was only granted `hosts:read` is refused
//! at the boundary — the manifest alone never grants access.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::capability::Capability;
use super::error::PluginError;

/// The set of capabilities a user has explicitly approved for one plugin.
///
/// Backed by a `BTreeSet` so iteration and serialization are deterministic
/// (catalog order), which keeps the registry file and the consent dialog
/// stable.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GrantedCapabilities(BTreeSet<Capability>);

impl GrantedCapabilities {
    /// An empty grant.
    pub fn new() -> Self {
        Self::default()
    }

    /// Build a grant from any iterator of capabilities.
    pub fn from_iter_caps(caps: impl IntoIterator<Item = Capability>) -> Self {
        Self(caps.into_iter().collect())
    }

    /// Whether `cap` has been granted.
    pub fn allows(&self, cap: Capability) -> bool {
        self.0.contains(&cap)
    }

    /// Runtime enforcement: succeed only when `cap` was granted.
    ///
    /// This is the single chokepoint every host function funnels through, so
    /// the "reject at runtime, not just at parse time" requirement has one
    /// implementation to test.
    pub fn require(&self, cap: Capability) -> Result<(), PluginError> {
        if self.allows(cap) { Ok(()) } else { Err(PluginError::CapabilityDenied(cap)) }
    }

    /// Add a capability to the grant.
    pub fn insert(&mut self, cap: Capability) {
        self.0.insert(cap);
    }

    /// Remove a capability from the grant.
    pub fn remove(&mut self, cap: Capability) -> bool {
        self.0.remove(&cap)
    }

    /// Iterate the granted capabilities in catalog order.
    pub fn iter(&self) -> impl Iterator<Item = Capability> + '_ {
        self.0.iter().copied()
    }

    /// The granted capabilities as a sorted vector.
    pub fn to_vec(&self) -> Vec<Capability> {
        self.0.iter().copied().collect()
    }

    /// Number of granted capabilities.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether nothing has been granted.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Keep only capabilities that are still declared by `manifest_caps`.
    ///
    /// Used when a plugin update drops a capability: the stale grant is pruned
    /// so the registry cannot accumulate permissions the plugin no longer has.
    pub fn intersect(&self, manifest_caps: &[Capability]) -> Self {
        Self(self.0.iter().copied().filter(|cap| manifest_caps.contains(cap)).collect())
    }
}

impl FromIterator<Capability> for GrantedCapabilities {
    fn from_iter<T: IntoIterator<Item = Capability>>(iter: T) -> Self {
        Self(iter.into_iter().collect())
    }
}

/// The capabilities a manifest declares that the user has *not* yet granted.
///
/// Non-empty means the user must be shown a consent dialog before the plugin
/// can run (or before an update is applied). The result preserves the order of
/// `manifest_caps`, which the manifest parser canonicalizes to catalog order.
pub fn consent_required(
    manifest_caps: &[Capability],
    granted: &GrantedCapabilities,
) -> Vec<Capability> {
    manifest_caps.iter().copied().filter(|cap| !granted.allows(*cap)).collect()
}

/// Whether the plugin may run with the current grant.
///
/// A plugin is runnable when every capability it declares has been granted. A
/// plugin that declares nothing is always runnable.
pub fn is_fully_granted(manifest_caps: &[Capability], granted: &GrantedCapabilities) -> bool {
    consent_required(manifest_caps, granted).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn require_enforces_at_runtime() {
        let granted = GrantedCapabilities::from_iter_caps([Capability::HostsRead]);
        assert!(granted.require(Capability::HostsRead).is_ok());
        // Declared-capability is irrelevant here: only the grant matters.
        assert_eq!(
            granted.require(Capability::SecretsRead),
            Err(PluginError::CapabilityDenied(Capability::SecretsRead))
        );
    }

    #[test]
    fn consent_required_lists_only_missing_caps_in_manifest_order() {
        // The manifest parser canonicalizes to catalog order, so the input here
        // is already sorted.
        let manifest = [Capability::HostsRead, Capability::NetworkHttp, Capability::SecretsRead];
        let granted = GrantedCapabilities::from_iter_caps([Capability::HostsRead]);
        let needed = consent_required(&manifest, &granted);
        assert_eq!(needed, vec![Capability::NetworkHttp, Capability::SecretsRead]);
        assert!(!is_fully_granted(&manifest, &granted));

        let full = GrantedCapabilities::from_iter_caps(manifest);
        assert!(consent_required(&manifest, &full).is_empty());
        assert!(is_fully_granted(&manifest, &full));
    }

    #[test]
    fn update_with_new_capability_needs_fresh_consent() {
        // v1 granted hosts:read.
        let v1_manifest = [Capability::HostsRead];
        let mut granted = GrantedCapabilities::from_iter_caps([Capability::HostsRead]);
        assert!(is_fully_granted(&v1_manifest, &granted));

        // v2 adds secrets:read. The old grant does NOT satisfy it...
        let v2_manifest = [Capability::HostsRead, Capability::SecretsRead];
        assert_eq!(consent_required(&v2_manifest, &granted), vec![Capability::SecretsRead]);
        assert!(!is_fully_granted(&v2_manifest, &granted));
        // ...and it is still refused at runtime until approved.
        assert_eq!(
            granted.require(Capability::SecretsRead),
            Err(PluginError::CapabilityDenied(Capability::SecretsRead))
        );

        // Approving it makes the plugin runnable again.
        granted.insert(Capability::SecretsRead);
        assert!(is_fully_granted(&v2_manifest, &granted));
    }

    #[test]
    fn intersect_prunes_capabilities_dropped_by_an_update() {
        let granted = GrantedCapabilities::from_iter_caps([
            Capability::HostsRead,
            Capability::SecretsRead,
            Capability::ClipboardWrite,
        ]);
        // The new manifest no longer declares secrets:read.
        let pruned = granted.intersect(&[Capability::HostsRead, Capability::ClipboardWrite]);
        assert_eq!(pruned.to_vec(), vec![Capability::HostsRead, Capability::ClipboardWrite]);
        assert!(!pruned.allows(Capability::SecretsRead));
    }

    #[test]
    fn serialization_is_deterministic_and_roundtrips() {
        let granted = GrantedCapabilities::from_iter_caps([
            Capability::ClipboardWrite,
            Capability::HostsRead,
            Capability::HostsRead,
        ]);
        let json = serde_json::to_string(&granted).unwrap();
        assert_eq!(json, r#"["hosts:read","clipboard:write"]"#);
        let back: GrantedCapabilities = serde_json::from_str(&json).unwrap();
        assert_eq!(back, granted);
        assert_eq!(back.len(), 2);
    }
}
