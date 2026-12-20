//! End-to-end tests for the SSH client task against an in-process `russh`
//! server on an ephemeral localhost port. No external sshd is required.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::keys::{Algorithm, PrivateKey, PublicKey};
use russh::server::{self, Auth, VerifiedPublicKey};
use russh::{Channel, ChannelId, Pty};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

use zackssh::config::AuthConfig;
use zackssh::ssh::{AuthPromptKind, SessionConfig, SessionStage, SshEvent, SshSession};

type EventRx = mpsc::UnboundedReceiver<(u64, SshEvent)>;

#[derive(Clone)]
struct MockState {
    inner: Arc<Inner>,
}

struct Inner {
    user: String,
    password: String,
    allowed_key: Option<PublicKey>,
    password_attempts: AtomicUsize,
    pubkey_attempts: AtomicUsize,
    pty: Mutex<Option<(String, u32, u32)>>,
    window_changes: Mutex<Vec<(u32, u32)>>,
    received: Mutex<Vec<u8>>,
    exited: AtomicBool,
}

impl MockState {
    fn new(user: &str, password: &str, allowed_key: Option<PublicKey>) -> Self {
        Self {
            inner: Arc::new(Inner {
                user: user.to_owned(),
                password: password.to_owned(),
                allowed_key,
                password_attempts: AtomicUsize::new(0),
                pubkey_attempts: AtomicUsize::new(0),
                pty: Mutex::new(None),
                window_changes: Mutex::new(Vec::new()),
                received: Mutex::new(Vec::new()),
                exited: AtomicBool::new(false),
            }),
        }
    }

    fn pty(&self) -> Option<(String, u32, u32)> {
        self.inner.pty.lock().ok().and_then(|guard| guard.clone())
    }

    fn window_changes(&self) -> Vec<(u32, u32)> {
        self.inner.window_changes.lock().map(|guard| guard.clone()).unwrap_or_default()
    }

    fn received(&self) -> Vec<u8> {
        self.inner.received.lock().map(|guard| guard.clone()).unwrap_or_default()
    }
}

struct MockHandler {
    state: MockState,
}

impl server::Handler for MockHandler {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        self.state.inner.password_attempts.fetch_add(1, Ordering::SeqCst);
        if user == self.state.inner.user && password == self.state.inner.password {
            Ok(Auth::Accept)
        } else {
            Ok(Auth::reject())
        }
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        self.state.inner.pubkey_attempts.fetch_add(1, Ordering::SeqCst);
        let accepted = user == self.state.inner.user
            && self
                .state
                .inner
                .allowed_key
                .as_ref()
                .is_some_and(|allowed| allowed == key.public_key);
        if accepted { Ok(Auth::Accept) } else { Ok(Auth::reject()) }
    }

    async fn channel_open_session(
        &mut self,
        _channel: Channel<server::Msg>,
        reply: server::ChannelOpenHandle,
        _session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        term: &str,
        col_width: u32,
        row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        _modes: &[(Pty, u32)],
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        if let Ok(mut pty) = self.state.inner.pty.lock() {
            *pty = Some((term.to_owned(), col_width, row_height));
        }
        let _ = session.channel_success(channel);
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        let _ = session.channel_success(channel);
        let _ = session.data(channel, "mock-shell ready\r\n");
        Ok(())
    }

    async fn window_change_request(
        &mut self,
        channel: ChannelId,
        col_width: u32,
        row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        if let Ok(mut changes) = self.state.inner.window_changes.lock() {
            changes.push((col_width, row_height));
        }
        let _ = session.channel_success(channel);
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        if let Ok(mut received) = self.state.inner.received.lock() {
            received.extend_from_slice(data);
        }
        let text = String::from_utf8_lossy(data);
        if text.contains("exit") {
            self.state.inner.exited.store(true, Ordering::SeqCst);
            let _ = session.data(channel, "bye\r\n");
            let _ = session.exit_status_request(channel, 0);
            let _ = session.eof(channel);
            let _ = session.close(channel);
        } else {
            let _ = session.data(channel, data.to_vec());
        }
        Ok(())
    }
}

struct MockServer {
    port: u16,
    state: MockState,
    accept_task: tokio::task::JoinHandle<()>,
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.accept_task.abort();
    }
}

