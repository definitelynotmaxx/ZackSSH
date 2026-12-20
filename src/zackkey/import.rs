//! Opening a `.zackkey` file and merging it into the local stores.
//!
//! The merge is strictly additive: an entry whose stable id already exists
//! locally is skipped and never overwritten. Hosts whose alias collides with a
//! *different* local host are renamed with an `-imp` suffix instead of
//! clobbering anything.

use std::path::Path;

use uuid::Uuid;

use crate::config::{AuthConfig, Host, HostStore, Key, KeyStore, Settings};
use crate::secrets::SecretStore;

use super::ZackKeyError;
use super::crypto::{decrypt, derive_key};
use super::format::{
    CANARY, ExportedHost, ExportedSettings, FORMAT_VERSION, HEADER_LEN, Header, ZackKeyPayload,
};

/// Options controlling an import.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ImportOptions {
    /// Apply the file's application settings to the local configuration.
    pub apply_settings: bool,
}

/// The local stores and directories an import writes into.
pub struct ImportContext<'a> {
    /// Directory holding managed key files.
    pub keys_dir: &'a Path,
    /// Local password cipher used to re-encrypt imported passwords.
    pub secrets: &'a SecretStore,
    /// Local settings, mutated only when `options.apply_settings` is set.
    pub settings: Option<&'a mut Settings>,
    /// Import behavior.
    pub options: ImportOptions,
}

/// What an import changed, for the final summary shown to the user.
#[derive(Debug, Clone, PartialEq)]
pub struct MergeSummary {
    /// Keys newly written to the key directory.
    pub keys_imported: usize,
    /// Keys skipped because their id already existed locally.
    pub keys_skipped: usize,
    /// Hosts newly added.
    pub hosts_imported: usize,
    /// Hosts skipped because their id already existed locally.
    pub hosts_skipped: usize,
    /// Hosts renamed because of an alias collision.
    pub hosts_renamed: usize,
    /// Passwords newly stored.
    pub passwords_imported: usize,
    /// Passwords skipped (already present, or their host is unknown).
    pub passwords_skipped: usize,
    /// Whether application settings were applied.
    pub settings_applied: bool,
}

impl MergeSummary {
    /// A one-line, human readable summary.
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        parts.push(format!(
            "{} host(s) imported, {} skipped (already present)",
            self.hosts_imported, self.hosts_skipped
        ));
        if self.hosts_renamed > 0 {
            parts.push(format!("{} renamed due to alias collision", self.hosts_renamed));
        }
        parts
            .push(format!("{} key(s) imported, {} skipped", self.keys_imported, self.keys_skipped));
        parts.push(format!(
            "{} password(s) imported, {} skipped",
            self.passwords_imported, self.passwords_skipped
        ));
        if self.settings_applied {
            parts.push("settings applied".to_owned());
        }
        parts.join("; ")
    }
}

/// Decrypt and decode a `.zackkey` file that is already in memory.
pub fn open(bytes: &[u8], password: &str) -> Result<ZackKeyPayload, ZackKeyError> {
    let header = Header::parse(bytes)?;
    let ciphertext = &bytes[HEADER_LEN..];
    if ciphertext.is_empty() {
        return Err(ZackKeyError::Corrupt("file has no ciphertext".to_owned()));
    }

    let key = derive_key(
        password.as_bytes(),
        &header.salt,
        header.memory_cost,
        header.time_cost,
        header.parallelism,
    )?;
    // A wrong password fails the AEAD tag check here; a modified file fails it
    // too, so both surface as a clean, secret-free "wrong password" error.
    let plaintext =
        decrypt(&key, &header.nonce, ciphertext).map_err(|_| ZackKeyError::WrongPassword)?;

    let payload: ZackKeyPayload = ciborium::from_reader(plaintext.as_slice())
        .map_err(|err| ZackKeyError::Corrupt(err.to_string()))?;

    if payload.canary != CANARY {
        return Err(ZackKeyError::WrongPassword);
    }
    if payload.format_version > FORMAT_VERSION {
        return Err(ZackKeyError::UnsupportedVersion {
            found: payload.format_version,
            supported: FORMAT_VERSION,
        });
    }
    Ok(payload)
}

