//! Applying an update: backup, self-replace and restart.
//!
//! Everything here writes through a [`WriteScope`], which is the single place
//! that enforces the data-directory invariant: an update may only touch the
//! install directory (where the executable lives) and the temp directory —
//! never the directory that holds hosts, keys, passwords and settings.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::UpdateError;

/// Name of the marker file that records an in-flight update, placed next to the
/// executable (never in the data directory).
const MARKER_FILE: &str = ".zackssh-update.json";

/// How many failed starts of the new version before we point the user at the
/// backup file.
const ROLLBACK_HINT_AFTER: u32 = 2;

/// The directories an update is allowed to write to, plus the one it must never
/// touch.
#[derive(Debug, Clone)]
pub struct WriteScope {
    install_dir: PathBuf,
    temp_dir: PathBuf,
    data_dir: PathBuf,
}

impl WriteScope {
    /// Build a scope and reject a configuration where the install directory
    /// lives inside the protected data directory.
    pub fn new(
        install_dir: impl Into<PathBuf>,
        temp_dir: impl Into<PathBuf>,
        data_dir: impl Into<PathBuf>,
    ) -> Result<Self, UpdateError> {
        let scope = Self {
            install_dir: normalize(&install_dir.into()),
            temp_dir: normalize(&temp_dir.into()),
            data_dir: normalize(&data_dir.into()),
        };
        if path_within(&scope.install_dir, &scope.data_dir) {
            return Err(UpdateError::DataDirViolation(format!(
                "the install directory {} is inside the data directory {}",
                scope.install_dir.display(),
                scope.data_dir.display()
            )));
        }
        Ok(scope)
    }

    /// The install directory.
    pub fn install_dir(&self) -> &Path {
        &self.install_dir
    }

    /// The temp directory used for downloads.
    pub fn temp_dir(&self) -> &Path {
        &self.temp_dir
    }

    /// The protected data directory.
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// Check that `path` may be written: it must be inside the install or temp
    /// directory and must not be inside the data directory.
    pub fn allow(&self, path: &Path) -> Result<(), UpdateError> {
        let target = normalize(path);
        if path_within(&target, &self.data_dir) {
            return Err(UpdateError::DataDirViolation(target.display().to_string()));
        }
        if path_within(&target, &self.install_dir) || path_within(&target, &self.temp_dir) {
            return Ok(());
        }
        Err(UpdateError::DataDirViolation(format!(
            "{} is outside the install and temp directories",
            target.display()
        )))
    }
}

/// The `.bak` path for an executable (`zack-app.exe` -> `zack-app.exe.bak`).
pub fn backup_path(exe: &Path) -> PathBuf {
    let mut name = exe.file_name().map(|name| name.to_os_string()).unwrap_or_default();
    name.push(".bak");
    exe.with_file_name(name)
}

/// The directory that contains `exe`.
pub fn install_dir_of(exe: &Path) -> Result<PathBuf, UpdateError> {
    exe.parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| UpdateError::Apply(format!("{} has no parent directory", exe.display())))
}

/// Copy the current executable to its `.bak` sibling. The backup is kept, never
/// deleted, so a manual rollback is always possible.
pub fn backup_current(scope: &WriteScope, exe: &Path) -> Result<PathBuf, UpdateError> {
    let backup = backup_path(exe);
    scope.allow(&backup)?;
    std::fs::copy(exe, &backup)?;
    Ok(backup)
}

/// Replace a *not-running* executable with `new_binary` (copy then atomic
/// rename). Used for simulated updates and tests; the live path uses
/// [`replace_running`].
pub fn swap_binary(scope: &WriteScope, exe: &Path, new_binary: &Path) -> Result<(), UpdateError> {
    scope.allow(exe)?;
    scope.allow(new_binary)?;
    let mut staged_name = exe.file_name().map(|name| name.to_os_string()).unwrap_or_default();
    staged_name.push(".incoming");
    let staged = exe.with_file_name(staged_name);
    scope.allow(&staged)?;
    std::fs::copy(new_binary, &staged)?;
    if let Err(err) = std::fs::rename(&staged, exe) {
        let _ = std::fs::remove_file(&staged);
        return Err(UpdateError::Apply(err.to_string()));
    }
    Ok(())
}