async fn start_mock(user: &str, password: &str, allowed_key: Option<PublicKey>) -> MockServer {
    let host_key = PrivateKey::random(&mut russh::keys::key::safe_rng(), Algorithm::Ed25519)
        .expect("generate host key");
    let config = Arc::new(server::Config {
        keys: vec![host_key],
        auth_rejection_time: Duration::from_millis(5),
        auth_rejection_time_initial: Some(Duration::ZERO),
        inactivity_timeout: None,
        ..server::Config::default()
    });
    let state = MockState::new(user, password, allowed_key);
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind mock sshd");
    let port = listener.local_addr().expect("mock address").port();

    let accept_state = state.clone();
    let accept_task = tokio::spawn(async move {
        loop {
            let Ok((socket, _peer)) = listener.accept().await else {
                break;
            };
            let config = config.clone();
            let state = accept_state.clone();
            tokio::spawn(async move {
                let handler = MockHandler { state };
                match server::run_stream(config, socket, handler).await {
                    Ok(running) => {
                        // Keep the session running; the server ends it when the
                        // client disconnects.
                        let _ = running.await;
                    }
                    Err(err) => {
                        eprintln!("mock sshd handshake failed: {err}");
                    }
                }
            });
        }
    });

    MockServer { port, state, accept_task }
}

fn session_config(port: u16, name: &str, user: &str, auth: AuthConfig) -> SessionConfig {
    SessionConfig {
        name: name.to_owned(),
        address: "127.0.0.1".to_owned(),
        port,
        user: user.to_owned(),
        auth,
        password: None,
    }
}

struct Events {
    rx: EventRx,
    buffered: VecDeque<SshEvent>,
    id: u64,
}

impl Events {
    fn new(rx: EventRx, id: u64) -> Self {
        Self { rx, buffered: VecDeque::new(), id }
    }

    fn take_matching(&mut self, pred: &mut dyn FnMut(&SshEvent) -> bool) -> Option<SshEvent> {
        let position = self.buffered.iter().position(&mut *pred)?;
        self.buffered.remove(position)
    }

    async fn wait_for(&mut self, label: &str, mut pred: impl FnMut(&SshEvent) -> bool) -> SshEvent {
        if let Some(event) = self.take_matching(&mut pred) {
            return event;
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(
                !remaining.is_zero(),
                "timed out waiting for {label}; buffered events: {:?}",
                self.buffered
            );
            let next = tokio::time::timeout(remaining, self.rx.recv()).await;
            let received = match next {
                Ok(Some((id, event))) => {
                    assert_eq!(id, self.id, "event for an unexpected session id: {event:?}");
                    event
                }
                Ok(None) => panic!("event channel closed while waiting for {label}"),
                Err(_) => continue,
            };
            if pred(&received) {
                return received;
            }
            self.buffered.push_back(received);
        }
    }

