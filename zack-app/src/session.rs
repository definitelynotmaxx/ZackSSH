//! SSH session management for the desktop app.
//!
//! [`Bridge`] owns a tokio runtime and forwards [`SshEvent`]s from every
//! session task to the UI thread, waking egui with a repaint request. The UI
//! never blocks on network I/O: it drains events once per frame and talks to a
//! session only through its [`SshSession`] handle.

use std::io;

use eframe::egui;
use tokio::runtime::Runtime;
use tokio::sync::mpsc;
use zackssh::ssh::{AuthPromptKind, SessionConfig, SessionStage, SshEvent, SshSession};
use zackssh::term::TerminalEmulator;

use crate::terminal::TerminalState;

/// A pending request for a secret (password or key passphrase).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthPrompt {
    pub kind: AuthPromptKind,
    pub message: String,
}

/// Where a session is in its lifecycle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionState {
    /// Still connecting or authenticating.
    Connecting,
    /// Waiting for the user to type a secret.
    Awaiting(AuthPrompt),
    /// The remote shell is ready.
    Connected,
    /// The session ended (cleanly or not).
    Ended { reason: String, clean: bool },
}

/// One SSH session as the UI sees it.
pub struct AppSession {
    pub id: u64,
    pub name: String,
    pub endpoint: String,
    /// The configuration this session was opened with, kept for reconnecting.
    pub config: SessionConfig,
    /// Per-host theme override captured when the session was opened.
    pub theme: Option<String>,
    pub handle: SshSession,
    pub emulator: TerminalEmulator,
    /// Persistent terminal UI state: selection, search and live font size.
    pub terminal: TerminalState,
    pub stage: SessionStage,
    pub state: SessionState,
    /// The PTY size currently requested, as `(columns, rows)`.
    pub size: (u16, u16),
    /// Wall-clock seconds since app start, used for the connecting spinner.
    pub since: f64,
}

impl AppSession {
    pub fn new(
        id: u64,
        config: &SessionConfig,
        cols: u16,
        rows: u16,
        since: f64,
        handle: SshSession,
    ) -> Self {
        Self {
            id,
            name: config.name.clone(),
            endpoint: config.endpoint(),
            config: config.clone(),
            theme: None,
            handle,
            emulator: TerminalEmulator::new(rows, cols),
            terminal: TerminalState::new(0.0),
            stage: SessionStage::Connecting,
            state: SessionState::Connecting,
            size: (cols, rows),
            since,
        }
    }

    /// Whether the session is still connecting or authenticating.
    pub fn is_pending(&self) -> bool {
        matches!(self.state, SessionState::Connecting | SessionState::Awaiting(_))
    }

    /// Apply an event emitted by this session's task.
    pub fn apply(&mut self, event: SshEvent) {
        match event {
            SshEvent::Stage(stage) => self.stage = stage,
            SshEvent::Connected { .. } => self.state = SessionState::Connected,
            SshEvent::Data(bytes) => self.emulator.process(&bytes),
            SshEvent::AuthPrompt { kind, message, .. } => {
                self.state = SessionState::Awaiting(AuthPrompt { kind, message });
            }
            SshEvent::Disconnected { reason, clean } => {
                self.state = SessionState::Ended { reason, clean };
            }
            SshEvent::Failed { message } => {
                self.state = SessionState::Ended { reason: message, clean: false };
            }
        }
    }
}

/// Owns the tokio runtime and pumps session events to the UI.
pub struct Bridge {
    runtime: Runtime,
    events: mpsc::UnboundedReceiver<(u64, SshEvent)>,
    sink: mpsc::UnboundedSender<(u64, SshEvent)>,
}

impl Bridge {
    /// Start the runtime and the forwarding task that wakes `ctx` on new events.
    pub fn new(ctx: &egui::Context) -> io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
        let (sink, mut raw) = mpsc::unbounded_channel::<(u64, SshEvent)>();
        let (ready_tx, events) = mpsc::unbounded_channel::<(u64, SshEvent)>();
        let wake = ctx.clone();
        runtime.spawn(async move {
            while let Some(event) = raw.recv().await {
                if ready_tx.send(event).is_err() {
                    break;
                }
                wake.request_repaint();
            }
        });
        Ok(Self { runtime, events, sink })
    }

    /// Spawn a session task for `config`.
    pub fn spawn(&self, id: u64, config: &SessionConfig, cols: u16, rows: u16) -> SshSession {
        // `SshSession::spawn` uses `tokio::spawn`, so the calling thread must be
        // inside the runtime context.
        let _guard = self.runtime.handle().enter();
        SshSession::spawn(id, config.clone(), cols, rows, self.sink.clone())
    }

    /// Pop the next pending event, if any.
    pub fn try_recv(&mut self) -> Option<(u64, SshEvent)> {
        self.events.try_recv().ok()
    }
}
