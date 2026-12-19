//! Themes: built-in palettes embedded at compile time plus user themes loaded
//! from `<config>/themes/*.toml`.
//!
//! A theme controls both the terminal palette (16 ANSI colors, default fg/bg,
//! cursor and accent) and the colors used by ZackSSH's own chrome (status bar,
//! dialogs, selections).

use std::fs;
use std::path::{Path, PathBuf};

use ratatui::style::Color;
use serde::Deserialize;
use thiserror::Error;

/// Identifier of the theme used when nothing else is configured.
pub const DEFAULT_THEME_ID: &str = "termius-dark";

/// Built-in themes, embedded into the binary with [`include_str!`].
pub const BUILTIN_THEMES: &[(&str, &str)] = &[
    ("termius-dark", include_str!("../themes/termius-dark.toml")),
    ("dracula", include_str!("../themes/dracula.toml")),
    ("solarized-dark", include_str!("../themes/solarized-dark.toml")),
];

/// Number of entries in a theme's ANSI palette.
pub const PALETTE_LEN: usize = 16;

/// Errors produced while parsing a theme file.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ThemeError {
    #[error("invalid theme TOML: {0}")]
    Toml(String),
    #[error("invalid theme: {0}")]
    Invalid(String),
}

/// Chrome colors (everything that is not remote terminal content).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UiTheme {
    pub bg: Color,
    pub fg: Color,
    pub dim: Color,
    pub accent: Color,
    pub border: Color,
    pub selection_bg: Color,
    pub selection_fg: Color,
    pub error: Color,
    pub success: Color,
    pub warning: Color,
}

/// A fully parsed theme.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    /// Stable identifier (the file stem for custom themes).
    pub id: String,
    /// Human readable display name.
    pub name: String,
    pub fg: Color,
    pub bg: Color,
    pub cursor: Color,
    pub accent: Color,
    /// The 16 ANSI colors (SGR 30-37 / 90-97 / 40-47 / 100-107).
    pub palette: [Color; PALETTE_LEN],
    pub ui: UiTheme,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ThemeFile {
    name: Option<String>,
    fg: String,
    bg: String,
    cursor: Option<String>,
    accent: String,
    palette: Vec<String>,
    ui_bg: String,
    ui_fg: String,
    ui_dim: String,
    ui_accent: Option<String>,
    ui_border: String,
    ui_selection_bg: String,
    ui_selection_fg: Option<String>,
    ui_error: String,
    ui_success: String,
    ui_warning: String,
}

impl Theme {
    /// Parse a theme from TOML source. `id` is the stable identifier (usually
    /// the file stem or the built-in name).
    pub fn from_toml(id: &str, source: &str) -> Result<Self, ThemeError> {
        let file: ThemeFile =
            toml::from_str(source).map_err(|err| ThemeError::Toml(err.to_string()))?;

        if file.palette.len() != PALETTE_LEN {
            return Err(ThemeError::Invalid(format!(
                "palette must contain exactly {PALETTE_LEN} colors, found {}",
                file.palette.len()
            )));
        }

        let fg = parse_color("fg", &file.fg)?;
        let bg = parse_color("bg", &file.bg)?;
        let accent = parse_color("accent", &file.accent)?;
        let cursor = match &file.cursor {
            Some(raw) => parse_color("cursor", raw)?,
            None => accent,
        };

        let mut palette = [Color::Reset; PALETTE_LEN];
        for (index, raw) in file.palette.iter().enumerate() {
            let color = parse_color(&format!("palette[{index}]"), raw)?;
            if let Some(slot) = palette.get_mut(index) {
                *slot = color;
            }
        }

        let ui_accent = match &file.ui_accent {
            Some(raw) => parse_color("ui_accent", raw)?,
            None => accent,
        };
        let ui_selection_fg_default = parse_color("ui_selection_fg", "#ffffff")?;
        let ui_selection_fg = match &file.ui_selection_fg {
            Some(raw) => parse_color("ui_selection_fg", raw)?,
            None => ui_selection_fg_default,
        };

        let ui = UiTheme {
            bg: parse_color("ui_bg", &file.ui_bg)?,
            fg: parse_color("ui_fg", &file.ui_fg)?,
            dim: parse_color("ui_dim", &file.ui_dim)?,
            accent: ui_accent,
            border: parse_color("ui_border", &file.ui_border)?,
            selection_bg: parse_color("ui_selection_bg", &file.ui_selection_bg)?,
            selection_fg: ui_selection_fg,
            error: parse_color("ui_error", &file.ui_error)?,
            success: parse_color("ui_success", &file.ui_success)?,
            warning: parse_color("ui_warning", &file.ui_warning)?,
        };

        let name = file
            .name
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| id.to_owned());

