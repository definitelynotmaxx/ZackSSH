//! Integration tests for the updater module.
//!
//! These exercise the public API end to end: version comparison, signature
//! verification, the "skip version" policy, the offline error path, and — most
//! importantly — the guarantee that an update never touches the application
//! data directory.

use std::path::Path;

use sha2::{Digest, Sha256};
use zackssh::updater::apply::{
    self, StartupOutcome, WriteScope, backup_current, finalize_on_startup, swap_binary,
};
use zackssh::updater::check::{binary_asset_candidates, is_newer, parse_version, should_offer};
use zackssh::updater::{Asset, ReleaseInfo, UpdateConfig, UpdateError, verify_bytes, verify_file};

fn version(text: &str) -> semver::Version {
    semver::Version::parse(text).expect("valid test version")
}

/// Hash every file under `dir` (path + contents) into one digest so two states
/// of the data directory can be compared byte for byte.
fn hash_dir(dir: &Path) -> String {
    let mut entries: Vec<_> = walk(dir)
        .into_iter()
        .map(|path| {
            let relative = path.strip_prefix(dir).unwrap_or(&path).to_path_buf();
            let bytes = std::fs::read(&path).unwrap_or_default();
            (relative, bytes)
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hasher = Sha256::new();
    for (relative, bytes) in entries {
        hasher.update(relative.to_string_lossy().as_bytes());
        hasher.update([0u8]);
        hasher.update(&bytes);
        hasher.update([0u8]);
    }
    hex::encode(hasher.finalize())
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let Ok(reader) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in reader.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(walk(&path));
        } else {
            out.push(path);
        }
    }
    out
}

#[test]
fn version_comparison_matches_semver() {
    assert!(is_newer(&version("0.16.0"), &version("0.17.0")));
    assert!(!is_newer(&version("0.17.0"), &version("0.17.0")));
    assert!(!is_newer(&version("0.18.0"), &version("0.17.0")));
    // Two-component legacy tags are normalised.
    assert_eq!(parse_version("v0.16").unwrap(), version("0.16.0"));
    // Pre-release ordering.
    assert!(is_newer(&version("1.0.0-rc.1"), &version("1.0.0")));
}

#[test]
fn signature_verification_accepts_and_rejects() {
    use ed25519_dalek::{Signer, SigningKey};

    let signing = SigningKey::from_bytes(&[42u8; 32]);
    let public = signing.verifying_key().to_bytes();
    let data = b"the downloaded installer bytes";
    let signature = signing.sign(data).to_bytes();

    verify_bytes(data, &signature, &public).expect("valid signature accepted");

    let mut tampered = data.to_vec();
    tampered.push(0);
    assert!(matches!(verify_bytes(&tampered, &signature, &public), Err(UpdateError::Verify(_))));
}

#[test]
fn verify_file_reads_detached_signature() {
    use ed25519_dalek::{Signer, SigningKey};

    let dir = tempfile::tempdir().expect("tempdir");
    let binary = dir.path().join("zack-app.exe");
    let signature_file = dir.path().join("zack-app.exe.sig");
    std::fs::write(&binary, b"binary-contents").expect("write binary");

    let signing = SigningKey::from_bytes(&[1u8; 32]);
    let public = signing.verifying_key().to_bytes();
    let signature = signing.sign(b"binary-contents").to_bytes();
    std::fs::write(&signature_file, hex::encode(signature)).expect("write signature");

    verify_file(&binary, &signature_file, &public).expect("verified");

    // A tampered binary is rejected.
    std::fs::write(&binary, b"binary-contentS").expect("tamper");
    assert!(verify_file(&binary, &signature_file, &public).is_err());
}

#[test]
fn skipped_version_is_not_offered_again_but_newer_ones_are() {
    let config = UpdateConfig::new(version("0.16.0"));
    let release = ReleaseInfo {
        version: version("0.17.0"),
        tag: "v0.17.0".into(),
        title: "ZackSSH 0.17".into(),
        notes: "- fixed things".into(),
        url: "https://example/release".into(),
        prerelease: false,
        assets: vec![Asset {
            name: binary_asset_candidates().remove(0),
            url: "https://example/bin".into(),
            size: 10,
        }],
    };

    assert!(should_offer(&config, &release, None));
    assert!(!should_offer(&config, &release, Some(&version("0.17.0"))));
    let newer = ReleaseInfo { version: version("0.18.0"), ..release };
    assert!(should_offer(&config, &newer, Some(&version("0.17.0"))));
}

