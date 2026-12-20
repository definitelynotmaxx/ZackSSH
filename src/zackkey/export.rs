//! Building a [`ZackKeyPayload`] from the local stores and sealing it into a
//! `.zackkey` file.
//!
//! Secrets are only ever handled in memory here. The vault password is used to
//! derive a key, then dropped; it is never written to disk or logged.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde_json::json;
use uuid::Uuid;

use crate::config::{AuthConfig, Host, KeyStore, Settings};
use crate::secrets::SecretStore;

use super::ZackKeyError;
use super::crypto::{derive_key, encrypt};
use super::format::{
    ExportedHost, ExportedKey, ExportedPassword, ExportedSettings, Header, MIN_PASSWORD_LEN,
    NONCE_LEN, SALT_LEN, ZackKeyPayload,
};

/// What to include in an export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExportSelection {
    /// Include managed SSH keys.
    pub keys: bool,
    /// Include hosts.
    pub hosts: bool,
    /// Include saved passwords (decrypted).
    pub passwords: bool,
    /// Include application settings.
    pub settings: bool,
}

impl ExportSelection {
    /// Everything selected.
    pub fn all() -> Self {
        Self { keys: true, hosts: true, passwords: true, settings: false }
    }

    /// Whether at least one category is selected.
    pub fn any(&self) -> bool {
        self.keys || self.hosts || self.passwords || self.settings
    }
}

/// Build the payload for an export. `keys_dir` is the directory holding managed
/// key files; key files that cannot be read are skipped (their hosts keep only
/// the path information stored in the host settings).
pub fn build_payload(
    hosts: &[Host],
    keys: &KeyStore,
    secrets: &SecretStore,
    keys_dir: &Path,
    settings: Option<&Settings>,
    selection: ExportSelection,
) -> Result<ZackKeyPayload, ZackKeyError> {
    let mut payload = ZackKeyPayload::new(env!("CARGO_PKG_VERSION"));

    // Managed keys, plus keys referenced by hosts through a raw path.
    let mut exported_ids: HashMap<Uuid, ()> = HashMap::new();
    if selection.keys {
        for key in keys.keys() {
            let path = super::super::config::keys::key_path(keys_dir, key);
            let Ok(raw_bytes) = std::fs::read(&path) else {
                continue;
            };
            payload.keys.push(ExportedKey {
                id: key.id,
                name: key.name.clone(),
                key_type: key.key_type.clone(),
                comment: key.comment.clone(),
                raw_bytes,
                created_at: key.created_at,
            });
            exported_ids.insert(key.id, ());
        }
    }

    // Synthesize keys for hosts whose key auth points at a plain path.
    let mut path_keys: HashMap<PathBuf, Uuid> = HashMap::new();
    if selection.keys {
        for host in hosts {
            let AuthConfig::Key { path } = &host.auth else {
                continue;
            };
            let already_managed = host.key_id.is_some_and(|id| exported_ids.contains_key(&id));
            if already_managed {
                continue;
            }
            let resolved = expand_path(path);
            if let Some(&id) = path_keys.get(&resolved) {
                let _ = id;
                continue;
            }
            let Ok(raw_bytes) = std::fs::read(&resolved) else {
                continue;
            };
            let id = Uuid::new_v4();
            path_keys.insert(resolved, id);
            exported_ids.insert(id, ());
            payload.keys.push(ExportedKey {
                id,
                name: key_name_from_path(path),
                key_type: guess_key_type(&raw_bytes),
                comment: None,
                raw_bytes,
                created_at: Utc::now(),
            });
        }
    }

    if selection.hosts {
        for host in hosts {
            let key_id = host.key_id.filter(|id| exported_ids.contains_key(id)).or_else(|| {
                match &host.auth {
                    AuthConfig::Key { path } => path_keys.get(&expand_path(path)).copied(),
                    _ => None,
                }
            });
            payload.hosts.push(ExportedHost {
                id: host.id,
                alias: host.name.clone(),
                hostname: host.address.clone(),
                port: host.port,
                user: host.user.clone(),
                key_id,
                jump_host_id: host.jump_host_id,
                settings: host_settings(host),
                created_at: Utc::now(),
            });
        }
    }

    if selection.passwords {
        for host in hosts {
            let Some(encoded) = &host.password_enc else {
                continue;
            };
            let Ok(plaintext) = secrets.decrypt(encoded) else {
                continue;
            };
            payload.passwords.push(ExportedPassword {
                id: host.password_id.unwrap_or_else(Uuid::new_v4),
                host_id: host.id,
                plaintext,
                created_at: Utc::now(),
            });
        }
    }

    if selection.settings
        && let Some(settings) = settings
    {
        payload.settings = Some(ExportedSettings {
            theme: settings.theme.clone(),
            terminal_font_size: settings.terminal_font_size,
            ready_mode: settings.ready_mode,
            autostart: settings.autostart,
        });
    }

    Ok(payload)
}