/// Replace the *currently running* executable with `new_binary`.
///
/// Uses the rename trick (via `self-replace`) so a running `.exe` on Windows
/// can be updated without a user-visible helper process. The current image is
/// moved aside and cleaned up after this process exits.
pub fn replace_running(scope: &WriteScope, new_binary: &Path) -> Result<(), UpdateError> {
    let exe = std::env::current_exe().map_err(|err| {
        UpdateError::Apply(format!("cannot locate the running executable: {err}"))
    })?;
    scope.allow(&exe)?;
    scope.allow(new_binary)?;
    self_replace::self_replace(new_binary)
        .map_err(|err| UpdateError::Apply(format!("self-replace failed: {err}")))
}

/// Start `exe` again with the same arguments and working directory as this
/// process, without waiting for it.
pub fn spawn_restart(exe: &Path, args: &[String]) -> Result<(), UpdateError> {
    let mut command = std::process::Command::new(exe);
    command.args(args);
    if let Ok(cwd) = std::env::current_dir() {
        command.current_dir(cwd);
    }
    command
        .spawn()
        .map(|_child| ())
        .map_err(|err| UpdateError::Apply(format!("could not start {}: {err}", exe.display())))
}

/// The arguments this process was started with (without the program name).
pub fn current_args() -> Vec<String> {
    std::env::args().skip(1).collect()
}

/// Marker written before the swap and cleared once the new version runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateMarker {
    /// The version the update is moving to.
    pub target_version: String,
    /// How many times the new version has started since the swap.
    pub attempts: u32,
}

/// Path of the marker file next to `exe`.
pub fn marker_path(exe: &Path) -> PathBuf {
    exe.with_file_name(MARKER_FILE)
}

/// Persist the update marker (called just before the swap).
pub fn write_marker(
    scope: &WriteScope,
    exe: &Path,
    target_version: &str,
) -> Result<(), UpdateError> {
    let path = marker_path(exe);
    scope.allow(&path)?;
    let marker = UpdateMarker { target_version: target_version.to_owned(), attempts: 0 };
    let body =
        serde_json::to_string_pretty(&marker).map_err(|err| UpdateError::Apply(err.to_string()))?;
    std::fs::write(&path, body)?;
    Ok(())
}

/// Read the update marker if one is present.
pub fn read_marker(exe: &Path) -> Option<UpdateMarker> {
    let body = std::fs::read_to_string(marker_path(exe)).ok()?;
    serde_json::from_str(&body).ok()
}

/// What happened when an in-flight update was finalised at startup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartupOutcome {
    /// No update was in flight.
    None,
    /// The new version started successfully; the backup and marker were removed.
    Completed { version: String },
    /// The new version has not come up yet; a manual rollback may be needed.
    RollbackRecommended { backup: PathBuf, attempts: u32 },
}

/// Finalise an update at application start.
///
/// * If the running version is at least the marker's target version, the update
///   succeeded: the `.bak` and marker are removed.
/// * Otherwise the attempt counter is bumped; after [`ROLLBACK_HINT_AFTER`]
///   starts the caller is told to surface the backup path to the user.
pub fn finalize_on_startup(
    scope: &WriteScope,
    exe: &Path,
    current_version: &str,
) -> Result<StartupOutcome, UpdateError> {
    let Some(mut marker) = read_marker(exe) else {
        return Ok(StartupOutcome::None);
    };
    let backup = backup_path(exe);
    if version_at_least(current_version, &marker.target_version) {
        let marker_path = marker_path(exe);
        scope.allow(&marker_path)?;
        scope.allow(&backup)?;
        let _ = std::fs::remove_file(&backup);
        let _ = std::fs::remove_file(&marker_path);
        return Ok(StartupOutcome::Completed { version: marker.target_version });
    }
    marker.attempts = marker.attempts.saturating_add(1);
    let marker_path = marker_path(exe);
    scope.allow(&marker_path)?;
    if let Ok(body) = serde_json::to_string_pretty(&marker) {
        let _ = std::fs::write(&marker_path, body);
    }
    if marker.attempts >= ROLLBACK_HINT_AFTER {
        Ok(StartupOutcome::RollbackRecommended { backup, attempts: marker.attempts })
    } else {
        Ok(StartupOutcome::None)
    }
}

