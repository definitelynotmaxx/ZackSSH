#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

//! `zack` — the ZackSSH binary: CLI parsing, configuration bootstrap, the
//! terminal setup and the top-level event loop.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use clap::Parser;
use crossterm::event::{self, EnableBracketedPaste, Event, KeyEvent};
use crossterm::execute;
use crossterm::terminal::{Clear, ClearType, EnterAlternateScreen, enable_raw_mode};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use tokio::sync::mpsc;

use zackssh::app::{App, AppData};
use zackssh::config::{
    ConfigPaths, Host, HostStore, KeyStore, Settings, ThemeStore, load_macros_file,
};
use zackssh::logging;
use zackssh::macros::MacroEngine;
use zackssh::secrets::SecretStore;
use zackssh::ssh::SshEvent;
use zackssh::zackkey::{self, ExportSelection, ImportOptions};

/// How often the input thread checks whether the UI has gone away.
const INPUT_POLL_INTERVAL: Duration = Duration::from_millis(250);
/// How often transient status messages are checked for expiry.
const STATUS_TICK: Duration = Duration::from_millis(200);
const DEFAULT_SSH_PORT: u16 = 22;

#[derive(Debug, Parser)]
#[command(
    name = "zack",
    version,
    about = "ZackSSH — a fast, minimal SSH client TUI with programmable hotkey macros"
)]
struct Cli {
    /// Saved host name, or [user@]host[:port] to connect directly
    #[arg(value_name = "HOST")]
    host: Option<String>,

    /// SSH port (overrides :port in HOST and the saved host's port)
    #[arg(long, value_name = "PORT")]
    port: Option<u16>,

    /// SSH user (overrides user@ in HOST and the saved host's user)
    #[arg(long, value_name = "USER")]
    user: Option<String>,

    /// Configuration directory (default: <platform config dir>/zackssh)
    #[arg(long, env = "ZACKSSH_CONFIG_DIR", value_name = "DIR")]
    config_dir: Option<PathBuf>,

    /// List saved hosts and exit
    #[arg(long)]
    list: bool,

    /// Export the keychain to an encrypted .zackkey file and exit
    #[arg(long, value_name = "FILE")]
    export_keychain: Option<PathBuf>,

    /// Import an encrypted .zackkey file additively and exit
    #[arg(long, value_name = "FILE")]
    import_keychain: Option<PathBuf>,

    /// With --export-keychain: include managed keys
    #[arg(long)]
    keychain_keys: bool,

    /// With --export-keychain: include hosts
    #[arg(long)]
    keychain_hosts: bool,

    /// With --export-keychain: include saved passwords
    #[arg(long)]
    keychain_passwords: bool,

    /// With --export-keychain: include application settings
    #[arg(long)]
    keychain_settings: bool,

    /// With --import-keychain: also apply the file's application settings
    #[arg(long)]
    keychain_apply_settings: bool,
}

impl Cli {
    /// Which categories to include in a keychain export.
    fn keychain_selection(&self) -> zackssh::zackkey::ExportSelection {
        let any = self.keychain_keys
            || self.keychain_hosts
            || self.keychain_passwords
            || self.keychain_settings;
        if !any {
            return zackssh::zackkey::ExportSelection {
                keys: true,
                hosts: true,
                passwords: true,
                settings: false,
            };
        }
        zackssh::zackkey::ExportSelection {
            keys: self.keychain_keys,
            hosts: self.keychain_hosts,
            passwords: self.keychain_passwords,
            settings: self.keychain_settings,
        }
    }
}

#[tokio::main]
async fn main() {
    if let Err(err) = run().await {
        eprintln!("zack: {err:#}");
        std::process::exit(1);
    }
}

