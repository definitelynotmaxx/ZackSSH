//! Saved hosts: data model, validation and TOML persistence.
//!
//! ```toml
//! [[host]]
//! name = "prod-web-1"
//! address = "203.0.113.10"
//! port = 22
//! user = "deploy"
//! auth = { type = "agent" }
//! theme = "dracula"        # optional
//! favorite = true          # optional
//! icon = "linux"           # optional: auto (default), a built-in kind, or an image path
//! password_enc = "v1:..."  # optional, written by the desktop client
//! ```
//!
//! The optional `icon` is used by the desktop app for the host avatar. It is
//! either one of the built-in kinds (`server`, `linux`, `windows`, `apple`,
//! `router`, `database`, `cloud`, `globe`) or a path to an image file. When it
//! is absent the app guesses: it uses the website favicon when the address is a
//! domain, otherwise a server icon.

use std::path::Path;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{ConfigError, read_optional, write_atomic};

const HOSTS_HEADER: &str = "\
# ZackSSH hosts — managed by `zack` and safe to edit by hand.
# See README.md for the full configuration reference.
";

/// Generate a fresh UUIDv4 for a new host.
fn new_id() -> Uuid {
    Uuid::new_v4()
}

/// How ZackSSH should authenticate against a host.
///
/// `Agent` and `Key` run the full auth chain (ssh-agent → key file →
/// password prompt); `Password` skips straight to the interactive password
/// prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum AuthConfig {
    Agent,
    Key { path: String },
    Password,
}

impl AuthConfig {
    /// Short label used in the host list and status bar.
    pub fn label(&self) -> String {
        match self {
            Self::Agent => "agent".to_owned(),
            Self::Key { path } => format!("key: {path}"),
            Self::Password => "password".to_owned(),
        }
    }

    /// Stable name used when cycling auth methods in the host editor.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::Key { .. } => "key",
            Self::Password => "password",
        }
    }
}

fn default_port() -> u16 {
    22
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// A saved host entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Host {
    /// Stable identity of the host; used for merge decisions instead of the
    /// name. Assigned automatically when an older file has no `id` yet.
    #[serde(default = "new_id")]
    pub id: Uuid,
    pub name: String,
    pub address: String,
    #[serde(default = "default_port")]
    pub port: u16,
    pub user: String,
    pub auth: AuthConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub favorite: bool,
    /// Avatar icon: a built-in kind name or a path to an image file. `None`
    /// lets the desktop app choose automatically (favicon or server icon).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Saved password encrypted by the desktop client (see `crate::secrets`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password_enc: Option<String>,
    /// Stable identity of the saved password (used by `.zackkey` export/import).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password_id: Option<Uuid>,
    /// Managed key used for key authentication (see `crate::config::keys`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_id: Option<Uuid>,
    /// Optional jump host reference (reserved for future use).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump_host_id: Option<Uuid>,
}

impl Host {
    /// An ad-hoc host built from the command line (`zack user@host:port`).
    /// It is never persisted unless the user saves it explicitly.
    pub fn adhoc(name: String, address: String, port: u16, user: String) -> Self {
        Self {
            id: new_id(),
            name,
            address,
            port,
            user,
            auth: AuthConfig::Agent,
            theme: None,
            favorite: false,
            icon: None,
            password_enc: None,
            password_id: None,
            key_id: None,
            jump_host_id: None,
        }
    }

    /// Human readable endpoint, e.g. `deploy@203.0.113.10:22`.
    pub fn endpoint(&self) -> String {
        format!("{}@{}:{}", self.user, self.address, self.port)
    }