        Ok(Self { id: id.to_owned(), name, fg, bg, cursor, accent, palette, ui })
    }

    /// Last-resort built-in theme used if the embedded theme files are broken.
    fn fallback() -> Self {
        let rgb = |r: u8, g: u8, b: u8| Color::Rgb(r, g, b);
        Self {
            id: DEFAULT_THEME_ID.to_owned(),
            name: "Termius Dark".to_owned(),
            fg: rgb(0xd8, 0xde, 0xe9),
            bg: rgb(0x16, 0x18, 0x21),
            cursor: rgb(0x7a, 0xa2, 0xf7),
            accent: rgb(0x7a, 0xa2, 0xf7),
            palette: [
                rgb(0x1b, 0x1e, 0x2b),
                rgb(0xf0, 0x71, 0x78),
                rgb(0xc3, 0xe8, 0x8d),
                rgb(0xff, 0xcb, 0x6b),
                rgb(0x82, 0xaa, 0xff),
                rgb(0xc7, 0x92, 0xea),
                rgb(0x89, 0xdd, 0xff),
                rgb(0xd8, 0xde, 0xe9),
                rgb(0x3b, 0x40, 0x55),
                rgb(0xff, 0x8b, 0x92),
                rgb(0xd5, 0xf0, 0xa3),
                rgb(0xff, 0xe0, 0xa3),
                rgb(0x9b, 0xb8, 0xff),
                rgb(0xdb, 0xb3, 0xf5),
                rgb(0xa6, 0xe9, 0xff),
                rgb(0xff, 0xff, 0xff),
            ],
            ui: UiTheme {
                bg: rgb(0x1b, 0x1e, 0x2b),
                fg: rgb(0xc8, 0xd0, 0xe0),
                dim: rgb(0x6b, 0x73, 0x94),
                accent: rgb(0x7a, 0xa2, 0xf7),
                border: rgb(0x34, 0x3a, 0x55),
                selection_bg: rgb(0x2e, 0x3a, 0x5c),
                selection_fg: rgb(0xff, 0xff, 0xff),
                error: rgb(0xf0, 0x71, 0x78),
                success: rgb(0xc3, 0xe8, 0x8d),
                warning: rgb(0xff, 0xcb, 0x6b),
            },
        }
    }
}