/// Lexically compare two dotted version strings (`a >= b`), padding missing
/// components with zero. Used only for the marker check, so a lightweight
/// comparison is enough.
fn version_at_least(current: &str, target: &str) -> bool {
    fn parts(text: &str) -> Vec<u64> {
        let core = text.trim_start_matches(['v', 'V']).split(['-', '+']).next().unwrap_or("");
        core.split('.').map(|part| part.parse::<u64>().unwrap_or(0)).collect()
    }
    let mut current = parts(current);
    let mut target = parts(target);
    let len = current.len().max(target.len());
    current.resize(len, 0);
    target.resize(len, 0);
    current >= target
}

/// Canonicalise a path, falling back to joining a canonicalised parent with the
/// file name so not-yet-existing targets still compare correctly.
fn normalize(path: &Path) -> PathBuf {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => {
            let name = path.file_name().unwrap_or_default();
            match parent.canonicalize() {
                Ok(canonical) => canonical.join(name),
                Err(_) => path.to_path_buf(),
            }
        }
        _ => path.to_path_buf(),
    }
}

/// `true` when `path` is `base` or lives underneath it.
fn path_within(path: &Path, base: &Path) -> bool {
    path == base || path.starts_with(base)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_at_least_handles_short_and_prefixed_versions() {
        assert!(version_at_least("0.17.0", "0.17.0"));
        assert!(version_at_least("0.18.0", "0.17.0"));
        assert!(version_at_least("v0.17.0", "0.17"));
        assert!(!version_at_least("0.16.0", "0.17.0"));
        assert!(version_at_least("1.0.0", "1.0.0-rc.1"));
    }

    #[test]
    fn write_scope_rejects_data_dir_and_foreign_paths() {
        let root = tempfile::tempdir().unwrap();
        let install = root.path().join("install");
        let temp = root.path().join("temp");
        let data = root.path().join("data");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::create_dir_all(&temp).unwrap();
        std::fs::create_dir_all(&data).unwrap();

        let scope = WriteScope::new(&install, &temp, &data).unwrap();
        assert!(scope.allow(&install.join("zack-app.exe")).is_ok());
        assert!(scope.allow(&temp.join("download.exe")).is_ok());
        assert!(scope.allow(&data.join("hosts.toml")).is_err());
        assert!(scope.allow(&root.path().join("elsewhere")).is_err());

        // An install directory inside the data directory is refused outright.
        let bad = WriteScope::new(data.join("install"), &temp, &data);
        assert!(matches!(bad, Err(UpdateError::DataDirViolation(_))));
    }

    #[test]
    fn backup_and_swap_keep_the_backup() {
        let root = tempfile::tempdir().unwrap();
        let install = root.path().join("install");
        std::fs::create_dir_all(&install).unwrap();
        let temp = root.path().join("temp");
        std::fs::create_dir_all(&temp).unwrap();
        let data = root.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let scope = WriteScope::new(&install, &temp, &data).unwrap();

        let exe = install.join("zack-app.exe");
        std::fs::write(&exe, b"old-binary").unwrap();
        let new_binary = temp.join("zack-app-new.exe");
        std::fs::write(&new_binary, b"new-binary").unwrap();

        let backup = backup_current(&scope, &exe).unwrap();
        assert_eq!(std::fs::read(&backup).unwrap(), b"old-binary");
        swap_binary(&scope, &exe, &new_binary).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new-binary");
        // The backup survives the swap.
        assert_eq!(std::fs::read(&backup).unwrap(), b"old-binary");
    }
}