/// Read, decrypt and merge a `.zackkey` file into the local stores.
pub fn import_zackkey_file(
    path: &Path,
    password: &str,
    hosts: &mut HostStore,
    keys: &mut KeyStore,
    context: ImportContext<'_>,
) -> Result<MergeSummary, ZackKeyError> {
    let bytes = std::fs::read(path)
        .map_err(|source| ZackKeyError::Io { path: path.to_path_buf(), source })?;
    let payload = open(&bytes, password)?;
    let ImportContext { keys_dir, secrets, settings, options } = context;
    merge(&payload, hosts, keys, secrets, keys_dir, settings, options)
}

/// Merge an already-decrypted payload into the local stores.
pub fn merge(
    payload: &ZackKeyPayload,
    hosts: &mut HostStore,
    keys: &mut KeyStore,
    secrets: &SecretStore,
    keys_dir: &Path,
    settings: Option<&mut Settings>,
    options: ImportOptions,
) -> Result<MergeSummary, ZackKeyError> {
    let mut summary = MergeSummary {
        keys_imported: 0,
        keys_skipped: 0,
        hosts_imported: 0,
        hosts_skipped: 0,
        hosts_renamed: 0,
        passwords_imported: 0,
        passwords_skipped: 0,
        settings_applied: false,
    };

    // --- keys ---------------------------------------------------------------
    // Maps an exported key id to the file name it was written to locally.
    let mut imported_key_files: std::collections::HashMap<Uuid, String> =
        std::collections::HashMap::new();
    for exported in &payload.keys {
        if keys.contains_id(exported.id) {
            summary.keys_skipped += 1;
            continue;
        }
        let file = unique_file_name(keys_dir, keys, &exported.name);
        let path = keys_dir.join(&file);
        write_key_file(&path, &exported.raw_bytes)?;
        let key = Key {
            id: exported.id,
            name: exported.name.clone(),
            key_type: exported.key_type.clone(),
            comment: exported.comment.clone(),
            file: file.clone(),
            created_at: exported.created_at,
        };
        keys.add(key).map_err(ZackKeyError::Payload)?;
        imported_key_files.insert(exported.id, file);
        summary.keys_imported += 1;
    }

    // --- hosts --------------------------------------------------------------
    for exported in &payload.hosts {
        if hosts.contains_id(exported.id) {
            summary.hosts_skipped += 1;
            continue;
        }
        let (alias, renamed) = unique_alias(hosts, &exported.alias);
        if renamed {
            summary.hosts_renamed += 1;
        }
        let host = build_host(exported, &alias, keys_dir, &imported_key_files);
        hosts.add(host).map_err(ZackKeyError::Payload)?;
        summary.hosts_imported += 1;
    }

    // --- passwords ----------------------------------------------------------
    for exported in &payload.passwords {
        // Skip when this password id is already stored on any host.
        let known = hosts.hosts().iter().any(|host| host.password_id == Some(exported.id));
        if known {
            summary.passwords_skipped += 1;
            continue;
        }
        let Some(host) = hosts.get_by_id_mut(exported.host_id) else {
            // The password's host is not present locally; skip it rather than
            // attaching a secret to the wrong host.
            summary.passwords_skipped += 1;
            continue;
        };
        let encoded = secrets.encrypt(&exported.plaintext).map_err(|err| {
            ZackKeyError::Crypto(format!("could not encrypt an imported password: {err}"))
        })?;
        host.password_enc = Some(encoded);
        host.password_id = Some(exported.id);
        if !matches!(host.auth, AuthConfig::Password) && host.password_enc.is_some() {
            host.auth = AuthConfig::Password;
        }
        summary.passwords_imported += 1;
    }

    // --- settings -----------------------------------------------------------
    if options.apply_settings
        && let (Some(exported), Some(target)) = (payload.settings.as_ref(), settings)
    {
        apply_settings(exported, target);
        summary.settings_applied = true;
    }

    Ok(summary)
}