/// Parse `#rrggbb` or `#rgb` colors. Anything else is rejected with a message
/// naming the offending field.
pub fn parse_color(field: &str, raw: &str) -> Result<Color, ThemeError> {
    let trimmed = raw.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    let invalid = || {
        ThemeError::Invalid(format!("{field}: expected a hex color like \"#7aa2f7\", got {raw:?}"))
    };

    let (r, g, b) = match hex.as_bytes() {
        [r1, r2, g1, g2, b1, b2] => (
            hex_byte(*r1, *r2).ok_or_else(invalid)?,
            hex_byte(*g1, *g2).ok_or_else(invalid)?,
            hex_byte(*b1, *b2).ok_or_else(invalid)?,
        ),
        [r, g, b] => {
            let r = hex_nibble(*r).ok_or_else(invalid)?;
            let g = hex_nibble(*g).ok_or_else(invalid)?;
            let b = hex_nibble(*b).ok_or_else(invalid)?;
            (r * 17, g * 17, b * 17)
        }
        _ => return Err(invalid()),
    };

    Ok(Color::Rgb(r, g, b))
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn hex_byte(high: u8, low: u8) -> Option<u8> {
    Some(hex_nibble(high)? * 16 + hex_nibble(low)?)
}

/// All themes known to the application.
#[derive(Debug, Clone)]
pub struct ThemeStore {
    themes: Vec<Theme>,
    default: Theme,
    warnings: Vec<String>,
}

impl ThemeStore {
    /// Load the embedded themes only.
    pub fn builtin() -> Self {
        let mut themes: Vec<Theme> = BUILTIN_THEMES
            .iter()
            .filter_map(|(id, source)| match Theme::from_toml(id, source) {
                Ok(theme) => Some(theme),
                Err(err) => {
                    tracing::error!(theme = id, error = %err, "embedded theme failed to parse");
                    None
                }
            })
            .collect();

        let default = match themes.iter().find(|t| t.id == DEFAULT_THEME_ID) {
            Some(theme) => theme.clone(),
            None => {
                let fallback = Theme::fallback();
                themes.insert(0, fallback.clone());
                fallback
            }
        };

        Self { themes, default, warnings: Vec::new() }
    }

    /// Load built-in themes plus `*.toml` files from `custom_dir`. A custom
    /// theme with the same id as a built-in one replaces it. Broken files are
    /// skipped and reported through [`ThemeStore::warnings`].
    pub fn load(custom_dir: &Path) -> Self {
        let mut store = Self::builtin();
        store.load_custom(custom_dir);
        store
    }

    fn load_custom(&mut self, dir: &Path) {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
            Err(err) => {
                self.warnings
                    .push(format!("Could not read theme directory {}: {err}", dir.display()));
                return;
            }
        };

        let mut paths: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_file()
                    && path
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))
            })
            .collect();
        paths.sort();

        for path in paths {
            let Some(id) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            let parsed = fs::read_to_string(&path)
                .map_err(|err| format!("could not read file: {err}"))
                .and_then(|source| Theme::from_toml(id, &source).map_err(|err| err.to_string()));

            match parsed {
                Ok(theme) => {
                    if let Some(existing) = self.themes.iter_mut().find(|t| t.id == theme.id) {
                        *existing = theme;
                    } else {
                        self.themes.push(theme);
                    }
                }
                Err(message) => {
                    self.warnings.push(format!("Theme {} was skipped: {message}", path.display()));
                }
            }
        }
    }

    /// Themes in display order: built-ins first, then custom themes sorted by
    /// file name.
    pub fn themes(&self) -> &[Theme] {
        &self.themes
    }

    /// Non-fatal problems encountered while loading custom themes.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Look up a theme by id.
    pub fn get(&self, id: &str) -> Option<&Theme> {
        self.themes.iter().find(|theme| theme.id == id)
    }

    /// The built-in default theme.
    pub fn default_theme(&self) -> &Theme {
        &self.default
    }

    /// Resolve a theme id, falling back to the default theme when the id is
    /// unknown or empty.
    pub fn resolve(&self, preferred: Option<&str>) -> &Theme {
        preferred
            .and_then(|id| self.get(id))
            .or_else(|| self.get(&self.default.id))
            .unwrap_or(&self.default)
    }

    /// Whether `id` names a known theme.
    pub fn contains(&self, id: &str) -> bool {
        self.get(id).is_some()
    }

    /// Return the id of the theme following `current` in display order,
    /// wrapping around at the end.
    pub fn next_id(&self, current: &str) -> String {
        let Some(themes) = (!self.themes.is_empty()).then_some(&self.themes) else {
            return self.default.id.clone();
        };
        let next = themes
            .iter()
            .position(|theme| theme.id == current)
            .map(|index| (index + 1) % themes.len())
            .unwrap_or(0);
        themes.get(next).map(|theme| theme.id.clone()).unwrap_or_else(|| self.default.id.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_themes_parse_and_include_expected_ids() {
        let store = ThemeStore::builtin();
        assert!(store.warnings().is_empty());
        for id in ["termius-dark", "dracula", "solarized-dark"] {
            let theme = store.get(id).unwrap_or_else(|| panic!("missing built-in theme {id}"));
            assert_eq!(theme.palette.len(), PALETTE_LEN);
            assert_eq!(theme.id, id);
        }
        assert_eq!(store.default_theme().id, DEFAULT_THEME_ID);
    }

    #[test]
    fn parses_hex_colors() {
        assert_eq!(parse_color("x", "#7aa2f7").unwrap(), Color::Rgb(0x7a, 0xa2, 0xf7));
        assert_eq!(parse_color("x", "7AA2F7").unwrap(), Color::Rgb(0x7a, 0xa2, 0xf7));
        assert_eq!(parse_color("x", "#fff").unwrap(), Color::Rgb(0xff, 0xff, 0xff));
        assert_eq!(parse_color("x", "#0a0").unwrap(), Color::Rgb(0x00, 0xaa, 0x00));
        for bad in ["", "#12", "#12345", "#1234567", "#gggggg", "blue", "#-12345", "#äöü", "äöüäöü"]
        {
            assert!(parse_color("x", bad).is_err(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn custom_theme_minimal_fields_use_defaults() {
        let source = r##"
            fg = "#ffffff"
            bg = "#000000"
            accent = "#ff0000"
            palette = [
              "#000000", "#010101", "#020202", "#030303",
              "#040404", "#050505", "#060606", "#070707",
              "#080808", "#090909", "#0a0a0a", "#0b0b0b",
              "#0c0c0c", "#0d0d0d", "#0e0e0e", "#0f0f0f",
            ]
            ui_bg = "#111111"
            ui_fg = "#222222"
            ui_dim = "#333333"
            ui_border = "#444444"
            ui_selection_bg = "#555555"
            ui_error = "#ff0000"
            ui_success = "#00ff00"
            ui_warning = "#ffff00"
        "##;
        let theme = Theme::from_toml("my-theme", source).unwrap();
        assert_eq!(theme.name, "my-theme");
        assert_eq!(theme.cursor, theme.accent);
        assert_eq!(theme.ui.accent, theme.accent);
        assert_eq!(theme.ui.selection_fg, Color::Rgb(255, 255, 255));
        assert_eq!(theme.palette[15], Color::Rgb(15, 15, 15));
    }

    #[test]
    fn rejects_wrong_palette_length_and_unknown_fields() {
        let base = BUILTIN_THEMES[1].1;
        let short = base.replace("\"#ffffff\",\n]", "]");
        let err = Theme::from_toml("dracula", &short).unwrap_err();
        assert!(err.to_string().contains("exactly 16 colors"), "{err}");

        let with_typo = format!("{base}\nunknown_key = \"#ffffff\"\n");
        let err = Theme::from_toml("dracula", &with_typo).unwrap_err();
        assert!(err.to_string().contains("unknown_key"), "{err}");
    }

    #[test]
    fn loads_custom_themes_and_overrides_builtin() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("dracula.toml"),
            BUILTIN_THEMES[1].1.replace("Dracula", "Dracula Custom"),
        )
        .unwrap();
        fs::write(dir.path().join("ocean.toml"), BUILTIN_THEMES[2].1).unwrap();
        fs::write(dir.path().join("broken.toml"), "fg = \"nope\"").unwrap();
        fs::write(dir.path().join("ignored.txt"), "not a theme").unwrap();

        let store = ThemeStore::load(dir.path());
        let ids: Vec<&str> = store.themes().iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["termius-dark", "dracula", "solarized-dark", "ocean"]);
        assert_eq!(store.get("dracula").unwrap().name, "Dracula Custom");
        assert_eq!(store.get("ocean").unwrap().id, "ocean");
        assert_eq!(store.warnings().len(), 1);
        assert!(store.warnings()[0].contains("broken.toml"));
    }

    #[test]
    fn resolves_with_fallback_and_cycles() {
        let store = ThemeStore::builtin();
        assert_eq!(store.resolve(Some("dracula")).id, "dracula");
        assert_eq!(store.resolve(Some("missing")).id, DEFAULT_THEME_ID);
        assert_eq!(store.resolve(None).id, DEFAULT_THEME_ID);
        assert_eq!(store.next_id("termius-dark"), "dracula");
        assert_eq!(store.next_id("dracula"), "solarized-dark");
        assert_eq!(store.next_id("solarized-dark"), "termius-dark");
        assert_eq!(store.next_id("missing"), "termius-dark");
    }

    #[test]
    fn missing_custom_dir_is_not_an_error() {
        let store = ThemeStore::load(Path::new("definitely/not/here"));
        assert_eq!(store.themes().len(), 3);
        assert!(store.warnings().is_empty());
    }
}
