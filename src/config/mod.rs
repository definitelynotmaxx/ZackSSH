//! Configuration: paths, settings, hosts, macros and themes.
//!
//! Everything lives in a single directory (by default `~/.config/zackssh` on
//! Linux, `%APPDATA%\zackssh` on Windows and
//! `~/Library/Application Support/zackssh` on macOS — see [`ConfigPaths`]):
//!
//! | File | Purpose |
//! |------|---------|
//! | `hosts.toml` | saved hosts |
//! | `macros.toml` | hotkey macros |
//! | `config.toml` | global settings (theme, terminal font size, tray mode) |
//! | `themes/*.toml` | custom themes |
//! | `secrets.key` | random key used to encrypt saved passwords |
//! | `logs/` | log files |

pub mod hosts;
pub mod keys;
pub mod macros;
pub mod migrate;
pub mod theme;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use hosts::{AuthConfig, Host, HostStore};
pub use keys::{Key, KeyStore, KeysFile};
pub use macros::{DEFAULT_MACROS_TOML, MacroActionConfig, MacroConfig, MacrosFile};
pub use migrate::{MigrationReport, migrate_dir};
pub use theme::{DEFAULT_THEME_ID, Theme, ThemeStore, UiTheme};

/// Environment variable that overrides the configuration directory. Useful
/// for testing and for keeping separate profiles.
pub const CONFIG_DIR_ENV: &str = "ZACKSSH_CONFIG_DIR";

/// Errors from loading, validating or saving configuration files. Every
/// variant carries the offending path (or what failed) for clear messages.
#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("could not determine a configuration directory; set {CONFIG_DIR_ENV} to choose one")]
    NoConfigDir,
    #[error("I/O error with {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid TOML in {path}: {source}")]
    Toml {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error("invalid configuration in {path}: {message}")]
    Validation { path: PathBuf, message: String },
    #[error("could not serialize {what}: {source}")]
    Serialize {
        what: &'static str,
        #[source]
        source: toml::ser::Error,
    },
}

/// Locations of all ZackSSH configuration files.
#[derive(Debug, Clone)]
pub struct ConfigPaths {
    dir: PathBuf,
}

impl ConfigPaths {
    /// Discover the configuration directory: `ZACKSSH_CONFIG_DIR` if set,
    /// otherwise `<platform config dir>/zackssh`.
    pub fn discover() -> Result<Self, ConfigError> {
        if let Some(dir) = std::env::var_os(CONFIG_DIR_ENV).filter(|value| !value.is_empty()) {
            return Ok(Self { dir: PathBuf::from(dir) });
        }
        let base = dirs::config_dir().ok_or(ConfigError::NoConfigDir)?;
        Ok(Self { dir: base.join("zackssh") })
    }

    /// Use an explicit directory (used by `--config-dir` and tests).
    pub fn from_dir(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// The configuration directory itself.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn hosts_file(&self) -> PathBuf {
        self.dir.join("hosts.toml")
    }

    pub fn keys_file(&self) -> PathBuf {
        self.dir.join("keys.toml")
    }

    /// Directory holding managed private key files.
    pub fn keys_dir(&self) -> PathBuf {
        self.dir.join("keys")
    }

    pub fn macros_file(&self) -> PathBuf {
        self.dir.join("macros.toml")
    }

    pub fn settings_file(&self) -> PathBuf {
        self.dir.join("config.toml")
    }

    /// Encryption key for passwords saved in `hosts.toml`.
    pub fn secrets_key_file(&self) -> PathBuf {
        self.dir.join("secrets.key")
    }

    pub fn themes_dir(&self) -> PathBuf {
        self.dir.join("themes")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.dir.join("logs")
    }

    /// Create the configuration and themes directories if needed.
    pub fn ensure_dirs(&self) -> Result<(), ConfigError> {
        for dir in [self.dir.clone(), self.themes_dir(), self.keys_dir()] {
            fs::create_dir_all(&dir).map_err(|source| ConfigError::Io { path: dir, source })?;
        }
        Ok(())
    }

