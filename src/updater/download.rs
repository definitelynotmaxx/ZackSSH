//! Streaming download of a release asset into the temp directory.
//!
//! The download is *lazy*: bytes are read in chunks and written straight to
//! disk while [`DownloadProgress`] is reported, so a large executable never has
//! to be buffered in memory and the UI can show a live progress bar.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use super::apply::WriteScope;
use super::{Asset, USER_AGENT, UpdateError};

/// How long the download may stall before it is abandoned, in seconds.
pub const DOWNLOAD_TIMEOUT: u64 = 300;

/// Size of each read/write chunk.
const CHUNK: usize = 64 * 1024;

/// Progress of an in-flight download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadProgress {
    /// Bytes written so far.
    pub received: u64,
    /// Total bytes expected, when the server (or release metadata) reports it.
    pub total: Option<u64>,
}

impl DownloadProgress {
    /// Completion in the `0.0..=1.0` range, when the total is known.
    pub fn fraction(&self) -> Option<f32> {
        self.total
            .filter(|total| *total > 0)
            .map(|total| (self.received as f64 / total as f64).clamp(0.0, 1.0) as f32)
    }
}

/// Download `asset` into `dest_dir`, reporting progress through `on_progress`.
///
/// The destination is validated against `scope`, so a download can never land
/// in the application data directory. Returns the path of the written file.
pub fn download(
    scope: &WriteScope,
    asset: &Asset,
    dest_dir: &Path,
    mut on_progress: impl FnMut(DownloadProgress),
) -> Result<PathBuf, UpdateError> {
    if asset.url.trim().is_empty() {
        return Err(UpdateError::NoAsset);
    }
    fs::create_dir_all(dest_dir)?;
    let destination = dest_dir.join(sanitize_file_name(&asset.name));
    scope.allow(&destination)?;

    let response = minreq::get(&asset.url)
        .with_header("User-Agent", USER_AGENT)
        .with_timeout(DOWNLOAD_TIMEOUT)
        .send_lazy()
        .map_err(|err| UpdateError::Network(err.to_string()))?;
    if response.status_code != 200 {
        return Err(UpdateError::Http { status: response.status_code });
    }
    let total = response
        .headers
        .get("content-length")
        .and_then(|value| value.trim().parse::<u64>().ok())
        .or(if asset.size > 0 { Some(asset.size) } else { None });

    let mut reader = response;
    let mut file = fs::File::create(&destination)?;
    let mut buffer = vec![0u8; CHUNK];
    let mut received: u64 = 0;
    on_progress(DownloadProgress { received, total });
    loop {
        let read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(err) => {
                drop(file);
                let _ = fs::remove_file(&destination);
                return Err(UpdateError::Io(err.to_string()));
            }
        };
        if let Err(err) = file.write_all(&buffer[..read]) {
            drop(file);
            let _ = fs::remove_file(&destination);
            return Err(UpdateError::Io(err.to_string()));
        }
        received += read as u64;
        on_progress(DownloadProgress { received, total });
    }
    file.flush()?;
    file.sync_all()?;

    if let Some(total) = total
        && total > 0
        && received != total
    {
        let _ = fs::remove_file(&destination);
        return Err(UpdateError::Incomplete { received, total });
    }
    Ok(destination)
}

/// Reduce an asset name to a safe single path component.
fn sanitize_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .collect();
    if cleaned.is_empty() { "update-download".to_owned() } else { cleaned }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_path_traversal() {
        assert_eq!(sanitize_file_name("../../evil.exe"), ".._.._evil.exe");
        assert_eq!(sanitize_file_name("ok-name_1.exe"), "ok-name_1.exe");
        assert_eq!(sanitize_file_name(""), "update-download");
    }

    #[test]
    fn progress_fraction_is_bounded() {
        assert_eq!(DownloadProgress { received: 50, total: Some(100) }.fraction(), Some(0.5));
        assert_eq!(DownloadProgress { received: 200, total: Some(100) }.fraction(), Some(1.0));
        assert_eq!(DownloadProgress { received: 5, total: None }.fraction(), None);
    }
}
