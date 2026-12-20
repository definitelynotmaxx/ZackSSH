//! SSH connection, authentication chain and PTY session.
//!
//! [`SshSession`] spawns a tokio task that owns the `russh` client handle, the
//! authenticated session channel and all network I/O. The UI talks to it only
//! through [`SessionCommand`]s (sent over an unbounded channel) and receives
//! [`SshEvent`]s on another channel, so no SSH work ever blocks the event
//! loop.

pub mod session;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use russh::client::{self, Handle};
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::AgentClient;
use russh::keys::{PrivateKeyWithHashAlg, PublicKeyOrCertificate, check_known_hosts_path};
use russh::{ChannelMsg, Disconnect};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use crate::config::AuthConfig;
use crate::config::hosts::Host;

/// How long a TCP connect + SSH handshake may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// How long the server may take to accept the session channel, PTY or shell.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// How many passphrase / password prompts are offered before giving up on a
/// method.
const MAX_PASSPHRASE_ATTEMPTS: usize = 3;
const MAX_PASSWORD_ATTEMPTS: usize = 3;
/// The PTY type requested from the server.
pub const TERM_TYPE: &str = "xterm-256color";

/// Everything needed to open one session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionConfig {
    /// Display name (saved host name or a host:port string for ad-hoc hosts).
    pub name: String,
    pub address: String,
    pub port: u16,
    pub user: String,
    pub auth: AuthConfig,
    /// Saved password (decrypted from the host entry before connecting).
    /// Tried before prompting the user.
    pub password: Option<String>,
}

impl SessionConfig {
    /// Build a session config from a saved host.
    pub fn from_host(host: &Host) -> Self {
        Self {
            name: host.name.clone(),
            address: host.address.clone(),
            port: host.port,
            user: host.user.clone(),
            auth: host.auth.clone(),
            password: None,
        }
    }

    /// `user@address:port`, used in status messages and prompts.
    pub fn endpoint(&self) -> String {
        format!("{}@{}:{}", self.user, self.address, self.port)
    }
}

/// What the session task is currently doing. Shown in the status bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionStage {
    Connecting,
    Authenticating,
    OpeningSession,
}

impl SessionStage {
    pub fn label(self) -> &'static str {
        match self {
            Self::Connecting => "connecting",
            Self::Authenticating => "authenticating",
            Self::OpeningSession => "opening shell",
        }
    }
}

/// Which secret a prompt is asking for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthPromptKind {
    Passphrase,
    Password,
}

impl AuthPromptKind {
    pub fn title(self) -> &'static str {
        match self {
            Self::Passphrase => "SSH key passphrase",
            Self::Password => "SSH password",
        }
    }
}

/// Events emitted by a session task. Every event is tagged with the session
/// id by the sender so the UI can ignore stale sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SshEvent {
    /// The session task entered a new setup stage.
    Stage(SessionStage),
    /// Authentication succeeded and the remote shell is ready.
    Connected { host: String, user: String, address: String, port: u16, cols: u16, rows: u16 },
    /// Output bytes from the remote PTY (stdout, stderr and control sequences).
    Data(Vec<u8>),
    /// The session needs a secret from the user. Reply with
    /// [`SessionCommand::Secret`] or [`SessionCommand::Cancel`].
    AuthPrompt { kind: AuthPromptKind, host: String, user: String, message: String },
    /// The session ended after having been connected.
    Disconnected { reason: String, clean: bool },
    /// The session could not be established.
    Failed { message: String },
}

/// Commands sent from the UI to a session task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionCommand {
    /// Bytes to type into the remote PTY.
    Input(Vec<u8>),
    /// Tell the remote PTY about a new window size.
    Resize { cols: u16, rows: u16 },
    /// Answer the pending [`SshEvent::AuthPrompt`].
    Secret(String),
    /// Dismiss the pending auth prompt. Passphrase prompts skip that key;
    /// password prompts abort authentication.
    Cancel,
    /// Close the session cleanly.
    Disconnect,
}

/// A handle to a running session task.
#[derive(Debug, Clone)]
pub struct SshSession {
    id: u64,
    commands: mpsc::UnboundedSender<SessionCommand>,
}

