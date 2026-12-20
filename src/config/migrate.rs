//! One-time data-model migration: assign stable ids to legacy entries.
//!
//! Older ZackSSH versions identified hosts by name and keys by path. The
//! `.zackkey` export/import feature needs stable [`Uuid`](uuid::Uuid) ids
//! instead. On first start after the update, every host and key entry that has
//! no `id` yet gets a fresh UUIDv4, and the file is written back once.
//!
//! The migration is idempotent: once every entry carries an `id`, the files are
//! left untouched, so there is no formatting churn on later starts.

use super::{ConfigError, ConfigPaths, HostStore, KeyStore, read_optional};

/// How many entries were given a new id during a migration run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MigrationReport {
    /// Number of host entries that received a new id.
    pub hosts_migrated: usize,
    /// Number of key entries that received a new id.
    pub keys_migrated: usize,
}

impl MigrationReport {
    /// Whether anything was migrated.
    pub fn changed(&self) -> bool {
        self.hosts_migrated > 0 || self.keys_migrated > 0
    }
}

/// Migrate `hosts.toml` and `keys.toml` in the configuration directory.
pub fn migrate_dir(paths: &ConfigPaths) -> Result<MigrationReport, ConfigError> {
    let mut report = MigrationReport::default();

    let hosts_path = paths.hosts_file();
    if let Some(source) = read_optional(&hosts_path)? {
        let missing = missing_ids(&source, "host");
        if missing > 0 {
            let store = HostStore::load(&hosts_path)?;
            store.save(&hosts_path)?;
            report.hosts_migrated = missing;
        }
    }

    let keys_path = paths.keys_file();
    if let Some(source) = read_optional(&keys_path)? {
        let missing = missing_ids(&source, "key");
        if missing > 0 {
            let store = KeyStore::load(&keys_path)?;
            store.save(&keys_path)?;
            report.keys_migrated = missing;
        }
    }

    Ok(report)
}

/// Count entries in the `table` array of a TOML document that lack an `id`
/// field. Unparseable documents count as zero and are left for the normal load
/// path to report.
fn missing_ids(source: &str, table: &str) -> usize {
    let Ok(value) = toml::from_str::<toml::Value>(source) else {
        return 0;
    };
    let Some(entries) = value.get(table).and_then(toml::Value::as_array) else {
        return 0;
    };
    entries.iter().filter(|entry| entry.get("id").is_none()).count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn assigns_ids_once_and_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::from_dir(dir.path());
        let legacy = r#"
[[host]]
name = "web"
address = "10.0.0.1"
user = "root"
auth = { type = "agent" }

[[host]]
name = "db"
address = "10.0.0.2"
user = "root"
auth = { type = "password" }
"#;
        fs::write(paths.hosts_file(), legacy).unwrap();

        let report = migrate_dir(&paths).unwrap();
        assert_eq!(report.hosts_migrated, 2);
        assert!(report.changed());

        let text = fs::read_to_string(paths.hosts_file()).unwrap();
        assert!(text.contains("id = "), "{text}");

        // The ids are persisted and stable across a reload.
        let store = HostStore::load(&paths.hosts_file()).unwrap();
        let ids: Vec<_> = store.hosts().iter().map(|host| host.id).collect();
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1]);

        // Running again changes nothing.
        let second = migrate_dir(&paths).unwrap();
        assert_eq!(second, MigrationReport::default());
        let store2 = HostStore::load(&paths.hosts_file()).unwrap();
        let ids2: Vec<_> = store2.hosts().iter().map(|host| host.id).collect();
        assert_eq!(ids, ids2);
    }

    #[test]
    fn missing_files_are_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::from_dir(dir.path());
        let report = migrate_dir(&paths).unwrap();
        assert_eq!(report, MigrationReport::default());
    }

    #[test]
    fn broken_documents_are_left_for_the_loader() {
        assert_eq!(missing_ids("not = = toml", "host"), 0);
        assert_eq!(missing_ids("", "host"), 0);
        assert_eq!(missing_ids("[[host]]\nid = \"x\"\n", "host"), 0);
    }
}
