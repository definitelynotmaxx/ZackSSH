//! Ed25519 signature verification for downloaded updates.
//!
//! Every release binary is accompanied by a `<binary>.sig` asset holding the
//! 64-byte Ed25519 signature (encoded as hex, with a raw 64-byte fallback). The
//! matching *private* key lives only in the release CI secrets; the public key
//! is embedded here as [`UPDATE_PUBKEY`].

use ed25519_dalek::{Signature, VerifyingKey};

use super::UpdateError;

/// Public key used to verify release signatures (32 raw Ed25519 bytes).
///
/// Generated for the ZackSSH release pipeline. The corresponding private key
/// must be stored **only** in the `UPDATE_SIGNING_KEY` CI secret; rotate both
/// together if the private key ever leaks.
pub static UPDATE_PUBKEY: &[u8; 32] = &[
    0x96, 0x78, 0x93, 0x80, 0x4e, 0xc7, 0x6d, 0x44, 0x4d, 0x80, 0xc0, 0x46, 0x9f, 0x93, 0xc9, 0x1d,
    0x0a, 0xe5, 0xf9, 0x1a, 0xdc, 0xd6, 0xfc, 0x48, 0x39, 0xf9, 0x25, 0x1a, 0xef, 0xfe, 0x41, 0x52,
];

/// Length of an Ed25519 signature in bytes.
pub const SIGNATURE_LENGTH: usize = 64;

/// Verify `signature` over `data` with an explicit public key.
pub fn verify_bytes(data: &[u8], signature: &[u8], pubkey: &[u8; 32]) -> Result<(), UpdateError> {
    let key = VerifyingKey::from_bytes(pubkey)
        .map_err(|err| UpdateError::Verify(format!("invalid embedded public key: {err}")))?;
    let signature = Signature::from_slice(signature)
        .map_err(|err| UpdateError::Verify(format!("invalid signature: {err}")))?;
    key.verify_strict(data, &signature)
        .map_err(|_| UpdateError::Verify("signature does not match the downloaded file".to_owned()))
}

/// Verify a signature against the embedded [`UPDATE_PUBKEY`].
pub fn verify_with_embedded(data: &[u8], signature: &[u8]) -> Result<(), UpdateError> {
    verify_bytes(data, signature, UPDATE_PUBKEY)
}

/// Read `data_path` and its detached signature file and verify them against
/// `pubkey`.
pub fn verify_file(
    data_path: &std::path::Path,
    signature_path: &std::path::Path,
    pubkey: &[u8; 32],
) -> Result<(), UpdateError> {
    let data = std::fs::read(data_path)?;
    let signature_bytes = std::fs::read(signature_path)?;
    let signature = signature_from_bytes(&signature_bytes)?;
    verify_bytes(&data, &signature, pubkey)
}

/// Decode a `.sig` asset body into the raw 64 signature bytes.
///
/// Accepts lowercase/uppercase hex (128 characters, optionally with trailing
/// whitespace) or a raw 64-byte body.
pub fn signature_from_bytes(bytes: &[u8]) -> Result<Vec<u8>, UpdateError> {
    let trimmed: &[u8] = {
        let mut end = bytes.len();
        while end > 0 && bytes[end - 1].is_ascii_whitespace() {
            end -= 1;
        }
        &bytes[..end]
    };
    let decoded =
        if trimmed.len() == SIGNATURE_LENGTH * 2 && trimmed.iter().all(u8::is_ascii_hexdigit) {
            hex::decode(trimmed)
                .map_err(|err| UpdateError::Verify(format!("invalid signature hex: {err}")))?
        } else {
            trimmed.to_vec()
        };
    if decoded.len() != SIGNATURE_LENGTH {
        return Err(UpdateError::Verify(format!(
            "expected a {SIGNATURE_LENGTH}-byte signature, got {} bytes",
            decoded.len()
        )));
    }
    Ok(decoded)
}

/// Decode a `.sig` asset body given as text.
pub fn signature_from_text(text: &str) -> Result<Vec<u8>, UpdateError> {
    signature_from_bytes(text.trim().as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn keypair(seed: u8) -> (SigningKey, [u8; 32]) {
        let signing = SigningKey::from_bytes(&[seed; 32]);
        let public = signing.verifying_key().to_bytes();
        (signing, public)
    }

    #[test]
    fn accepts_valid_signature_and_rejects_tampering() {
        let (signing, public) = keypair(7);
        let data = b"zackssh release binary bytes";
        let signature = signing.sign(data).to_bytes();

        verify_bytes(data, &signature, &public).unwrap();

        // A single flipped byte in the payload must be rejected.
        let mut tampered = data.to_vec();
        tampered[0] ^= 0x01;
        assert!(verify_bytes(&tampered, &signature, &public).is_err());

        // A tampered signature must be rejected too.
        let mut bad_signature = signature;
        bad_signature[0] ^= 0xff;
        assert!(verify_bytes(data, &bad_signature, &public).is_err());

        // The wrong key must not validate the (valid) signature.
        let (_other_signing, other_public) = keypair(9);
        assert!(verify_bytes(data, &signature, &other_public).is_err());
    }

    #[test]
    fn signature_text_accepts_hex_and_raw() {
        let (signing, _public) = keypair(3);
        let signature = signing.sign(b"hello").to_bytes();

        let hex_text = hex::encode(signature);
        assert_eq!(signature_from_text(&hex_text).unwrap(), signature.to_vec());
        assert_eq!(signature_from_text(&format!("  {hex_text}\n")).unwrap(), signature.to_vec());

        // Raw 64-byte signatures are accepted through the byte decoder.
        assert_eq!(signature_from_bytes(&signature).unwrap(), signature.to_vec());

        assert!(signature_from_text("too short").is_err());
        assert!(signature_from_bytes(&[0u8; 63]).is_err());
    }
}
