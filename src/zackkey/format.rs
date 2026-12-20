//! On-disk layout of a `.zackkey` file and its CBOR payload schema.
//!
//! A `.zackkey` file is a small fixed binary header followed by an AEAD
//! ciphertext. The header is intentionally *not* encrypted so that opening a
//! file can validate the magic bytes and version before ever asking for a
//! password:
//!
//! ```text
//! offset  size  field
//! 0       4     magic bytes "ZACK"
//! 4       1     format_version
//! 5       4     argon2 memory_cost (KiB, little endian)
//! 9       4     argon2 time_cost (little endian)
//! 13      4     argon2 parallelism (little endian)
//! 17      16    argon2 salt
//! 33      24    XChaCha20-Poly1305 nonce
//! 57      ..    AEAD ciphertext = CBOR payload + 16 byte Poly1305 tag
//! ```
//!
//! The payload is CBOR (no compression) and is only ever produced or consumed
//! after the AEAD tag has been verified.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::ZackKeyError;

/// Magic bytes at the start of every `.zackkey` file.
pub const MAGIC: [u8; 4] = *b"ZACK";
/// Highest `format_version` this build can read or write.
pub const FORMAT_VERSION: u8 = 1;
/// Length of the random Argon2 salt in bytes.
pub const SALT_LEN: usize = 16;
/// Length of the XChaCha20-Poly1305 nonce in bytes.
pub const NONCE_LEN: usize = 24;
/// Length of the derived encryption key in bytes.
pub const KEY_LEN: usize = 32;

/// Fixed canary stored inside the encrypted payload. It is checked right after
/// decryption so a wrong password is reported cleanly instead of surfacing as a
/// confusing CBOR parse error.
pub const CANARY: &str = "ZACKKEY-OK";

/// Default Argon2id memory cost in 1 KiB blocks (64 MiB), per OWASP guidance.
pub const ARGON2_MEMORY_COST_KIB: u32 = 64 * 1024;
/// Default Argon2id iteration count (time cost).
pub const ARGON2_TIME_COST: u32 = 3;
/// Default Argon2id parallelism (lanes).
pub const ARGON2_PARALLELISM: u32 = 4;

/// Minimum accepted vault password length in characters.
pub const MIN_PASSWORD_LEN: usize = 8;

/// Serialized size of the fixed header in bytes.
pub const HEADER_LEN: usize = 4 + 1 + 4 + 4 + 4 + SALT_LEN + NONCE_LEN;

/// The unencrypted header of a `.zackkey` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    /// Format version this file was written with.
    pub format_version: u8,
    /// Argon2id memory cost in KiB.
    pub memory_cost: u32,
    /// Argon2id time cost (iterations).
    pub time_cost: u32,
    /// Argon2id parallelism (lanes).
    pub parallelism: u32,
    /// Random Argon2 salt.
    pub salt: [u8; SALT_LEN],
    /// Random XChaCha20-Poly1305 nonce. Never reused across exports.
    pub nonce: [u8; NONCE_LEN],
}

impl Header {
    /// Build a header with the current default Argon2id parameters.
    pub fn new(salt: [u8; SALT_LEN], nonce: [u8; NONCE_LEN]) -> Self {
        Self {
            format_version: FORMAT_VERSION,
            memory_cost: ARGON2_MEMORY_COST_KIB,
            time_cost: ARGON2_TIME_COST,
            parallelism: ARGON2_PARALLELISM,
            salt,
            nonce,
        }
    }

    /// Serialize the header into its fixed binary layout.
    pub fn to_bytes(&self) -> [u8; HEADER_LEN] {
        let mut out = [0u8; HEADER_LEN];
        out[0..4].copy_from_slice(&MAGIC);
        out[4] = self.format_version;
        out[5..9].copy_from_slice(&self.memory_cost.to_le_bytes());
        out[9..13].copy_from_slice(&self.time_cost.to_le_bytes());
        out[13..17].copy_from_slice(&self.parallelism.to_le_bytes());
        out[17..33].copy_from_slice(&self.salt);
        out[33..57].copy_from_slice(&self.nonce);
        out
    }

    /// Parse and validate a header from the front of a file.
    ///
    /// A wrong magic value means "not a `.zackkey` file" and a version newer
    /// than [`FORMAT_VERSION`] means "update ZackSSH"; both are reported
    /// distinctly so the caller can show a precise message.
    pub fn parse(bytes: &[u8]) -> Result<Self, ZackKeyError> {
        if bytes.len() < 4 || bytes[0..4] != MAGIC {
            return Err(ZackKeyError::NotZackKey);
        }
        if bytes.len() < HEADER_LEN {
            return Err(ZackKeyError::Corrupt("file is shorter than the header".to_owned()));
        }
        let format_version = bytes[4];
        if format_version > FORMAT_VERSION {
            return Err(ZackKeyError::UnsupportedVersion {
                found: format_version,
                supported: FORMAT_VERSION,
            });
        }
        let memory_cost = u32::from_le_bytes(read4(bytes, 5));
        let time_cost = u32::from_le_bytes(read4(bytes, 9));
        let parallelism = u32::from_le_bytes(read4(bytes, 13));
        let mut salt = [0u8; SALT_LEN];
        salt.copy_from_slice(&bytes[17..33]);
        let mut nonce = [0u8; NONCE_LEN];
        nonce.copy_from_slice(&bytes[33..57]);
        Ok(Self { format_version, memory_cost, time_cost, parallelism, salt, nonce })
    }
}