#[test]
fn offline_download_fails_without_panicking() {
    let root = tempfile::tempdir().expect("tempdir");
    let install = root.path().join("install");
    let temp = root.path().join("temp");
    let data = root.path().join("data");
    for dir in [&install, &temp, &data] {
        std::fs::create_dir_all(dir).expect("mkdir");
    }
    let scope = WriteScope::new(&install, &temp, &data).expect("scope");

    let asset = Asset {
        name: "zack-app.exe".into(),
        // Port 1 refuses connections immediately on every platform.
        url: "http://127.0.0.1:1/does-not-exist.exe".into(),
        size: 0,
    };
    let result = zackssh::updater::download(&scope, &asset, &temp, |_| {});
    assert!(matches!(result, Err(UpdateError::Network(_))), "got {result:?}");
}

#[test]
fn simulated_update_leaves_the_data_directory_byte_identical() {
    let root = tempfile::tempdir().expect("tempdir");
    let install = root.path().join("install");
    let temp = root.path().join("temp");
    let data = root.path().join("data");
    for dir in [&install, &temp, &data] {
        std::fs::create_dir_all(dir).expect("mkdir");
    }

    // A data directory with hosts, keys, passwords and settings.
    std::fs::write(data.join("hosts.toml"), "[[hosts]]\nname = \"prod\"\n").expect("hosts");
    std::fs::write(data.join("keys.toml"), "[[keys]]\nname = \"id_ed25519\"\n").expect("keys");
    std::fs::write(data.join("secrets.key"), [7u8, 8, 9, 10]).expect("secrets");
    std::fs::write(data.join("config.toml"), "theme = \"zack-dark\"\n").expect("config");
    std::fs::create_dir_all(data.join("keys")).expect("keys dir");
    std::fs::write(data.join("keys").join("id_ed25519"), b"PRIVATE KEY").expect("key file");

    let before = hash_dir(&data);

    let scope = WriteScope::new(&install, &temp, &data).expect("scope");
    let exe = install.join("zack-app.exe");
    std::fs::write(&exe, b"OLD BINARY v0.16.0").expect("old exe");
    let new_binary = temp.join("zack-app-new.exe");
    std::fs::write(&new_binary, b"NEW BINARY v0.17.0").expect("new exe");

    // Run the update exactly as the app would, minus the live self-replace.
    let backup = backup_current(&scope, &exe).expect("backup");
    apply::write_marker(&scope, &exe, "0.17.0").expect("marker");
    swap_binary(&scope, &exe, &new_binary).expect("swap");

    assert_eq!(std::fs::read(&exe).expect("read exe"), b"NEW BINARY v0.17.0");
    assert_eq!(std::fs::read(&backup).expect("read backup"), b"OLD BINARY v0.16.0");

    // The "new version" starts and finalises the update.
    let outcome = finalize_on_startup(&scope, &exe, "0.17.0").expect("finalize");
    assert_eq!(outcome, StartupOutcome::Completed { version: "0.17.0".into() });
    assert!(!backup.exists(), "the backup is removed after a successful start");

    // The data directory must be untouched, byte for byte.
    let after = hash_dir(&data);
    assert_eq!(before, after, "the data directory changed during the update");

    // And the updater refuses to write anywhere inside it.
    assert!(matches!(scope.allow(&data.join("hosts.toml")), Err(UpdateError::DataDirViolation(_))));
}

#[test]
fn failed_start_recommends_a_rollback_and_keeps_the_backup() {
    let root = tempfile::tempdir().expect("tempdir");
    let install = root.path().join("install");
    let temp = root.path().join("temp");
    let data = root.path().join("data");
    for dir in [&install, &temp, &data] {
        std::fs::create_dir_all(dir).expect("mkdir");
    }
    let scope = WriteScope::new(&install, &temp, &data).expect("scope");
    let exe = install.join("zack-app.exe");
    std::fs::write(&exe, b"OLD").expect("old exe");
    let backup = backup_current(&scope, &exe).expect("backup");
    apply::write_marker(&scope, &exe, "0.17.0").expect("marker");

    // Two starts that never reach 0.17.0: the backup stays and a hint appears.
    let first = finalize_on_startup(&scope, &exe, "0.16.0").expect("first");
    assert_eq!(first, StartupOutcome::None);
    let second = finalize_on_startup(&scope, &exe, "0.16.0").expect("second");
    assert!(matches!(second, StartupOutcome::RollbackRecommended { .. }));
    assert!(backup.exists(), "the backup must survive for a manual rollback");
}
