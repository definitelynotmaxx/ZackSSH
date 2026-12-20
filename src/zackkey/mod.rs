//! Keychain export/import as a single encrypted `.zackkey` file.
//!
//! The feature is split so that the file format and the cryptography can be
//! tested without any UI:
//!
//! * [`format`] - the `.zackkey` header and the CBOR payload schema.
//! * [`crypto`] - Argon2id key derivation and XChaCha20-Poly1305 encryption.
//! * [`export`] - building a payload from the local stores and writing a file.
//! * [`import`] - opening a file and merging it additively into the local data.
//!
//! A `.zackkey` file protects every secret with a password chosen by the user.
//! It never stores that password and never logs plaintext.

pub mod crypto;
pub mod export;
pub mod format;
pub mod import;

use std::path::PathBuf;

use thiserror::Error;

pub use crypto::{DerivedKey, SecretBytes, decrypt, derive_key, encrypt};
pub use export::{ExportSelection, build_payload, write_zackkey_file};
pub use format::{
    ARGON2_MEMORY_COST_KIB, ARGON2_PARALLELISM, ARGON2_TIME_COST, CANARY, FORMAT_VERSION,
    HEADER_LEN, Header, MAGIC, MIN_PASSWORD_LEN, NONCE_LEN, SALT_LEN, ZackKeyPayload,
};
pub use import::{ImportContext, ImportOptions, MergeSummary, import_zackkey_file};

/// Errors produced by the `.zackkey` format, its crypto and the export/import
/// flows. No variant ever embeds a secret.
#[derive(Debug, Error)]
pub enum ZackKeyError {
    /// A file could not be read or written.
    #[error("I/O error with {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The file did not start with the `ZACK` magic bytes.
    #[error("this is not a ZackSSH keychain file (.zackkey)")]
    NotZackKey,
    /// The file was written by a newer format version.
    #[error(
        "this .zackkey file uses format version {found}, but this build only supports up to {supported}; please update ZackSSH"
    )]
    UnsupportedVersion { found: u8, supported: u8 },
    /// The AEAD tag check failed: wrong password or a modified file.
    #[error("wrong password (or the .zackkey file was modified)")]
    WrongPassword,
    /// The decrypted payload was structurally invalid.
    #[error("the .zackkey file is damaged or has an unexpected structure")]
    Corrupt(String),
    /// Argon2id key derivation failed.
    #[error("could not derive the encryption key: {0}")]
    Kdf(String),
    /// Symmetric encryption failed.
    #[error("could not encrypt the keychain: {0}")]
    Crypto(String),
    /// AEAD decryption failed.
    #[error("wrong password (or the .zackkey file was modified)")]
    Decrypt,
    /// The payload decoded but its contents were rejected.
    #[error("invalid keychain payload: {0}")]
    Payload(String),
}
