//! The host's fixed capability catalog.
//!
//! A plugin can only ask for capabilities that appear in this enum — the list
//! is compiled into the host and cannot be extended by a plugin manifest. Each
//! capability maps to a small set of host functions, and every one of those
//! functions re-checks the *user-granted* set at call time (see
//! [`crate::plugins::permissions`]).
//!
//! The string form (`"hosts:read"`, `"network:http"`, ...) is the on-the-wire
//! spelling used in `plugin.toml` and in the store index, so it is what the
//! serde impls and [`Capability::parse`] deal in.

use std::fmt;
use std::str::FromStr;

use serde::de::{self, Deserializer};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};

use super::error::PluginError;

/// A single permission a plugin can request.
///
/// The order of the variants is the order the UI lists them in and the order
/// they are serialized in, chosen to put the sensitive capabilities last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Capability {
    /// Read the saved host list (names, addresses, users, auth method).
    HostsRead,
    /// Create, edit or delete saved hosts.
    HostsWrite,
    /// Read the terminal scrollback and current screen.
    TerminalRead,
    /// Send input to the terminal / running session.
    TerminalWrite,
    /// Read the system clipboard.
    ClipboardRead,
    /// Write to the system clipboard.
    ClipboardWrite,
    /// Perform HTTP requests through the host's `host_http_fetch`.
    NetworkHttp,
    /// Read and write the plugin's isolated key-value store.
    StoragePlugin,
    /// Show desktop notifications.
    NotificationsShow,
    /// Read decrypted secrets: saved passwords and private key material.
    SecretsRead,
}

impl Capability {
    /// The complete catalog, in display order.
    pub const ALL: [Capability; 10] = [
        Capability::HostsRead,
        Capability::HostsWrite,
        Capability::TerminalRead,
        Capability::TerminalWrite,
        Capability::ClipboardRead,
        Capability::ClipboardWrite,
        Capability::NetworkHttp,
        Capability::StoragePlugin,
        Capability::NotificationsShow,
        Capability::SecretsRead,
    ];

    /// The canonical wire string, e.g. `"hosts:read"`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Capability::HostsRead => "hosts:read",
            Capability::HostsWrite => "hosts:write",
            Capability::TerminalRead => "terminal:read",
            Capability::TerminalWrite => "terminal:write",
            Capability::ClipboardRead => "clipboard:read",
            Capability::ClipboardWrite => "clipboard:write",
            Capability::NetworkHttp => "network:http",
            Capability::StoragePlugin => "storage:plugin",
            Capability::NotificationsShow => "notifications:show",
            Capability::SecretsRead => "secrets:read",
        }
    }

    /// Parse a wire string, rejecting anything outside the catalog.
    pub fn parse(value: &str) -> Result<Self, PluginError> {
        match value.trim() {
            "hosts:read" => Ok(Capability::HostsRead),
            "hosts:write" => Ok(Capability::HostsWrite),
            "terminal:read" => Ok(Capability::TerminalRead),
            "terminal:write" => Ok(Capability::TerminalWrite),
            "clipboard:read" => Ok(Capability::ClipboardRead),
            "clipboard:write" => Ok(Capability::ClipboardWrite),
            "network:http" => Ok(Capability::NetworkHttp),
            "storage:plugin" => Ok(Capability::StoragePlugin),
            "notifications:show" => Ok(Capability::NotificationsShow),
            "secrets:read" => Ok(Capability::SecretsRead),
            other => Err(PluginError::UnknownCapability(other.to_owned())),
        }
    }

    /// How dangerous the capability is, for badges and sort order.
    pub const fn risk(self) -> Risk {
        match self {
            Capability::HostsRead
            | Capability::TerminalRead
            | Capability::ClipboardRead
            | Capability::StoragePlugin
            | Capability::NotificationsShow => Risk::Low,
            Capability::ClipboardWrite => Risk::Low,
            Capability::HostsWrite | Capability::TerminalWrite => Risk::Medium,
            Capability::NetworkHttp => Risk::High,
            Capability::SecretsRead => Risk::Critical,
        }
    }

    /// One-line explanation shown in the install-consent dialog.
    pub const fn description(self) -> &'static str {
        match self {
            Capability::HostsRead => "See your saved hosts (names, addresses and users).",
            Capability::HostsWrite => "Create, edit and delete saved hosts.",
            Capability::TerminalRead => "Read the terminal output of your sessions.",
            Capability::TerminalWrite => "Send input to your terminal sessions.",
            Capability::ClipboardRead => "Read the contents of the system clipboard.",
            Capability::ClipboardWrite => "Copy text to the system clipboard.",
            Capability::NetworkHttp => "Send data to servers on the internet.",
            Capability::StoragePlugin => "Keep its own private notes (isolated per plugin).",
            Capability::NotificationsShow => "Show desktop notifications.",
            Capability::SecretsRead => "Read your decrypted passwords and private keys.",
        }
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Capability {
    type Err = PluginError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl Serialize for Capability {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Capability {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Capability::parse(&raw).map_err(de::Error::custom)
    }
}

/// A coarse risk tier attached to a capability or a whole plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Risk {
    /// Harmless on its own.
    Low,
    /// Can change the user's data or sessions.
    Medium,
    /// Can talk to the network.
    High,
    /// Can read secrets — the highest tier.
    Critical,
}