/// Build a local [`Host`] from an exported one, resolving the key reference.
fn build_host(
    exported: &ExportedHost,
    alias: &str,
    keys_dir: &Path,
    imported_key_files: &std::collections::HashMap<Uuid, String>,
) -> Host {
    let auth = match exported.key_id.and_then(|id| imported_key_files.get(&id)) {
        Some(file) => AuthConfig::Key { path: keys_dir.join(file).to_string_lossy().into_owned() },
        None => auth_from_settings(&exported.settings),
    };
    Host {
        id: exported.id,
        name: alias.to_owned(),
        address: exported.hostname.clone(),
        port: exported.port,
        user: exported.user.clone(),
        auth,
        theme: exported.settings.get("theme").and_then(|v| v.as_str()).map(str::to_owned),
        favorite: exported
            .settings
            .get("favorite")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        icon: exported.settings.get("icon").and_then(|v| v.as_str()).map(str::to_owned),
        password_enc: None,
        password_id: None,
        key_id: exported.key_id,
        jump_host_id: exported.jump_host_id,
    }
}

fn auth_from_settings(settings: &serde_json::Value) -> AuthConfig {
    match settings.get("auth") {
        Some(serde_json::Value::String(kind)) if kind == "password" => AuthConfig::Password,
        Some(serde_json::Value::String(kind)) if kind == "agent" => AuthConfig::Agent,
        Some(serde_json::Value::Object(map)) => {
            match map.get("key_path").and_then(|v| v.as_str()) {
                Some(path) => AuthConfig::Key { path: path.to_owned() },
                None => AuthConfig::Agent,
            }
        }
        _ => AuthConfig::Agent,
    }
}

fn apply_settings(exported: &ExportedSettings, target: &mut Settings) {
    if !exported.theme.trim().is_empty() {
        target.theme = exported.theme.clone();
    }
    if exported.terminal_font_size.is_finite() {
        target.terminal_font_size = exported.terminal_font_size;
    }
    target.ready_mode = exported.ready_mode;
    target.autostart = exported.autostart;
}

/// Choose an alias that does not collide with an existing host, appending
/// `-imp`, `-imp2`, `-imp3`, ... as needed.
fn unique_alias(hosts: &HostStore, base: &str) -> (String, bool) {
    if !hosts.name_taken(base) {
        return (base.to_owned(), false);
    }
    let candidate = format!("{base}-imp");
    if !hosts.name_taken(&candidate) {
        return (candidate, true);
    }
    for counter in 2u32.. {
        let candidate = format!("{base}-imp{counter}");
        if !hosts.name_taken(&candidate) {
            return (candidate, true);
        }
    }
    unreachable!("u32 range exhausted while choosing an import alias")
}

/// Pick a file name for a key that is unique among existing keys and files.
fn unique_file_name(keys_dir: &Path, keys: &KeyStore, name: &str) -> String {
    let base = sanitize_file_stem(name);
    let taken = |candidate: &str| {
        keys.keys().iter().any(|key| key.file.eq_ignore_ascii_case(candidate))
            || keys_dir.join(candidate).exists()
    };
    if !taken(&base) {
        return base;
    }
    for counter in 2u32.. {
        let candidate = format!("{base}-{counter}");
        if !taken(&candidate) {
            return candidate;
        }
    }
    unreachable!("u32 range exhausted while choosing a key file name")
}

/// Reduce a display name to a safe file stem.
fn sanitize_file_stem(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' })
        .collect();
    out = out.trim_matches(['.', '_', '-']).to_owned();
    if out.is_empty() {
        out = "key".to_owned();
    }
    out.truncate(80);
    out
}