impl SshSession {
    /// Spawn a session task for `config` at the given initial PTY size.
    /// Events are delivered as `(session_id, event)` pairs.
    pub fn spawn(
        id: u64,
        config: SessionConfig,
        cols: u16,
        rows: u16,
        events: mpsc::UnboundedSender<(u64, SshEvent)>,
    ) -> Self {
        let (commands, command_rx) = mpsc::unbounded_channel();
        tokio::spawn(run_session(id, config, cols, rows, command_rx, events));
        Self { id, commands }
    }

    /// The id this session tags its events with.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Send a command. Returns `false` if the session task has ended.
    pub fn send(&self, command: SessionCommand) -> bool {
        self.commands.send(command).is_ok()
    }

    /// Send raw input bytes.
    pub fn input(&self, bytes: Vec<u8>) -> bool {
        self.send(SessionCommand::Input(bytes))
    }

    /// Resize the remote PTY.
    pub fn resize(&self, cols: u16, rows: u16) -> bool {
        self.send(SessionCommand::Resize { cols, rows })
    }

    /// Answer an auth prompt with a secret.
    pub fn secret(&self, secret: String) -> bool {
        self.send(SessionCommand::Secret(secret))
    }

    /// Dismiss an auth prompt.
    pub fn cancel(&self) -> bool {
        self.send(SessionCommand::Cancel)
    }

    /// Ask the session to disconnect.
    pub fn disconnect(&self) -> bool {
        self.send(SessionCommand::Disconnect)
    }
}

/// A session handle detached from any network task, for application tests.
#[cfg(test)]
pub(crate) fn test_pair(id: u64) -> (SshSession, mpsc::UnboundedReceiver<SessionCommand>) {
    let (commands, receiver) = mpsc::unbounded_channel();
    (SshSession { id, commands }, receiver)
}

/// Host key verification failures and other handler-side errors.
#[derive(Debug, Error)]
pub enum ClientHandlerError {
    #[error(
        "host key for {host}:{port} does not match the entry at line {line} of known_hosts; refusing to connect. If the server key was rotated legitimately, update ~/.ssh/known_hosts."
    )]
    HostKeyChanged { host: String, port: u16, line: usize },
    #[error("could not verify the host key for {host}:{port} against {path}: {source}")]
    KnownHosts {
        host: String,
        port: u16,
        path: PathBuf,
        #[source]
        source: russh::keys::Error,
    },
    #[error(transparent)]
    Ssh(#[from] russh::Error),
}

/// `russh` client handler implementing Trust-On-First-Use host key checking
/// against the user's `~/.ssh/known_hosts` (read-only; unknown keys are
/// accepted with a warning, changed keys are rejected).
pub struct ClientHandler {
    host: String,
    port: u16,
    known_hosts: Option<PathBuf>,
}

impl ClientHandler {
    pub fn new(host: impl Into<String>, port: u16, known_hosts: Option<PathBuf>) -> Self {
        Self { host: host.into(), port, known_hosts }
    }
}

impl client::Handler for ClientHandler {
    type Error = ClientHandlerError;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let key = server_public_key.public_key();
        let Some(path) = &self.known_hosts else {
            warn!(host = %self.host, port = self.port, "no home directory for known_hosts; accepting server key without verification (TOFU)");
            return Ok(true);
        };

        match check_known_hosts_path(&self.host, self.port, &key, path) {
            Ok(true) => Ok(true),
            Ok(false) => {
                warn!(
                    host = %self.host,
                    port = self.port,
                    fingerprint = %key.fingerprint(russh::keys::HashAlg::Sha256),
                    "unknown server key (not in known_hosts); accepting on first use (TOFU)"
                );
                Ok(true)
            }
            Err(russh::keys::Error::KeyChanged { line }) => {
                Err(ClientHandlerError::HostKeyChanged {
                    host: self.host.clone(),
                    port: self.port,
                    line,
                })
            }
            Err(source) => Err(ClientHandlerError::KnownHosts {
                host: self.host.clone(),
                port: self.port,
                path: path.clone(),
                source,
            }),
        }
    }
}

type EventSender = mpsc::UnboundedSender<(u64, SshEvent)>;

