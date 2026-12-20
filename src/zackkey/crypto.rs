//! Key derivation and authenticated encryption for `.zackkey` files.
//!
//! A vault password is stretched into a 256-bit key with Argon2id and used to
//! encrypt the CBOR payload with XChaCha20-Poly1305. Every export uses a fresh
//! random salt and nonce, so the same password never produces the same
//! ciphertext twice. Derived keys and plaintext buffers are wrapped in
//! [`zeroize::Zeroizing`] so they are wiped from memory on drop.

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use zeroize::Zeroizing;

/// Convenience alias so call sites read clearly.
type Cipher = XChaCha20Poly1305;

use super::ZackKeyError;
use super::format::{KEY_LEN, NONCE_LEN};

/// A derived 256-bit encryption key that wipes itself on drop.
pub type DerivedKey = Zeroizing<[u8; KEY_LEN]>;

/// A plaintext buffer that wipes itself on drop.
pub type SecretBytes = Zeroizing<Vec<u8>>;

/// Derive a 256-bit key from `password` using Argon2id with the parameters
/// stored in a file header. The parameters are validated by Argon2 itself, so a
/// corrupt header yields a clear error instead of an overflow or panic.
pub fn derive_key(
    password: &[u8],
    salt: &[u8],
    memory_cost: u32,
    time_cost: u32,
    parallelism: u32,
) -> Result<DerivedKey, ZackKeyError> {
    let params = Params::new(memory_cost, time_cost, parallelism, Some(KEY_LEN))
        .map_err(|err| ZackKeyError::Kdf(err.to_string()))?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut key = Zeroizing::new([0u8; KEY_LEN]);
    argon2
        .hash_password_into(password, salt, key.as_mut())
        .map_err(|err| ZackKeyError::Kdf(err.to_string()))?;
    Ok(key)
}

/// Encrypt `plaintext` with XChaCha20-Poly1305 under `key` and `nonce`.
pub fn encrypt(
    key: &[u8; KEY_LEN],
    nonce: &[u8; NONCE_LEN],
    plaintext: &[u8],
) -> Result<Vec<u8>, ZackKeyError> {
    let cipher = Cipher::new(&Key::from(*key));
    cipher
        .encrypt(&XNonce::from(*nonce), plaintext)
        .map_err(|_| ZackKeyError::Crypto("could not encrypt the payload".to_owned()))
}

/// Decrypt a ciphertext produced by [`encrypt`]. A wrong password (or a
/// tampered file) makes the Poly1305 tag check fail, which is reported as
/// [`ZackKeyError::Decrypt`] so the caller can refine the message via the
/// canary check.
pub fn decrypt(
    key: &[u8; KEY_LEN],
    nonce: &[u8; NONCE_LEN],
    ciphertext: &[u8],
) -> Result<SecretBytes, ZackKeyError> {
    let cipher = Cipher::new(&Key::from(*key));
    let plaintext =
        cipher.decrypt(&XNonce::from(*nonce), ciphertext).map_err(|_| ZackKeyError::Decrypt)?;
    Ok(Zeroizing::new(plaintext))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zackkey::format::{ARGON2_MEMORY_COST_KIB, ARGON2_PARALLELISM, ARGON2_TIME_COST};

    fn params() -> (u32, u32, u32) {
        // Keep tests fast while staying above Argon2's minimums.
        (ARGON2_MEMORY_COST_KIB / 64, ARGON2_TIME_COST, ARGON2_PARALLELISM)
    }

    #[test]
    fn known_answer_derivation_is_stable() {
        let (m, t, p) = params();
        let first =
            derive_key(b"correct horse battery staple", b"0123456789abcdef", m, t, p).unwrap();
        let second =
            derive_key(b"correct horse battery staple", b"0123456789abcdef", m, t, p).unwrap();
        assert_eq!(first.as_ref(), second.as_ref(), "derivation must be deterministic");
        assert_eq!(first.len(), KEY_LEN);

        let other_salt =
            derive_key(b"correct horse battery staple", b"fedcba9876543210", m, t, p).unwrap();
        assert_ne!(first.as_ref(), other_salt.as_ref(), "salt must change the key");

        let other_pw = derive_key(b"different password", b"0123456789abcdef", m, t, p).unwrap();
        assert_ne!(first.as_ref(), other_pw.as_ref(), "password must change the key");
    }

    #[test]
    fn rejects_out_of_range_parameters() {
        assert!(derive_key(b"pw", b"salt", 1, 3, 4).is_err(), "memory too small");
        assert!(
            derive_key(b"pw", b"salt", ARGON2_MEMORY_COST_KIB, 0, 4).is_err(),
            "time too small"
        );
        assert!(
            derive_key(b"pw", b"salt", ARGON2_MEMORY_COST_KIB, 3, 0).is_err(),
            "parallelism too small"
        );
    }

    #[test]
    fn encrypt_decrypt_roundtrip_and_tamper_detection() {
        let (m, t, p) = params();
        let key = derive_key(b"hunter2", b"salt-16-bytes!!!", m, t, p).unwrap();
        let nonce = [42u8; NONCE_LEN];
        let message = b"top secret payload";

        let ciphertext = encrypt(&key, &nonce, message).unwrap();
        assert_ne!(ciphertext.as_slice(), message);
        let plain = decrypt(&key, &nonce, &ciphertext).unwrap();
        assert_eq!(plain.as_slice(), message);

        // A single flipped bit must break the Poly1305 tag.
        let mut tampered = ciphertext.clone();
        tampered[0] ^= 0x01;
        assert!(matches!(decrypt(&key, &nonce, &tampered), Err(ZackKeyError::Decrypt)));

        // The wrong key must not decrypt.
        let wrong = derive_key(b"hunter3", b"salt-16-bytes!!!", m, t, p).unwrap();
        assert!(decrypt(&wrong, &nonce, &ciphertext).is_err());
    }

    #[test]
    fn nonce_length_is_24_bytes() {
        assert_eq!(NONCE_LEN, 24);
        let nonce = [0u8; NONCE_LEN];
        assert_eq!(nonce.len(), 24);
    }
}