async fn run() -> anyhow::Result<()> {
    let cli = Cli::parse();

    let paths = resolve_config_paths(cli.config_dir.clone())?;
    let config_dir = paths.dir().display().to_string();
    paths
        .bootstrap()
        .with_context(|| format!("could not initialise configuration in {config_dir}"))?;

    // Give any legacy entries a stable id before anything else reads them.
    if let Err(err) = zackssh::config::migrate_dir(&paths) {
        eprintln!("zack: warning: could not migrate configuration: {err}");
    }

    let hosts_path = paths.hosts_file();
    let mut hosts = HostStore::load(&hosts_path)
        .with_context(|| format!("could not load saved hosts from {}", hosts_path.display()))?;

    let macros_path = paths.macros_file();
    let macros_file = load_macros_file(&macros_path)
        .with_context(|| format!("could not load macros from {}", macros_path.display()))?;
    let macros = MacroEngine::from_file(&macros_file)
        .with_context(|| format!("invalid macros in {}", macros_path.display()))?;

    let settings_path = paths.settings_file();
    let mut settings = Settings::load(&settings_path)
        .with_context(|| format!("could not load settings from {}", settings_path.display()))?;

    let themes = ThemeStore::load(&paths.themes_dir());
    let theme_warnings: Vec<String> = themes.warnings().to_vec();

    // Keychain export/import run headless and exit before the TUI starts.
    if let Some(file) = cli.export_keychain.clone() {
        return export_keychain(&paths, &hosts, &settings, &cli, &file);
    }
    if let Some(file) = cli.import_keychain.clone() {
        return import_keychain(&paths, &mut hosts, &mut settings, &cli, &file);
    }

    // `--list` prints the saved hosts and exits without starting the TUI.
    if cli.list {
        return print_hosts(&hosts);
    }

    // Resolve the initial host before touching the terminal so bad arguments
    // produce a plain error message instead of a flash of raw mode.
    let initial_host = match cli.host.as_deref() {
        Some(spec) => Some(resolve_host(spec, cli.user.as_deref(), cli.port, &hosts)?),
        None => None,
    };

    let log_guard = match logging::init(&paths.logs_dir()) {
        Ok(guard) => Some(guard),
        Err(err) => {
            eprintln!("zack: warning: file logging is disabled: {err:#}");
            None
        }
    };
    tracing::info!(version = env!("CARGO_PKG_VERSION"), config_dir = %config_dir, "zackssh starting");
    for warning in &theme_warnings {
        tracing::warn!("{warning}");
        eprintln!("zack: warning: {warning}");
    }
    logging::install_panic_hook();

    let terminal_guard = TerminalGuard::enter()?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))
        .context("could not initialise the terminal")?;
    terminal.hide_cursor().context("could not hide the terminal cursor")?;
    let size = terminal.size().context("could not read the terminal size")?;
    let cols = size.width.max(1);
    let rows = size.height.max(1);

    let (events_tx, mut events_rx) = mpsc::unbounded_channel::<(u64, SshEvent)>();
    let (input_tx, mut input_rx) = mpsc::unbounded_channel::<InputEvent>();
    spawn_input_thread(input_tx)?;

    let mut app =
        App::new(AppData { paths, hosts, macros, themes, settings }, events_tx, cols, rows);
    app.note_theme_warnings(&theme_warnings);
    if let Some(host) = &initial_host {
        app.connect_host(host);
    }

    let mut ticker = tokio::time::interval(STATUS_TICK);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        terminal.draw(|frame| app.draw(frame)).context("could not draw the frame")?;
        if app.should_quit() {
            break;
        }
        tokio::select! {
            input = input_rx.recv() => match input {
                Some(InputEvent::Key(key)) => app.handle_key(key),
                Some(InputEvent::Paste(text)) => app.handle_paste(text),
                Some(InputEvent::Resize(cols, rows)) => app.handle_resize(cols, rows),
                Some(InputEvent::Error(message)) => bail!("{message}"),
                None => break,
            },
            session_event = events_rx.recv() => match session_event {
                Some((id, event)) => app.handle_session_event(id, event),
                None => break,
            },
            _ = ticker.tick() => app.expire_status(),
        }
    }

    // Explicit teardown order: drop the terminal first, then restore the
    // user's terminal, then flush pending log lines.
    drop(terminal);
    drop(terminal_guard);
    drop(log_guard);
    Ok(())
}

fn resolve_config_paths(cli_dir: Option<PathBuf>) -> anyhow::Result<ConfigPaths> {
    match cli_dir.filter(|dir| !dir.as_os_str().is_empty()) {
        Some(dir) => Ok(ConfigPaths::from_dir(dir)),
        None => ConfigPaths::discover().context(
            "could not determine the configuration directory; pass --config-dir or set ZACKSSH_CONFIG_DIR",
        ),
    }
}

fn print_hosts(hosts: &HostStore) -> anyhow::Result<()> {
    let stdout = io::stdout();
    let mut out = stdout.lock();
    write_hosts(&mut out, hosts).context("could not write the host list to stdout")
}