fn emit(events: &EventSender, id: u64, event: SshEvent) {
    if events.send((id, event)).is_err() {
        debug!(session = id, "UI event receiver closed; dropping session event");
    }
}

fn known_hosts_file() -> Option<PathBuf> {
    dirs::home_dir().map(|home| home.join(".ssh").join("known_hosts"))
}

fn default_identity_path(file_name: &str) -> Option<PathBuf> {
    dirs::home_dir().map(|home| home.join(".ssh").join(file_name))
}

/// Expand a leading `~` in a key path.
pub fn expand_tilde(path: &str) -> PathBuf {
    if path == "~" {
        return dirs::home_dir().unwrap_or_else(|| PathBuf::from(path));
    }
    for prefix in ["~/", "~\\"] {
        if let Some(rest) = path.strip_prefix(prefix) {
            return match dirs::home_dir() {
                Some(home) => home.join(rest),
                None => PathBuf::from(path),
            };
        }
    }
    PathBuf::from(path)
}

/// The ordered authentication attempts for a configured auth method.
#[derive(Debug, Clone, PartialEq, Eq)]
enum AuthMethod {
    Agent,
    Key(PathBuf),
    Password,
}

fn auth_plan(auth: &AuthConfig) -> Vec<AuthMethod> {
    match auth {
        AuthConfig::Agent => {
            let mut plan = vec![AuthMethod::Agent];
            for name in ["id_ed25519", "id_ecdsa", "id_rsa"] {
                if let Some(path) = default_identity_path(name) {
                    plan.push(AuthMethod::Key(path));
                }
            }
            plan.push(AuthMethod::Password);
            plan
        }
        AuthConfig::Key { path } => {
            vec![AuthMethod::Agent, AuthMethod::Key(expand_tilde(path)), AuthMethod::Password]
        }
        AuthConfig::Password => vec![AuthMethod::Password],
    }
}

enum SecretOutcome {
    Secret(String),
    Cancelled,
    Disconnected,
}

async fn wait_for_secret(commands: &mut mpsc::UnboundedReceiver<SessionCommand>) -> SecretOutcome {
    loop {
        match commands.recv().await {
            Some(SessionCommand::Secret(secret)) => return SecretOutcome::Secret(secret),
            Some(SessionCommand::Cancel) => return SecretOutcome::Cancelled,
            Some(SessionCommand::Disconnect) | None => return SecretOutcome::Disconnected,
            Some(SessionCommand::Input(_) | SessionCommand::Resize { .. }) => {}
        }
    }
}

enum AuthOutcome {
    Authenticated,
    Cancelled(String),
    Disconnected,
}

