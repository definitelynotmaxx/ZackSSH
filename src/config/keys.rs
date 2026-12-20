//! Managed SSH keys: data model and TOML persistence.
//!
//! A "key" here is a private key file that ZackSSH has imported into its own
//! key directory (`<config>/keys/`). Each entry has a stable [`Uuid`] so that
//! hosts and `.zackkey` exports can refer to a key independently of its file
//! name or path.
//!
//! ```toml
//! [[key]]
//! id = "...uuid..."
//! name = "work-ed25519"
//! key_type = "ed25519"
//! comment = "work laptop"      # optional
//! file = "work-ed25519"        # file name inside <config>/keys/
//! created_at = "2026-01-01T00:00:00Z"
//! ```

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{ConfigError, read_optional, write_atomic};

const KEYS_HEADER: &str = "\
# ZackSSH keys - managed by the desktop app and safe to edit by hand.
# See README.md for the full configuration reference.
";

/// Generate a fresh UUIDv4 for a new entry.
fn new_id() -> Uuid {
    Uuid::new_v4()
}

/// Current timestamp, used as the default for `created_at`.
fn now() -> DateTime<Utc> {
    Utc::now()
}

/// Default value of the informational `key_type` field.
fn default_key_type() -> String {
    "ssh".to_owned()
}

fn is_default_key_type(value: &str) -> bool {
    value == "ssh"
}

/// A managed private key stored in the app key directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Key {
    /// Stable identity of the key; used for merge decisions.
    #[serde(default = "new_id")]
    pub id: Uuid,
    /// Human readable name shown in the UI.
    pub name: String,
    /// Informational key type (`ed25519`, `rsa`, ...).
    #[serde(default = "default_key_type", skip_serializing_if = "is_default_key_type")]
    pub key_type: String,
    /// Optional comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// File name inside the key directory. Never an absolute path.
    pub file: String,
    /// When the key was imported.
    #[serde(default = "now")]
    pub created_at: DateTime<Utc>,
}

impl Key {
    /// A new key entry with a fresh id.
    pub fn new(name: impl Into<String>, file: impl Into<String>) -> Self {
        Self {
            id: new_id(),
            name: name.into(),
            key_type: default_key_type(),
            comment: None,
            file: file.into(),
            created_at: now(),
        }
    }

    /// Validate the entry in isolation.
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("Key name must not be empty.".to_owned());
        }
        if self.file.trim().is_empty() {
            return Err("Key file must not be empty.".to_owned());
        }
        if self.file.contains(['/', '\\']) || self.file.contains("..") {
            return Err("Key file must be a plain file name inside the key directory.".to_owned());
        }
        if self.name.chars().any(|c| c.is_control()) || self.file.chars().any(|c| c.is_control()) {
            return Err("Key name and file must not contain control characters.".to_owned());
        }
        Ok(())
    }
}

/// On-disk representation of `keys.toml`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeysFile {
    #[serde(default, rename = "key", skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<Key>,
}

/// In-memory list of managed keys.
#[derive(Debug, Clone, Default)]
pub struct KeyStore {
    keys: Vec<Key>,
}

impl KeyStore {
    /// Parse and validate `keys.toml` contents. An empty file is a valid,
    /// empty store.
    pub fn from_toml(source: &str) -> Result<Self, String> {
        let file: KeysFile =
            toml::from_str(source).map_err(|err| format!("invalid keys TOML: {err}"))?;
        let store = Self { keys: file.keys };
        store.validate_all().map_err(|err| format!("invalid keys: {err}"))?;
        Ok(store)
    }

