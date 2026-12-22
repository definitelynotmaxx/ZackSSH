//! The isolated `storage:plugin` key-value store.
//!
//! Every plugin id gets its own directory and its own `store.toml`; there is no
//! API that reaches across ids, so plugin A can never read plugin B's data (and
//! neither can reach the app's own data directory). The id is validated as a
//! reverse-DNS identifier before it is ever used as a path component, which
//! rules out traversal. A byte quota is enforced on every write.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::error::PluginError;
use super::manifest::validate_id;

/// Longest accepted storage key.
pub const MAX_KEY_LEN: usize = 128;

/// On-disk shape of a plugin's store.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoreFile {
    #[serde(default)]
    data: BTreeMap<String, String>,
}

/// A single plugin's isolated key-value store.
#[derive(Debug, Clone)]
pub struct PluginStorage {
    id: String,
    dir: PathBuf,
    limit: u64,
    data: BTreeMap<String, String>,
}

impl PluginStorage {
    /// Open (or create) the store for `id` under `root`.
    ///
    /// `root` is the plugins data directory (`<config>/plugins/data`); the
    /// plugin's own sub-directory is derived from the validated id.
    pub fn open(root: &Path, id: &str, limit: u64) -> Result<Self, PluginError> {
        validate_id(id)?;
        let dir = root.join(id);
        std::fs::create_dir_all(&dir)?;
        let file = dir.join("store.toml");
        let data = match std::fs::read_to_string(&file) {
            Ok(source) => {
                let parsed: StoreFile = toml::from_str(&source)
                    .map_err(|err| PluginError::Io(format!("invalid store for {id}: {err}")))?;
                parsed.data
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(err) => return Err(err.into()),
        };
        Ok(Self { id: id.to_owned(), dir, limit, data })
    }

    /// The plugin id this store belongs to.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The directory backing this store.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The byte quota for this store.
    pub fn limit(&self) -> u64 {
        self.limit
    }

    /// Bytes currently used (sum of key and value lengths).
    pub fn bytes_used(&self) -> u64 {
        self.data.iter().map(|(k, v)| (k.len() + v.len()) as u64).sum()
    }

    /// Number of stored entries.
    pub fn len(&self) -> usize {
        self.data.len()
    }

    /// Whether the store is empty.
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// Read a value.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.data.get(key).map(String::as_str)
    }

    /// The stored keys, in sorted order.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.data.keys().map(String::as_str)
    }

    /// Write a value, enforcing the quota, and persist.
    pub fn set(&mut self, key: &str, value: &str) -> Result<(), PluginError> {
        validate_key(key)?;
        let previous = self.data.insert(key.to_owned(), value.to_owned());
        let used = self.bytes_used();
        if used > self.limit {
            // Roll the change back so a rejected write leaves the store intact.
            match previous {
                Some(old) => {
                    self.data.insert(key.to_owned(), old);
                }
                None => {
                    self.data.remove(key);
                }
            }
            return Err(PluginError::StorageQuota { used, limit: self.limit });
        }
        self.persist()
    }

    /// Remove a key, returning whether it existed.
    pub fn remove(&mut self, key: &str) -> Result<bool, PluginError> {
        let existed = self.data.remove(key).is_some();
        if existed {
            self.persist()?;
        }
        Ok(existed)
    }

    /// Remove every entry.
    pub fn clear(&mut self) -> Result<(), PluginError> {
        self.data.clear();
        self.persist()
    }

    fn persist(&self) -> Result<(), PluginError> {
        let body = toml::to_string(&StoreFile { data: self.data.clone() })
            .map_err(|err| PluginError::Io(format!("could not serialize store: {err}")))?;
        write_atomic(&self.dir.join("store.toml"), &body)
    }
}

/// Validate a storage key: non-empty, bounded, no control characters.
fn validate_key(key: &str) -> Result<(), PluginError> {
    if key.is_empty() {
        return Err(PluginError::Io("storage key must not be empty".to_owned()));
    }
    if key.len() > MAX_KEY_LEN {
        return Err(PluginError::Io(format!("storage key must be at most {MAX_KEY_LEN} bytes")));
    }
    if key.chars().any(char::is_control) {
        return Err(PluginError::Io("storage key must not contain control characters".to_owned()));
    }
    Ok(())
}

/// Write `content` atomically (temp file + rename).
fn write_atomic(path: &Path, content: &str) -> Result<(), PluginError> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut tmp = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    tmp.push(".tmp");
    let tmp_path = path.with_file_name(tmp);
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

    #[test]
    fn stores_and_persists_values() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PluginStorage::open(dir.path(), "com.example.a", 1024).unwrap();
        assert!(store.is_empty());
        assert_eq!(store.get("theme"), None);

        store.set("theme", "dark").unwrap();
        store.set("count", "3").unwrap();
        assert_eq!(store.get("theme"), Some("dark"));
        assert_eq!(store.len(), 2);

        // Re-open: the data is on disk.
        let reopened = PluginStorage::open(dir.path(), "com.example.a", 1024).unwrap();
        assert_eq!(reopened.get("theme"), Some("dark"));
        assert_eq!(reopened.get("count"), Some("3"));

        store.remove("count").unwrap();
        assert_eq!(store.get("count"), None);
    }

    #[test]
    fn enforces_the_byte_quota_and_rolls_back() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = PluginStorage::open(dir.path(), "com.example.a", 10).unwrap();
        store.set("k", "12345").unwrap(); // 1 + 5 = 6 bytes
        assert_eq!(store.bytes_used(), 6);

        // This write would push usage to 11 > 10, so it is rejected...
        let err = store.set("k", "1234567890").unwrap_err();
        assert!(matches!(err, PluginError::StorageQuota { .. }), "{err}");
        // ...and the previous value is untouched.
        assert_eq!(store.get("k"), Some("12345"));
        assert_eq!(store.bytes_used(), 6);
    }

    #[test]
    fn storage_is_isolated_per_plugin_id() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = PluginStorage::open(dir.path(), "com.example.a", 1024).unwrap();
        let mut b = PluginStorage::open(dir.path(), "com.example.b", 1024).unwrap();

        a.set("secret", "A-only").unwrap();
        b.set("secret", "B-only").unwrap();

        // Each store only ever sees its own data...
        assert_eq!(a.get("secret"), Some("A-only"));
        assert_eq!(b.get("secret"), Some("B-only"));
        // ...and they live in separate directories.
        assert_ne!(a.dir(), b.dir());
        assert!(a.dir().ends_with("com.example.a"));
        assert!(b.dir().ends_with("com.example.b"));

        // A fresh handle for A still only sees A's data.
        let a2 = PluginStorage::open(dir.path(), "com.example.a", 1024).unwrap();
        assert_eq!(a2.get("secret"), Some("A-only"));
        assert_eq!(a2.len(), 1);
    }

    #[test]
    fn rejects_invalid_ids_and_keys() {
        let dir = tempfile::tempdir().unwrap();
        // Path traversal / bad ids are refused before touching the filesystem.
        assert!(PluginStorage::open(dir.path(), "../evil", 1024).is_err());
        assert!(PluginStorage::open(dir.path(), "nodots", 1024).is_err());

        let mut store = PluginStorage::open(dir.path(), "com.example.a", 1024).unwrap();
        assert!(store.set("", "x").is_err());
        assert!(store.set(&"k".repeat(MAX_KEY_LEN + 1), "x").is_err());
        assert!(store.set("bad\nkey", "x").is_err());
    }
}