/// Connect, authenticate, request a PTY and shell, then pump data until the
/// session ends. Always emits exactly one terminal event (`Failed` or
/// `Disconnected`) before returning.
async fn run_session(
    id: u64,
    config: SessionConfig,
    cols: u16,
    rows: u16,
    mut commands: mpsc::UnboundedReceiver<SessionCommand>,
    events: EventSender,
) {
    let endpoint = config.endpoint();
    emit(&events, id, SshEvent::Stage(SessionStage::Connecting));
    info!(session = id, host = %config.name, endpoint = %endpoint, "connecting");

    let handler = ClientHandler::new(config.address.clone(), config.port, known_hosts_file());
    let client_config = Arc::new(client::Config {
        inactivity_timeout: None,
        keepalive_interval: Some(Duration::from_secs(30)),
        keepalive_max: 3,
        ..client::Config::default()
    });

    let connect_result = tokio::time::timeout(
        CONNECT_TIMEOUT,
        client::connect(client_config, (config.address.as_str(), config.port), handler),
    )
    .await;

    let mut handle: Handle<ClientHandler> = match connect_result {
        Ok(Ok(handle)) => handle,
        Ok(Err(err)) => {
            let message = format!("Could not connect to {endpoint}: {err}");
            warn!(session = id, error = %err, "connection failed");
            emit(&events, id, SshEvent::Failed { message });
            return;
        }
        Err(_) => {
            let message = format!(
                "Connection to {endpoint} timed out after {} seconds.",
                CONNECT_TIMEOUT.as_secs()
            );
            warn!(session = id, "connection timed out");
            emit(&events, id, SshEvent::Failed { message });
            return;
        }
    };

    emit(&events, id, SshEvent::Stage(SessionStage::Authenticating));
    match authenticate(&mut handle, &config, &mut commands, &events, id, &endpoint).await {
        Ok(AuthOutcome::Authenticated) => {}
        Ok(AuthOutcome::Cancelled(message)) => {
            let _ = handle.disconnect(Disconnect::ByApplication, "", "en").await;
            emit(&events, id, SshEvent::Failed { message });
            return;
        }
        Ok(AuthOutcome::Disconnected) => {
            let _ = handle.disconnect(Disconnect::ByApplication, "", "en").await;
            emit(
                &events,
                id,
                SshEvent::Disconnected { reason: "Disconnected.".to_owned(), clean: true },
            );
            return;
        }
        Err(message) => {
            let _ = handle.disconnect(Disconnect::ByApplication, "", "en").await;
            warn!(session = id, error = %message, "authentication failed");
            emit(&events, id, SshEvent::Failed { message });
            return;
        }
    }
    info!(session = id, endpoint = %endpoint, "authenticated");

    emit(&events, id, SshEvent::Stage(SessionStage::OpeningSession));
    let mut channel =
        match tokio::time::timeout(REQUEST_TIMEOUT, handle.channel_open_session()).await {
            Ok(Ok(channel)) => channel,
            Ok(Err(err)) => {
                let _ = handle.disconnect(Disconnect::ByApplication, "", "en").await;
                emit(
                    &events,
                    id,
                    SshEvent::Failed {
                        message: format!("Could not open a session channel on {endpoint}: {err}"),
                    },
                );
                return;
            }
            Err(_) => {
                let _ = handle.disconnect(Disconnect::ByApplication, "", "en").await;
                emit(
                    &events,
                    id,
                    SshEvent::Failed {
                        message: format!("Timed out opening a session channel on {endpoint}."),
                    },
                );
                return;
            }
        };

    let setup = async {
        channel
            .request_pty(true, TERM_TYPE, u32::from(cols), u32::from(rows), 0, 0, &[])
            .await
            .map_err(|err| format!("Could not request a PTY: {err}"))?;
        wait_for_success(&mut channel, "PTY request", id, &events).await?;
        channel
            .request_shell(true)
            .await
            .map_err(|err| format!("Could not request a remote shell: {err}"))?;
        wait_for_success(&mut channel, "shell request", id, &events).await?;
        Ok::<(), String>(())
    }
    .await;

    if let Err(message) = setup {
        let _ = handle.disconnect(Disconnect::ByApplication, "", "en").await;
        emit(&events, id, SshEvent::Failed { message });
        return;
    }

    info!(session = id, cols, rows, "remote shell ready");
    emit(
        &events,
        id,
        SshEvent::Connected {
            host: config.name.clone(),
            user: config.user.clone(),
            address: config.address.clone(),
            port: config.port,
            cols,
            rows,
        },
    );

    let (mut read_half, write_half) = channel.split();
    let mut exit_status: Option<u32> = None;
    let mut saw_eof = false;
    let end: SessionEnd;

    loop {
        tokio::select! {
            command = commands.recv() => {
                match command {
                    None => {
                        end = SessionEnd::clean("Detached from session.");
                        break;
                    }
                    Some(SessionCommand::Input(bytes)) => {
                        if let Err(err) = write_half.data_bytes(bytes).await {
                            end = SessionEnd::unclean(format!("Connection lost while sending input: {err}"));
                            break;
                        }
                    }
                    Some(SessionCommand::Resize { cols, rows }) => {
                        if let Err(err) = write_half.window_change(u32::from(cols), u32::from(rows), 0, 0).await {
                            warn!(session = id, error = %err, "failed to send window-change");
                        }
                    }
                    Some(SessionCommand::Disconnect) => {
                        let _ = write_half.eof().await;
                        let _ = write_half.close().await;
                        end = SessionEnd::clean("Disconnected.");
                        break;
                    }
                    Some(SessionCommand::Secret(_) | SessionCommand::Cancel) => {
                        debug!(session = id, "ignoring auth command after authentication");
                    }
                }
            }
            message = read_half.wait() => {
                match message {
                    Some(ChannelMsg::Data { data }) => {
                        emit(&events, id, SshEvent::Data(data.to_vec()));
                    }
                    Some(ChannelMsg::ExtendedData { data, .. }) => {
                        emit(&events, id, SshEvent::Data(data.to_vec()));
                    }
                    Some(ChannelMsg::ExitStatus { exit_status: code }) => {
                        exit_status = Some(code);
                    }
                    Some(ChannelMsg::ExitSignal { signal_name, error_message, .. }) => {
                        let detail = if error_message.is_empty() {
                            format!("{signal_name:?}")
                        } else {
                            format!("{signal_name:?}: {error_message}")
                        };
                        end = SessionEnd::unclean(format!("Remote shell terminated by signal {detail}."));
                        break;
                    }
                    Some(ChannelMsg::Eof) => {
                        saw_eof = true;
                    }
                    Some(ChannelMsg::Close) | None => {
                        end = match exit_status {
                            Some(0) => SessionEnd::clean("Remote shell exited with status 0."),
                            Some(code) => SessionEnd::unclean(format!("Remote shell exited with status {code}.")),
                            None if saw_eof => SessionEnd::clean("Remote shell closed the session."),
                            None => SessionEnd::unclean("Connection closed by remote host."),
                        };
                        break;
                    }
                    Some(_) => {}
                }
            }
        }
    }

    let _ = handle.disconnect(Disconnect::ByApplication, "", "en").await;
    info!(session = id, clean = end.clean, reason = %end.reason, "session ended");
    emit(&events, id, SshEvent::Disconnected { reason: end.reason, clean: end.clean });
}

