//! Encrypted-at-rest storage for saved passwords.
//!
//! Passwords typed into the desktop client can be stored in `hosts.toml` as a
//! single opaque string. They are encrypted with ChaCha20-Poly1305 using a
//! random 256-bit key that lives next to the configuration in `secrets.key`.
//! Every value gets a fresh random 96-bit nonce, so encrypting the same
//! password twice produces different ciphertexts.
//!
//! The key file is created on first use. On Unix it is written with mode
//! `0600`; on Windows it inherits the ACL of the per-user configuration
//! directory. This protects passwords from casual inspection of `hosts.toml`,
//! backups and synced folders. It is not a substitute for full-disk
//! encryption: anyone who can read the key file can decrypt the passwords.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use thiserror::Error;

/// Prefix of every encoded value produced by [`SecretStore::encrypt`].
const FORMAT_PREFIX: &str = "v1";
/// Length of a ChaCha20-Poly1305 nonce in bytes.
const NONCE_LEN: usize = 12;
/// Length of the key file content in hex characters.
const KEY_HEX_LEN: usize = 64;

/// Errors from loading the key file or encrypting/decrypting a value.
#[derive(Debug, Error)]
pub enum SecretError {
    #[error("I/O error with {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid secrets key in {path}: {message}")]
    InvalidKey { path: PathBuf, message: String },
    #[error("could not obtain random bytes from the operating system: {0}")]
    Random(String),
    #[error("could not encrypt the password")]
    Encrypt,
    #[error("could not decrypt the saved password; the key may have changed")]
    Decrypt,
    #[error("saved password has an unsupported format")]
    Format,
}

/// A key loaded from `secrets.key`, ready to encrypt and decrypt values.
pub struct SecretStore {
    cipher: ChaCha20Poly1305,
    key_path: PathBuf,
}

impl SecretStore {
    /// Load the key at `path`, creating a random key when the file does not
    /// exist yet.
    pub fn load_or_create(path: &Path) -> Result<Self, SecretError> {
        let key_bytes = match fs::read_to_string(path) {
            Ok(source) => parse_key(path, &source)?,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let mut key_bytes = [0u8; 32];
                getrandom::fill(&mut key_bytes)
                    .map_err(|err| SecretError::Random(err.to_string()))?;
                write_key(path, &key_bytes)?;
                key_bytes
            }
            Err(source) => {
                return Err(SecretError::Io { path: path.to_path_buf(), source });
            }
        };

        let key = Key::from(key_bytes);
        Ok(Self { cipher: ChaCha20Poly1305::new(&key), key_path: path.to_path_buf() })
    }

    /// The key file backing this store.
    pub fn key_path(&self) -> &Path {
        &self.key_path
    }

    /// Encrypt `plaintext` into a self-describing, ASCII-only value.
    pub fn encrypt(&self, plaintext: &str) -> Result<String, SecretError> {
        let mut nonce_bytes = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce_bytes).map_err(|err| SecretError::Random(err.to_string()))?;
        let nonce = Nonce::from(nonce_bytes);
        let ciphertext =
            self.cipher.encrypt(&nonce, plaintext.as_bytes()).map_err(|_| SecretError::Encrypt)?;
        Ok(format!("{FORMAT_PREFIX}:{}:{}", hex::encode(nonce_bytes), hex::encode(ciphertext)))
    }

    /// Decrypt a value previously produced by [`Self::encrypt`].
    pub fn decrypt(&self, encoded: &str) -> Result<String, SecretError> {
        let mut parts = encoded.split(':');
        let (Some(prefix), Some(nonce_hex), Some(cipher_hex), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(SecretError::Format);
        };
        if prefix != FORMAT_PREFIX {
            return Err(SecretError::Format);
        }

        let nonce_bytes = hex::decode(nonce_hex).map_err(|_| SecretError::Format)?;
        let nonce_array: [u8; NONCE_LEN] =
            nonce_bytes.try_into().map_err(|_| SecretError::Format)?;
        let ciphertext = hex::decode(cipher_hex).map_err(|_| SecretError::Format)?;
        if ciphertext.is_empty() {
            return Err(SecretError::Format);
        }

        let nonce = Nonce::from(nonce_array);
        let plaintext =
            self.cipher.decrypt(&nonce, ciphertext.as_slice()).map_err(|_| SecretError::Decrypt)?;
        String::from_utf8(plaintext).map_err(|_| SecretError::Format)
    }
}