impl Risk {
    /// Short label for the badge.
    pub const fn label(self) -> &'static str {
        match self {
            Risk::Low => "low risk",
            Risk::Medium => "medium risk",
            Risk::High => "network access",
            Risk::Critical => "reads secrets",
        }
    }
}

/// The highest risk among `capabilities`, or [`Risk::Low`] for an empty list.
pub fn highest_risk(capabilities: &[Capability]) -> Risk {
    capabilities.iter().map(|cap| cap.risk()).max().unwrap_or(Risk::Low)
}

/// Whether a plugin can both read secrets *and* reach the network.
///
/// This is the classic exfiltration path (read a password, POST it somewhere),
/// so the store and the consent dialog must flag it prominently.
pub fn is_exfiltration_risk(capabilities: &[Capability]) -> bool {
    capabilities.contains(&Capability::SecretsRead)
        && capabilities.contains(&Capability::NetworkHttp)
}

/// The warning text used for the exfiltration badge.
pub const EXFILTRATION_WARNING: &str = "Can read your passwords and send data to the internet.";

/// Sort a capability list into catalog order and drop duplicates.
pub fn canonicalize(capabilities: &mut Vec<Capability>) {
    capabilities.sort();
    capabilities.dedup();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_through_wire_strings() {
        for cap in Capability::ALL {
            assert_eq!(Capability::parse(cap.as_str()), Ok(cap));
            assert_eq!(cap.to_string(), cap.as_str());
            assert_eq!(cap.as_str().parse::<Capability>(), Ok(cap));
        }
    }

    #[test]
    fn rejects_unknown_capabilities() {
        assert_eq!(
            Capability::parse("filesystem:read"),
            Err(PluginError::UnknownCapability("filesystem:read".to_owned()))
        );
        // Whitespace is trimmed, but the spelling must be exact.
        assert_eq!(Capability::parse("  hosts:read \n"), Ok(Capability::HostsRead));
        assert!(Capability::parse("hosts_read").is_err());
        assert!(Capability::parse("").is_err());
    }

    #[test]
    fn serde_uses_wire_strings() {
        let caps = vec![Capability::HostsRead, Capability::SecretsRead, Capability::NetworkHttp];
        let json = serde_json::to_string(&caps).unwrap();
        assert_eq!(json, r#"["hosts:read","secrets:read","network:http"]"#);
        let back: Vec<Capability> = serde_json::from_str(&json).unwrap();
        assert_eq!(back, caps);

        let err = serde_json::from_str::<Capability>("\"nope:no\"").unwrap_err();
        assert!(err.to_string().contains("unknown capability"), "{err}");
    }

    #[test]
    fn secrets_is_the_highest_risk() {
        assert_eq!(Capability::SecretsRead.risk(), Risk::Critical);
        assert_eq!(Capability::NetworkHttp.risk(), Risk::High);
        assert_eq!(Capability::HostsWrite.risk(), Risk::Medium);
        assert_eq!(Capability::HostsRead.risk(), Risk::Low);

        assert_eq!(highest_risk(&[]), Risk::Low);
        assert_eq!(highest_risk(&[Capability::HostsRead, Capability::SecretsRead]), Risk::Critical);
    }

    #[test]
    fn exfiltration_badge_requires_both_capabilities() {
        // Both together: the dangerous combination.
        assert!(is_exfiltration_risk(&[Capability::SecretsRead, Capability::NetworkHttp]));
        // Either alone is not flagged.
        assert!(!is_exfiltration_risk(&[Capability::SecretsRead]));
        assert!(!is_exfiltration_risk(&[Capability::NetworkHttp]));
        assert!(!is_exfiltration_risk(&[Capability::HostsRead, Capability::ClipboardWrite]));
        assert!(!is_exfiltration_risk(&[]));
    }

    #[test]
    fn canonicalize_sorts_and_dedups() {
        let mut caps = vec![Capability::SecretsRead, Capability::HostsRead, Capability::HostsRead];
        canonicalize(&mut caps);
        assert_eq!(caps, vec![Capability::HostsRead, Capability::SecretsRead]);
    }
}