struct SessionEnd {
    reason: String,
    clean: bool,
}

impl SessionEnd {
    fn clean(reason: impl Into<String>) -> Self {
        Self { reason: reason.into(), clean: true }
    }

    fn unclean(reason: impl Into<String>) -> Self {
        Self { reason: reason.into(), clean: false }
    }
}

async fn wait_for_success(
    channel: &mut russh::Channel<client::Msg>,
    what: &str,
    id: u64,
    events: &EventSender,
) -> Result<(), String> {
    loop {
        match tokio::time::timeout(REQUEST_TIMEOUT, channel.wait()).await {
            Err(_) => {
                return Err(format!(
                    "Timed out after {} seconds waiting for the server to accept the {what}.",
                    REQUEST_TIMEOUT.as_secs()
                ));
            }
            Ok(Some(ChannelMsg::Success)) => return Ok(()),
            Ok(Some(ChannelMsg::Failure)) => return Err(format!("The server refused the {what}.")),
            Ok(Some(ChannelMsg::Data { data })) => emit(events, id, SshEvent::Data(data.to_vec())),
            Ok(Some(ChannelMsg::ExtendedData { data, .. })) => {
                emit(events, id, SshEvent::Data(data.to_vec()));
            }
            Ok(Some(ChannelMsg::Close)) | Ok(None) => {
                return Err(format!("The server closed the channel while waiting for the {what}."));
            }
            Ok(Some(_)) => {}
        }
    }
}