    /// Validate a host entry in isolation. Returns a user-facing message.
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("Name must not be empty.".to_owned());
        }
        if self.name.chars().any(|c| c.is_control()) {
            return Err("Name must not contain control characters.".to_owned());
        }
        if self.address.trim().is_empty() {
            return Err("Address must not be empty.".to_owned());
        }
        if self.address.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err("Address must not contain spaces.".to_owned());
        }
        if self.port == 0 {
            return Err("Port must be between 1 and 65535.".to_owned());
        }
        if self.user.trim().is_empty() {
            return Err("User must not be empty.".to_owned());
        }
        if self.user.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err("User must not contain spaces.".to_owned());
        }
        if let AuthConfig::Key { path } = &self.auth {
            if path.trim().is_empty() {
                return Err("Key path is required for key authentication.".to_owned());
            }
            if path.chars().any(|c| c.is_control()) {
                return Err("Key path must not contain control characters.".to_owned());
            }
        }
        if let Some(theme) = &self.theme
            && theme.trim().is_empty()
        {
            return Err("Theme override must not be blank; leave it empty for none.".to_owned());
        }
        if let Some(icon) = &self.icon
            && icon.chars().any(|c| c.is_control())
        {
            return Err("Icon must not contain control characters.".to_owned());
        }
        if let Some(encoded) = &self.password_enc {
            if encoded.trim().is_empty() {
                return Err("Saved password is empty; remove it or enter it again.".to_owned());
            }
            if encoded.chars().any(|c| c.is_control()) {
                return Err("Saved password must not contain control characters.".to_owned());
            }
        }
        Ok(())
    }
}

/// On-disk representation of `hosts.toml`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostsFile {
    #[serde(default, rename = "host", skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<Host>,
}

/// In-memory host list with validation and search.
#[derive(Debug, Clone, Default)]
pub struct HostStore {
    hosts: Vec<Host>,
}

impl HostStore {
    /// Parse and validate the contents of a `hosts.toml` file. An empty file
    /// is a valid, empty host list.
    pub fn from_toml(source: &str) -> Result<Self, String> {
        let file: HostsFile =
            toml::from_str(source).map_err(|err| format!("invalid hosts TOML: {err}"))?;
        let store = Self { hosts: file.hosts };
        store.validate_all().map_err(|err| format!("invalid hosts: {err}"))?;
        Ok(store)
    }

