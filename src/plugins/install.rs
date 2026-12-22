//! Downloading and installing a plugin's WebAssembly module.
//!
//! The flow mirrors the app updater: fetch the wasm asset from the plugin's
//! GitHub release, hash the bytes *as they stream in*, and only write the file
//! to disk once the SHA-256 matches the value pinned in the store index. A
//! mismatch aborts before anything is written, so a compromised plugin
//! repository cannot swap in a different binary without the index (and its
//! human review) covering that exact hash.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::error::PluginError;
use super::manifest::validate_id;

/// How long the download may stall before it is abandoned, in seconds.
pub const DOWNLOAD_TIMEOUT: u64 = 300;

/// Size of each read/write chunk while streaming.
const CHUNK: usize = 64 * 1024;

/// The user agent sent with every request (GitHub requires one).
pub const USER_AGENT: &str = concat!("ZackSSH/", env!("CARGO_PKG_VERSION"));

/// Progress of an in-flight plugin download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstallProgress {
    /// Bytes received so far.
    pub received: u64,
    /// Total bytes expected, when the server reports a content length.
    pub total: Option<u64>,
}

impl InstallProgress {
    /// Completion in the `0.0..=1.0` range, when the total is known.
    pub fn fraction(&self) -> Option<f32> {
        self.total
            .filter(|total| *total > 0)
            .map(|total| (self.received as f64 / total as f64).clamp(0.0, 1.0) as f32)
    }
}

/// Lowercase hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// Compare `bytes` against an expected SHA-256 hex string.
///
/// The comparison is done in constant-ish time over the hex string; more
/// importantly it is *exact* — any difference is a hard failure.
pub fn verify_sha256(bytes: &[u8], expected: &str) -> Result<(), PluginError> {
    let actual = sha256_hex(bytes);
    if actual.eq_ignore_ascii_case(expected.trim()) {
        Ok(())
    } else {
        Err(PluginError::ChecksumMismatch {
            expected: expected.trim().to_ascii_lowercase(),
            actual,
        })
    }
}

/// Download `url`, verifying the SHA-256 as the bytes arrive.
///
/// The bytes are only returned once the hash matches, so callers can treat a
/// successful return as "this is exactly the reviewed binary".
pub fn download_verified(
    url: &str,
    expected_sha256: &str,
    mut on_progress: impl FnMut(InstallProgress),
) -> Result<Vec<u8>, PluginError> {
    if url.trim().is_empty() {
        return Err(PluginError::Network("empty download URL".to_owned()));
    }
    let response = minreq::get(url)
        .with_header("User-Agent", USER_AGENT)
        .with_timeout(DOWNLOAD_TIMEOUT)
        .send_lazy()
        .map_err(|err| PluginError::Network(err.to_string()))?;
    if response.status_code != 200 {
        return Err(PluginError::Http { status: response.status_code });
    }
    let total =
        response.headers.get("content-length").and_then(|value| value.trim().parse::<u64>().ok());

    let mut reader = response;
    let mut buffer = vec![0u8; CHUNK];
    let mut bytes = Vec::new();
    let mut received: u64 = 0;
    let mut hasher = Sha256::new();
    on_progress(InstallProgress { received, total });
    loop {
        let read = reader.read(&mut buffer).map_err(|err| PluginError::Network(err.to_string()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        bytes.extend_from_slice(&buffer[..read]);
        received += read as u64;
        on_progress(InstallProgress { received, total });
    }

    if let Some(total) = total
        && total > 0
        && received != total
    {
        return Err(PluginError::Network(format!(
            "incomplete download: got {received} of {total} bytes"
        )));
    }

    let actual = hex::encode(hasher.finalize());
    if actual.eq_ignore_ascii_case(expected_sha256.trim()) {
        Ok(bytes)
    } else {
        Err(PluginError::ChecksumMismatch {
            expected: expected_sha256.trim().to_ascii_lowercase(),
            actual,
        })
    }
}

/// Write verified wasm `bytes` into `plugin_dir` at the manifest's `wasm_entry`.
///
/// The write is atomic (temp file + rename) so a crash mid-install can never
/// leave a half-written module that the runtime might load. The destination is
/// checked to stay inside `plugin_dir`, so a malicious `wasm_entry` cannot
/// escape.
pub fn install_wasm(
    plugin_dir: &Path,
    wasm_entry: &str,
    bytes: &[u8],
) -> Result<PathBuf, PluginError> {
    let destination = safe_join(plugin_dir, wasm_entry)?;
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)?;
    }
    write_atomic_bytes(&destination, bytes)?;
    Ok(destination)
}