async fn authenticate(
    handle: &mut Handle<ClientHandler>,
    config: &SessionConfig,
    commands: &mut mpsc::UnboundedReceiver<SessionCommand>,
    events: &EventSender,
    id: u64,
    endpoint: &str,
) -> Result<AuthOutcome, String> {
    let user = config.user.as_str();
    let mut attempted: Vec<String> = Vec::new();

    for method in auth_plan(&config.auth) {
        match method {
            AuthMethod::Agent => {
                attempted.push("ssh-agent".to_owned());
                match try_agent(handle, user).await {
                    Ok(true) => {
                        info!(session = id, "authenticated via ssh-agent");
                        return Ok(AuthOutcome::Authenticated);
                    }
                    Ok(false) => debug!(session = id, "ssh-agent offered no accepted identity"),
                    Err(err) => {
                        debug!(session = id, error = %err, "ssh-agent unavailable or failed")
                    }
                }
            }
            AuthMethod::Key(path) => {
                let label = format!("key {}", path.display());
                attempted.push(label);
                match try_key(handle, config, &path, commands, events, id, endpoint).await? {
                    KeyOutcome::Accepted => {
                        info!(session = id, path = %path.display(), "authenticated with key");
                        return Ok(AuthOutcome::Authenticated);
                    }
                    KeyOutcome::Rejected => {
                        debug!(session = id, path = %path.display(), "key was not accepted")
                    }
                    KeyOutcome::Skipped => {}
                    KeyOutcome::Disconnected => return Ok(AuthOutcome::Disconnected),
                }
            }
            AuthMethod::Password => {
                attempted.push("password".to_owned());
                match try_password(handle, config, commands, events, id, endpoint).await? {
                    PasswordOutcome::Accepted => {
                        info!(session = id, "authenticated with password");
                        return Ok(AuthOutcome::Authenticated);
                    }
                    PasswordOutcome::Cancelled => {
                        return Ok(AuthOutcome::Cancelled("Authentication cancelled.".to_owned()));
                    }
                    PasswordOutcome::Disconnected => return Ok(AuthOutcome::Disconnected),
                }
            }
        }
    }

    Err(format!("Authentication failed for {endpoint}: tried {}.", attempted.join(", ")))
}

enum KeyOutcome {
    Accepted,
    /// The key loaded fine but the server rejected it (or the agent-less
    /// protocol failed); move on to the next method.
    Rejected,
    /// The key is unusable (missing, unreadable, or the user dismissed the
    /// passphrase prompt); move on to the next method.
    Skipped,
    Disconnected,
}

enum PasswordOutcome {
    Accepted,
    Cancelled,
    Disconnected,
}

async fn try_key(
    handle: &mut Handle<ClientHandler>,
    config: &SessionConfig,
    path: &std::path::Path,
    commands: &mut mpsc::UnboundedReceiver<SessionCommand>,
    events: &EventSender,
    id: u64,
    endpoint: &str,
) -> Result<KeyOutcome, String> {
    let key = match russh::keys::load_secret_key(path, None) {
        Ok(key) => key,
        Err(russh::keys::Error::KeyIsEncrypted) => {
            let mut loaded = None;
            for attempt in 1..=MAX_PASSPHRASE_ATTEMPTS {
                let message = if attempt == 1 {
                    format!("Enter passphrase for key {}:", path.display())
                } else {
                    format!(
                        "Incorrect passphrase for key {} (attempt {attempt}/{MAX_PASSPHRASE_ATTEMPTS}):",
                        path.display()
                    )
                };
                emit(
                    events,
                    id,
                    SshEvent::AuthPrompt {
                        kind: AuthPromptKind::Passphrase,
                        host: config.name.clone(),
                        user: config.user.clone(),
                        message,
                    },
                );
                match wait_for_secret(commands).await {
                    SecretOutcome::Secret(secret) => {
                        match russh::keys::load_secret_key(path, Some(&secret)) {
                            Ok(key) => {
                                loaded = Some(key);
                                break;
                            }
                            Err(err) => {
                                debug!(session = id, error = %err, "passphrase did not decrypt key");
                            }
                        }
                    }
                    SecretOutcome::Cancelled => {
                        debug!(session = id, "passphrase prompt cancelled; skipping key");
                        return Ok(KeyOutcome::Skipped);
                    }
                    SecretOutcome::Disconnected => return Ok(KeyOutcome::Disconnected),
                }
            }
            match loaded {
                Some(key) => key,
                None => {
                    warn!(session = id, path = %path.display(), "could not decrypt key after {MAX_PASSPHRASE_ATTEMPTS} attempts; skipping");
                    return Ok(KeyOutcome::Skipped);
                }
            }
        }
        Err(err) => {
            debug!(session = id, path = %path.display(), error = %err, "key not usable; skipping");
            return Ok(KeyOutcome::Skipped);
        }
    };

    let rsa_hash = handle
        .best_supported_rsa_hash()
        .await
        .map_err(|err| format!("SSH error while authenticating to {endpoint}: {err}"))?
        .flatten();
    let key = PrivateKeyWithHashAlg::new(Arc::new(key), rsa_hash);
    match handle.authenticate_publickey(config.user.clone(), key).await {
        Ok(result) if result.success() => Ok(KeyOutcome::Accepted),
        Ok(_) => Ok(KeyOutcome::Rejected),
        Err(err) => Err(format!("SSH error while authenticating to {endpoint}: {err}")),
    }
}