    /// First-run bootstrap: create directories and write default `macros.toml`,
    /// `hosts.toml` and `config.toml` when they do not exist yet. Existing
    /// files are never touched.
    pub fn bootstrap(&self) -> Result<(), ConfigError> {
        self.ensure_dirs()?;

        let macros_file = self.macros_file();
        if !macros_file.exists() {
            write_atomic(&macros_file, DEFAULT_MACROS_TOML)?;
        }

        let hosts_file = self.hosts_file();
        if !hosts_file.exists() {
            let header = "# ZackSSH hosts — managed by `zack` and safe to edit by hand.\n";
            write_atomic(&hosts_file, header)?;
        }

        let keys_file = self.keys_file();
        if !keys_file.exists() {
            let header = "# ZackSSH keys - managed by the desktop app and safe to edit by hand.\n";
            write_atomic(&keys_file, header)?;
        }

        let settings_file = self.settings_file();
        if !settings_file.exists() {
            Settings::default().save(&settings_file)?;
        }

        Ok(())
    }
}

/// Default terminal text size in points.
pub const DEFAULT_TERMINAL_FONT_SIZE: f32 = 14.0;
/// Smallest accepted terminal text size in points.
pub const MIN_TERMINAL_FONT_SIZE: f32 = 8.0;
/// Largest accepted terminal text size in points.
pub const MAX_TERMINAL_FONT_SIZE: f32 = 32.0;

/// Global settings persisted in `config.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Settings {
    /// Id of the active theme (built-in id or a custom theme's file stem).
    pub theme: String,
    /// Terminal text size in points (`8.0..=32.0`).
    pub terminal_font_size: f32,
    /// Keep the app in the system tray after its window is closed and offer
    /// the saved hosts from the tray menu.
    pub ready_mode: bool,
    /// Start hidden in the tray when signing in to Windows.
    pub autostart: bool,
    /// Check GitHub for a newer release on every start.
    pub auto_update: bool,
    /// A release version the user chose to skip; it is not offered again, but
    /// newer versions still are.
    pub skipped_version: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: DEFAULT_THEME_ID.to_owned(),
            terminal_font_size: DEFAULT_TERMINAL_FONT_SIZE,
            ready_mode: false,
            autostart: false,
            auto_update: true,
            skipped_version: None,
        }
    }
}

impl Settings {
    /// Load `config.toml`; a missing file yields defaults.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let Some(source) = read_optional(path)? else {
            return Ok(Self::default());
        };
        let settings: Self = toml::from_str(&source)
            .map_err(|source| ConfigError::Toml { path: path.to_path_buf(), source })?;
        if settings.theme.trim().is_empty() {
            return Err(ConfigError::Validation {
                path: path.to_path_buf(),
                message: "`theme` must not be empty".to_owned(),
            });
        }
        if !settings.terminal_font_size.is_finite()
            || !(MIN_TERMINAL_FONT_SIZE..=MAX_TERMINAL_FONT_SIZE)
                .contains(&settings.terminal_font_size)
        {
            return Err(ConfigError::Validation {
                path: path.to_path_buf(),
                message: format!(
                    "`terminal_font_size` must be between {MIN_TERMINAL_FONT_SIZE} and \
                     {MAX_TERMINAL_FONT_SIZE}"
                ),
            });
        }
        Ok(settings)
    }

    /// Persist settings atomically, with a short header comment.
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        let body = toml::to_string_pretty(self)
            .map_err(|source| ConfigError::Serialize { what: "config.toml", source })?;
        write_atomic(path, &format!("# ZackSSH settings\n{body}"))
    }
}

/// Load `macros.toml`, falling back to the built-in default file when it does
/// not exist yet.
pub fn load_macros_file(path: &Path) -> Result<MacrosFile, ConfigError> {
    let Some(source) = read_optional(path)? else {
        return MacrosFile::from_toml(DEFAULT_MACROS_TOML)
            .map_err(|message| ConfigError::Validation { path: path.to_path_buf(), message });
    };
    MacrosFile::from_toml(&source)
        .map_err(|message| ConfigError::Validation { path: path.to_path_buf(), message })
}