/// Host-specific settings stored as a flexible JSON value.
fn host_settings(host: &Host) -> serde_json::Value {
    let auth = match &host.auth {
        AuthConfig::Agent => json!("agent"),
        AuthConfig::Password => json!("password"),
        AuthConfig::Key { path } => json!({ "key_path": path }),
    };
    json!({
        "favorite": host.favorite,
        "theme": host.theme,
        "icon": host.icon,
        "auth": auth,
    })
}

/// Serialize and encrypt a payload, returning the complete file bytes.
pub fn seal(payload: &ZackKeyPayload, password: &str) -> Result<Vec<u8>, ZackKeyError> {
    if password.chars().count() < MIN_PASSWORD_LEN {
        return Err(ZackKeyError::Payload(format!(
            "the vault password must be at least {MIN_PASSWORD_LEN} characters long"
        )));
    }

    let mut salt = [0u8; SALT_LEN];
    let mut nonce = [0u8; NONCE_LEN];
    getrandom::fill(&mut salt).map_err(random_error)?;
    getrandom::fill(&mut nonce).map_err(random_error)?;
    let header = Header::new(salt, nonce);

    let mut plaintext = Vec::new();
    ciborium::into_writer(payload, &mut plaintext)
        .map_err(|err| ZackKeyError::Payload(err.to_string()))?;

    let key = derive_key(
        password.as_bytes(),
        &header.salt,
        header.memory_cost,
        header.time_cost,
        header.parallelism,
    )?;
    let ciphertext = encrypt(&key, &header.nonce, &plaintext)?;

    let mut out = Vec::with_capacity(super::format::HEADER_LEN + ciphertext.len());
    out.extend_from_slice(&header.to_bytes());
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

/// Build and write a `.zackkey` file atomically.
pub fn write_zackkey_file(
    path: &Path,
    password: &str,
    payload: &ZackKeyPayload,
) -> Result<(), ZackKeyError> {
    let bytes = seal(payload, password)?;
    write_atomic_bytes(path, &bytes)
}

/// Write bytes to `path` atomically (temp file + rename), creating parents.
fn write_atomic_bytes(path: &Path, bytes: &[u8]) -> Result<(), ZackKeyError> {
    use std::io::Write;

    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|source| ZackKeyError::Io { path: parent.to_path_buf(), source })?;
    }

    let mut tmp_name = path.file_name().map(|name| name.to_os_string()).unwrap_or_default();
    tmp_name.push(".tmp");
    let tmp_path = path.with_file_name(tmp_name);

    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp_path)?;
        file.write_all(bytes)?;
        file.flush()?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(source) = result {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(ZackKeyError::Io { path: tmp_path, source });
    }

    if let Err(source) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(ZackKeyError::Io { path: path.to_path_buf(), source });
    }
    Ok(())
}

fn random_error(err: getrandom::Error) -> ZackKeyError {
    ZackKeyError::Crypto(format!("could not obtain random bytes: {err}"))
}

/// Expand a leading `~` to the user's home directory.
fn expand_path(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(path)
}

fn key_name_from_path(path: &str) -> String {
    Path::new(path).file_name().and_then(|name| name.to_str()).unwrap_or(path).to_owned()
}

/// Best-effort guess of an OpenSSH key type from its raw bytes.
fn guess_key_type(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(256)]);
    if text.contains("OPENSSH PRIVATE KEY") {
        "openssh".to_owned()
    } else if text.contains("BEGIN RSA PRIVATE KEY") {
        "rsa".to_owned()
    } else if text.contains("BEGIN EC PRIVATE KEY") {
        "ecdsa".to_owned()
    } else if text.contains("BEGIN DSA PRIVATE KEY") {
        "dsa".to_owned()
    } else if text.contains("BEGIN PRIVATE KEY") {
        "pkcs8".to_owned()
    } else {
        "ssh".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{HostStore, Key};

    fn secret_store(dir: &Path) -> SecretStore {
        SecretStore::load_or_create(&dir.join("secrets.key")).unwrap()
    }

    #[test]
    fn builds_payload_for_hosts_keys_and_passwords() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = secret_store(dir.path());
        let keys_dir = dir.path().join("keys");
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
        pw_host.password_enc = Some(secrets.encrypt("hunter2").unwrap());
        hosts.add(pw_host).unwrap();

        let payload =
            build_payload(hosts.hosts(), &keys, &secrets, &keys_dir, None, ExportSelection::all())
                .unwrap();

        assert_eq!(payload.keys.len(), 1);
        assert_eq!(payload.keys[0].id, key_id);
        assert_eq!(payload.hosts.len(), 2);
        assert_eq!(payload.hosts[0].key_id, Some(key_id));
        assert_eq!(payload.passwords.len(), 1);
        assert_eq!(payload.passwords[0].plaintext, "hunter2");
    }

    #[test]
    fn seal_and_password_requirements() {
        let payload = ZackKeyPayload::new("test");
        assert!(matches!(seal(&payload, "short"), Err(ZackKeyError::Payload(_))));
        let bytes = seal(&payload, "long-enough-password").unwrap();
        assert_eq!(&bytes[0..4], b"ZACK");
        assert!(bytes.len() > super::super::format::HEADER_LEN);
    }
}