async fn try_password(
    handle: &mut Handle<ClientHandler>,
    config: &SessionConfig,
    commands: &mut mpsc::UnboundedReceiver<SessionCommand>,
    events: &EventSender,
    id: u64,
    endpoint: &str,
) -> Result<PasswordOutcome, String> {
    if let Some(saved) = config.password.as_deref().filter(|password| !password.is_empty()) {
        match handle.authenticate_password(config.user.clone(), saved).await {
            Ok(result) if result.success() => {
                info!(session = id, "authenticated with saved password");
                return Ok(PasswordOutcome::Accepted);
            }
            Ok(_) => debug!(session = id, "saved password rejected"),
            Err(err) => {
                return Err(format!("SSH error while authenticating to {endpoint}: {err}"));
            }
        }
    }

    for attempt in 1..=MAX_PASSWORD_ATTEMPTS {
        let peer = format!("{}@{}", config.user, config.address);
        let message = if attempt == 1 {
            format!("{peer}'s password:")
        } else {
            format!(
                "Permission denied. {peer}'s password (attempt {attempt}/{MAX_PASSWORD_ATTEMPTS}):"
            )
        };
        emit(
            events,
            id,
            SshEvent::AuthPrompt {
                kind: AuthPromptKind::Password,
                host: config.name.clone(),
                user: config.user.clone(),
                message,
            },
        );
        match wait_for_secret(commands).await {
            SecretOutcome::Secret(password) => {
                match handle.authenticate_password(config.user.clone(), password).await {
                    Ok(result) if result.success() => return Ok(PasswordOutcome::Accepted),
                    Ok(_) => debug!(session = id, attempt, "password rejected"),
                    Err(err) => {
                        return Err(format!("SSH error while authenticating to {endpoint}: {err}"));
                    }
                }
            }
            SecretOutcome::Cancelled => return Ok(PasswordOutcome::Cancelled),
            SecretOutcome::Disconnected => return Ok(PasswordOutcome::Disconnected),
        }
    }
    Err(format!(
        "Authentication failed for {endpoint}: permission denied after {MAX_PASSWORD_ATTEMPTS} password attempts."
    ))
}

#[cfg(unix)]
async fn try_agent(handle: &mut Handle<ClientHandler>, user: &str) -> Result<bool, String> {
    let client = AgentClient::connect_env()
        .await
        .map_err(|err| format!("ssh-agent not available ({err})"))?;
    agent_authenticate(client, handle, user).await
}

#[cfg(windows)]
async fn try_agent(handle: &mut Handle<ClientHandler>, user: &str) -> Result<bool, String> {
    const OPENSSH_AGENT_PIPE: &str = r"\\.\pipe\openssh-ssh-agent";
    match AgentClient::connect_named_pipe(OPENSSH_AGENT_PIPE).await {
        Ok(client) => agent_authenticate(client, handle, user).await,
        Err(pipe_err) => match AgentClient::connect_pageant().await {
            Ok(client) => agent_authenticate(client, handle, user).await,
            Err(pageant_err) => Err(format!(
                "ssh-agent not available (OpenSSH agent pipe: {pipe_err}; Pageant: {pageant_err})"
            )),
        },
    }
}

#[cfg(not(any(unix, windows)))]
async fn try_agent(_handle: &mut Handle<ClientHandler>, _user: &str) -> Result<bool, String> {
    Err("ssh-agent is not supported on this platform".to_owned())
}