/// Write the `--list` table: one tab-separated line per host, prefixed with
/// `*` for favorites.
fn write_hosts(out: &mut impl Write, hosts: &HostStore) -> io::Result<()> {
    if hosts.is_empty() {
        writeln!(out, "No saved hosts. Run `zack` and press n to add one, or edit hosts.toml.")?;
        return Ok(());
    }
    for host in hosts.hosts() {
        let marker = if host.favorite { "*" } else { " " };
        let theme = host.theme.as_deref().unwrap_or("-");
        writeln!(
            out,
            "{marker} {}\t{}\t{}\ttheme={theme}",
            host.name,
            host.endpoint(),
            host.auth.label()
        )?;
    }
    Ok(())
}

// ----- keychain export/import ---------------------------------------------

/// Read the vault password from `ZACKSSH_VAULT_PASSWORD`, falling back to a
/// prompt on stderr and a line from stdin.
fn read_vault_password(prompt: &str) -> anyhow::Result<String> {
    if let Ok(value) = std::env::var("ZACKSSH_VAULT_PASSWORD")
        && !value.is_empty()
    {
        return Ok(value);
    }
    let mut stderr = io::stderr();
    write!(stderr, "{prompt}")?;
    stderr.flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line).context("could not read the vault password")?;
    let password = line.trim_end_matches(['\r', '\n']).to_owned();
    if password.is_empty() {
        bail!("the vault password must not be empty");
    }
    Ok(password)
}

/// Export the keychain to a `.zackkey` file.
fn export_keychain(
    paths: &ConfigPaths,
    hosts: &HostStore,
    settings: &Settings,
    cli: &Cli,
    file: &Path,
) -> anyhow::Result<()> {
    let secrets = SecretStore::load_or_create(&paths.secrets_key_file())
        .context("could not open encrypted password storage")?;
    let keys = KeyStore::load(&paths.keys_file())
        .with_context(|| format!("could not load keys from {}", paths.keys_file().display()))?;
    let selection: ExportSelection = cli.keychain_selection();
    if !selection.any() {
        bail!("select at least one category to export");
    }
    let password = read_vault_password("Vault password: ")?;
    let payload = zackkey::build_payload(
        hosts.hosts(),
        &keys,
        &secrets,
        &paths.keys_dir(),
        Some(settings),
        selection,
    )
    .map_err(|err| anyhow!("could not build the keychain: {err}"))?;
    zackkey::write_zackkey_file(file, &password, &payload)
        .map_err(|err| anyhow!("could not write {}: {err}", file.display()))?;
    println!(
        "Exported {} host(s), {} key(s) and {} password(s) to {}",
        payload.hosts.len(),
        payload.keys.len(),
        payload.passwords.len(),
        file.display()
    );
    Ok(())
}

/// Import a `.zackkey` file additively.
fn import_keychain(
    paths: &ConfigPaths,
    hosts: &mut HostStore,
    settings: &mut Settings,
    cli: &Cli,
    file: &Path,
) -> anyhow::Result<()> {
    let secrets = SecretStore::load_or_create(&paths.secrets_key_file())
        .context("could not open encrypted password storage")?;
    let mut keys = KeyStore::load(&paths.keys_file())
        .with_context(|| format!("could not load keys from {}", paths.keys_file().display()))?;
    let password = read_vault_password("Vault password: ")?;
    let options = ImportOptions { apply_settings: cli.keychain_apply_settings };
    let context = zackkey::ImportContext {
        keys_dir: &paths.keys_dir(),
        secrets: &secrets,
        settings: Some(settings),
        options,
    };
    let summary = zackkey::import_zackkey_file(file, &password, hosts, &mut keys, context)
        .map_err(|err| anyhow!("could not import {}: {err}", file.display()))?;

    hosts.save(&paths.hosts_file()).context("could not save hosts")?;
    keys.save(&paths.keys_file()).context("could not save keys")?;
    if summary.settings_applied {
        settings.save(&paths.settings_file()).context("could not save settings")?;
    }
    println!("{}", summary.describe());
    Ok(())
}