    /// Load `hosts.toml`. A missing file yields an empty store.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let Some(source) = read_optional(path)? else {
            return Ok(Self::default());
        };
        Self::from_toml(&source)
            .map_err(|message| ConfigError::Validation { path: path.to_path_buf(), message })
    }

    /// Serialize to TOML (without the leading comment header).
    pub fn to_toml(&self) -> Result<String, ConfigError> {
        toml::to_string_pretty(&HostsFile { hosts: self.hosts.clone() })
            .map_err(|source| ConfigError::Serialize { what: "hosts.toml", source })
    }

    /// Persist atomically to `path`, creating parent directories as needed.
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        let body = self.to_toml()?;
        write_atomic(path, &format!("{HOSTS_HEADER}{body}"))
    }

    /// All hosts in file order.
    pub fn hosts(&self) -> &[Host] {
        &self.hosts
    }

    /// Number of saved hosts.
    pub fn len(&self) -> usize {
        self.hosts.len()
    }

    /// Whether there are no saved hosts.
    pub fn is_empty(&self) -> bool {
        self.hosts.is_empty()
    }

    fn index_of(&self, name: &str) -> Option<usize> {
        self.hosts
            .iter()
            .position(|host| host.name == name)
            .or_else(|| self.hosts.iter().position(|host| host.name.eq_ignore_ascii_case(name)))
    }

    /// Look up a host by name (exact match first, then case-insensitive).
    pub fn get(&self, name: &str) -> Option<&Host> {
        self.index_of(name).and_then(|index| self.hosts.get(index))
    }

    /// Look up a host by its stable id.
    pub fn get_by_id(&self, id: Uuid) -> Option<&Host> {
        self.hosts.iter().find(|host| host.id == id)
    }

    /// Look up a host by id for mutation.
    pub fn get_by_id_mut(&mut self, id: Uuid) -> Option<&mut Host> {
        self.hosts.iter_mut().find(|host| host.id == id)
    }

    /// Whether a host with this id already exists.
    pub fn contains_id(&self, id: Uuid) -> bool {
        self.get_by_id(id).is_some()
    }

    /// Whether a host name is already taken (case-insensitively).
    pub fn name_taken(&self, name: &str) -> bool {
        self.hosts.iter().any(|host| host.name.eq_ignore_ascii_case(name))
    }

    /// Validate every host and reject duplicate names.
    pub fn validate_all(&self) -> Result<(), String> {
        for (index, host) in self.hosts.iter().enumerate() {
            host.validate().map_err(|err| format!("host #{}: {err}", index + 1))?;
            if let Some(other) = self
                .hosts
                .iter()
                .skip(index + 1)
                .find(|other| other.name.eq_ignore_ascii_case(&host.name))
            {
                return Err(format!(
                    "duplicate host name {:?} (also used by {:?})",
                    host.name, other.name
                ));
            }
        }
        Ok(())
    }

    /// Add a new host after validating it.
    pub fn add(&mut self, host: Host) -> Result<(), String> {
        host.validate()?;
        if self.index_of(&host.name).is_some() {
            return Err(format!("A host named {:?} already exists.", host.name));
        }
        self.hosts.push(host);
        Ok(())
    }

    /// Replace the host previously stored under `original_name`. Renaming is
    /// allowed as long as the new name does not collide with another host.
    pub fn update(&mut self, original_name: &str, host: Host) -> Result<(), String> {
        host.validate()?;
        let Some(index) = self.index_of(original_name) else {
            return Err(format!("Host {original_name:?} no longer exists."));
        };
        if let Some(existing) = self.index_of(&host.name)
            && existing != index
        {
            return Err(format!("A host named {:?} already exists.", host.name));
        }
        if let Some(slot) = self.hosts.get_mut(index) {
            *slot = host;
            Ok(())
        } else {
            Err(format!("Host {original_name:?} no longer exists."))
        }
    }

    /// Remove a host by name, returning the removed entry.
    pub fn remove(&mut self, name: &str) -> Option<Host> {
        let index = self.index_of(name)?;
        (index < self.hosts.len()).then(|| self.hosts.remove(index))
    }

    /// Flip a host's favorite flag, returning the new value.
    pub fn toggle_favorite(&mut self, name: &str) -> Option<bool> {
        let index = self.index_of(name)?;
        let host = self.hosts.get_mut(index)?;
        host.favorite = !host.favorite;
        Some(host.favorite)
    }

    /// Indices of hosts matching `query`, ordered favorites-first, then by
    /// name. Every whitespace-separated term must match somewhere in the
    /// host's name, address, user, auth label or theme.
    pub fn search(&self, query: &str) -> Vec<usize> {
        let terms: Vec<String> = query.split_whitespace().map(|term| term.to_lowercase()).collect();

        let mut indices: Vec<usize> = self
            .hosts
            .iter()
            .enumerate()
            .filter(|(_, host)| host_matches(host, &terms))
            .map(|(index, _)| index)
            .collect();

        indices.sort_by(|&a, &b| {
            let (Some(ha), Some(hb)) = (self.hosts.get(a), self.hosts.get(b)) else {
                return a.cmp(&b);
            };
            hb.favorite
                .cmp(&ha.favorite)
                .then_with(|| ha.name.to_lowercase().cmp(&hb.name.to_lowercase()))
                .then_with(|| a.cmp(&b))
        });
        indices
    }
}