async fn agent_authenticate<S>(
    mut client: AgentClient<S>,
    handle: &mut Handle<ClientHandler>,
    user: &str,
) -> Result<bool, String>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    let identities = client
        .request_identities()
        .await
        .map_err(|err| format!("could not list ssh-agent identities: {err}"))?;
    if identities.is_empty() {
        return Ok(false);
    }
    let rsa_hash = handle
        .best_supported_rsa_hash()
        .await
        .map_err(|err| format!("SSH error while querying RSA hash support: {err}"))?
        .flatten();

    for identity in &identities {
        let result = match identity {
            AgentIdentity::PublicKey { key, .. } => handle
                .authenticate_publickey_with(user, key.clone(), rsa_hash, &mut client)
                .await
                .map(|r| r.success()),
            AgentIdentity::Certificate { certificate, .. } => handle
                .authenticate_certificate_with(user, certificate.clone(), rsa_hash, &mut client)
                .await
                .map(|r| r.success()),
        };
        match result {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(err) => debug!(error = %err, "ssh-agent identity failed; trying next"),
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_plan_follows_the_documented_chain() {
        let agent = auth_plan(&AuthConfig::Agent);
        assert_eq!(agent.first(), Some(&AuthMethod::Agent));
        assert_eq!(agent.last(), Some(&AuthMethod::Password));
        assert!(agent.iter().filter(|m| matches!(m, AuthMethod::Key(_))).count() <= 3);

        let key = auth_plan(&AuthConfig::Key { path: "~/.ssh/my_key".into() });
        assert_eq!(key.len(), 3);
        assert_eq!(key[0], AuthMethod::Agent);
        match &key[1] {
            AuthMethod::Key(path) => assert!(path.ends_with(".ssh/my_key"), "{path:?}"),
            other => panic!("expected key method, got {other:?}"),
        }
        assert_eq!(key[2], AuthMethod::Password);

        assert_eq!(auth_plan(&AuthConfig::Password), vec![AuthMethod::Password]);
    }

    #[test]
    fn tilde_expansion_handles_plain_absolute_and_home_paths() {
        let plain = expand_tilde("keys/id_ed25519");
        assert_eq!(plain, PathBuf::from("keys/id_ed25519"));
        let absolute = expand_tilde("/tmp/key");
        assert_eq!(absolute, PathBuf::from("/tmp/key"));
        if let Some(home) = dirs::home_dir() {
            assert_eq!(expand_tilde("~"), home);
            assert_eq!(expand_tilde("~/.ssh/id_ed25519"), home.join(".ssh/id_ed25519"));
            assert_eq!(expand_tilde("~\\.ssh\\id_ed25519"), home.join(".ssh\\id_ed25519"));
        }
    }

    #[tokio::test]
    async fn handler_accepts_unknown_host_key_on_first_use() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("known_hosts");
        let mut public = russh::keys::PrivateKey::random(
            &mut russh::keys::key::safe_rng(),
            russh::keys::Algorithm::Ed25519,
        )
        .expect("key")
        .public_key()
        .clone();
        public.set_comment("");
        let key = PublicKeyOrCertificate::PublicKey { key: public, hash_alg: None };
        let mut handler = ClientHandler::new("example.test", 22, Some(path));
        assert!(client::Handler::check_server_key(&mut handler, &key).await.expect("TOFU"));
    }

    #[tokio::test]
    async fn handler_rejects_a_changed_host_key() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("known_hosts");
        let mut rng = russh::keys::key::safe_rng();
        let recorded = russh::keys::PrivateKey::random(&mut rng, russh::keys::Algorithm::Ed25519)
            .expect("key")
            .public_key()
            .clone();
        let other = russh::keys::PrivateKey::random(&mut rng, russh::keys::Algorithm::Ed25519)
            .expect("key")
            .public_key()
            .clone();
        // known_hosts line format: host keytype base64-key
        let line = format!("example.test {}", recorded.to_openssh().expect("openssh key"));
        std::fs::write(&path, line).expect("write known_hosts");

        let key = PublicKeyOrCertificate::PublicKey { key: other, hash_alg: None };
        let mut handler = ClientHandler::new("example.test", 22, Some(path));
        let err = client::Handler::check_server_key(&mut handler, &key)
            .await
            .expect_err("changed key must be rejected");
        assert!(matches!(err, ClientHandlerError::HostKeyChanged { line: 1, .. }), "{err:?}");
        assert!(err.to_string().contains("does not match"), "{err}");
    }
}