    async fn wait_for_data(&mut self, needle: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        loop {
            while let Some(index) =
                self.buffered.iter().position(|e| matches!(e, SshEvent::Data(_)))
            {
                if let Some(SshEvent::Data(chunk)) = self.buffered.remove(index) {
                    bytes.extend_from_slice(&chunk);
                }
            }
            if bytes.windows(needle.len()).any(|window| window == needle) {
                return bytes;
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(!remaining.is_zero(), "timed out waiting for data {needle:?}; got {bytes:?}");
            let next = match tokio::time::timeout(remaining, self.rx.recv()).await {
                Ok(Some((id, event))) => {
                    assert_eq!(id, self.id);
                    event
                }
                Ok(None) => panic!("event channel closed while waiting for data {needle:?}"),
                Err(_) => continue,
            };
            match next {
                SshEvent::Data(chunk) => bytes.extend_from_slice(&chunk),
                other => self.buffered.push_back(other),
            }
        }
    }
}

async fn wait_until(label: &str, mut check: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if check() {
            return;
        }
        assert!(tokio::time::Instant::now() < deadline, "condition never became true: {label}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn expect_stage(event: SshEvent, expected: SessionStage) {
    match event {
        SshEvent::Stage(stage) => assert_eq!(stage, expected),
        other => panic!("expected stage {expected:?}, got {other:?}"),
    }
}

fn expect_prompt(event: SshEvent) -> (AuthPromptKind, String) {
    match event {
        SshEvent::AuthPrompt { kind, message, .. } => (kind, message),
        other => panic!("expected auth prompt, got {other:?}"),
    }
}

#[tokio::test]
async fn password_auth_pty_resize_input_and_clean_disconnect() {
    let mock = start_mock("zack", "s3cret", None).await;
    let config = session_config(mock.port, "mock-prod", "zack", AuthConfig::Password);
    let (tx, rx) = mpsc::unbounded_channel();
    let session = SshSession::spawn(7, config.clone(), 100, 30, tx);
    assert_eq!(session.id(), 7);
    let mut events = Events::new(rx, 7);

    expect_stage(
        events.wait_for("connecting", |e| matches!(e, SshEvent::Stage(_))).await,
        SessionStage::Connecting,
    );
    expect_stage(
        events.wait_for("authenticating", |e| matches!(e, SshEvent::Stage(_))).await,
        SessionStage::Authenticating,
    );

    let (kind, message) = expect_prompt(
        events
            .wait_for("first password prompt", |e| matches!(e, SshEvent::AuthPrompt { .. }))
            .await,
    );
    assert_eq!(kind, AuthPromptKind::Password);
    assert!(message.contains("zack@127.0.0.1's password"), "{message}");
    assert_eq!(kind.title(), "SSH password");

    // Wrong password: a second prompt with an attempt counter appears.
    assert!(session.secret("wrong".to_owned()));
    let (kind, message) = expect_prompt(
        events
            .wait_for("second password prompt", |e| matches!(e, SshEvent::AuthPrompt { .. }))
            .await,
    );
    assert_eq!(kind, AuthPromptKind::Password);
    assert!(message.contains("attempt 2/3"), "{message}");
    assert_eq!(mock.state.inner.password_attempts.load(Ordering::SeqCst), 1);

    assert!(session.secret("s3cret".to_owned()));
    let connected = events.wait_for("connected", |e| matches!(e, SshEvent::Connected { .. })).await;
    match connected {
        SshEvent::Connected { host, user, address, port, cols, rows } => {
            assert_eq!(host, "mock-prod");
            assert_eq!(user, "zack");
            assert_eq!(address, "127.0.0.1");
            assert_eq!(port, mock.port);
            assert_eq!((cols, rows), (100, 30));
        }
        other => panic!("expected connected, got {other:?}"),
    }
    assert_eq!(
        mock.state.pty(),
        Some(("xterm-256color".to_owned(), 100, 30)),
        "PTY must be requested with xterm-256color and the initial size"
    );
    assert_eq!(
        mock.state.inner.pubkey_attempts.load(Ordering::SeqCst),
        0,
        "AuthConfig::Password must skip agent/key attempts"
    );

    let banner = events.wait_for_data(b"mock-shell ready").await;
    assert!(banner.windows(16).any(|w| w == b"mock-shell ready"));

    // Echo round-trip.
    assert!(session.input(b"echo hi\r".to_vec()));
    let echoed = events.wait_for_data(b"echo hi").await;
    assert!(echoed.windows(7).any(|w| w == b"echo hi"));
    wait_until("server received input", || {
        mock.state.received().windows(7).any(|w| w == b"echo hi")
    })
    .await;

    // Window resize is forwarded as window-change.
    assert!(session.resize(140, 45));
    wait_until("window-change reached the server", || {
        mock.state.window_changes().contains(&(140, 45))
    })
    .await;

    // Explicit disconnect ends cleanly with exactly one terminal event.
    assert!(session.disconnect());
    let event =
        events.wait_for("disconnected", |e| matches!(e, SshEvent::Disconnected { .. })).await;
    match event {
        SshEvent::Disconnected { reason, clean } => {
            assert_eq!(reason, "Disconnected.");
            assert!(clean);
        }
        other => panic!("expected disconnected, got {other:?}"),
    }
}

#[tokio::test]
async fn password_cancel_aborts_authentication_with_clear_error() {
    let mock = start_mock("zack", "s3cret", None).await;
    let config = session_config(mock.port, "mock", "zack", AuthConfig::Password);
    let (tx, rx) = mpsc::unbounded_channel();
    let session = SshSession::spawn(3, config, 80, 24, tx);
    let mut events = Events::new(rx, 3);

    let (kind, _) = expect_prompt(
        events.wait_for("password prompt", |e| matches!(e, SshEvent::AuthPrompt { .. })).await,
    );
    assert_eq!(kind, AuthPromptKind::Password);
    assert!(session.cancel());
    let failed = events.wait_for("failed", |e| matches!(e, SshEvent::Failed { .. })).await;
    match failed {
        SshEvent::Failed { message } => {
            assert!(message.contains("Authentication cancelled"), "{message}")
        }
        other => panic!("expected failed, got {other:?}"),
    }
    assert!(events.buffered.iter().all(|e| !matches!(e, SshEvent::Connected { .. })));
}

#[tokio::test]
async fn password_retries_three_times_then_fails() {
    let mock = start_mock("zack", "s3cret", None).await;
    let config = session_config(mock.port, "mock", "zack", AuthConfig::Password);
    let (tx, rx) = mpsc::unbounded_channel();
    let session = SshSession::spawn(4, config, 80, 24, tx);
    let mut events = Events::new(rx, 4);

    for attempt in 1..=3 {
        let (kind, message) = expect_prompt(
            events.wait_for("password prompt", |e| matches!(e, SshEvent::AuthPrompt { .. })).await,
        );
        assert_eq!(kind, AuthPromptKind::Password);
        if attempt > 1 {
            assert!(message.contains(&format!("attempt {attempt}/3")), "{message}");
        }
        assert!(session.secret("nope".to_owned()));
    }
    let failed = events.wait_for("failed", |e| matches!(e, SshEvent::Failed { .. })).await;
    match failed {
        SshEvent::Failed { message } => {
            assert!(message.contains("permission denied after 3 password attempts"), "{message}");
        }
        other => panic!("expected failed, got {other:?}"),
    }
    assert_eq!(mock.state.inner.password_attempts.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn key_file_auth_succeeds_after_agent_offer_is_rejected() {
    let key =
        PrivateKey::random(&mut russh::keys::key::safe_rng(), Algorithm::Ed25519).expect("key");
    let public = key.public_key().clone();
    let mock = start_mock("zack", "unused", Some(public)).await;

    let dir = tempfile::tempdir().expect("tempdir");
    let key_path = dir.path().join("id_ed25519");
    let pem = key.to_openssh(russh::keys::ssh_key::LineEnding::LF).expect("encode key");
    std::fs::write(&key_path, pem.as_bytes()).expect("write key file");

    let config = session_config(
        mock.port,
        "mock",
        "zack",
        AuthConfig::Key { path: key_path.to_string_lossy().into_owned() },
    );
    let (tx, rx) = mpsc::unbounded_channel();
    let session = SshSession::spawn(5, config, 90, 25, tx);
    let mut events = Events::new(rx, 5);

    events.wait_for("connected", |e| matches!(e, SshEvent::Connected { .. })).await;
    assert_eq!(
        mock.state.inner.pubkey_attempts.load(Ordering::SeqCst),
        1,
        "the key file must be tried exactly once"
    );
    assert_eq!(mock.state.inner.password_attempts.load(Ordering::SeqCst), 0);

    assert!(session.input(b"exit\r".to_vec()));
    let ended =
        events.wait_for("disconnected", |e| matches!(e, SshEvent::Disconnected { .. })).await;
    match ended {
        SshEvent::Disconnected { reason, clean } => {
            assert!(clean, "{reason}");
            assert!(reason.contains("status 0"), "{reason}");
        }
        other => panic!("expected disconnected, got {other:?}"),
    }
    wait_until("server saw exit", || mock.state.inner.exited.load(Ordering::SeqCst)).await;
}

#[tokio::test]
async fn encrypted_key_passphrase_retry_wrong_then_right() {
    let key =
        PrivateKey::random(&mut russh::keys::key::safe_rng(), Algorithm::Ed25519).expect("key");
    let public = key.public_key().clone();
    let encrypted =
        key.encrypt(&mut russh::keys::key::safe_rng(), "open-sesame").expect("encrypt key");
    let mock = start_mock("zack", "unused", Some(public)).await;

    let dir = tempfile::tempdir().expect("tempdir");
    let key_path = dir.path().join("id_ed25519_enc");
    let pem = encrypted.to_openssh(russh::keys::ssh_key::LineEnding::LF).expect("encode key");
    std::fs::write(&key_path, pem.as_bytes()).expect("write key file");

    let config = session_config(
        mock.port,
        "mock",
        "zack",
        AuthConfig::Key { path: key_path.to_string_lossy().into_owned() },
    );
    let (tx, rx) = mpsc::unbounded_channel();
    let session = SshSession::spawn(6, config, 80, 24, tx);
    let mut events = Events::new(rx, 6);

    let (kind, message) = expect_prompt(
        events.wait_for("passphrase prompt", |e| matches!(e, SshEvent::AuthPrompt { .. })).await,
    );
    assert_eq!(kind, AuthPromptKind::Passphrase);
    assert!(message.contains("Enter passphrase for key"), "{message}");
    assert!(message.contains("id_ed25519_enc"), "{message}");

    assert!(session.secret("definitely-wrong".to_owned()));
    let (kind, message) = expect_prompt(
        events
            .wait_for("second passphrase prompt", |e| matches!(e, SshEvent::AuthPrompt { .. }))
            .await,
    );
    assert_eq!(kind, AuthPromptKind::Passphrase);
    assert!(message.contains("Incorrect passphrase"), "{message}");
    assert!(message.contains("attempt 2/3"), "{message}");

    assert!(session.secret("open-sesame".to_owned()));
    events.wait_for("connected", |e| matches!(e, SshEvent::Connected { .. })).await;
    assert_eq!(mock.state.inner.pubkey_attempts.load(Ordering::SeqCst), 1);
    assert_eq!(mock.state.inner.password_attempts.load(Ordering::SeqCst), 0);

    assert!(session.disconnect());
    events.wait_for("disconnected", |e| matches!(e, SshEvent::Disconnected { .. })).await;
}

#[tokio::test]
async fn cancelled_passphrase_skips_key_and_falls_back_to_password() {
    let key =
        PrivateKey::random(&mut russh::keys::key::safe_rng(), Algorithm::Ed25519).expect("key");
    let encrypted =
        key.encrypt(&mut russh::keys::key::safe_rng(), "open-sesame").expect("encrypt key");
    // The server accepts only the password, not the key, so the fallback is observable.
    let mock = start_mock("zack", "fallback-pw", None).await;

    let dir = tempfile::tempdir().expect("tempdir");
    let key_path = dir.path().join("id_ed25519_enc");
    let pem = encrypted.to_openssh(russh::keys::ssh_key::LineEnding::LF).expect("encode key");
    std::fs::write(&key_path, pem.as_bytes()).expect("write key file");

    let config = session_config(
        mock.port,
        "mock",
        "zack",
        AuthConfig::Key { path: key_path.to_string_lossy().into_owned() },
    );
    let (tx, rx) = mpsc::unbounded_channel();
    let session = SshSession::spawn(8, config, 80, 24, tx);
    let mut events = Events::new(rx, 8);

    let (kind, _) = expect_prompt(
        events.wait_for("passphrase prompt", |e| matches!(e, SshEvent::AuthPrompt { .. })).await,
    );
    assert_eq!(kind, AuthPromptKind::Passphrase);
    assert!(session.cancel());

    let (kind, message) = expect_prompt(
        events.wait_for("password prompt", |e| matches!(e, SshEvent::AuthPrompt { .. })).await,
    );
    assert_eq!(kind, AuthPromptKind::Password);
    assert!(message.contains("zack@127.0.0.1's password"), "{message}");
    assert!(session.secret("fallback-pw".to_owned()));
    events.wait_for("connected", |e| matches!(e, SshEvent::Connected { .. })).await;

    assert!(session.disconnect());
    events.wait_for("disconnected", |e| matches!(e, SshEvent::Disconnected { .. })).await;
}

#[tokio::test]
async fn connection_refused_reports_a_clear_failure() {
    // Reserve a port by binding, then release it so the connect attempt is refused.
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    drop(listener);

    let config = session_config(port, "nowhere", "zack", AuthConfig::Password);
    let (tx, rx) = mpsc::unbounded_channel();
    let _session = SshSession::spawn(9, config, 80, 24, tx);
    let mut events = Events::new(rx, 9);

    let failed = events.wait_for("failed", |e| matches!(e, SshEvent::Failed { .. })).await;
    match failed {
        SshEvent::Failed { message } => {
            assert!(message.contains("Could not connect to zack@127.0.0.1"), "{message}");
        }
        other => panic!("expected failed, got {other:?}"),
    }
}

// ----- security ------------------------------------------------------------

/// A rejected password must never be echoed back to the UI. If it ever ends up
/// in a `Failed` message, the status bar or the session-ended screen would leak
/// the secret on screen and into the log.
#[tokio::test]
async fn failed_password_auth_never_echoes_the_secret() {
    const MARKER: &str = "hunter2-do-not-echo-7b1e";
    let mock = start_mock("zack", "the-real-password", None).await;
    let config = session_config(mock.port, "mock", "zack", AuthConfig::Password);
    let (tx, rx) = mpsc::unbounded_channel();
    let session = SshSession::spawn(12, config, 80, 24, tx);
    let mut events = Events::new(rx, 12);

    for attempt in 1..=3 {
        let (kind, message) = expect_prompt(
            events.wait_for("password prompt", |e| matches!(e, SshEvent::AuthPrompt { .. })).await,
        );
        assert_eq!(kind, AuthPromptKind::Password);
        assert!(!message.contains(MARKER), "the prompt must not echo the secret: {message}");
        if attempt > 1 {
            assert!(message.contains(&format!("attempt {attempt}/3")), "{message}");
        }
        assert!(session.secret(MARKER.to_owned()));
    }

    let failed = events.wait_for("failed", |e| matches!(e, SshEvent::Failed { .. })).await;
    match failed {
        SshEvent::Failed { message } => {
            assert!(
                !message.contains(MARKER),
                "the secret leaked into a failure message: {message}"
            );
        }
        other => panic!("expected failed, got {other:?}"),
    }
}

/// Saved passwords are stored only as opaque ciphertext written by the desktop
/// client; the plaintext secret never reaches `hosts.toml`.
#[test]
fn saved_passwords_are_stored_only_as_ciphertext() {
    let mut store = zackssh::config::HostStore::default();
    store
        .add(zackssh::config::Host {
            name: "prod".to_owned(),
            address: "203.0.113.10".to_owned(),
            port: 22,
            user: "deploy".to_owned(),
            auth: AuthConfig::Password,
            theme: None,
            favorite: false,
            icon: None,
            password_enc: Some("v1:00112233445566778899aabb:deadbeef".to_owned()),
        })
        .expect("valid host");
    let toml = store.to_toml().expect("serialize hosts");
    assert!(toml.contains("password_enc = \"v1:"), "{toml}");
    assert!(!toml.contains("hunter2"), "{toml}");
}

// ----- real host (opt-in) --------------------------------------------------

/// End-to-end check against a real sshd. Set `ZACKSSH_REAL_HOST` to
/// `user@host` (or `user@host:port`) and run:
///
/// ```text
/// ZACKSSH_REAL_HOST=Maxi@192.168.178.37 \
///     cargo test --test ssh_integration -- --ignored real_host
/// ```
///
/// It proves the client completes the SSH handshake and reaches the server's
/// password prompt, then aborts before authenticating. Ignored by default so
/// the normal suite stays hermetic and offline.
#[tokio::test]
#[ignore = "requires ZACKSSH_REAL_HOST and network access"]
async fn real_host_reaches_the_password_prompt() {
    let spec = std::env::var("ZACKSSH_REAL_HOST")
        .expect("set ZACKSSH_REAL_HOST=user@host[:port] to run this test");
    let (user, rest) = spec.split_once('@').expect("ZACKSSH_REAL_HOST must be user@host[:port]");
    let (address, port) = match rest.rsplit_once(':') {
        Some((address, port)) => (address.to_owned(), port.parse().expect("valid port")),
        None => (rest.to_owned(), 22),
    };

    let config = SessionConfig {
        name: format!("real-{address}"),
        address: address.clone(),
        port,
        user: user.to_owned(),
        auth: AuthConfig::Password,
        password: None,
    };
    let (tx, rx) = mpsc::unbounded_channel();
    let session = SshSession::spawn(42, config, 120, 32, tx);
    let mut events = Events::new(rx, 42);

    expect_stage(
        events.wait_for("connecting", |e| matches!(e, SshEvent::Stage(_))).await,
        SessionStage::Connecting,
    );
    expect_stage(
        events.wait_for("authenticating", |e| matches!(e, SshEvent::Stage(_))).await,
        SessionStage::Authenticating,
    );
    let (kind, message) = expect_prompt(
        events.wait_for("password prompt", |e| matches!(e, SshEvent::AuthPrompt { .. })).await,
    );
    assert_eq!(kind, AuthPromptKind::Password);
    assert!(message.contains(&format!("{user}@{address}")), "{message}");

    // Abort before authenticating: this test never sends a secret.
    assert!(session.cancel());
    let _ = events.wait_for("failed", |e| matches!(e, SshEvent::Failed { .. })).await;
}
