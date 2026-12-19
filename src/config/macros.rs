//! Configuration file model for `macros.toml`.
//!
//! ```toml
//! [[macros]]
//! key = "F3"
//! label = "clear"
//! actions = [ { type = "send", text = "clear", newline = true } ]
//! ```
//!
//! The runtime interpretation of these entries (key parsing, matching,
//! encoding) lives in [`crate::macros`].

use serde::{Deserialize, Serialize};

/// Default `macros.toml` written on first run (F1 git status, F2 history,
/// F3 clear).
pub const DEFAULT_MACROS_TOML: &str = include_str!("../assets/default_macros.toml");

/// On-disk representation of `macros.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MacrosFile {
    #[serde(default, rename = "macros", skip_serializing_if = "Vec::is_empty")]
    pub macros: Vec<MacroConfig>,
}

impl MacrosFile {
    /// Parse `macros.toml` source. Unknown fields and action types are
    /// rejected with a descriptive error.
    pub fn from_toml(source: &str) -> Result<Self, String> {
        toml::from_str(source).map_err(|err| format!("invalid macros TOML: {err}"))
    }

    /// Serialize back to TOML.
    pub fn to_toml(&self) -> Result<String, String> {
        toml::to_string_pretty(self).map_err(|err| format!("could not serialize macros: {err}"))
    }
}

/// One `[[macros]]` entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MacroConfig {
    /// Key chord in crossterm syntax, e.g. `"F3"` or `"Ctrl+Shift+R"`.
    pub key: String,
    /// Short description shown in the status bar.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// Actions executed in order when the key is pressed. This field is
    /// required; an explicit empty list is allowed and makes the macro a
    /// no-op that swallows the key.
    pub actions: Vec<MacroActionConfig>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// A single macro action as written in `macros.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum MacroActionConfig {
    /// Type `text` into the remote session. `newline` defaults to `false`.
    Send {
        text: String,
        #[serde(default, skip_serializing_if = "is_false")]
        newline: bool,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_macros_parse_and_include_required_bindings() {
        let file = MacrosFile::from_toml(DEFAULT_MACROS_TOML).unwrap();
        assert_eq!(file.macros.len(), 3);

        let f3 = file.macros.iter().find(|m| m.key == "F3").unwrap();
        assert_eq!(f3.label, "clear");
        assert_eq!(
            f3.actions,
            vec![MacroActionConfig::Send { text: "clear".into(), newline: true }]
        );

        let f1 = file.macros.iter().find(|m| m.key == "F1").unwrap();
        assert_eq!(
            f1.actions,
            vec![MacroActionConfig::Send {
                text: "git status --short --branch".into(),
                newline: true
            }]
        );

        let f2 = file.macros.iter().find(|m| m.key == "F2").unwrap();
        assert_eq!(
            f2.actions,
            vec![MacroActionConfig::Send { text: "history | tail -20".into(), newline: true }]
        );
    }

    #[test]
    fn example_from_spec_parses_with_and_without_newline() {
        let file = MacrosFile::from_toml(
            r#"
[[macros]]
key = "F5"
label = "deploy check"
actions = [
  { type = "send", text = "systemctl status nginx", newline = true },
]

[[macros]]
key = "Alt+1"
actions = [ { type = "send", text = "echo hi" } ]
"#,
        )
        .unwrap();
        assert_eq!(file.macros.len(), 2);
        assert_eq!(
            file.macros[0].actions,
            vec![MacroActionConfig::Send { text: "systemctl status nginx".into(), newline: true }]
        );
        assert_eq!(file.macros[1].label, "");
        assert_eq!(
            file.macros[1].actions,
            vec![MacroActionConfig::Send { text: "echo hi".into(), newline: false }],
            "newline defaults to false"
        );
    }

    #[test]
    fn rejects_unknown_action_type_and_fields() {
        let err = MacrosFile::from_toml(
            r#"
[[macros]]
key = "F4"
actions = [ { type = "launch-missiles", target = "moon" } ]
"#,
        )
        .unwrap_err();
        assert!(err.contains("launch-missiles") || err.contains("unknown"), "{err}");

        let err = MacrosFile::from_toml(
            r#"
[[macros]]
key = "F4"
lable = "typo"
actions = []
"#,
        )
        .unwrap_err();
        assert!(err.contains("lable") || err.contains("unknown field"), "{err}");
    }

    #[test]
    fn roundtrips_through_toml() {
        let file = MacrosFile::from_toml(DEFAULT_MACROS_TOML).unwrap();
        let text = file.to_toml().unwrap();
        let again = MacrosFile::from_toml(&text).unwrap();
        assert_eq!(again, file);
    }
}