/// Resolve the `HOST` command-line argument: a saved host name (matched
/// exactly, then case-insensitively) or an ad-hoc `[user@]host[:port]`.
fn resolve_host(
    spec: &str,
    user_override: Option<&str>,
    port_override: Option<u16>,
    hosts: &HostStore,
) -> anyhow::Result<Host> {
    let spec = spec.trim();
    if spec.is_empty() {
        bail!("host must not be empty");
    }
    let host = match hosts.get(spec) {
        Some(saved) => {
            let mut host = saved.clone();
            if let Some(user) = user_override {
                host.user = user.to_owned();
            }
            if let Some(port) = port_override {
                host.port = port;
            }
            host
        }
        None => parse_adhoc(spec, user_override, port_override)?,
    };
    if host.port == 0 {
        bail!("port must be between 1 and 65535");
    }
    host.validate().map_err(|message| anyhow!("invalid host {spec:?}: {message}"))?;
    Ok(host)
}

/// Parse an ad-hoc `[user@]host[:port]` target. `[ipv6]` and `[ipv6]:port`
/// are accepted; unbracketed addresses with more than one colon are rejected
/// as ambiguous.
fn parse_adhoc(
    spec: &str,
    user_override: Option<&str>,
    port_override: Option<u16>,
) -> anyhow::Result<Host> {
    let (parsed_user, host_port) = match spec.split_once('@') {
        Some((user, rest)) => {
            if user.is_empty() {
                bail!("invalid host {spec:?}: the user before '@' must not be empty");
            }
            if rest.contains('@') {
                bail!("invalid host {spec:?}: only one '@' is allowed");
            }
            (Some(user), rest)
        }
        None => (None, spec),
    };
    if host_port.is_empty() {
        bail!("invalid host {spec:?}: host must not be empty");
    }

    let (address, port_text) = split_host_port(host_port, spec)?;
    if address.is_empty() {
        bail!("invalid host {spec:?}: host must not be empty");
    }
    let parsed_port = match port_text {
        Some(text) => Some(parse_port(text, spec)?),
        None => None,
    };

    let user = match user_override {
        Some(user) => user.to_owned(),
        None => match parsed_user {
            Some(user) => user.to_owned(),
            None => default_username().ok_or_else(|| {
                anyhow!("could not determine your username; pass --user or use user@host")
            })?,
        },
    };
    let port = match port_override.or(parsed_port) {
        Some(0) => bail!("port must be between 1 and 65535"),
        Some(port) => port,
        None => DEFAULT_SSH_PORT,
    };

    let name = format!("{user}@{address}:{port}");
    Ok(Host::adhoc(name, address.to_owned(), port, user))
}

fn split_host_port<'a>(
    host_port: &'a str,
    spec: &str,
) -> anyhow::Result<(&'a str, Option<&'a str>)> {
    if let Some(rest) = host_port.strip_prefix('[') {
        let Some((address, after)) = rest.split_once(']') else {
            bail!("invalid host {spec:?}: missing ']' in bracketed IPv6 address");
        };
        if after.is_empty() {
            return Ok((address, None));
        }
        let Some(port_text) = after.strip_prefix(':') else {
            bail!("invalid host {spec:?}: expected ':port' after ']'");
        };
        if port_text.is_empty() {
            bail!("invalid host {spec:?}: port after ']' must not be empty");
        }
        if port_text.contains(':') {
            bail!("invalid host {spec:?}: unexpected ':' in the port");
        }
        return Ok((address, Some(port_text)));
    }

    match host_port.matches(':').count() {
        0 => Ok((host_port, None)),
        1 => match host_port.split_once(':') {
            Some((address, port_text)) => {
                if port_text.is_empty() {
                    bail!("invalid host {spec:?}: port after ':' must not be empty");
                }
                Ok((address, Some(port_text)))
            }
            None => Ok((host_port, None)),
        },
        _ => bail!(
            "invalid host {spec:?}: unbracketed IPv6 addresses are ambiguous; use [address] or [address]:port"
        ),
    }
}

fn parse_port(text: &str, spec: &str) -> anyhow::Result<u16> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        bail!("invalid port {text:?} in host {spec:?}");
    }
    match text.parse::<u16>() {
        Ok(0) => bail!("port must be between 1 and 65535"),
        Ok(port) => Ok(port),
        Err(_) => bail!("port {text:?} in host {spec:?} is out of range (1-65535)"),
    }
}