fn parse_key(path: &Path, source: &str) -> Result<[u8; 32], SecretError> {
    let text = source.trim();
    if text.len() != KEY_HEX_LEN {
        return Err(SecretError::InvalidKey {
            path: path.to_path_buf(),
            message: format!("expected {KEY_HEX_LEN} hex characters"),
        });
    }
    let bytes = hex::decode(text).map_err(|_| SecretError::InvalidKey {
        path: path.to_path_buf(),
        message: "expected hexadecimal characters".to_owned(),
    })?;
    bytes.try_into().map_err(|_| SecretError::InvalidKey {
        path: path.to_path_buf(),
        message: "expected 32 key bytes".to_owned(),
    })
}

/// Write a new key file atomically with owner-only permissions where the
/// platform supports them.
fn write_key(path: &Path, key: &[u8; 32]) -> Result<(), SecretError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|source| SecretError::Io { path: parent.to_path_buf(), source })?;
    }

    let mut tmp_name = path.file_name().map(|name| name.to_os_string()).unwrap_or_default();
    tmp_name.push(format!(".{}.tmp", std::process::id()));
    let tmp_path = path.with_file_name(tmp_name);

    let result = (|| -> std::io::Result<()> {
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp_path)?;
        file.write_all(hex::encode(key).as_bytes())?;
        file.write_all(b"\n")?;
        file.flush()?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(source) = result {
        let _ = fs::remove_file(&tmp_path);
        return Err(SecretError::Io { path: tmp_path, source });
    }

    if let Err(source) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(SecretError::Io { path: path.to_path_buf(), source });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(dir: &Path) -> SecretStore {
        SecretStore::load_or_create(&dir.join("secrets.key")).unwrap()
    }

    #[test]
    fn roundtrips_and_uses_a_fresh_nonce() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(dir.path());
        let first = store.encrypt("hunter2").unwrap();
        let second = store.encrypt("hunter2").unwrap();

        assert!(first.starts_with("v1:"), "{first}");
        assert_ne!(first, second, "nonces must not repeat");
        assert_eq!(store.decrypt(&first).unwrap(), "hunter2");
        assert_eq!(store.decrypt(&second).unwrap(), "hunter2");
    }

    #[test]
    fn key_file_is_created_once_and_reused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("secrets.key");
        let first = SecretStore::load_or_create(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.trim().len(), KEY_HEX_LEN, "{text}");
        let encrypted = first.encrypt("secret").unwrap();

        let second = SecretStore::load_or_create(&path).unwrap();
        assert_eq!(second.decrypt(&encrypted).unwrap(), "secret");
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
    }

    #[test]
    fn a_different_key_cannot_decrypt() {
        let first_dir = tempfile::tempdir().unwrap();
        let second_dir = tempfile::tempdir().unwrap();
        let first = store(first_dir.path());
        let second = store(second_dir.path());
        let encrypted = first.encrypt("secret").unwrap();
        let err = second.decrypt(&encrypted).unwrap_err().to_string();
        assert!(err.contains("could not decrypt"), "{err}");
    }

    #[test]
    fn rejects_malformed_values_and_keys() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(dir.path());
        for value in
            ["", "v1", "v2:00:11", "v1:zz:11", "v1:000000000000000000000000:", "v1:0011:22"]
        {
            let err = store.decrypt(value).unwrap_err().to_string();
            assert!(err.contains("format") || err.contains("decrypt"), "{value}: {err}");
        }

        let bad_key = dir.path().join("bad.key");
        fs::write(&bad_key, "not-a-key\n").unwrap();
        let err = SecretStore::load_or_create(&bad_key).err().unwrap().to_string();
        assert!(err.contains("invalid secrets key"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn key_file_is_owner_only_on_unix() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.key");
        let _ = SecretStore::load_or_create(&path).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}