fn write_key_file(path: &Path, bytes: &[u8]) -> Result<(), ZackKeyError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|source| ZackKeyError::Io { path: parent.to_path_buf(), source })?;
    }
    std::fs::write(path, bytes)
        .map_err(|source| ZackKeyError::Io { path: path.to_path_buf(), source })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::KeyStore;
    use crate::zackkey::export::{ExportSelection, build_payload, seal};

    fn secret_store(dir: &Path) -> SecretStore {
        SecretStore::load_or_create(&dir.join("secrets.key")).unwrap()
    }

    fn sample_payload() -> (ZackKeyPayload, Vec<u8>) {
        let payload = ZackKeyPayload {
            format_version: FORMAT_VERSION,
            exported_at: chrono::Utc::now(),
            client_version: "test".to_owned(),
            canary: CANARY.to_owned(),
            keys: vec![super::super::format::ExportedKey {
                id: Uuid::new_v4(),
                name: "work".to_owned(),
                key_type: "ed25519".to_owned(),
                comment: None,
                raw_bytes: b"-----BEGIN OPENSSH PRIVATE KEY-----\nABC\n".to_vec(),
                created_at: chrono::Utc::now(),
            }],
            hosts: vec![super::super::format::ExportedHost {
                id: Uuid::new_v4(),
                alias: "web".to_owned(),
                hostname: "10.0.0.1".to_owned(),
                port: 22,
                user: "root".to_owned(),
                key_id: None,
                jump_host_id: None,
                settings: serde_json::json!({ "favorite": true, "theme": "dracula", "auth": "password" }),
                created_at: chrono::Utc::now(),
            }],
            passwords: vec![super::super::format::ExportedPassword {
                id: Uuid::new_v4(),
                host_id: Uuid::nil(),
                plaintext: "hunter2".to_owned(),
                created_at: chrono::Utc::now(),
            }],
            settings: None,
        };
        let bytes = seal(&payload, "correct horse battery").unwrap();
        (payload, bytes)
    }

    #[test]
    fn open_roundtrips_and_rejects_wrong_password() {
        let (payload, bytes) = sample_payload();
        let opened = open(&bytes, "correct horse battery").unwrap();
        assert_eq!(opened.canary, payload.canary);
        assert_eq!(opened.keys.len(), 1);

        assert!(matches!(open(&bytes, "wrong password!"), Err(ZackKeyError::WrongPassword)));
    }

    #[test]
    fn tampered_file_is_rejected() {
        let (_payload, mut bytes) = sample_payload();
        let last = bytes.len() - 1;
        bytes[last] ^= 0x01;
        assert!(matches!(open(&bytes, "correct horse battery"), Err(ZackKeyError::WrongPassword)));
    }

    #[test]
    fn not_a_zackkey_file_is_reported_before_password() {
        assert!(matches!(open(b"GIF89a not ours", "whatever"), Err(ZackKeyError::NotZackKey)));
    }

    #[test]
    fn merge_is_additive_and_renames_collisions() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = secret_store(dir.path());
        let keys_dir = dir.path().join("keys");
        let (payload, _) = sample_payload();

        let mut hosts = HostStore::default();
        let mut keys = KeyStore::default();
        // Pre-existing host with the same alias but a different id.
        hosts.add(Host::adhoc("web".into(), "192.168.0.1".into(), 22, "local".into())).unwrap();

        let summary = merge(
            &payload,
            &mut hosts,
            &mut keys,
            &secrets,
            &keys_dir,
            None,
            ImportOptions::default(),
        )
        .unwrap();
        assert_eq!(summary.keys_imported, 1);
        assert_eq!(summary.hosts_imported, 1);
        assert_eq!(summary.hosts_renamed, 1);
        assert_eq!(hosts.len(), 2);
        assert!(hosts.get("web-imp").is_some());
        assert_eq!(hosts.get("web").unwrap().user, "local", "existing host untouched");

        // The password's host id was nil, so it is skipped.
        assert_eq!(summary.passwords_imported, 0);
        assert_eq!(summary.passwords_skipped, 1);
    }

    #[test]
    fn merge_skips_existing_ids_and_applies_passwords() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = secret_store(dir.path());
        let keys_dir = dir.path().join("keys");
        let (mut payload, _) = sample_payload();
        // Point the password at the exported host.
        let host_id = payload.hosts[0].id;
        payload.passwords[0].host_id = host_id;

        let mut hosts = HostStore::default();
        let mut keys = KeyStore::default();
        let first = merge(
            &payload,
            &mut hosts,
            &mut keys,
            &secrets,
            &keys_dir,
            None,
            ImportOptions::default(),
        )
        .unwrap();
        assert_eq!(first.hosts_imported, 1);
        assert_eq!(first.passwords_imported, 1);
        let stored = hosts.get_by_id(host_id).unwrap();
        assert_eq!(stored.password_id, Some(payload.passwords[0].id));
        assert!(matches!(stored.auth, AuthConfig::Password));
        assert_eq!(secrets.decrypt(stored.password_enc.as_deref().unwrap()).unwrap(), "hunter2");

        // Re-importing the same payload changes nothing.
        let second = merge(
            &payload,
            &mut hosts,
            &mut keys,
            &secrets,
            &keys_dir,
            None,
            ImportOptions::default(),
        )
        .unwrap();
        assert_eq!(second.hosts_imported, 0);
        assert_eq!(second.hosts_skipped, 1);
        assert_eq!(second.keys_skipped, 1);
        assert_eq!(second.passwords_skipped, 1);
    }

    #[test]
    fn roundtrip_export_then_import_into_empty_instance() {
        let source = tempfile::tempdir().unwrap();
        let secrets = secret_store(source.path());
        let keys_dir = source.path().join("keys");
        std::fs::create_dir_all(&keys_dir).unwrap();
        std::fs::write(keys_dir.join("work"), b"-----BEGIN OPENSSH PRIVATE KEY-----\nX\n").unwrap();

        let mut keys = KeyStore::default();
        let key = Key::new("work", "work");
        let key_id = key.id;
        keys.add(key).unwrap();

        let mut hosts = HostStore::default();
        let mut host = Host::adhoc("web".into(), "10.0.0.1".into(), 22, "root".into());
        host.auth = AuthConfig::Key { path: "~/.ssh/id_ed25519".into() };
        host.key_id = Some(key_id);
        hosts.add(host).unwrap();
        let mut pw_host = Host::adhoc("db".into(), "10.0.0.2".into(), 22, "root".into());
        pw_host.auth = AuthConfig::Password;
        pw_host.password_enc = Some(secrets.encrypt("s3cret").unwrap());
        hosts.add(pw_host).unwrap();

        let payload =
            build_payload(hosts.hosts(), &keys, &secrets, &keys_dir, None, ExportSelection::all())
                .unwrap();
        let bytes = seal(&payload, "correct horse battery").unwrap();

        // Import into a fresh instance.
        let target = tempfile::tempdir().unwrap();
        let target_secrets = secret_store(target.path());
        let target_keys_dir = target.path().join("keys");
        let mut new_hosts = HostStore::default();
        let mut new_keys = KeyStore::default();
        let opened = open(&bytes, "correct horse battery").unwrap();
        let summary = merge(
            &opened,
            &mut new_hosts,
            &mut new_keys,
            &target_secrets,
            &target_keys_dir,
            None,
            ImportOptions::default(),
        )
        .unwrap();

        assert_eq!(summary.hosts_imported, 2);
        assert_eq!(summary.keys_imported, 1);
        assert_eq!(summary.passwords_imported, 1);
        assert_eq!(new_keys.len(), 1);
        assert_eq!(new_keys.keys()[0].id, key_id);
        // The imported key file exists and the host points at it.
        assert!(target_keys_dir.join(&new_keys.keys()[0].file).exists());
        let web = new_hosts.get("web").unwrap();
        assert!(matches!(web.auth, AuthConfig::Key { .. }));
        let db = new_hosts.get("db").unwrap();
        assert_eq!(target_secrets.decrypt(db.password_enc.as_deref().unwrap()).unwrap(), "s3cret");
    }
}