fn default_username() -> Option<String> {
    for key in ["USER", "USERNAME"] {
        if let Ok(value) = std::env::var(key) {
            let value = value.trim();
            if !value.is_empty() {
                return Some(value.to_owned());
            }
        }
    }
    None
}

// ----- terminal setup ------------------------------------------------------

/// Restores the terminal on drop, including early error returns from `run`.
struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> anyhow::Result<Self> {
        enable_raw_mode().context("could not enable raw mode")?;
        let mut stdout = io::stdout();
        let result =
            execute!(stdout, EnterAlternateScreen, EnableBracketedPaste, Clear(ClearType::All));
        if let Err(err) = result {
            logging::restore_terminal_best_effort();
            return Err(err).context("could not enter the alternate screen");
        }
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        logging::restore_terminal_best_effort();
    }
}

// ----- input thread --------------------------------------------------------

#[derive(Debug)]
enum InputEvent {
    Key(KeyEvent),
    Paste(String),
    Resize(u16, u16),
    Error(String),
}

/// Read terminal events on a dedicated OS thread (crossterm's polling API is
/// blocking) and forward them to the async event loop.
fn spawn_input_thread(tx: mpsc::UnboundedSender<InputEvent>) -> anyhow::Result<()> {
    std::thread::Builder::new()
        .name("zack-input".to_owned())
        .spawn(move || input_loop(&tx))
        .context("could not spawn the input thread")?;
    Ok(())
}

