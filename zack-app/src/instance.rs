//! Single-instance guard.
//!
//! Starting a second copy of the desktop app would add a second window and a
//! second system-tray icon. The first process holds an exclusive lock on
//! `<config>/zackssh.lock`; a later process asks the running instance to show
//! itself (by touching `<config>/zackssh.wake`) and then exits.
//!
//! The lock is released as soon as the [`InstanceGuard`] is dropped, which the
//! updater relies on: it drops the guard *before* spawning the replacement so
//! the new process can take the lock.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

/// Held for as long as this process is the primary instance.
pub struct InstanceGuard {
    /// Keeping the file open keeps the lock held.
    _file: File,
    /// Path of the wake file a second instance touches.
    wake: PathBuf,
}

impl InstanceGuard {
    /// Try to become the primary instance in `dir`.
    ///
    /// Returns `Ok(None)` when another instance already holds the lock; that
    /// instance is asked to show its window first.
    pub fn acquire(dir: &Path) -> io::Result<Option<Self>> {
        let lock_path = dir.join("zackssh.lock");
        let wake = dir.join("zackssh.wake");
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self { _file: file, wake })),
            Err(std::fs::TryLockError::WouldBlock) => {
                request_show(&wake);
                Ok(None)
            }
            Err(std::fs::TryLockError::Error(err)) => Err(err),
        }
    }

    /// Whether a second instance asked this one to show itself since the last
    /// check; consumes the request.
    pub fn take_show_request(&self) -> bool {
        if std::fs::metadata(&self.wake).is_ok() {
            let _ = std::fs::remove_file(&self.wake);
            true
        } else {
            false
        }
    }
}

/// Ask the primary instance to show its window.
fn request_show(wake: &Path) {
    let _ = std::fs::write(wake, b"show");
}