fn host_matches(host: &Host, terms: &[String]) -> bool {
    if terms.is_empty() {
        return true;
    }
    let haystack = format!(
        "{}\n{}\n{}\n{}\n{}\n{}",
        host.name,
        host.address,
        host.port,
        host.user,
        host.auth.label(),
        host.theme.as_deref().unwrap_or_default()
    )
    .to_lowercase();
    terms.iter().all(|term| haystack.contains(term))
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = r#"
[[host]]
name = "prod-web-1"
address = "203.0.113.10"
port = 22
user = "deploy"
auth = { type = "agent" }
theme = "dracula"        # optional

[[host]]
name = "homelab"
address = "192.168.1.50"
user = "root"
auth = { type = "key", path = "~/.ssh/id_ed25519" }
"#;

    #[test]
    fn parses_documented_example() {
        let store = HostStore::from_toml(EXAMPLE).unwrap();
        assert_eq!(store.len(), 2);

        let prod = store.get("prod-web-1").unwrap();
        assert_eq!(prod.address, "203.0.113.10");
        assert_eq!(prod.port, 22);
        assert_eq!(prod.user, "deploy");
        assert_eq!(prod.auth, AuthConfig::Agent);
        assert_eq!(prod.theme.as_deref(), Some("dracula"));
        assert!(!prod.favorite);

        let homelab = store.get("HOMELAB").unwrap();
        assert_eq!(homelab.name, "homelab");
        assert_eq!(homelab.port, 22, "port defaults to 22");
        assert_eq!(homelab.auth, AuthConfig::Key { path: "~/.ssh/id_ed25519".to_owned() });
        assert_eq!(homelab.theme, None);
        assert_eq!(homelab.endpoint(), "root@192.168.1.50:22");
    }

    #[test]
    fn empty_input_is_valid_empty_store() {
        let store = HostStore::from_toml("").unwrap();
        assert!(store.is_empty());
        assert_eq!(store.search(""), Vec::<usize>::new());
    }

    #[test]
    fn password_auth_and_favorite_parse() {
        let store = HostStore::from_toml(
            r#"
[[host]]
name = "nas"
address = "nas.local"
user = "admin"
auth = { type = "password" }
favorite = true
"#,
        )
        .unwrap();
        let host = store.get("nas").unwrap();
        assert_eq!(host.auth, AuthConfig::Password);
        assert!(host.favorite);
    }

    #[test]
    fn rejects_invalid_entries_with_context() {
        let missing_user = r#"
[[host]]
name = "x"
address = "1.2.3.4"
auth = { type = "agent" }
"#;
        let err = HostStore::from_toml(missing_user).unwrap_err();
        assert!(err.contains("user"), "{err}");

        let unknown_auth = r#"
[[host]]
name = "x"
address = "1.2.3.4"
user = "u"
auth = { type = "magic" }
"#;
        let err = HostStore::from_toml(unknown_auth).unwrap_err();
        assert!(err.contains("magic") || err.contains("unknown"), "{err}");

        let empty_key = r#"
[[host]]
name = "x"
address = "1.2.3.4"
user = "u"
auth = { type = "key", path = "  " }
"#;
        let err = HostStore::from_toml(empty_key).unwrap_err();
        assert!(err.contains("Key path"), "{err}");

        let zero_port = r#"
[[host]]
name = "x"
address = "1.2.3.4"
port = 0
user = "u"
auth = { type = "agent" }
"#;
        let err = HostStore::from_toml(zero_port).unwrap_err();
        assert!(err.contains("Port"), "{err}");

        let typo = r#"
[[host]]
name = "x"
address = "1.2.3.4"
user = "u"
auth = { type = "agent" }
favrite = true
"#;
        let err = HostStore::from_toml(typo).unwrap_err();
        assert!(err.contains("favrite") || err.contains("unknown field"), "{err}");
    }

    #[test]
    fn rejects_duplicate_names_case_insensitively() {
        let dup = r#"
[[host]]
name = "Web"
address = "1.1.1.1"
user = "u"
auth = { type = "agent" }

[[host]]
name = "web"
address = "2.2.2.2"
user = "u"
auth = { type = "agent" }
"#;
        let err = HostStore::from_toml(dup).unwrap_err();
        assert!(err.contains("duplicate"), "{err}");
    }

    #[test]
    fn crud_and_rename() {
        let mut store = HostStore::default();
        let mut host = Host::adhoc("web".into(), "10.0.0.1".into(), 2222, "root".into());
        store.add(host.clone()).unwrap();
        assert!(store.add(host.clone()).is_err(), "duplicate add must fail");
        assert!(store.add(host.clone()).is_err());
        host.name = "WEB".into();
        assert!(store.add(host.clone()).is_err(), "duplicates are case-insensitive");

        let mut renamed = store.get("web").unwrap().clone();
        renamed.name = "web-1".into();
        renamed.port = 2200;
        store.update("web", renamed).unwrap();
        assert!(store.get("web").is_none());
        assert_eq!(store.get("web-1").unwrap().port, 2200);

        let mut clash = store.get("web-1").unwrap().clone();
        clash.name = "".into();
        assert!(store.update("web-1", clash).is_err());

        assert!(
            store.update("ghost", Host::adhoc("g".into(), "h".into(), 22, "u".into())).is_err()
        );

        let second = Host::adhoc("db".into(), "10.0.0.2".into(), 22, "root".into());
        store.add(second).unwrap();
        let mut renamed_second = store.get("db").unwrap().clone();
        renamed_second.name = "web-1".into();
        let err = store.update("db", renamed_second).unwrap_err();
        assert!(err.contains("already exists"), "{err}");

        assert!(store.toggle_favorite("db").unwrap());
        assert!(store.get("db").unwrap().favorite);

        let removed = store.remove("DB").unwrap();
        assert_eq!(removed.name, "db");
        assert!(store.remove("db").is_none());
    }

    #[test]
    fn icon_roundtrips_and_is_optional() {
        let store = HostStore::from_toml(
            r#"
[[host]]
name = "web"
address = "example.com"
user = "root"
auth = { type = "agent" }
icon = "linux"
"#,
        )
        .unwrap();
        assert_eq!(store.get("web").unwrap().icon.as_deref(), Some("linux"));
        let text = store.to_toml().unwrap();
        assert!(text.contains("icon = \"linux\""), "{text}");

        let plain = HostStore::from_toml(EXAMPLE).unwrap().to_toml().unwrap();
        assert!(!plain.contains("icon"), "absent icon is skipped: {plain}");
    }

    #[test]
    fn serialization_uses_host_array_of_tables_and_roundtrips() {
        let store = HostStore::from_toml(EXAMPLE).unwrap();
        let text = store.to_toml().unwrap();
        assert!(text.contains("[[host]]"), "{text}");
        assert!(text.contains("type = \"agent\""), "{text}");
        assert!(text.contains("type = \"key\""), "{text}");
        assert!(!text.contains("favorite = false"), "defaults are skipped: {text}");

        let again = HostStore::from_toml(&text).unwrap();
        assert_eq!(again.hosts(), store.hosts());
    }

    #[test]
    fn search_matches_fields_and_sorts_favorites_first() {
        let mut store = HostStore::from_toml(
            r#"
[[host]]
name = "zeta"
address = "203.0.113.10"
user = "deploy"
auth = { type = "agent" }

[[host]]
name = "alpha"
address = "192.168.1.50"
user = "root"
auth = { type = "key", path = "~/.ssh/id_ed25519" }
favorite = true

[[host]]
name = "beta"
address = "203.0.113.20"
user = "deploy"
auth = { type = "password" }
theme = "dracula"
"#,
        )
        .unwrap();

        let all: Vec<&str> =
            store.search("").iter().map(|&i| store.hosts()[i].name.as_str()).collect();
        assert_eq!(all, ["alpha", "beta", "zeta"]);

        let deploys: Vec<&str> =
            store.search("DEPLOY").iter().map(|&i| store.hosts()[i].name.as_str()).collect();
        assert_eq!(deploys, ["beta", "zeta"]);

        let by_theme: Vec<&str> =
            store.search("dracula").iter().map(|&i| store.hosts()[i].name.as_str()).collect();
        assert_eq!(by_theme, ["beta"]);

        let multi: Vec<&str> = store
            .search("deploy 203.0.113.10")
            .iter()
            .map(|&i| store.hosts()[i].name.as_str())
            .collect();
        assert_eq!(multi, ["zeta"]);

        assert!(store.search("no-such-host").is_empty());

        store.toggle_favorite("zeta");
        let all: Vec<&str> =
            store.search("").iter().map(|&i| store.hosts()[i].name.as_str()).collect();
        assert_eq!(all, ["alpha", "zeta", "beta"]);
    }

    #[test]
    fn save_and_load_roundtrip_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("hosts.toml");
        let store = HostStore::from_toml(EXAMPLE).unwrap();
        store.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# ZackSSH hosts"), "{text}");
        let loaded = HostStore::load(&path).unwrap();
        assert_eq!(loaded.hosts(), store.hosts());
    }
}