fn input_loop(tx: &mpsc::UnboundedSender<InputEvent>) {
    loop {
        match event::poll(INPUT_POLL_INTERVAL) {
            Ok(true) => match event::read() {
                Ok(Event::Key(key)) => {
                    if tx.send(InputEvent::Key(key)).is_err() {
                        break;
                    }
                }
                Ok(Event::Paste(text)) => {
                    if tx.send(InputEvent::Paste(text)).is_err() {
                        break;
                    }
                }
                Ok(Event::Resize(cols, rows)) => {
                    if tx.send(InputEvent::Resize(cols, rows)).is_err() {
                        break;
                    }
                }
                Ok(_) => {}
                Err(err) => {
                    let _ =
                        tx.send(InputEvent::Error(format!("could not read terminal input: {err}")));
                    break;
                }
            },
            Ok(false) => {
                if tx.is_closed() {
                    break;
                }
            }
            Err(err) => {
                let _ = tx.send(InputEvent::Error(format!("could not poll terminal input: {err}")));
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zackssh::config::AuthConfig;

    const HOSTS: &str = r#"
[[host]]
name = "prod-web-1"
address = "203.0.113.10"
port = 22
user = "deploy"
auth = { type = "agent" }
theme = "dracula"
favorite = true

[[host]]
name = "homelab"
address = "192.168.1.50"
user = "root"
auth = { type = "key", path = "~/.ssh/id_ed25519" }
"#;

    fn store() -> HostStore {
        HostStore::from_toml(HOSTS).unwrap()
    }

    fn resolve_err(spec: &str, user: Option<&str>, port: Option<u16>, hosts: &HostStore) -> String {
        resolve_host(spec, user, port, hosts).unwrap_err().to_string()
    }

    #[test]
    fn cli_parses_positional_host_and_options() {
        let cli = Cli::try_parse_from([
            "zack",
            "prod-web-1",
            "--port",
            "2222",
            "--user",
            "ops",
            "--config-dir",
            "/tmp/zack",
            "--list",
        ])
        .unwrap();
        assert_eq!(cli.host.as_deref(), Some("prod-web-1"));
        assert_eq!(cli.port, Some(2222));
        assert_eq!(cli.user.as_deref(), Some("ops"));
        assert_eq!(cli.config_dir, Some(PathBuf::from("/tmp/zack")));
        assert!(cli.list);

        let cli = Cli::try_parse_from(["zack"]).unwrap();
        assert_eq!(cli.host, None);
        assert_eq!(cli.port, None);
        assert_eq!(cli.user, None);
        assert_eq!(cli.config_dir, None);
        assert!(!cli.list);

        assert!(Cli::try_parse_from(["zack", "--port", "not-a-port"]).is_err());
        assert!(Cli::try_parse_from(["zack", "--port", "70000"]).is_err());
        assert!(Cli::try_parse_from(["zack", "--unknown"]).is_err());
        assert!(Cli::try_parse_from(["zack", "a", "b"]).is_err());
    }

    #[test]
    fn resolve_config_paths_prefers_the_explicit_directory() {
        let paths = resolve_config_paths(Some(PathBuf::from("relative/cfg"))).unwrap();
        assert_eq!(paths.dir(), std::path::Path::new("relative/cfg"));
    }

    #[test]
    fn saved_hosts_resolve_exactly_or_case_insensitively() {
        let hosts = store();
        let exact = resolve_host("prod-web-1", None, None, &hosts).unwrap();
        assert_eq!(exact, *hosts.get("prod-web-1").unwrap());
        assert_eq!(exact.user, "deploy");
        assert_eq!(exact.port, 22);
        assert_eq!(exact.auth, AuthConfig::Agent);
        assert_eq!(exact.theme.as_deref(), Some("dracula"));
        assert!(exact.favorite);

        // Saved names match case-insensitively but keep their stored spelling.
        let upper = resolve_host("PROD-WEB-1", None, None, &hosts).unwrap();
        assert_eq!(upper.name, "prod-web-1");
        assert_eq!(upper.address, "203.0.113.10");

        // Only the stored entry itself is used, never an ad-hoc parse.
        let homelab = resolve_host("  homelab  ", None, None, &hosts).unwrap();
        assert_eq!(homelab.auth, AuthConfig::Key { path: "~/.ssh/id_ed25519".to_owned() });
        assert_eq!(homelab.port, 22);
    }

    #[test]
    fn overrides_replace_saved_user_and_port_only() {
        let hosts = store();
        let host = resolve_host("prod-web-1", Some("ops"), Some(2222), &hosts).unwrap();
        assert_eq!(host.name, "prod-web-1");
        assert_eq!(host.user, "ops");
        assert_eq!(host.port, 2222);
        assert_eq!(host.address, "203.0.113.10");
        assert_eq!(host.auth, AuthConfig::Agent);
        assert_eq!(host.theme.as_deref(), Some("dracula"));
        assert!(host.favorite);

        let err = resolve_err("prod-web-1", Some("ops"), Some(0), &hosts);
        assert!(err.contains("port must be between 1 and 65535"), "{err}");

        let err = resolve_err("prod-web-1", Some(""), None, &hosts);
        assert!(err.contains("invalid host \"prod-web-1\""), "{err}");
        assert!(err.contains("User must not be empty"), "{err}");
    }

    #[test]
    fn adhoc_targets_become_hosts_with_port_22_by_default() {
        let hosts = HostStore::default();
        let host = resolve_host("alice@example.com", None, None, &hosts).unwrap();
        assert_eq!(host.name, "alice@example.com:22");
        assert_eq!(host.address, "example.com");
        assert_eq!(host.port, 22);
        assert_eq!(host.user, "alice");
        assert_eq!(host.auth, AuthConfig::Agent);
        assert_eq!(host.theme, None);
        assert!(!host.favorite);
        host.validate().unwrap();

        let host = resolve_host("bob@example.com:2222", None, None, &hosts).unwrap();
        assert_eq!(host.name, "bob@example.com:2222");
        assert_eq!(host.user, "bob");
        assert_eq!(host.address, "example.com");
        assert_eq!(host.port, 2222);

        // The username comes from --user when no user@ was given.
        let host = resolve_host("example.com:2200", Some("carol"), None, &hosts).unwrap();
        assert_eq!(host.name, "carol@example.com:2200");
        assert_eq!(host.user, "carol");
        assert_eq!(host.port, 2200);

        // --user and --port take precedence over user@ / :port.
        let host =
            resolve_host("dave@example.com:2200", Some("carol"), Some(2022), &hosts).unwrap();
        assert_eq!(host.name, "carol@example.com:2022");
        assert_eq!(host.user, "carol");
        assert_eq!(host.address, "example.com");
        assert_eq!(host.port, 2022);

        let host = resolve_host("host", Some("u"), None, &hosts).unwrap();
        assert_eq!(host.name, "u@host:22");
    }

    #[test]
    fn bracketed_ipv6_targets_parse_address_and_port() {
        let hosts = HostStore::default();

        let host = resolve_host("[::1]", Some("root"), None, &hosts).unwrap();
        assert_eq!(host.address, "::1");
        assert_eq!(host.port, 22);
        assert_eq!(host.name, "root@::1:22");

        let host = resolve_host("[2001:db8::1]:2200", Some("root"), None, &hosts).unwrap();
        assert_eq!(host.address, "2001:db8::1");
        assert_eq!(host.port, 2200);
        assert_eq!(host.name, "root@2001:db8::1:2200");

        let host = resolve_host("ops@[fe80::1]:22", None, None, &hosts).unwrap();
        assert_eq!(host.user, "ops");
        assert_eq!(host.address, "fe80::1");
        assert_eq!(host.name, "ops@fe80::1:22");

        let host = resolve_host("[::1]:2200", Some("root"), Some(2222), &hosts).unwrap();
        assert_eq!(host.address, "::1");
        assert_eq!(host.port, 2222);

        let err = resolve_err("[::1]:0", Some("root"), None, &hosts);
        assert!(err.contains("port must be between 1 and 65535"), "{err}");
    }

    #[test]
    fn malformed_adhoc_targets_are_rejected_with_clear_messages() {
        let hosts = HostStore::default();
        let cases: &[(&str, Option<&str>, Option<u16>, &str)] = &[
            ("", None, None, "host must not be empty"),
            ("   ", None, None, "host must not be empty"),
            ("user@", None, None, "host must not be empty"),
            ("@host", None, None, "user before '@' must not be empty"),
            ("a@b@c", None, None, "only one '@' is allowed"),
            (":22", Some("u"), None, "host must not be empty"),
            ("host:", Some("u"), None, "port after ':' must not be empty"),
            ("host:abc", Some("u"), None, "invalid port \"abc\""),
            ("host:0", Some("u"), None, "port must be between 1 and 65535"),
            ("host:70000", Some("u"), None, "out of range (1-65535)"),
            ("host:22:33", Some("u"), None, "unbracketed IPv6 addresses are ambiguous"),
            ("::1", Some("u"), None, "unbracketed IPv6 addresses are ambiguous"),
            ("[::1", Some("u"), None, "missing ']' in bracketed IPv6 address"),
            ("[::1]x", Some("u"), None, "expected ':port' after ']'"),
            ("[::1]:", Some("u"), None, "port after ']' must not be empty"),
            ("[::1]:22:33", Some("u"), None, "unexpected ':' in the port"),
            ("[::1]:abc", Some("u"), None, "invalid port \"abc\""),
            ("host", Some("u"), Some(0), "port must be between 1 and 65535"),
            ("bad host", Some("u"), None, "Address must not contain spaces"),
            ("host", Some("bad user"), None, "User must not contain spaces"),
            ("host", Some(""), None, "User must not be empty"),
        ];
        for &(spec, user, port, expected) in cases {
            let err = resolve_err(spec, user, port, &hosts);
            assert!(err.contains(expected), "spec={spec:?}: expected {expected:?} in {err:?}");
        }
    }

    #[test]
    fn keychain_selection_defaults_and_flags() {
        let default = Cli::try_parse_from(["zack"]).unwrap();
        let selection = default.keychain_selection();
        assert!(selection.keys && selection.hosts && selection.passwords);
        assert!(!selection.settings);

        let only_keys = Cli::try_parse_from(["zack", "--keychain-keys"]).unwrap();
        let selection = only_keys.keychain_selection();
        assert!(selection.keys);
        assert!(!selection.hosts && !selection.passwords && !selection.settings);

        let everything = Cli::try_parse_from([
            "zack",
            "--export-keychain",
            "out.zackkey",
            "--keychain-keys",
            "--keychain-hosts",
            "--keychain-passwords",
            "--keychain-settings",
        ])
        .unwrap();
        assert_eq!(
            everything.export_keychain.as_deref(),
            Some(std::path::Path::new("out.zackkey"))
        );
        assert!(everything.keychain_selection().settings);
    }

    #[test]
    fn list_output_is_tab_separated_with_favorite_marker() {
        let mut out = Vec::new();
        write_hosts(&mut out, &store()).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert_eq!(
            text,
            "* prod-web-1\tdeploy@203.0.113.10:22\tagent\ttheme=dracula\n  homelab\troot@192.168.1.50:22\tkey: ~/.ssh/id_ed25519\ttheme=-\n"
        );

        let mut out = Vec::new();
        write_hosts(&mut out, &HostStore::default()).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert_eq!(
            text,
            "No saved hosts. Run `zack` and press n to add one, or edit hosts.toml.\n"
        );
    }
}