/// Read a file, returning `Ok(None)` when it does not exist.
pub fn read_optional(path: &Path) -> Result<Option<String>, ConfigError> {
    match fs::read_to_string(path) {
        Ok(source) => Ok(Some(source)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(ConfigError::Io { path: path.to_path_buf(), source }),
    }
}

/// Write `content` to `path` atomically: write a sibling temporary file, flush
/// it, then rename it over the destination. Parent directories are created.
pub fn write_atomic(path: &Path, content: &str) -> Result<(), ConfigError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|source| ConfigError::Io { path: parent.to_path_buf(), source })?;
    }

    let mut tmp_name = path.file_name().map(|name| name.to_os_string()).unwrap_or_default();
    tmp_name.push(".tmp");
    let tmp_path = path.with_file_name(tmp_name);

    let write_result = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&tmp_path)?;
        file.write_all(content.as_bytes())?;
        file.flush()?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(source) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(ConfigError::Io { path: tmp_path, source });
    }

    if let Err(source) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(ConfigError::Io { path: path.to_path_buf(), source });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_creates_default_files_once() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::from_dir(dir.path().join("cfg"));
        paths.bootstrap().unwrap();

        assert!(paths.hosts_file().exists());
        assert!(paths.macros_file().exists());
        assert!(paths.settings_file().exists());
        assert!(paths.themes_dir().is_dir());

        let macros = fs::read_to_string(paths.macros_file()).unwrap();
        assert!(macros.contains("key = \"F3\""), "{macros}");
        assert!(macros.contains("text = \"clear\""), "{macros}");

        // User edits survive a second bootstrap.
        fs::write(paths.macros_file(), "# custom\n").unwrap();
        paths.bootstrap().unwrap();
        assert_eq!(fs::read_to_string(paths.macros_file()).unwrap(), "# custom\n");
    }

    #[test]
    fn settings_roundtrip_and_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let settings = Settings::load(&path).unwrap();
        assert_eq!(settings, Settings::default());
        assert_eq!(settings.theme, DEFAULT_THEME_ID);

        let custom = Settings {
            theme: "dracula".into(),
            terminal_font_size: 18.0,
            ready_mode: true,
            autostart: true,
            auto_update: false,
            skipped_version: Some("0.17.0".into()),
        };
        custom.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), custom);

        // Older config files only contain `theme`; the new fields default.
        fs::write(&path, "theme = \"dracula\"\n").unwrap();
        let legacy = Settings::load(&path).unwrap();
        assert_eq!(legacy.theme, "dracula");
        assert_eq!(legacy.terminal_font_size, DEFAULT_TERMINAL_FONT_SIZE);
        assert!(!legacy.ready_mode);
        assert!(!legacy.autostart);
        assert!(legacy.auto_update);
        assert!(legacy.skipped_version.is_none());

        fs::write(&path, "theme = \"dracula\"\nterminal_font_size = 7.5\n").unwrap();
        let err = Settings::load(&path).unwrap_err().to_string();
        assert!(err.contains("terminal_font_size"), "{err}");

        fs::write(&path, "theme = \"dracula\"\nterminal_font_size = 64.0\n").unwrap();
        let err = Settings::load(&path).unwrap_err().to_string();
        assert!(err.contains("terminal_font_size"), "{err}");

        fs::write(&path, "theme = \"dracula\"\nterminal_font_size = nan\n").unwrap();
        let err = Settings::load(&path).unwrap_err().to_string();
        assert!(err.contains("terminal_font_size"), "{err}");

        fs::write(&path, "theme = \"\"\n").unwrap();
        let err = Settings::load(&path).unwrap_err().to_string();
        assert!(err.contains("must not be empty"), "{err}");

        fs::write(&path, "theme = \"dracula\"\nunknown = 1\n").unwrap();
        let err = Settings::load(&path).unwrap_err().to_string();
        assert!(err.contains("unknown") || err.contains("unknown field"), "{err}");

        fs::write(&path, "theme = [").unwrap();
        let err = Settings::load(&path).unwrap_err().to_string();
        assert!(err.contains("invalid TOML"), "{err}");
    }

    #[test]
    fn macros_file_helper_uses_default_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("macros.toml");
        let file = load_macros_file(&missing).unwrap();
        assert_eq!(file.macros.len(), 3);

        let bad = dir.path().join("bad.toml");
        fs::write(&bad, "[[macros]]\nkey = \"F3\"\n").unwrap();
        let err = load_macros_file(&bad).unwrap_err().to_string();
        assert!(err.contains("actions"), "{err}");
    }

    #[test]
    fn atomic_write_replaces_existing_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a").join("b").join("file.txt");
        write_atomic(&path, "first").unwrap();
        write_atomic(&path, "second").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "second");
        assert!(!path.with_file_name("file.txt.tmp").exists());
    }
}