    /// Load `keys.toml`; a missing file yields an empty store.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let Some(source) = read_optional(path)? else {
            return Ok(Self::default());
        };
        Self::from_toml(&source)
            .map_err(|message| ConfigError::Validation { path: path.to_path_buf(), message })
    }

    /// Serialize to TOML (without the leading comment header).
    pub fn to_toml(&self) -> Result<String, ConfigError> {
        toml::to_string_pretty(&KeysFile { keys: self.keys.clone() })
            .map_err(|source| ConfigError::Serialize { what: "keys.toml", source })
    }

    /// Persist atomically to `path`.
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        let body = self.to_toml()?;
        write_atomic(path, &format!("{KEYS_HEADER}{body}"))
    }

    /// All keys in file order.
    pub fn keys(&self) -> &[Key] {
        &self.keys
    }

    /// Number of managed keys.
    pub fn len(&self) -> usize {
        self.keys.len()
    }

    /// Whether there are no managed keys.
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// Look up a key by its stable id.
    pub fn get_by_id(&self, id: Uuid) -> Option<&Key> {
        self.keys.iter().find(|key| key.id == id)
    }

    /// Whether a key with this id is already present.
    pub fn contains_id(&self, id: Uuid) -> bool {
        self.get_by_id(id).is_some()
    }

    /// Validate every key and reject duplicate ids or file names.
    pub fn validate_all(&self) -> Result<(), String> {
        for (index, key) in self.keys.iter().enumerate() {
            key.validate().map_err(|err| format!("key #{}: {err}", index + 1))?;
            if self.keys.iter().skip(index + 1).any(|other| other.id == key.id) {
                return Err(format!("duplicate key id {}", key.id));
            }
            if self
                .keys
                .iter()
                .skip(index + 1)
                .any(|other| other.file.eq_ignore_ascii_case(&key.file))
            {
                return Err(format!("duplicate key file {:?}", key.file));
            }
        }
        Ok(())
    }

    /// Add a validated key entry.
    pub fn add(&mut self, key: Key) -> Result<(), String> {
        key.validate()?;
        if self.contains_id(key.id) {
            return Err(format!("A key with id {} already exists.", key.id));
        }
        self.keys.push(key);
        Ok(())
    }
}

/// Resolve the on-disk path of a managed key inside `keys_dir`.
pub fn key_path(keys_dir: &Path, key: &Key) -> PathBuf {
    keys_dir.join(&key.file)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = r#"
[[key]]
id = "11111111-1111-4111-8111-111111111111"
name = "work"
key_type = "ed25519"
file = "work-ed25519"

[[key]]
name = "legacy"
file = "legacy-rsa"
"#;

    #[test]
    fn parses_and_assigns_missing_ids() {
        let store = KeyStore::from_toml(EXAMPLE).unwrap();
        assert_eq!(store.len(), 2);
        let work = store.keys()[0].clone();
        assert_eq!(work.name, "work");
        assert_eq!(work.key_type, "ed25519");
        assert_eq!(work.file, "work-ed25519");
        assert_eq!(work.id.to_string(), "11111111-1111-4111-8111-111111111111");
        // A missing id and key_type fall back to a fresh id and "ssh".
        assert_eq!(store.keys()[1].key_type, "ssh");
        assert!(!store.keys()[1].id.is_nil());
    }

    #[test]
    fn roundtrips_and_skips_defaults() {
        let store = KeyStore::from_toml(EXAMPLE).unwrap();
        let text = store.to_toml().unwrap();
        assert!(text.contains("[[key]]"), "{text}");
        let again = KeyStore::from_toml(&text).unwrap();
        assert_eq!(again.keys(), store.keys());
    }

    #[test]
    fn rejects_bad_files_and_duplicate_ids() {
        assert!(KeyStore::from_toml("[[key]]\nname = \"x\"\nfile = \"a/b\"\n").is_err());
        assert!(KeyStore::from_toml("[[key]]\nname = \"\"\nfile = \"a\"\n").is_err());
        let dup = r#"
[[key]]
id = "11111111-1111-4111-8111-111111111111"
name = "a"
file = "a"

[[key]]
id = "11111111-1111-4111-8111-111111111111"
name = "b"
file = "b"
"#;
        let err = KeyStore::from_toml(dup).unwrap_err();
        assert!(err.contains("duplicate key id"), "{err}");
    }

    #[test]
    fn save_and_load_roundtrip_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("keys.toml");
        let store = KeyStore::from_toml(EXAMPLE).unwrap();
        store.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# ZackSSH keys"), "{text}");
        assert_eq!(KeyStore::load(&path).unwrap().keys(), store.keys());
    }
}