/// Join a validated relative path onto `base`, refusing any escape.
fn safe_join(base: &Path, relative: &str) -> Result<PathBuf, PluginError> {
    if relative.trim().is_empty()
        || relative.starts_with('/')
        || relative.contains('\\')
        || relative.contains(':')
    {
        return Err(PluginError::Manifest(format!("unsafe wasm_entry {relative:?}")));
    }
    for component in relative.split('/') {
        if component.is_empty() || component == "." || component == ".." {
            return Err(PluginError::Manifest(format!("unsafe wasm_entry {relative:?}")));
        }
    }
    let candidate = base.join(relative);
    // Defence in depth: the normalised path must still start with `base`.
    let normalized = normalize(&candidate);
    let normalized_base = normalize(base);
    if !normalized.starts_with(&normalized_base) {
        return Err(PluginError::Manifest(format!(
            "wasm_entry {relative:?} escapes the plugin dir"
        )));
    }
    Ok(candidate)
}

/// Lexically normalise a path (resolve `.`/`..` without touching the disk).
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Write `bytes` atomically (temp file + rename), creating parents as needed.
fn write_atomic_bytes(path: &Path, bytes: &[u8]) -> Result<(), PluginError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut tmp = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    tmp.push(".tmp");
    let tmp_path = path.with_file_name(tmp);
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp_path)?;
        file.write_all(bytes)?;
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

/// Remove a plugin's directory (the module and any side files).
pub fn remove_plugin_dir(plugins_root: &Path, id: &str) -> Result<(), PluginError> {
    validate_id(id)?;
    let dir = plugins_root.join(id);
    match std::fs::remove_dir_all(&dir) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_known_vectors() {
        // SHA-256 of the empty string and of "abc".
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn verify_accepts_matching_hash_case_insensitively() {
        let bytes = b"abc";
        assert!(
            verify_sha256(
                bytes,
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
            )
            .is_ok()
        );
        assert!(
            verify_sha256(
                bytes,
                "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD"
            )
            .is_ok()
        );
    }

    #[test]
    fn verify_rejects_a_tampered_wasm() {
        // A "good" module and a tampered one differ only in a byte.
        let good = b"\0asm\x01\0\0\0";
        let mut tampered = good.to_vec();
        tampered.push(0xff);
        let good_hash = sha256_hex(good);

        assert!(verify_sha256(good, &good_hash).is_ok());
        let err = verify_sha256(&tampered, &good_hash).unwrap_err();
        match err {
            PluginError::ChecksumMismatch { expected, actual } => {
                assert_eq!(expected, good_hash);
                assert_ne!(actual, good_hash);
            }
            other => panic!("expected ChecksumMismatch, got {other}"),
        }
    }

    #[test]
    fn install_wasm_writes_atomically_and_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = b"\0asm\x01\0\0\0fake-module";
        let path = install_wasm(dir.path(), "plugin.wasm", bytes).unwrap();
        assert!(path.ends_with("plugin.wasm"));
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        // No stray temp file left behind.
        assert!(!dir.path().join("plugin.wasm.tmp").exists());
    }

    #[test]
    fn install_wasm_creates_nested_directories() {
        let dir = tempfile::tempdir().unwrap();
        let path = install_wasm(dir.path(), "bin/plugin.wasm", b"x").unwrap();
        assert!(path.ends_with("bin/plugin.wasm") || path.ends_with("bin\\plugin.wasm"));
        assert!(path.exists());
    }

    #[test]
    fn install_wasm_refuses_escapes() {
        let dir = tempfile::tempdir().unwrap();
        for bad in ["../evil.wasm", "/abs.wasm", "a/../../evil.wasm", "c:\\evil.wasm"] {
            assert!(install_wasm(dir.path(), bad, b"x").is_err(), "entry {bad:?}");
        }
    }

    #[test]
    fn remove_plugin_dir_is_idempotent_and_validates_id() {
        let root = tempfile::tempdir().unwrap();
        let plugin_dir = root.path().join("com.example.a");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(plugin_dir.join("plugin.wasm"), b"x").unwrap();

        remove_plugin_dir(root.path(), "com.example.a").unwrap();
        assert!(!plugin_dir.exists());
        // Removing again is fine.
        remove_plugin_dir(root.path(), "com.example.a").unwrap();
        // Bad ids are rejected before touching the filesystem.
        assert!(remove_plugin_dir(root.path(), "../evil").is_err());
    }
}