fn read4(bytes: &[u8], offset: usize) -> [u8; 4] {
    let mut out = [0u8; 4];
    out.copy_from_slice(&bytes[offset..offset + 4]);
    out
}

/// The decrypted contents of a `.zackkey` file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ZackKeyPayload {
    /// Format version of the payload (mirrors the header).
    pub format_version: u8,
    /// When the export was created (UTC).
    pub exported_at: DateTime<Utc>,
    /// Version string of the exporting client.
    pub client_version: String,
    /// Fixed canary used to validate the password after decryption.
    pub canary: String,
    /// Exported SSH keys.
    pub keys: Vec<ExportedKey>,
    /// Exported hosts.
    pub hosts: Vec<ExportedHost>,
    /// Exported passwords (plaintext; protected by the outer AEAD envelope).
    pub passwords: Vec<ExportedPassword>,
    /// Optional application settings, only present when requested at export.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<ExportedSettings>,
}

impl ZackKeyPayload {
    /// A new, empty payload for the current format version.
    pub fn new(client_version: impl Into<String>) -> Self {
        Self {
            format_version: FORMAT_VERSION,
            exported_at: Utc::now(),
            client_version: client_version.into(),
            canary: CANARY.to_owned(),
            keys: Vec::new(),
            hosts: Vec::new(),
            passwords: Vec::new(),
            settings: None,
        }
    }
}

/// One exported SSH key, carrying the raw file contents verbatim.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExportedKey {
    pub id: Uuid,
    pub name: String,
    pub key_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// Raw bytes of the key file, exactly as read from disk.
    pub raw_bytes: Vec<u8>,
    pub created_at: DateTime<Utc>,
}

/// One exported host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExportedHost {
    pub id: Uuid,
    pub alias: String,
    pub hostname: String,
    pub port: u16,
    pub user: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump_host_id: Option<Uuid>,
    #[serde(default)]
    pub settings: Value,
    pub created_at: DateTime<Utc>,
}

/// One exported password. The plaintext is only protected by the file's AEAD
/// envelope, never by a second layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExportedPassword {
    pub id: Uuid,
    pub host_id: Uuid,
    pub plaintext: String,
    pub created_at: DateTime<Utc>,
}

/// Application settings bundled with an export.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExportedSettings {
    pub theme: String,
    pub terminal_font_size: f32,
    pub ready_mode: bool,
    pub autostart: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_roundtrips_through_bytes() {
        let header = Header::new([7u8; SALT_LEN], [9u8; NONCE_LEN]);
        let bytes = header.to_bytes();
        assert_eq!(bytes.len(), HEADER_LEN);
        assert_eq!(&bytes[0..4], b"ZACK");
        let parsed = Header::parse(&bytes).unwrap();
        assert_eq!(parsed, header);
        assert_eq!(parsed.memory_cost, ARGON2_MEMORY_COST_KIB);
        assert_eq!(parsed.time_cost, ARGON2_TIME_COST);
        assert_eq!(parsed.parallelism, ARGON2_PARALLELISM);
    }

    #[test]
    fn rejects_wrong_magic_and_short_files() {
        assert!(matches!(Header::parse(b"nope"), Err(ZackKeyError::NotZackKey)));
        assert!(matches!(Header::parse(b""), Err(ZackKeyError::NotZackKey)));
        // Correct magic but truncated header.
        assert!(matches!(Header::parse(b"ZACK\x01"), Err(ZackKeyError::Corrupt(_))));
    }

    #[test]
    fn rejects_future_format_versions() {
        let mut bytes = Header::new([0u8; SALT_LEN], [0u8; NONCE_LEN]).to_bytes();
        bytes[4] = FORMAT_VERSION + 1;
        let err = Header::parse(&bytes).unwrap_err();
        assert!(matches!(err, ZackKeyError::UnsupportedVersion { .. }));
        assert!(err.to_string().contains("update"));
    }

    #[test]
    fn payload_defaults_are_sane() {
        let payload = ZackKeyPayload::new("test");
        assert_eq!(payload.format_version, FORMAT_VERSION);
        assert_eq!(payload.canary, CANARY);
        assert!(payload.keys.is_empty());
        assert!(payload.settings.is_none());
    }
}
