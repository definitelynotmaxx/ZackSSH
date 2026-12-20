//! Application state and the decoupled event loop core.
//!
//! [`App`] owns everything the UI renders and turns input events (key
//! presses, pastes, resizes) and session events ([`SshEvent`]) into state
//! changes. It never blocks: the SSH session task communicates through the
//! event sender given to [`App::new`], and input is fed in by the caller.
//!
//! Key handling in the terminal view follows a fixed order: hotkey macros
//! first (they may swallow or override any chord), then built-in application
//! shortcuts, then scrollback snap-to-live, and finally xterm key encoding
//! forwarded to the remote shell.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use tokio::sync::mpsc;
use tracing::{debug, warn};
use uuid::Uuid;

use crate::action::Action;
use crate::config::{AuthConfig, ConfigPaths, Host, HostStore, Settings, Theme, ThemeStore};
use crate::macros::{MacroEngine, app_shortcut, encode_key};
use crate::ssh::{AuthPromptKind, SessionConfig, SessionStage, SshEvent, SshSession};
use crate::term::TerminalEmulator;

#[cfg(test)]
use crate::ssh::SessionCommand;

/// How long transient status-bar messages stay visible.
pub const STATUS_TTL: Duration = Duration::from_secs(4);

/// Key path suggested when a host is switched to key authentication.
pub const DEFAULT_KEY_PATH: &str = "~/.ssh/id_ed25519";

/// Severity of a transient status-bar message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageKind {
    Info,
    Success,
    Warning,
    Error,
}

/// A transient message shown in the footer / status bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusMessage {
    pub text: String,
    pub kind: MessageKind,
    pub expires_at: Instant,
}

impl StatusMessage {
    /// Whether the message should still be shown at `now`.
    pub fn visible_at(&self, now: Instant) -> bool {
        now < self.expires_at
    }
}

/// Which top-level view is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    HostList,
    Terminal,
}

/// Focusable fields of the host editor, in tab order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditField {
    Name,
    Address,
    Port,
    User,
    Auth,
    KeyPath,
    Theme,
    Favorite,
}

impl EditField {
    const ALL: [Self; 8] = [
        Self::Name,
        Self::Address,
        Self::Port,
        Self::User,
        Self::Auth,
        Self::KeyPath,
        Self::Theme,
        Self::Favorite,
    ];

    /// Label shown in the editor.
    pub fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Address => "Address",
            Self::Port => "Port",
            Self::User => "User",
            Self::Auth => "Auth",
            Self::KeyPath => "Key path",
            Self::Theme => "Theme",
            Self::Favorite => "Favorite",
        }
    }

    /// Whether the field accepts typed text (and shows a text caret).
    pub fn is_text(self) -> bool {
        !matches!(self, Self::Auth | Self::Favorite)
    }
}

/// In-progress host form state for the add/edit dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostEditState {
    /// `Some(name)` when editing an existing host (rename target), `None` for
    /// a new host.
    pub original_name: Option<String>,
    /// Stable identity of the host (preserved across edits).
    pub id: Uuid,
    pub name: String,
    pub address: String,
    pub port: String,
    pub user: String,
    pub auth: AuthConfig,
    pub theme: String,
    pub favorite: bool,
    /// Icon carried through an edit so the CLI never drops a value set by the
    /// desktop client.
    pub icon: Option<String>,
    /// Encrypted password carried through an edit so the CLI never drops a
    /// secret saved by the desktop client.
    pub password_enc: Option<String>,
    /// Stable identity of the saved password.
    pub password_id: Option<Uuid>,
    /// Managed key reference carried through an edit.
    pub key_id: Option<Uuid>,
    /// Optional jump host reference carried through an edit.
    pub jump_host_id: Option<Uuid>,
    pub field: EditField,
    pub error: Option<String>,
}

impl HostEditState {
    /// An empty form for `n` (new host).
    pub fn new_host() -> Self {
        Self {
            original_name: None,
            id: Uuid::new_v4(),
            name: String::new(),
            address: String::new(),
            port: "22".to_owned(),
            user: String::new(),
            auth: AuthConfig::Agent,
            theme: String::new(),
            favorite: false,
            icon: None,
            password_enc: None,
            password_id: None,
            key_id: None,
            jump_host_id: None,
            field: EditField::Name,
            error: None,
        }
    }

    /// A form pre-filled from an existing host (`e`).
    pub fn from_host(host: &Host) -> Self {
        Self {
            original_name: Some(host.name.clone()),
            id: host.id,
            name: host.name.clone(),
            address: host.address.clone(),
            port: host.port.to_string(),
            user: host.user.clone(),
            auth: host.auth.clone(),
            theme: host.theme.clone().unwrap_or_default(),
            favorite: host.favorite,
            icon: host.icon.clone(),
            password_enc: host.password_enc.clone(),
            password_id: host.password_id,
            key_id: host.key_id,
            jump_host_id: host.jump_host_id,
            field: EditField::Name,
            error: None,
        }
    }

    /// Dialog title.
    pub fn title(&self) -> &'static str {
        if self.original_name.is_some() { "Edit host" } else { "New host" }
    }

    /// Fields currently visible, in tab order. `Key path` only appears for
    /// key authentication.
    pub fn fields(&self) -> Vec<EditField> {
        EditField::ALL
            .into_iter()
            .filter(|field| {
                *field != EditField::KeyPath || matches!(self.auth, AuthConfig::Key { .. })
            })
            .collect()
    }

    /// Build and validate a [`Host`] from the current form values.
    pub fn build_host(&self) -> Result<Host, String> {
        let port: u16 = match self.port.trim().parse() {
            Ok(port) => port,
            Err(_) => return Err("Port must be a number between 1 and 65535.".to_owned()),
        };
        let auth = match &self.auth {
            AuthConfig::Key { path } => AuthConfig::Key { path: path.trim().to_owned() },
            other => other.clone(),
        };
        let theme = self.theme.trim();
        let password_enc =
            if matches!(auth, AuthConfig::Password) { self.password_enc.clone() } else { None };
        let host = Host {
            id: self.id,
            name: self.name.trim().to_owned(),
            address: self.address.trim().to_owned(),
            port,
            user: self.user.trim().to_owned(),
            auth,
            theme: (!theme.is_empty()).then(|| theme.to_owned()),
            favorite: self.favorite,
            icon: self.icon.clone(),
            password_enc,
            password_id: self.password_id,
            key_id: self.key_id,
            jump_host_id: self.jump_host_id,
        };
        host.validate()?;
        Ok(host)
    }

    fn focus_next(&mut self, forward: bool) {
        let fields = self.fields();
        if fields.is_empty() {
            return;
        }
        let next = match fields.iter().position(|field| *field == self.field) {
            Some(index) if forward => (index + 1) % fields.len(),
            Some(index) => (index + fields.len() - 1) % fields.len(),
            None if forward => 0,
            None => fields.len() - 1,
        };
        if let Some(field) = fields.get(next) {
            self.field = *field;
        }
    }

    fn cycle_auth(&mut self, forward: bool) {
        self.auth = match (&self.auth, forward) {
            (AuthConfig::Agent, true) | (AuthConfig::Password, false) => {
                AuthConfig::Key { path: DEFAULT_KEY_PATH.to_owned() }
            }
            (AuthConfig::Key { .. }, true) | (AuthConfig::Agent, false) => AuthConfig::Password,
            (AuthConfig::Password, true) | (AuthConfig::Key { .. }, false) => AuthConfig::Agent,
        };
        // The `Key path` row disappears when leaving key auth; move focus to
        // the Auth row instead of leaving it on a hidden field.
        if self.field == EditField::KeyPath && !matches!(self.auth, AuthConfig::Key { .. }) {
            self.field = EditField::Auth;
        }
        self.error = None;
    }
}

/// State for the auth prompt overlay (passphrase or password).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthPromptState {
    pub kind: AuthPromptKind,
    pub host: String,
    pub user: String,
    pub message: String,
    pub input: String,
}

/// State for the dialog shown after a session ended or failed to connect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionEndedState {
    pub title: &'static str,
    pub message: String,
    pub endpoint: String,
    pub clean: bool,
    pub config: SessionConfig,
    pub host_theme: Option<String>,
}

/// The modal overlay currently covering the base view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Overlay {
    Help,
    HostEdit(HostEditState),
    ConfirmDelete { name: String },
    AuthPrompt(AuthPromptState),
    SessionEnded(SessionEndedState),
}

/// The terminal view for the active (or most recent) session.
pub struct TerminalView {
    pub config: SessionConfig,
    pub host_theme: Option<String>,
    pub cols: u16,
    pub rows: u16,
    pub emulator: TerminalEmulator,
    pub stage: SessionStage,
    pub connected: bool,
}

impl TerminalView {
    fn new(config: SessionConfig, host_theme: Option<String>, cols: u16, rows: u16) -> Self {
        let cols = cols.max(1);
        let rows = rows.max(1);
        Self {
            config,
            host_theme,
            cols,
            rows,
            emulator: TerminalEmulator::new(rows, cols),
            stage: SessionStage::Connecting,
            connected: false,
        }
    }
}

/// Everything [`App::new`] needs to start (grouped to keep the signature
/// small).
pub struct AppData {
    pub paths: ConfigPaths,
    pub hosts: HostStore,
    pub macros: MacroEngine,
    pub themes: ThemeStore,
    pub settings: Settings,
}

/// The whole application state.
pub struct App {
    // File context (private: tests in this module inspect `paths` directly).
    paths: ConfigPaths,
    /// Saved hosts (UI reads).
    pub(crate) hosts: HostStore,
    /// Compiled hotkey macros (UI reads labels).
    pub(crate) macros: MacroEngine,
    /// All available themes (UI resolves names).
    pub(crate) themes: ThemeStore,
    /// Global settings; `settings.theme` is the persisted global theme.
    pub(crate) settings: Settings,

    events_tx: mpsc::UnboundedSender<(u64, SshEvent)>,
    /// Active top-level view.
    pub(crate) mode: Mode,
    /// Modal overlay, if any.
    pub(crate) overlay: Option<Overlay>,
    /// Terminal view for the active or most recent session.
    pub(crate) terminal: Option<TerminalView>,
    /// Handle of the live session task, if any.
    pub(crate) session: Option<SshSession>,
    active_session_id: Option<u64>,
    next_session_id: u64,

    /// Current host-list search query.
    pub(crate) host_query: String,
    /// Whether typed characters go into the search query.
    pub(crate) search_focus: bool,
    /// Selected index into the filtered host list.
    pub(crate) host_selection: usize,
    /// First visible row of the filtered host list.
    pub(crate) host_offset: usize,

    message: Option<StatusMessage>,
    cols: u16,
    rows: u16,
    /// Theme chosen with Alt+T during the current terminal session; takes
    /// precedence over the host's theme override.
    session_theme_override: Option<String>,

    quit: bool,

    #[cfg(test)]
    test_sessions_enabled: bool,
    #[cfg(test)]
    test_session_commands: Option<mpsc::UnboundedReceiver<SessionCommand>>,
}

impl App {
    /// Build the application state. `cols` and `rows` are the full terminal
    /// size (the terminal view reserves the last row for the status bar).
    pub fn new(
        data: AppData,
        events_tx: mpsc::UnboundedSender<(u64, SshEvent)>,
        cols: u16,
        rows: u16,
    ) -> Self {
        let AppData { paths, hosts, macros, themes, settings } = data;
        if !themes.contains(&settings.theme) {
            warn!(theme = %settings.theme, "configured global theme is unknown; using the default theme");
        }
        Self {
            paths,
            hosts,
            macros,
            themes,
            settings,
            events_tx,
            mode: Mode::HostList,
            overlay: None,
            terminal: None,
            session: None,
            active_session_id: None,
            next_session_id: 1,
            host_query: String::new(),
            search_focus: false,
            host_selection: 0,
            host_offset: 0,
            message: None,
            cols: cols.max(1),
            rows: rows.max(1),
            session_theme_override: None,
            quit: false,
            #[cfg(test)]
            test_sessions_enabled: false,
            #[cfg(test)]
            test_session_commands: None,
        }
    }

    /// Whether the main loop should exit.
    pub fn should_quit(&self) -> bool {
        self.quit
    }

    /// Current top-level view.
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Id of the theme the active view resolves to: session override > host
    /// theme > global setting > built-in default.
    pub fn theme_id(&self) -> &str {
        match self.mode {
            Mode::HostList => self.settings.theme.as_str(),
            Mode::Terminal => self
                .terminal
                .as_ref()
                .and_then(|view| {
                    self.session_theme_override.as_deref().or(view.host_theme.as_deref())
                })
                .unwrap_or(self.settings.theme.as_str()),
        }
    }

    /// The resolved theme for the active view.
    pub fn theme(&self) -> &Theme {
        self.themes.resolve(Some(self.theme_id()))
    }

    /// Show a transient status message for [`STATUS_TTL`].
    pub fn set_status(&mut self, kind: MessageKind, text: impl Into<String>) {
        self.set_status_at(kind, text, Instant::now());
    }

    fn set_status_at(&mut self, kind: MessageKind, text: impl Into<String>, now: Instant) {
        self.message =
            Some(StatusMessage { text: text.into(), kind, expires_at: now + STATUS_TTL });
    }

    /// The currently visible message, if any.
    pub fn visible_message(&self) -> Option<&StatusMessage> {
        self.visible_message_at(Instant::now())
    }

    fn visible_message_at(&self, now: Instant) -> Option<&StatusMessage> {
        self.message.as_ref().filter(|message| message.visible_at(now))
    }

    /// Drop the transient message once it has expired. Called on a timer.
    pub fn expire_status(&mut self) {
        self.expire_status_at(Instant::now());
    }

    fn expire_status_at(&mut self, now: Instant) {
        if self.message.as_ref().is_some_and(|message| !message.visible_at(now)) {
            self.message = None;
        }
    }

    /// Report non-fatal theme loading problems (bad custom theme files).
    pub fn note_theme_warnings(&mut self, warnings: &[String]) {
        let Some(first) = warnings.first() else {
            return;
        };
        let text = if warnings.len() == 1 {
            first.clone()
        } else {
            format!("{first} (+{} more theme warnings)", warnings.len() - 1)
        };
        self.set_status(MessageKind::Warning, text);
    }

    /// Connect to `host`, replacing any current session and switching to the
    /// terminal view.
    pub fn connect_host(&mut self, host: &Host) {
        if let Some(theme) = &host.theme
            && !self.themes.contains(theme)
        {
            warn!(host = %host.name, theme = %theme, "host theme override is unknown; using the global theme");
        }
        let config = SessionConfig::from_host(host);
        self.spawn_session(config, host.theme.clone());
    }

    fn spawn_session(&mut self, config: SessionConfig, host_theme: Option<String>) {
        if let Some(previous) = self.session.take() {
            let _ = previous.disconnect();
        }
        let id = self.next_session_id;
        self.next_session_id = self.next_session_id.checked_add(1).unwrap_or(1);
        let (cols, rows) = crate::ui::layout::terminal_viewport(self.cols, self.rows);

        #[cfg(test)]
        let session = if self.test_sessions_enabled {
            let (session, commands) = crate::ssh::test_pair(id);
            self.test_session_commands = Some(commands);
            session
        } else {
            SshSession::spawn(id, config.clone(), cols, rows, self.events_tx.clone())
        };
        #[cfg(not(test))]
        let session = SshSession::spawn(id, config.clone(), cols, rows, self.events_tx.clone());

        self.active_session_id = Some(id);
        self.session = Some(session);
        self.mode = Mode::Terminal;
        self.overlay = None;
        self.session_theme_override = None;
        let endpoint = config.endpoint();
        self.terminal = Some(TerminalView::new(config, host_theme, cols, rows));
        self.set_status(MessageKind::Info, format!("Connecting to {endpoint}…"));
    }

    /// Drop the current session (if any) and show the host list.
    fn show_hosts(&mut self) {
        let previous_name = self.terminal.as_ref().map(|view| view.config.name.clone());
        if let Some(session) = self.session.take() {
            let _ = session.disconnect();
        }
        // Clearing the id first makes any events still in flight from the old
        // session (including its final `Disconnected`) get ignored.
        self.active_session_id = None;
        self.mode = Mode::HostList;
        self.overlay = None;
        self.terminal = None;
        self.session_theme_override = None;
        self.host_query.clear();
        self.search_focus = false;
        self.host_selection = 0;
        self.host_offset = 0;
        if let Some(name) = previous_name {
            self.reposition_selection_on(&name);
        }
    }

    /// Apply a session event. Events from sessions that are no longer active
    /// are ignored.
    pub fn handle_session_event(&mut self, id: u64, event: SshEvent) {
        if self.active_session_id != Some(id) {
            debug!(session = id, "ignoring event from an inactive session");
            return;
        }
        match event {
            SshEvent::Stage(stage) => {
                if let Some(view) = self.terminal.as_mut() {
                    view.stage = stage;
                }
            }
            SshEvent::Connected { .. } => {
                if let Some(view) = self.terminal.as_mut() {
                    view.connected = true;
                }
                let endpoint =
                    self.terminal.as_ref().map(|view| view.config.endpoint()).unwrap_or_default();
                self.set_status(MessageKind::Success, format!("Connected to {endpoint}."));
            }
            SshEvent::Data(bytes) => {
                if let Some(view) = self.terminal.as_mut() {
                    view.emulator.process(&bytes);
                }
            }
            SshEvent::AuthPrompt { kind, host, user, message } => {
                self.overlay = Some(Overlay::AuthPrompt(AuthPromptState {
                    kind,
                    host,
                    user,
                    message,
                    input: String::new(),
                }));
            }
            SshEvent::Disconnected { reason, clean } => {
                self.finish_session("Session ended", reason, clean);
            }
            SshEvent::Failed { message } => {
                self.finish_session("Connection failed", message, false);
            }
        }
    }

    fn finish_session(&mut self, title: &'static str, message: String, clean: bool) {
        self.session = None;
        self.active_session_id = None;
        if let Some(view) = self.terminal.as_mut() {
            view.connected = false;
        }
        let kind = if clean { MessageKind::Success } else { MessageKind::Error };
        self.set_status(kind, message.clone());
        let Some(view) = self.terminal.as_ref() else {
            return;
        };
        let state = SessionEndedState {
            title,
            message,
            endpoint: view.config.endpoint(),
            clean,
            config: view.config.clone(),
            host_theme: view.host_theme.clone(),
        };
        self.overlay = Some(Overlay::SessionEnded(state));
    }

    /// Handle a crossterm key event.
    pub fn handle_key(&mut self, event: KeyEvent) {
        if !matches!(event.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
            return;
        }
        match self.mode {
            Mode::HostList => self.handle_host_list_key(event),
            Mode::Terminal => self.handle_terminal_key(event),
        }
    }

    /// Handle pasted text (bracketed paste).
    pub fn handle_paste(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        match self.mode {
            Mode::HostList => {
                if let Some(Overlay::HostEdit(edit)) = self.overlay.as_mut() {
                    for ch in text.chars() {
                        if !ch.is_control() {
                            push_edit_char(edit, ch);
                        }
                    }
                } else if self.overlay.is_none() && self.search_focus {
                    let before = self.host_query.len();
                    self.host_query.extend(text.chars().filter(|ch| !ch.is_control()));
                    if self.host_query.len() != before {
                        self.host_selection = 0;
                        self.host_offset = 0;
                        self.clamp_selection();
                    }
                }
                // Other host-list overlays ignore pastes.
            }
            Mode::Terminal => {
                if let Some(Overlay::AuthPrompt(prompt)) = self.overlay.as_mut() {
                    prompt.input.extend(
                        text.chars().filter(|ch| !ch.is_control() && *ch != '\n' && *ch != '\r'),
                    );
                } else if self.overlay.is_none() {
                    if let Some(view) = self.terminal.as_mut() {
                        view.emulator.scroll_to_bottom();
                    }
                    self.send_input(text.into_bytes());
                }
            }
        }
    }

    /// Handle a terminal resize.
    pub fn handle_resize(&mut self, cols: u16, rows: u16) {
        let cols = cols.max(1);
        let rows = rows.max(1);
        if cols == self.cols && rows == self.rows {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        let (term_cols, term_rows) = crate::ui::layout::terminal_viewport(cols, rows);
        if let Some(view) = self.terminal.as_mut() {
            view.cols = term_cols;
            view.rows = term_rows;
            view.emulator.resize(term_rows, term_cols);
        }
        if let Some(session) = &self.session {
            let _ = session.resize(term_cols, term_rows);
        }
    }

    /// Draw the full UI into `frame`.
    pub fn draw(&mut self, frame: &mut ratatui::Frame<'_>) {
        crate::ui::draw(frame, self);
    }

    // ----- actions ---------------------------------------------------------

    fn apply_action(&mut self, action: Action) {
        match action {
            Action::Send { text, newline } => self.action_send(text, newline),
            Action::Quit => self.quit = true,
            Action::ShowHosts => self.show_hosts(),
            Action::CycleTheme => self.cycle_theme(),
            Action::ScrollPageUp => {
                if let Some(view) = self.terminal.as_mut() {
                    view.emulator.scroll_page_up();
                }
            }
            Action::ScrollPageDown => {
                if let Some(view) = self.terminal.as_mut() {
                    view.emulator.scroll_page_down();
                }
            }
            Action::ScrollTop => {
                if let Some(view) = self.terminal.as_mut() {
                    view.emulator.scroll_to_top();
                }
            }
            Action::ScrollBottom => {
                if let Some(view) = self.terminal.as_mut() {
                    view.emulator.scroll_to_bottom();
                }
            }
        }
    }

    fn is_connected(&self) -> bool {
        self.session.is_some() && self.terminal.as_ref().is_some_and(|view| view.connected)
    }

    fn action_send(&mut self, text: String, newline: bool) {
        if !self.is_connected() {
            self.set_status(MessageKind::Warning, "Not connected.");
            return;
        }
        let mut bytes = text.into_bytes();
        if newline {
            bytes.push(b'\r');
        }
        self.send_input(bytes);
    }

    fn send_input(&mut self, bytes: Vec<u8>) {
        if bytes.is_empty() || !self.is_connected() {
            return;
        }
        let sent = self.session.as_ref().is_some_and(|session| session.input(bytes));
        if !sent {
            self.set_status(MessageKind::Warning, "Could not send input: the session has ended.");
        }
    }

    fn cycle_theme(&mut self) {
        let current = self.theme().id.clone();
        let next = self.themes.next_id(&current);
        let label = self.themes.resolve(Some(&next)).name.clone();
        self.settings.theme = next.clone();
        if self.mode == Mode::Terminal {
            self.session_theme_override = Some(next);
        }
        match self.settings.save(&self.paths.settings_file()) {
            Ok(()) => self.set_status(MessageKind::Info, format!("Theme: {label}")),
            Err(err) => {
                warn!(error = %err, "could not persist theme selection");
                self.set_status(MessageKind::Error, format!("Theme: {label} (not saved: {err})"));
            }
        }
    }

    // ----- host list -------------------------------------------------------

    fn handle_host_list_key(&mut self, event: KeyEvent) {
        if self.overlay.is_some() {
            self.handle_host_overlay_key(event);
            return;
        }
        // Built-in shortcuts (Alt+Q quit, Alt+C host list, Alt+T theme) work
        // from the host list, including while the search box has focus.
        if let Some(action) = app_shortcut(&event) {
            self.apply_action(action);
            return;
        }
        if is_ctrl_char(&event, 'c') {
            self.quit = true;
            return;
        }
        if self.search_focus {
            self.handle_search_key(event);
        } else {
            self.handle_host_base_key(event);
        }
    }

    fn handle_search_key(&mut self, event: KeyEvent) {
        match event.code {
            KeyCode::Enter => self.search_focus = false,
            KeyCode::Esc => {
                self.host_query.clear();
                self.search_focus = false;
                self.host_selection = 0;
                self.host_offset = 0;
            }
            KeyCode::Up => self.select_prev(),
            KeyCode::Down => self.select_next(),
            KeyCode::PageUp => self.select_page(false),
            KeyCode::PageDown => self.select_page(true),
            KeyCode::Home => self.select_first(),
            KeyCode::End => self.select_last(),
            KeyCode::Backspace
                if !event.modifiers.intersects(KeyModifiers::ALT | KeyModifiers::SUPER) =>
            {
                if self.host_query.pop().is_some() {
                    self.host_selection = 0;
                    self.host_offset = 0;
                    self.clamp_selection();
                }
            }
            KeyCode::Char('u') if event.modifiers.contains(KeyModifiers::CONTROL) => {
                self.host_query.clear();
                self.host_selection = 0;
                self.host_offset = 0;
            }
            KeyCode::Char(c) if is_text_input(&event) => {
                self.host_query.push(c);
                self.host_selection = 0;
                self.host_offset = 0;
                self.clamp_selection();
            }
            _ => {}
        }
    }

    fn handle_host_base_key(&mut self, event: KeyEvent) {
        match event.code {
            KeyCode::Up => self.select_prev(),
            KeyCode::Down => self.select_next(),
            KeyCode::PageUp => self.select_page(false),
            KeyCode::PageDown => self.select_page(true),
            KeyCode::Home => self.select_first(),
            KeyCode::End => self.select_last(),
            KeyCode::Enter => {
                if let Some(host) = self.selected_host().cloned() {
                    self.connect_host(&host);
                }
            }
            KeyCode::Esc => {
                if !self.host_query.is_empty() {
                    self.host_query.clear();
                    self.host_selection = 0;
                    self.host_offset = 0;
                }
            }
            KeyCode::Char(c) if is_text_input(&event) => match c.to_ascii_lowercase() {
                'n' => self.overlay = Some(Overlay::HostEdit(HostEditState::new_host())),
                'e' => self.start_edit_selected(),
                'd' => self.start_delete_selected(),
                'f' => self.toggle_selected_favorite(),
                '/' => self.search_focus = true,
                '?' => self.overlay = Some(Overlay::Help),
                'q' => self.quit = true,
                _ => {}
            },
            _ => {}
        }
    }

    /// Host indices after applying the current search query (favorites first).
    pub(crate) fn filtered_hosts(&self) -> Vec<usize> {
        self.hosts.search(&self.host_query)
    }

    fn selected_host(&self) -> Option<&Host> {
        let indices = self.filtered_hosts();
        let index = *indices.get(self.host_selection)?;
        self.hosts.hosts().get(index)
    }

    fn clamp_selection(&mut self) {
        let count = self.filtered_hosts().len();
        if count == 0 {
            self.host_selection = 0;
            self.host_offset = 0;
            return;
        }
        self.host_selection = self.host_selection.min(count - 1);
        self.host_offset = self.host_offset.min(self.host_selection);
    }

    fn reposition_selection_on(&mut self, name: &str) {
        let position = self
            .filtered_hosts()
            .into_iter()
            .position(|index| self.hosts.hosts().get(index).is_some_and(|host| host.name == name));
        if let Some(position) = position {
            self.host_selection = position;
            self.host_offset = self.host_offset.min(position);
        } else {
            self.clamp_selection();
        }
    }

    fn select_next(&mut self) {
        let count = self.filtered_hosts().len();
        if count > 0 {
            self.host_selection = (self.host_selection + 1).min(count - 1);
        }
    }

    fn select_prev(&mut self) {
        self.host_selection = self.host_selection.saturating_sub(1);
    }

    fn host_page(&self) -> usize {
        usize::from(self.rows.saturating_sub(4)).max(1)
    }

    fn select_page(&mut self, down: bool) {
        let count = self.filtered_hosts().len();
        if count == 0 {
            self.host_selection = 0;
            return;
        }
        let page = self.host_page();
        self.host_selection = if down {
            self.host_selection.saturating_add(page).min(count - 1)
        } else {
            self.host_selection.saturating_sub(page)
        };
    }

    fn select_first(&mut self) {
        self.host_selection = 0;
    }

    fn select_last(&mut self) {
        let count = self.filtered_hosts().len();
        self.host_selection = count.saturating_sub(1);
    }

    fn start_edit_selected(&mut self) {
        let Some(host) = self.selected_host().cloned() else {
            self.set_status(MessageKind::Info, "Select a host to edit.");
            return;
        };
        self.overlay = Some(Overlay::HostEdit(HostEditState::from_host(&host)));
    }

    fn start_delete_selected(&mut self) {
        let Some(name) = self.selected_host().map(|host| host.name.clone()) else {
            self.set_status(MessageKind::Info, "Select a host to delete.");
            return;
        };
        self.overlay = Some(Overlay::ConfirmDelete { name });
    }

    fn toggle_selected_favorite(&mut self) {
        let Some(name) = self.selected_host().map(|host| host.name.clone()) else {
            self.set_status(MessageKind::Info, "Select a host to favorite.");
            return;
        };
        let mut next = self.hosts.clone();
        let Some(favorite) = next.toggle_favorite(&name) else {
            return;
        };
        match next.save(&self.paths.hosts_file()) {
            Ok(()) => {
                self.hosts = next;
                self.reposition_selection_on(&name);
                let verb = if favorite { "Added" } else { "Removed" };
                let preposition = if favorite { "to" } else { "from" };
                self.set_status(
                    MessageKind::Success,
                    format!("{verb} {name} {preposition} favorites."),
                );
            }
            Err(err) => self.set_status(MessageKind::Error, format!("Could not save hosts: {err}")),
        }
    }

    fn handle_host_overlay_key(&mut self, event: KeyEvent) {
        if is_alt_char(&event, 'q') || is_ctrl_char(&event, 'c') {
            self.quit = true;
            return;
        }
        if is_alt_char(&event, 'c') {
            self.show_hosts();
            return;
        }
        match self.overlay.take() {
            Some(Overlay::Help) => {
                if !help_closes(&event) {
                    self.overlay = Some(Overlay::Help);
                }
            }
            Some(Overlay::HostEdit(mut edit)) => match self.handle_edit_key(event, &mut edit) {
                EditOutcome::Stay => self.overlay = Some(Overlay::HostEdit(edit)),
                EditOutcome::Cancel | EditOutcome::Committed => {}
            },
            Some(Overlay::ConfirmDelete { name }) => match event.code {
                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter
                    if is_text_input(&event) =>
                {
                    self.delete_host(&name);
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {}
                _ => self.overlay = Some(Overlay::ConfirmDelete { name }),
            },
            // Terminal-only overlays never live in host-list mode.
            other => self.overlay = other,
        }
    }

    fn handle_edit_key(&mut self, event: KeyEvent, edit: &mut HostEditState) -> EditOutcome {
        match event.code {
            KeyCode::Esc => return EditOutcome::Cancel,
            KeyCode::Enter => {
                if !is_text_input(&event) {
                    return EditOutcome::Stay;
                }
                return if self.commit_edit(edit) {
                    EditOutcome::Committed
                } else {
                    EditOutcome::Stay
                };
            }
            KeyCode::Tab | KeyCode::Down if is_text_input(&event) => {
                edit.focus_next(true);
                return EditOutcome::Stay;
            }
            KeyCode::BackTab | KeyCode::Up if is_text_input(&event) => {
                edit.focus_next(false);
                return EditOutcome::Stay;
            }
            KeyCode::Left | KeyCode::Right if is_text_input(&event) => {
                // Left/Right cycle Auth and Theme (and flip Favorite); they
                // do nothing in text fields (there is no in-field cursor).
                self.edit_change_value(edit, event.code == KeyCode::Right);
                return EditOutcome::Stay;
            }
            KeyCode::Char(' ') if is_text_input(&event) => {
                if matches!(edit.field, EditField::Auth | EditField::Theme | EditField::Favorite) {
                    self.edit_change_value(edit, true);
                } else {
                    push_edit_char(edit, ' ');
                }
                return EditOutcome::Stay;
            }
            KeyCode::Char('u') if is_ctrl_char(&event, 'u') => {
                if let Some(text) = edit_text_mut(edit) {
                    text.clear();
                    edit.error = None;
                }
                return EditOutcome::Stay;
            }
            KeyCode::Backspace
                if !event.modifiers.intersects(KeyModifiers::ALT | KeyModifiers::SUPER) =>
            {
                if let Some(text) = edit_text_mut(edit) {
                    text.pop();
                    edit.error = None;
                }
                return EditOutcome::Stay;
            }
            KeyCode::Char(c) if is_text_input(&event) => {
                push_edit_char(edit, c);
                return EditOutcome::Stay;
            }
            _ => {}
        }
        EditOutcome::Stay
    }

    fn edit_change_value(&mut self, edit: &mut HostEditState, forward: bool) {
        match edit.field {
            EditField::Auth => edit.cycle_auth(forward),
            EditField::Theme => cycle_edit_theme(edit, &self.themes, forward),
            EditField::Favorite => {
                edit.favorite = !edit.favorite;
                edit.error = None;
            }
            _ => {}
        }
    }

    fn commit_edit(&mut self, edit: &mut HostEditState) -> bool {
        let host = match edit.build_host() {
            Ok(host) => host,
            Err(message) => {
                edit.error = Some(message);
                return false;
            }
        };
        if let Some(theme) = &host.theme
            && !self.themes.contains(theme)
        {
            edit.error = Some(format!(
                "Unknown theme {theme:?}. Use Left/Right on the Theme field to pick an available theme."
            ));
            return false;
        }
        let mut next = self.hosts.clone();
        let result = match &edit.original_name {
            Some(original) => next.update(original, host.clone()),
            None => next.add(host.clone()),
        };
        if let Err(message) = result {
            edit.error = Some(message);
            return false;
        }
        match next.save(&self.paths.hosts_file()) {
            Ok(()) => {
                self.hosts = next;
                let verb = if edit.original_name.is_some() { "Updated" } else { "Added" };
                self.focus_host_after_save(&host.name);
                self.set_status(MessageKind::Success, format!("{verb} host {}.", host.name));
                true
            }
            Err(err) => {
                edit.error = Some(format!("Could not save hosts: {err}"));
                false
            }
        }
    }

    fn focus_host_after_save(&mut self, name: &str) {
        // Keep the active search filter when the saved host still matches it;
        // otherwise clear it so the host cannot vanish from the list.
        let position = self
            .filtered_hosts()
            .into_iter()
            .position(|index| self.hosts.hosts().get(index).is_some_and(|host| host.name == name));
        match position {
            Some(position) => {
                self.host_selection = position;
                self.host_offset = self.host_offset.min(position);
            }
            None => {
                self.host_query.clear();
                self.search_focus = false;
                self.reposition_selection_on(name);
            }
        }
    }

    fn delete_host(&mut self, name: &str) {
        let mut next = self.hosts.clone();
        if next.remove(name).is_none() {
            self.set_status(MessageKind::Warning, format!("Host {name:?} no longer exists."));
            return;
        }
        match next.save(&self.paths.hosts_file()) {
            Ok(()) => {
                self.hosts = next;
                self.clamp_selection();
                self.set_status(MessageKind::Success, format!("Deleted host {name}."));
            }
            Err(err) => self.set_status(MessageKind::Error, format!("Could not save hosts: {err}")),
        }
    }

    // ----- terminal view ---------------------------------------------------

    fn handle_terminal_key(&mut self, event: KeyEvent) {
        if self.overlay.is_some() {
            self.handle_terminal_overlay_key(event);
            return;
        }
        // 1. Hotkey macros run before anything else, including app shortcuts.
        if let Some(actions) = self.macros.resolve(&event).map(<[Action]>::to_vec) {
            for action in actions {
                let stops = matches!(action, Action::Quit | Action::ShowHosts);
                self.apply_action(action);
                if stops || self.quit || self.mode != Mode::Terminal {
                    break;
                }
            }
            return;
        }
        // 2. Built-in application shortcuts.
        if let Some(action) = app_shortcut(&event) {
            self.apply_action(action);
            return;
        }
        // 3. Typing while scrolled back returns to the live output.
        if let Some(view) = self.terminal.as_mut()
            && !view.emulator.is_at_bottom()
        {
            view.emulator.scroll_to_bottom();
        }
        // 4. Forward the xterm-encoded key to the remote shell.
        if let Some(bytes) = encode_key(&event) {
            self.send_input(bytes);
        }
    }

    fn handle_terminal_overlay_key(&mut self, event: KeyEvent) {
        if is_alt_char(&event, 'q') {
            self.quit = true;
            return;
        }
        if is_alt_char(&event, 'c') {
            self.show_hosts();
            return;
        }
        match self.overlay.take() {
            Some(Overlay::Help) => {
                if !help_closes(&event) {
                    self.overlay = Some(Overlay::Help);
                }
            }
            Some(Overlay::AuthPrompt(mut prompt)) => {
                if self.handle_auth_prompt_key(event, &mut prompt) {
                    self.overlay = Some(Overlay::AuthPrompt(prompt));
                }
            }
            Some(Overlay::SessionEnded(state)) => {
                if is_text_input(&event) {
                    match event.code {
                        KeyCode::Char('r') | KeyCode::Char('R') => {
                            self.spawn_session(state.config, state.host_theme);
                            return;
                        }
                        KeyCode::Char('h') | KeyCode::Char('H') | KeyCode::Esc => {
                            self.show_hosts();
                            return;
                        }
                        KeyCode::Char('q') | KeyCode::Char('Q') => {
                            self.quit = true;
                            return;
                        }
                        _ => {}
                    }
                }
                self.overlay = Some(Overlay::SessionEnded(state));
            }
            // Host-list overlays never live in terminal mode.
            other => self.overlay = other,
        }
    }

    /// Returns `true` while the prompt should stay open (more input typed).
    fn handle_auth_prompt_key(&mut self, event: KeyEvent, prompt: &mut AuthPromptState) -> bool {
        match event.code {
            KeyCode::Esc => {
                if let Some(session) = &self.session {
                    let _ = session.cancel();
                }
                false
            }
            KeyCode::Enter => {
                self.submit_auth(&prompt.input);
                false
            }
            KeyCode::Backspace
                if !event.modifiers.intersects(KeyModifiers::ALT | KeyModifiers::SUPER) =>
            {
                prompt.input.pop();
                true
            }
            KeyCode::Char('u') if is_ctrl_char(&event, 'u') => {
                prompt.input.clear();
                true
            }
            KeyCode::Char(c) if is_text_input(&event) => {
                prompt.input.push(c);
                true
            }
            _ => true,
        }
    }

    fn submit_auth(&mut self, secret: &str) {
        let sent = self.session.as_ref().is_some_and(|session| session.secret(secret.to_owned()));
        if !sent {
            self.set_status(MessageKind::Warning, "The connection is no longer active.");
        }
    }

    // ----- test hooks ------------------------------------------------------

    #[cfg(test)]
    pub(crate) fn enable_test_sessions(&mut self) {
        self.test_sessions_enabled = true;
    }

    #[cfg(test)]
    pub(crate) fn take_test_session_commands(
        &mut self,
    ) -> Option<mpsc::UnboundedReceiver<SessionCommand>> {
        self.test_session_commands.take()
    }

    #[cfg(test)]
    pub(crate) fn active_session_id(&self) -> Option<u64> {
        self.active_session_id
    }
}

enum EditOutcome {
    Stay,
    Cancel,
    Committed,
}

fn push_edit_char(edit: &mut HostEditState, c: char) {
    if c.is_control() {
        return;
    }
    let field = edit.field;
    let Some(text) = edit_text_mut(edit) else {
        return;
    };
    if field == EditField::Port {
        if c.is_ascii_digit() && text.len() < 5 {
            text.push(c);
            edit.error = None;
        }
    } else {
        text.push(c);
        edit.error = None;
    }
}

fn edit_text_mut(edit: &mut HostEditState) -> Option<&mut String> {
    match edit.field {
        EditField::Name => Some(&mut edit.name),
        EditField::Address => Some(&mut edit.address),
        EditField::Port => Some(&mut edit.port),
        EditField::User => Some(&mut edit.user),
        EditField::KeyPath => match &mut edit.auth {
            AuthConfig::Key { path } => Some(path),
            _ => None,
        },
        EditField::Theme => Some(&mut edit.theme),
        EditField::Auth | EditField::Favorite => None,
    }
}

fn cycle_edit_theme(edit: &mut HostEditState, themes: &ThemeStore, forward: bool) {
    // Index 0 is "no override" (empty string), followed by the theme ids.
    let count = themes.themes().len() + 1;
    let current = if edit.theme.is_empty() {
        Some(0)
    } else {
        themes.themes().iter().position(|theme| theme.id == edit.theme).map(|index| index + 1)
    };
    let next = match current {
        Some(index) if forward => (index + 1) % count,
        Some(index) => (index + count - 1) % count,
        None => 0,
    };
    edit.theme = if next == 0 {
        String::new()
    } else {
        themes.themes().get(next - 1).map(|theme| theme.id.clone()).unwrap_or_default()
    };
    edit.error = None;
}

fn is_text_input(event: &KeyEvent) -> bool {
    !event.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
}

fn is_ctrl_char(event: &KeyEvent, ch: char) -> bool {
    event.modifiers.contains(KeyModifiers::CONTROL)
        && !event.modifiers.intersects(KeyModifiers::ALT | KeyModifiers::SUPER)
        && matches!(event.code, KeyCode::Char(c) if c.eq_ignore_ascii_case(&ch))
}

fn is_alt_char(event: &KeyEvent, ch: char) -> bool {
    let modifiers = event.modifiers;
    modifiers.contains(KeyModifiers::ALT)
        && !modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::SHIFT | KeyModifiers::SUPER)
        && matches!(event.code, KeyCode::Char(c) if c.eq_ignore_ascii_case(&ch))
}

fn help_closes(event: &KeyEvent) -> bool {
    match event.code {
        KeyCode::Esc | KeyCode::Enter => true,
        KeyCode::Char(c) if is_text_input(event) => c == '?' || c.eq_ignore_ascii_case(&'q'),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use tokio::sync::mpsc::UnboundedReceiver;

    use crate::config::load_macros_file;
    use crate::macros::{KeyChord, MacroBinding};
    use crate::ssh::SessionCommand;

    const HOSTS: &str = r#"
[[host]]
name = "prod-web-1"
address = "203.0.113.10"
port = 22
user = "deploy"
auth = { type = "agent" }
theme = "dracula"

[[host]]
name = "homelab"
address = "192.168.1.50"
user = "root"
auth = { type = "key", path = "~/.ssh/id_ed25519" }
favorite = true

[[host]]
name = "nas"
address = "nas.local"
port = 2222
user = "admin"
auth = { type = "password" }
"#;

    // ----- harness ---------------------------------------------------------

    fn test_app_with(
        cols: u16,
        rows: u16,
        hosts_toml: &str,
        macros: Option<MacroEngine>,
    ) -> (tempfile::TempDir, App) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::from_dir(dir.path().join("cfg"));
        paths.bootstrap().unwrap();
        let hosts = HostStore::from_toml(hosts_toml).unwrap();
        hosts.save(&paths.hosts_file()).unwrap();
        let macros = macros.unwrap_or_else(|| {
            let file = load_macros_file(&paths.macros_file()).unwrap();
            MacroEngine::from_file(&file).unwrap()
        });
        let themes = ThemeStore::load(&paths.themes_dir());
        let (events_tx, _events_rx) = mpsc::unbounded_channel();
        let data = AppData { paths, hosts, macros, themes, settings: Settings::default() };
        let mut app = App::new(data, events_tx, cols, rows);
        app.enable_test_sessions();
        (dir, app)
    }

    fn test_app(hosts_toml: &str) -> (tempfile::TempDir, App) {
        test_app_with(80, 24, hosts_toml, None)
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn mod_key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    fn alt(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT)
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    fn tap(app: &mut App, event: KeyEvent) {
        app.handle_key(event);
    }

    fn type_text(app: &mut App, text: &str) {
        for ch in text.chars() {
            app.handle_key(key(KeyCode::Char(ch)));
        }
    }

    /// Draw the app into an off-screen buffer and return the trimmed rows.
    fn render_at(app: &mut App, cols: u16, rows: u16) -> Vec<String> {
        let backend = TestBackend::new(cols, rows);
        let mut terminal = Terminal::new(backend).unwrap();
        let completed = terminal.draw(|frame| app.draw(frame)).unwrap();
        let buffer = completed.buffer;
        let area = buffer.area;
        (0..area.height)
            .map(|y| {
                (0..area.width)
                    .map(|x| buffer.cell((x, y)).map(|cell| cell.symbol()).unwrap_or(" "))
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }

    fn render(app: &mut App) -> Vec<String> {
        render_at(app, 80, 24)
    }

    fn drain(rx: &mut UnboundedReceiver<SessionCommand>) -> Vec<SessionCommand> {
        let mut commands = Vec::new();
        while let Ok(command) = rx.try_recv() {
            commands.push(command);
        }
        commands
    }

    fn inputs(commands: &[SessionCommand]) -> Vec<Vec<u8>> {
        commands
            .iter()
            .filter_map(|command| match command {
                SessionCommand::Input(bytes) => Some(bytes.clone()),
                _ => None,
            })
            .collect()
    }

    /// Connect to the named saved host through the test session hooks.
    fn start_session(app: &mut App, name: &str) -> (u64, UnboundedReceiver<SessionCommand>) {
        let host = app.hosts.get(name).unwrap().clone();
        app.connect_host(&host);
        let rx = app.take_test_session_commands().expect("test session should be spawned");
        let id = app.active_session_id().expect("active session id");
        (id, rx)
    }

    /// Connect and immediately deliver `Connected`.
    fn connect_ready(app: &mut App, name: &str) -> (u64, UnboundedReceiver<SessionCommand>) {
        let (id, rx) = start_session(app, name);
        let view = app.terminal.as_ref().unwrap();
        let config = view.config.clone();
        let (cols, rows) = (view.cols, view.rows);
        app.handle_session_event(
            id,
            SshEvent::Connected {
                host: config.address.clone(),
                user: config.user.clone(),
                address: config.address.clone(),
                port: config.port,
                cols,
                rows,
            },
        );
        (id, rx)
    }

    fn edit_state(app: &mut App) -> &mut HostEditState {
        match app.overlay.as_mut() {
            Some(Overlay::HostEdit(edit)) => edit,
            other => panic!("expected the host editor, got {other:?}"),
        }
    }

    fn chord(text: &str) -> KeyChord {
        KeyChord::parse(text).unwrap()
    }

    fn binding(text: &str, actions: Vec<Action>) -> MacroBinding {
        MacroBinding { chord: chord(text), label: text.to_owned(), actions }
    }

    // ----- host list -------------------------------------------------------

    #[test]
    fn host_list_renders_hosts_search_box_and_hints() {
        let (_dir, mut app) = test_app(HOSTS);
        let rows = render(&mut app);

        assert!(rows[0].starts_with("ZackSSH"), "{:?}", rows[0]);
        assert!(rows[0].ends_with("theme: Zack Dark"), "{:?}", rows[0]);
        assert!(rows[1].starts_with("/ Search hosts… (press /)"), "{:?}", rows[1]);
        assert!(rows[1].ends_with("3/3 hosts"), "{:?}", rows[1]);
        assert!(rows[2].chars().all(|ch| ch == '─'), "{:?}", rows[2]);

        // Favorites come first, then hosts sorted by name.
        assert_eq!(rows[3], "★ homelab  root@192.168.1.50:22  [key: ~/.ssh/id_ed25519]");
        assert_eq!(rows[4], "  nas  admin@nas.local:2222  [password]");
        assert_eq!(rows[5], "  prod-web-1  deploy@203.0.113.10:22  [agent]  ·  theme: dracula");
        assert!(rows[6..23].iter().all(|row| row.is_empty()), "{rows:#?}");

        let footer = &rows[23];
        assert!(footer.contains("Enter connect"), "{footer:?}");
        assert!(footer.contains("Alt+T theme"), "{footer:?}");
    }

    #[test]
    fn empty_host_list_renders_onboarding_and_shortcut_guidance() {
        let (_dir, mut app) = test_app("");
        let rows = render(&mut app);
        assert!(rows[1].ends_with("0/0 hosts"), "{:?}", rows[1]);
        assert!(
            rows.iter().any(|row| row.contains(
                "No hosts yet. Press 'n' to add your first host, or run `zack user@host`."
            )),
            "{rows:#?}"
        );

        for (ch, expected) in [
            ('e', "Select a host to edit."),
            ('d', "Select a host to delete."),
            ('f', "Select a host to favorite."),
        ] {
            tap(&mut app, key(KeyCode::Char(ch)));
            let message = app.visible_message().unwrap();
            assert_eq!(message.kind, MessageKind::Info);
            assert_eq!(message.text, expected);
            assert!(app.overlay.is_none(), "{ch} must not open a dialog without a host");
        }

        // Enter on an empty list does nothing.
        tap(&mut app, key(KeyCode::Enter));
        assert_eq!(app.mode, Mode::HostList);
        assert!(app.session.is_none());

        // Shortcuts are case-insensitive ('N' with Shift opens the editor).
        tap(&mut app, mod_key(KeyCode::Char('N'), KeyModifiers::SHIFT));
        assert!(matches!(app.overlay, Some(Overlay::HostEdit(_))));
    }

    #[test]
    fn search_filters_live_and_escape_clears() {
        let (_dir, mut app) = test_app(HOSTS);

        tap(&mut app, key(KeyCode::Char('/')));
        assert!(app.search_focus);
        let rows = render(&mut app);
        assert!(rows[1].starts_with("/ ▏"), "{:?}", rows[1]);
        assert!(rows[23].contains("Type to filter"), "{:?}", rows[23]);

        type_text(&mut app, "web");
        assert_eq!(app.host_query, "web");
        let rows = render(&mut app);
        assert!(rows[1].starts_with("/ web▏"), "{:?}", rows[1]);
        assert!(rows[1].ends_with("1/3 hosts"), "{:?}", rows[1]);
        assert_eq!(rows[3], "  prod-web-1  deploy@203.0.113.10:22  [agent]  ·  theme: dracula");
        assert!(rows[4].is_empty(), "{rows:#?}");

        // A query without matches shows the empty-filter message.
        type_text(&mut app, "zzz");
        let rows = render(&mut app);
        assert!(rows[1].ends_with("0/3 hosts"), "{:?}", rows[1]);
        assert!(
            rows.join("\n").contains("No hosts match your search. Press Esc to clear the filter."),
            "{rows:#?}"
        );

        // Backspace removes one character, Ctrl+U clears everything.
        tap(&mut app, key(KeyCode::Backspace));
        assert_eq!(app.host_query, "webzz");
        tap(&mut app, ctrl('u'));
        assert_eq!(app.host_query, "");
        assert!(app.search_focus);

        // 'q' and '?' are plain search characters while the box has focus.
        type_text(&mut app, "q?");
        assert_eq!(app.host_query, "q?");
        assert!(!app.should_quit());
        assert!(app.overlay.is_none());
        tap(&mut app, ctrl('u'));

        type_text(&mut app, "nas");
        assert_eq!(app.host_selection, 0);

        // Enter keeps the filter and returns to list shortcuts.
        tap(&mut app, key(KeyCode::Enter));
        assert!(!app.search_focus);
        assert_eq!(app.host_query, "nas");
        let rows = render(&mut app);
        assert!(rows[1].starts_with("/ nas"), "{:?}", rows[1]);
        assert!(!rows[1].contains('▏'), "{:?}", rows[1]);
        assert!(rows[23].contains("Enter connect"), "{:?}", rows[23]);

        // Esc on the list clears a non-empty filter.
        tap(&mut app, key(KeyCode::Esc));
        assert_eq!(app.host_query, "");
        assert_eq!(app.filtered_hosts().len(), 3);

        // Esc while typing clears the filter and closes the search box.
        tap(&mut app, key(KeyCode::Char('/')));
        type_text(&mut app, "pro");
        tap(&mut app, key(KeyCode::Esc));
        assert!(app.host_query.is_empty());
        assert!(!app.search_focus);
        assert_eq!(app.filtered_hosts().len(), 3);
    }

    #[test]
    fn search_mode_navigation_and_typing_resets_selection() {
        let (_dir, mut app) = test_app(HOSTS);
        tap(&mut app, key(KeyCode::Char('/')));
        type_text(&mut app, "a"); // matches homelab, nas and prod-web-1
        assert_eq!(app.filtered_hosts().len(), 3);
        tap(&mut app, key(KeyCode::Down));
        tap(&mut app, key(KeyCode::Down));
        assert_eq!(app.host_selection, 2);
        tap(&mut app, key(KeyCode::End));
        assert_eq!(app.host_selection, 2);
        tap(&mut app, key(KeyCode::Home));
        assert_eq!(app.host_selection, 0);
        tap(&mut app, key(KeyCode::PageDown));
        assert_eq!(app.host_selection, 2);
        tap(&mut app, key(KeyCode::PageUp));
        assert_eq!(app.host_selection, 0);

        tap(&mut app, key(KeyCode::Down));
        assert_eq!(app.host_selection, 1);
        // Editing the query returns the selection to the first match.
        type_text(&mut app, "s");
        assert_eq!(app.host_query, "as");
        assert_eq!(app.host_selection, 0);
        assert_eq!(app.filtered_hosts().len(), 1);
        assert_eq!(app.selected_host().unwrap().name, "nas");

        // Backspace also resets the selection.
        tap(&mut app, key(KeyCode::Down));
        assert_eq!(app.host_selection, 0, "a single match clamps the selection");
    }

    #[test]
    fn host_list_navigation_clamps_and_scrolls() {
        let mut hosts = String::new();
        for i in 0..30 {
            hosts.push_str(&format!(
                "[[host]]\nname = \"host-{i:02}\"\naddress = \"10.0.0.{}\"\nuser = \"u\"\nauth = {{ type = \"agent\" }}\n\n",
                i + 1
            ));
        }
        let (_dir, mut app) = test_app_with(40, 10, &hosts, None);

        tap(&mut app, key(KeyCode::Up));
        assert_eq!(app.host_selection, 0);
        for _ in 0..40 {
            tap(&mut app, key(KeyCode::Down));
        }
        assert_eq!(app.host_selection, 29);

        // rows = 10: rows 3..9 are the list (6 rows), row 9 is the footer.
        let rows = render_at(&mut app, 40, 10);
        assert!(rows.iter().any(|row| row.contains("host-29")), "{rows:#?}");
        assert!(!rows.iter().any(|row| row.contains("host-00")), "{rows:#?}");
        assert!(app.host_offset <= app.host_selection);
        assert!(app.host_selection < app.host_offset + 6);

        tap(&mut app, key(KeyCode::Home));
        assert_eq!(app.host_selection, 0);
        let rows = render_at(&mut app, 40, 10);
        assert!(rows.iter().any(|row| row.contains("host-00")), "{rows:#?}");

        // Page size is rows - 4 = 6.
        tap(&mut app, key(KeyCode::PageDown));
        assert_eq!(app.host_selection, 6);
        tap(&mut app, key(KeyCode::End));
        assert_eq!(app.host_selection, 29);
        tap(&mut app, key(KeyCode::PageUp));
        assert_eq!(app.host_selection, 23);
        tap(&mut app, key(KeyCode::PageDown));
        assert_eq!(app.host_selection, 29);
        tap(&mut app, key(KeyCode::PageDown));
        assert_eq!(app.host_selection, 29);

        // Esc on an unfiltered list is a no-op.
        tap(&mut app, key(KeyCode::Esc));
        assert_eq!(app.host_selection, 29);
    }

    #[test]
    fn enter_connects_selected_host_and_opens_terminal_view() {
        let (_dir, mut app) = test_app(HOSTS);
        tap(&mut app, key(KeyCode::Down)); // homelab -> nas
        tap(&mut app, key(KeyCode::Enter));

        assert_eq!(app.mode, Mode::Terminal);
        assert!(app.overlay.is_none());
        let view = app.terminal.as_ref().unwrap();
        assert_eq!(view.config.name, "nas");
        assert_eq!(view.config.address, "nas.local");
        assert_eq!(view.config.port, 2222);
        assert_eq!(view.config.user, "admin");
        assert_eq!(view.config.auth, AuthConfig::Password);
        assert_eq!(view.host_theme, None);
        assert_eq!(view.stage, SessionStage::Connecting);
        assert!(!view.connected);

        let id = app.active_session_id().unwrap();
        assert_eq!(app.session.as_ref().unwrap().id(), id);
        assert!(app.take_test_session_commands().is_some());

        let message = app.visible_message().unwrap();
        assert_eq!(message.kind, MessageKind::Info);
        assert_eq!(message.text, "Connecting to admin@nas.local:2222…");

        let rows = render(&mut app);
        assert!(rows[10].contains("Connecting…"), "{rows:#?}");
        assert!(rows[11].contains("admin@nas.local:2222"), "{:?}", rows[11]);
        assert!(rows[23].contains("nas"), "{:?}", rows[23]);
        assert!(rows[23].contains("connecting…"), "{:?}", rows[23]);
        assert!(rows[23].contains("Connecting to admin@nas.local:2222…"), "{:?}", rows[23]);
    }

    #[test]
    fn new_host_editor_adds_host_with_keyboard_only_and_persists() {
        let (_dir, mut app) = test_app(HOSTS);
        let first_theme = app.themes.themes()[0].id.clone();

        tap(&mut app, key(KeyCode::Char('n')));
        assert!(
            matches!(&app.overlay, Some(Overlay::HostEdit(edit)) if edit.original_name.is_none())
        );

        let rows = render(&mut app);
        let text = rows.join("\n");
        assert!(text.contains("New host"), "{text}");
        for label in ["Name", "Address", "Port", "User", "Auth", "Theme", "Favorite"] {
            assert!(text.contains(label), "missing {label} in\n{text}");
        }
        assert!(!text.contains("Key path"), "agent auth has no key path row:\n{text}");
        assert!(text.contains("Tab / ↑ ↓ move · ← → / Space change · Enter save · Esc cancel"));

        type_text(&mut app, "web");
        tap(&mut app, key(KeyCode::Tab));
        type_text(&mut app, "10.0.0.5");
        tap(&mut app, key(KeyCode::Tab)); // Port, prefilled with 22
        assert_eq!(edit_state(&mut app).field, EditField::Port);
        assert_eq!(edit_state(&mut app).port, "22");
        tap(&mut app, ctrl('u'));
        type_text(&mut app, "2222");
        tap(&mut app, key(KeyCode::Tab));
        assert_eq!(edit_state(&mut app).field, EditField::User);
        type_text(&mut app, "alice");
        tap(&mut app, key(KeyCode::Tab));
        assert_eq!(edit_state(&mut app).field, EditField::Auth);
        assert_eq!(edit_state(&mut app).auth, AuthConfig::Agent);

        // Auth: agent -> key -> password -> agent.
        tap(&mut app, key(KeyCode::Right));
        assert_eq!(
            edit_state(&mut app).auth,
            AuthConfig::Key { path: DEFAULT_KEY_PATH.to_owned() }
        );
        let rows = render(&mut app);
        let text = rows.join("\n");
        assert!(text.contains("Key path"), "{text}");
        assert!(text.contains("Space / ← → cycles agent · key · password"), "{text}");

        tap(&mut app, key(KeyCode::Tab));
        assert_eq!(edit_state(&mut app).field, EditField::KeyPath);
        tap(&mut app, ctrl('u'));
        type_text(&mut app, "~/.ssh/id_custom");
        tap(&mut app, key(KeyCode::Tab));
        assert_eq!(edit_state(&mut app).field, EditField::Theme);
        tap(&mut app, key(KeyCode::Right));
        assert_eq!(edit_state(&mut app).theme, first_theme);
        tap(&mut app, key(KeyCode::Tab));
        assert_eq!(edit_state(&mut app).field, EditField::Favorite);
        tap(&mut app, key(KeyCode::Char(' ')));
        assert!(edit_state(&mut app).favorite);

        let rows = render(&mut app);
        let text = rows.join("\n");
        assert!(text.contains("Space toggles"), "{text}");
        assert!(text.contains("~/.ssh/id_custom"), "{text}");
        assert!(text.contains("yes"), "{text}");
        assert!(text.contains(&first_theme), "{text}");

        tap(&mut app, key(KeyCode::Enter));
        assert!(app.overlay.is_none());
        assert_eq!(app.mode, Mode::HostList);
        let message = app.visible_message().unwrap();
        assert_eq!(
            (message.kind, message.text.as_str()),
            (MessageKind::Success, "Added host web.")
        );

        let host = app.hosts.get("web").unwrap();
        assert_eq!(host.address, "10.0.0.5");
        assert_eq!(host.port, 2222);
        assert_eq!(host.user, "alice");
        assert_eq!(host.auth, AuthConfig::Key { path: "~/.ssh/id_custom".to_owned() });
        assert_eq!(host.theme.as_deref(), Some(first_theme.as_str()));
        assert!(host.favorite);
        assert_eq!(app.selected_host().unwrap().name, "web");

        // Persisted to disk and reloadable.
        let reloaded = HostStore::load(&app.paths.hosts_file()).unwrap();
        assert_eq!(reloaded.hosts(), app.hosts.hosts());
        assert_eq!(reloaded.get("web").unwrap().auth, host.auth);
        let rows = render(&mut app);
        assert!(
            rows.iter().any(|row| row.starts_with("★ web") || row.starts_with("★ web ")),
            "{rows:#?}"
        );
    }

    #[test]
    fn host_editor_reports_validation_errors_inline() {
        let (_dir, mut app) = test_app(HOSTS);

        // Empty name.
        tap(&mut app, key(KeyCode::Char('n')));
        tap(&mut app, key(KeyCode::Enter));
        assert_eq!(edit_state(&mut app).error.as_deref(), Some("Name must not be empty."));
        assert!(matches!(app.overlay, Some(Overlay::HostEdit(_))));
        let rows = render(&mut app);
        assert!(rows.join("\n").contains("Name must not be empty."), "{rows:#?}");

        // Out-of-range port typed into the form.
        type_text(&mut app, "x");
        assert!(edit_state(&mut app).error.is_none(), "typing clears the old error");
        tap(&mut app, key(KeyCode::Tab));
        type_text(&mut app, "1.2.3.4");
        tap(&mut app, key(KeyCode::Tab));
        tap(&mut app, ctrl('u'));
        type_text(&mut app, "0");
        tap(&mut app, key(KeyCode::Tab));
        type_text(&mut app, "u");
        tap(&mut app, key(KeyCode::Enter));
        assert_eq!(
            edit_state(&mut app).error.as_deref(),
            Some("Port must be between 1 and 65535.")
        );
        assert!(app.hosts.get("x").is_none());

        // Duplicate name (case-insensitive) is rejected without touching the list.
        {
            let edit = edit_state(&mut app);
            edit.name = "NAS".into();
            edit.port = "22".into();
            edit.error = None;
        }
        tap(&mut app, key(KeyCode::Enter));
        assert_eq!(
            edit_state(&mut app).error.as_deref(),
            Some("A host named \"NAS\" already exists.")
        );
        assert_eq!(app.hosts.len(), 3);
        assert!(!fs::read_to_string(app.paths.hosts_file()).unwrap().contains("name = \"NAS\""));

        // Fixing the name saves the host.
        {
            let edit = edit_state(&mut app);
            edit.field = EditField::Name;
        }
        tap(&mut app, ctrl('u'));
        type_text(&mut app, "nas-2");
        tap(&mut app, key(KeyCode::Enter));
        assert!(app.overlay.is_none());
        assert_eq!(app.hosts.len(), 4);
        assert_eq!(app.hosts.get("nas-2").unwrap().port, 22);
        assert_eq!(app.visible_message().unwrap().text, "Added host nas-2.");
        let reloaded = HostStore::load(&app.paths.hosts_file()).unwrap();
        assert!(reloaded.get("nas-2").is_some());

        // Unknown theme ids are rejected before saving.
        tap(&mut app, key(KeyCode::Char('n')));
        {
            let edit = edit_state(&mut app);
            edit.name = "themed".into();
            edit.address = "10.1.1.1".into();
            edit.port = "22".into();
            edit.user = "u".into();
            edit.theme = "nope".into();
            edit.field = EditField::Theme;
        }
        tap(&mut app, key(KeyCode::Enter));
        let error = edit_state(&mut app).error.clone().unwrap();
        assert!(error.contains("Unknown theme \"nope\""), "{error}");
        assert!(render(&mut app).join("\n").contains("Unknown theme"), "error is drawn inline");
        assert_eq!(app.hosts.len(), 4);

        edit_state(&mut app).theme = "dracula".into();
        tap(&mut app, key(KeyCode::Enter));
        assert!(app.overlay.is_none());
        assert_eq!(app.hosts.get("themed").unwrap().theme.as_deref(), Some("dracula"));
        assert_eq!(
            HostStore::load(&app.paths.hosts_file())
                .unwrap()
                .get("themed")
                .unwrap()
                .theme
                .as_deref(),
            Some("dracula")
        );

        // Key auth requires a non-blank path.
        tap(&mut app, key(KeyCode::Char('n')));
        {
            let edit = edit_state(&mut app);
            edit.name = "keyless".into();
            edit.address = "10.2.2.2".into();
            edit.port = "22".into();
            edit.user = "u".into();
            edit.auth = AuthConfig::Key { path: "   ".into() };
        }
        tap(&mut app, key(KeyCode::Enter));
        assert_eq!(
            edit_state(&mut app).error.as_deref(),
            Some("Key path is required for key authentication.")
        );
        assert!(app.hosts.get("keyless").is_none());
    }

    #[test]
    fn host_editor_edits_renames_and_persists_existing_host() {
        let (_dir, mut app) = test_app(HOSTS);
        tap(&mut app, key(KeyCode::Down)); // nas
        tap(&mut app, key(KeyCode::Char('e')));
        {
            let edit = edit_state(&mut app);
            assert_eq!(edit.original_name.as_deref(), Some("nas"));
            assert_eq!(edit.title(), "Edit host");
            assert_eq!(edit.name, "nas");
            assert_eq!(edit.address, "nas.local");
            assert_eq!(edit.port, "2222");
            assert_eq!(edit.user, "admin");
            assert_eq!(edit.auth, AuthConfig::Password);
            assert_eq!(edit.theme, "");
            assert!(!edit.favorite);
            assert_eq!(edit.field, EditField::Name);
        }
        let rows = render(&mut app);
        let text = rows.join("\n");
        assert!(text.contains("Edit host"), "{text}");
        assert!(text.contains("nas.local"), "{text}");
        assert!(text.contains("password"), "{text}");
        assert!(text.contains("(global default)"), "{text}");

        // Change the port: Tab to Address, Tab to Port.
        tap(&mut app, key(KeyCode::Tab));
        tap(&mut app, key(KeyCode::Tab));
        assert_eq!(edit_state(&mut app).field, EditField::Port);
        tap(&mut app, ctrl('u'));
        type_text(&mut app, "2201");
        tap(&mut app, key(KeyCode::Enter));
        assert!(app.overlay.is_none());
        assert_eq!(app.hosts.len(), 3);
        assert_eq!(app.hosts.get("nas").unwrap().port, 2201);
        assert_eq!(app.visible_message().unwrap().text, "Updated host nas.");
        assert_eq!(app.selected_host().unwrap().name, "nas");
        assert_eq!(
            HostStore::load(&app.paths.hosts_file()).unwrap().get("nas").unwrap().port,
            2201
        );

        // Rename the same host.
        tap(&mut app, key(KeyCode::Char('e')));
        assert_eq!(edit_state(&mut app).original_name.as_deref(), Some("nas"));
        tap(&mut app, ctrl('u'));
        type_text(&mut app, "nas-renamed");
        tap(&mut app, key(KeyCode::Enter));
        assert!(app.overlay.is_none());
        assert!(app.hosts.get("nas").is_none());
        let renamed = app.hosts.get("nas-renamed").unwrap();
        assert_eq!(renamed.port, 2201);
        assert_eq!(renamed.address, "nas.local");
        assert_eq!(app.selected_host().unwrap().name, "nas-renamed");
        assert_eq!(app.visible_message().unwrap().text, "Updated host nas-renamed.");
        let reloaded = HostStore::load(&app.paths.hosts_file()).unwrap();
        assert!(reloaded.get("nas").is_none());
        assert!(reloaded.get("nas-renamed").is_some());

        // Esc cancels without saving changes.
        tap(&mut app, key(KeyCode::Char('e')));
        type_text(&mut app, "-temp");
        tap(&mut app, key(KeyCode::Esc));
        assert!(app.overlay.is_none());
        assert!(app.hosts.get("nas-renamed-temp").is_none());
        assert!(app.overlay.is_none());
    }

    #[test]
    fn host_editor_field_navigation_and_cycling() {
        let (_dir, mut app) = test_app(HOSTS);
        let first_theme = app.themes.themes()[0].id.clone();
        let last_theme = app.themes.themes().last().unwrap().id.clone();

        tap(&mut app, key(KeyCode::Char('n')));
        assert_eq!(edit_state(&mut app).fields().len(), 7, "agent auth hides Key path");
        assert!(!edit_state(&mut app).fields().contains(&EditField::KeyPath));

        // BackTab from the first row wraps to the last row, Tab wraps back.
        tap(&mut app, mod_key(KeyCode::BackTab, KeyModifiers::SHIFT));
        assert_eq!(edit_state(&mut app).field, EditField::Favorite);
        tap(&mut app, key(KeyCode::Tab));
        assert_eq!(edit_state(&mut app).field, EditField::Name);

        // Auth cycling: agent -> key -> password -> agent.
        edit_state(&mut app).field = EditField::Auth;
        tap(&mut app, key(KeyCode::Right));
        assert_eq!(
            edit_state(&mut app).auth,
            AuthConfig::Key { path: DEFAULT_KEY_PATH.to_owned() }
        );
        assert!(edit_state(&mut app).fields().contains(&EditField::KeyPath));
        tap(&mut app, key(KeyCode::Tab));
        assert_eq!(edit_state(&mut app).field, EditField::KeyPath);
        // Space types a space into the text field.
        tap(&mut app, key(KeyCode::Char(' ')));
        assert_eq!(
            edit_state(&mut app).auth,
            AuthConfig::Key { path: format!("{DEFAULT_KEY_PATH} ") }
        );
        tap(&mut app, key(KeyCode::Backspace));
        tap(&mut app, ctrl('u'));
        type_text(&mut app, "~/.ssh/work");
        assert_eq!(edit_state(&mut app).auth, AuthConfig::Key { path: "~/.ssh/work".into() });

        edit_state(&mut app).field = EditField::Auth;
        tap(&mut app, key(KeyCode::Right));
        assert_eq!(edit_state(&mut app).auth, AuthConfig::Password);
        tap(&mut app, key(KeyCode::Left));
        assert_eq!(
            edit_state(&mut app).auth,
            AuthConfig::Key { path: DEFAULT_KEY_PATH.to_owned() }
        );

        // Leaving key auth hides Key path and moves focus back to Auth.
        edit_state(&mut app).field = EditField::KeyPath;
        edit_state(&mut app).cycle_auth(true);
        assert_eq!(edit_state(&mut app).auth, AuthConfig::Password);
        assert_eq!(edit_state(&mut app).field, EditField::Auth);
        // Backward cycling: password -> key -> agent.
        tap(&mut app, key(KeyCode::Left));
        assert_eq!(
            edit_state(&mut app).auth,
            AuthConfig::Key { path: DEFAULT_KEY_PATH.to_owned() }
        );
        tap(&mut app, key(KeyCode::Left));
        assert_eq!(edit_state(&mut app).auth, AuthConfig::Agent);

        // Theme: Left from "(global default)" wraps to the last available theme.
        edit_state(&mut app).field = EditField::Theme;
        assert_eq!(edit_state(&mut app).theme, "");
        tap(&mut app, key(KeyCode::Left));
        assert_eq!(edit_state(&mut app).theme, last_theme);
        tap(&mut app, key(KeyCode::Char(' ')));
        assert_eq!(edit_state(&mut app).theme, "");
        tap(&mut app, key(KeyCode::Char(' ')));
        assert_eq!(edit_state(&mut app).theme, first_theme);
        tap(&mut app, ctrl('u'));
        type_text(&mut app, "dracula");
        assert_eq!(edit_state(&mut app).theme, "dracula");

        // Favorite toggles with Right, Left and Space.
        edit_state(&mut app).field = EditField::Favorite;
        assert!(!edit_state(&mut app).favorite);
        tap(&mut app, key(KeyCode::Right));
        assert!(edit_state(&mut app).favorite);
        tap(&mut app, key(KeyCode::Char(' ')));
        assert!(!edit_state(&mut app).favorite);

        // Port accepts at most five digits; letters are dropped.
        edit_state(&mut app).field = EditField::Port;
        tap(&mut app, ctrl('u'));
        type_text(&mut app, "12ab34567");
        assert_eq!(edit_state(&mut app).port, "12345");

        // Left/Right do nothing in plain text fields.
        edit_state(&mut app).field = EditField::Name;
        type_text(&mut app, "abc");
        tap(&mut app, key(KeyCode::Left));
        tap(&mut app, key(KeyCode::Right));
        assert_eq!(edit_state(&mut app).name, "abc");

        // A focused text field keeps the caret after the value.
        let rows = render(&mut app);
        assert!(rows.iter().any(|row| row.contains("abc▏")), "{rows:#?}");
    }

    #[test]
    fn delete_confirmation_removes_hosts_and_persists() {
        let (_dir, mut app) = test_app(HOSTS);

        // homelab is selected initially; move to nas.
        tap(&mut app, key(KeyCode::Down));
        tap(&mut app, key(KeyCode::Char('d')));
        assert_eq!(app.overlay, Some(Overlay::ConfirmDelete { name: "nas".into() }));

        let rows = render(&mut app);
        let text = rows.join("\n");
        assert!(text.contains("Delete host"), "{text}");
        assert!(text.contains("Delete host \"nas\"?"), "{text}");
        assert!(text.contains("[y] Delete    [n] Cancel    (Esc cancels)"), "{text}");

        // Unknown keys keep the dialog open; n and Esc cancel.
        tap(&mut app, key(KeyCode::Char('x')));
        assert!(matches!(app.overlay, Some(Overlay::ConfirmDelete { .. })));
        tap(&mut app, key(KeyCode::Char('n')));
        assert!(app.overlay.is_none());
        assert_eq!(app.hosts.len(), 3);

        tap(&mut app, key(KeyCode::Char('d')));
        tap(&mut app, key(KeyCode::Esc));
        assert!(app.overlay.is_none());
        assert_eq!(app.hosts.len(), 3);

        // Enter confirms deletion.
        tap(&mut app, key(KeyCode::Char('d')));
        tap(&mut app, key(KeyCode::Enter));
        assert!(app.overlay.is_none());
        assert_eq!(app.hosts.len(), 2);
        assert!(app.hosts.get("nas").is_none());
        let message = app.visible_message().unwrap();
        assert_eq!(
            (message.kind, message.text.as_str()),
            (MessageKind::Success, "Deleted host nas.")
        );
        assert_eq!(
            app.selected_host().unwrap().name,
            "prod-web-1",
            "selection clamps to a valid row"
        );
        let reloaded = HostStore::load(&app.paths.hosts_file()).unwrap();
        assert_eq!(reloaded.hosts(), app.hosts.hosts());

        // y deletes the selected host as well.
        tap(&mut app, key(KeyCode::Char('d')));
        assert_eq!(app.overlay, Some(Overlay::ConfirmDelete { name: "prod-web-1".into() }));
        tap(&mut app, key(KeyCode::Char('y')));
        assert_eq!(app.hosts.len(), 1);
        assert_eq!(app.visible_message().unwrap().text, "Deleted host prod-web-1.");
        assert_eq!(app.selected_host().unwrap().name, "homelab");

        // Deleting the last host leaves the empty state.
        tap(&mut app, key(KeyCode::Char('d')));
        tap(&mut app, key(KeyCode::Char('Y')));
        assert!(app.hosts.is_empty());
        let rows = render(&mut app);
        assert!(rows.join("\n").contains("No hosts yet."), "{rows:#?}");
        assert_eq!(HostStore::load(&app.paths.hosts_file()).unwrap().len(), 0);
    }

    #[test]
    fn favorite_toggle_persists_and_reorders_the_list() {
        let (_dir, mut app) = test_app(HOSTS);
        assert_eq!(app.selected_host().unwrap().name, "homelab");

        // Un-favoriting homelab keeps it first because it sorts by name as well.
        tap(&mut app, key(KeyCode::Char('f')));
        let message = app.visible_message().unwrap();
        assert_eq!(
            (message.kind, message.text.as_str()),
            (MessageKind::Success, "Removed homelab from favorites.")
        );
        assert!(!app.hosts.get("homelab").unwrap().favorite);
        assert_eq!(app.host_selection, 0);
        assert_eq!(app.selected_host().unwrap().name, "homelab");
        let rows = render(&mut app);
        assert_eq!(rows[3], "  homelab  root@192.168.1.50:22  [key: ~/.ssh/id_ed25519]");
        assert!(rows[4].starts_with("  nas"), "{:?}", rows[4]);
        assert!(
            !HostStore::load(&app.paths.hosts_file()).unwrap().get("homelab").unwrap().favorite
        );

        // Favoriting it again restores the star.
        tap(&mut app, key(KeyCode::Char('f')));
        let message = app.visible_message().unwrap();
        assert_eq!(message.text, "Added homelab to favorites.");
        assert!(app.hosts.get("homelab").unwrap().favorite);
        assert_eq!(app.host_selection, 0);
        let rows = render(&mut app);
        assert!(rows[3].starts_with("★ homelab"), "{:?}", rows[3]);
        assert_eq!(HostStore::load(&app.paths.hosts_file()).unwrap().hosts(), app.hosts.hosts());

        // Favoriting prod-web-1 moves it up and the selection follows it.
        tap(&mut app, key(KeyCode::End));
        assert_eq!(app.selected_host().unwrap().name, "prod-web-1");
        tap(&mut app, key(KeyCode::Char('f')));
        let message = app.visible_message().unwrap();
        assert_eq!(message.text, "Added prod-web-1 to favorites.");
        assert!(app.hosts.get("prod-web-1").unwrap().favorite);
        assert_eq!(app.host_selection, 1, "homelab, prod-web-1, nas");
        assert_eq!(app.selected_host().unwrap().name, "prod-web-1");
        let rows = render(&mut app);
        assert!(rows[3].starts_with("★ homelab"), "{:?}", rows[3]);
        assert!(rows[4].starts_with("★ prod-web-1"), "{:?}", rows[4]);
        assert!(rows[5].starts_with("  nas"), "{:?}", rows[5]);
        assert!(
            HostStore::load(&app.paths.hosts_file()).unwrap().get("prod-web-1").unwrap().favorite
        );

        // Un-favoriting moves it back down; the selection stays on it.
        tap(&mut app, key(KeyCode::Char('f')));
        let message = app.visible_message().unwrap();
        assert_eq!(message.text, "Removed prod-web-1 from favorites.");
        assert_eq!(app.host_selection, 2, "homelab, nas, prod-web-1");
        assert_eq!(app.selected_host().unwrap().name, "prod-web-1");
        let rows = render(&mut app);
        assert!(rows[5].starts_with("  prod-web-1"), "{:?}", rows[5]);
        assert_eq!(HostStore::load(&app.paths.hosts_file()).unwrap().hosts(), app.hosts.hosts());
    }

    #[test]
    fn host_list_help_and_quit_shortcuts() {
        // q quits the host list.
        let (_dir, mut app) = test_app(HOSTS);
        tap(&mut app, key(KeyCode::Char('q')));
        assert!(app.should_quit());

        // Ctrl+C quits the host list and search focus.
        let (_dir, mut app) = test_app(HOSTS);
        tap(&mut app, ctrl('c'));
        assert!(app.should_quit());

        let (_dir, mut app) = test_app(HOSTS);
        tap(&mut app, key(KeyCode::Char('/')));
        tap(&mut app, ctrl('c'));
        assert!(app.should_quit());

        // Alt+Q quits.
        let (_dir, mut app) = test_app(HOSTS);
        tap(&mut app, alt('q'));
        assert!(app.should_quit());

        // Help opens with '?' and closes with Esc, Enter, '?' or 'q' without quitting.
        let (_dir, mut app) = test_app(HOSTS);
        for close in [
            key(KeyCode::Esc),
            key(KeyCode::Enter),
            key(KeyCode::Char('?')),
            key(KeyCode::Char('q')),
            key(KeyCode::Char('Q')),
        ] {
            tap(&mut app, key(KeyCode::Char('?')));
            assert_eq!(app.overlay, Some(Overlay::Help));
            tap(&mut app, close);
            assert!(app.overlay.is_none());
            assert!(!app.should_quit());
        }
        // Unrelated keys keep Help open.
        tap(&mut app, key(KeyCode::Char('?')));
        tap(&mut app, key(KeyCode::Char('x')));
        assert_eq!(app.overlay, Some(Overlay::Help));

        // Alt+C on Help returns to the host list.
        tap(&mut app, alt('c'));
        assert_eq!(app.mode, Mode::HostList);
        assert!(app.overlay.is_none());

        // Alt+Q and Ctrl+C quit even with the overlay open.
        tap(&mut app, key(KeyCode::Char('?')));
        tap(&mut app, alt('q'));
        assert!(app.should_quit());

        let (_dir, mut app) = test_app(HOSTS);
        tap(&mut app, key(KeyCode::Char('?')));
        tap(&mut app, ctrl('c'));
        assert!(app.should_quit());
    }

    #[test]
    fn help_overlay_lists_shortcuts_macros_and_scrollback() {
        let (_dir, mut app) = test_app(HOSTS);
        tap(&mut app, key(KeyCode::Char('?')));
        let rows = render_at(&mut app, 100, 40);
        let text = rows.join("\n");
        for expected in [
            "Help",
            "Host list",
            "Alt+T cycle theme · Alt+C host list · Alt+Q quit · Ctrl+C quit",
            "Terminal",
            "Keys are forwarded to the shell, including Ctrl+S / Ctrl+Q.",
            "Macros run before forwarding:",
            "F1 git status",
            "F2 history",
            "F3 clear",
            "Scrollback (5000 lines)",
            "Shift+PgUp / Shift+PgDn page · Shift+Home top · Shift+End live",
            "Typing any key returns to the live view.",
            "Prompts",
            "Enter submit · Esc cancel (passphrase skips key; password aborts)",
            "Esc / Enter / ? / q close this help",
        ] {
            assert!(text.contains(expected), "help is missing {expected:?}:\n{text}");
        }
    }

    #[test]
    fn search_completion_in_host_list_clears_filter_for_unmatched_rename() {
        let (_dir, mut app) = test_app(HOSTS);
        // Filter to "web" (only prod-web-1 matches), then rename it so it no
        // longer matches the active filter.
        tap(&mut app, key(KeyCode::Char('/')));
        type_text(&mut app, "web");
        tap(&mut app, key(KeyCode::Enter));
        assert_eq!(app.filtered_hosts().len(), 1);
        tap(&mut app, key(KeyCode::Char('e')));
        assert_eq!(edit_state(&mut app).original_name.as_deref(), Some("prod-web-1"));
        tap(&mut app, ctrl('u'));
        type_text(&mut app, "edge-1");
        tap(&mut app, key(KeyCode::Enter));
        assert!(app.overlay.is_none());
        assert!(app.host_query.is_empty(), "filter is cleared so the saved host stays visible");
        assert_eq!(app.visible_message().unwrap().text, "Updated host edge-1.");
        assert_eq!(app.selected_host().unwrap().name, "edge-1");
        assert!(app.hosts.get("prod-web-1").is_none());
        assert_eq!(app.hosts.get("edge-1").unwrap().theme.as_deref(), Some("dracula"));

        // Adding a matching host under a filter keeps the filter.
        tap(&mut app, key(KeyCode::Char('/')));
        type_text(&mut app, "edge");
        tap(&mut app, key(KeyCode::Enter));
        tap(&mut app, key(KeyCode::Char('n')));
        {
            let edit = edit_state(&mut app);
            edit.name = "edge-2".into();
            edit.address = "10.9.9.9".into();
            edit.port = "22".into();
            edit.user = "u".into();
            edit.field = EditField::User;
        }
        tap(&mut app, key(KeyCode::Enter));
        assert_eq!(app.host_query, "edge");
        assert_eq!(app.filtered_hosts().len(), 2);
        assert_eq!(app.selected_host().unwrap().name, "edge-2");
    }

    // ----- terminal & sessions --------------------------------------------

    #[test]
    fn session_stages_connect_and_render_output() {
        let (_dir, mut app) = test_app(HOSTS);
        tap(&mut app, key(KeyCode::Enter)); // homelab (favorite first)
        let id = app.active_session_id().unwrap();
        let mut rx = app.take_test_session_commands().unwrap();
        assert!(drain(&mut rx).is_empty());

        let rows = render(&mut app);
        assert!(rows[10].contains("Connecting…"), "{rows:#?}");
        assert!(rows[11].contains("root@192.168.1.50:22"), "{:?}", rows[11]);

        app.handle_session_event(id, SshEvent::Stage(SessionStage::Authenticating));
        assert_eq!(app.terminal.as_ref().unwrap().stage, SessionStage::Authenticating);
        let rows = render(&mut app);
        assert!(rows[10].contains("Authenticating…"), "{rows:#?}");
        assert!(rows[23].contains("authenticating…"), "{:?}", rows[23]);
        assert!(rows[23].contains("Connecting to root@192.168.1.50:22…"), "{:?}", rows[23]);

        app.handle_session_event(id, SshEvent::Stage(SessionStage::OpeningSession));
        let rows = render(&mut app);
        assert!(rows[10].contains("Opening shell…"), "{rows:#?}");
        assert!(rows[23].contains("opening shell…"), "{:?}", rows[23]);

        app.handle_session_event(
            id,
            SshEvent::Connected {
                host: "192.168.1.50".into(),
                user: "root".into(),
                address: "192.168.1.50".into(),
                port: 22,
                cols: 80,
                rows: 23,
            },
        );
        assert!(app.terminal.as_ref().unwrap().connected);
        let message = app.visible_message().unwrap();
        assert_eq!(message.kind, MessageKind::Success);
        assert_eq!(message.text, "Connected to root@192.168.1.50:22.");
        let rows = render(&mut app);
        assert!(!rows.iter().any(|row| row.contains("Connecting…")), "{rows:#?}");
        assert!(rows[23].contains("connected"), "{:?}", rows[23]);
        assert!(rows[23].contains("Connected to root@192.168.1.50:22."), "{:?}", rows[23]);

        app.handle_session_event(id, SshEvent::Data(b"hello from the shell\r\n$ ".to_vec()));
        let rows = render(&mut app);
        assert!(rows[0].starts_with("hello from the shell"), "{:?}", rows[0]);
        assert!(rows[1].starts_with("$"), "{:?}", rows[1]);

        // Once the transient message expires the right side shows theme + macros.
        app.expire_status_at(Instant::now() + STATUS_TTL + Duration::from_millis(1));
        assert!(app.visible_message().is_none());
        let rows = render_at(&mut app, 160, 24);
        let bar = &rows[23];
        assert!(bar.contains("homelab"), "{bar:?}");
        assert!(bar.contains("root@192.168.1.50:22"), "{bar:?}");
        assert!(bar.contains("connected"), "{bar:?}");
        assert!(bar.contains("theme: Zack Dark"), "{bar:?}");
        assert!(bar.contains("F1 git status"), "{bar:?}");
        assert!(bar.contains("F2 history"), "{bar:?}");
        assert!(bar.contains("F3 clear"), "{bar:?}");
        assert!(bar.ends_with("F3 clear"), "{bar:?}");
    }

    #[test]
    fn stale_session_events_are_ignored() {
        let (_dir, mut app) = test_app(HOSTS);
        let (id, mut rx) = connect_ready(&mut app, "homelab");

        app.handle_session_event(id + 7, SshEvent::Data(b"stale output".to_vec()));
        app.handle_session_event(
            id + 7,
            SshEvent::Disconnected { reason: "boom".into(), clean: false },
        );
        app.handle_session_event(id + 7, SshEvent::Failed { message: "nope".into() });
        app.handle_session_event(
            id + 7,
            SshEvent::AuthPrompt {
                kind: AuthPromptKind::Password,
                host: "h".into(),
                user: "u".into(),
                message: "m".into(),
            },
        );
        assert!(app.overlay.is_none());
        assert!(app.session.is_some());
        assert!(app.terminal.as_ref().unwrap().connected);
        let rows = render(&mut app);
        assert!(!rows.join("\n").contains("stale output"));

        // After leaving the terminal, late events from the old session are ignored too.
        tap(&mut app, alt('c'));
        assert_eq!(app.mode, Mode::HostList);
        assert!(app.session.is_none());
        let commands = drain(&mut rx);
        assert!(commands.contains(&SessionCommand::Disconnect), "{commands:?}");

        app.handle_session_event(id, SshEvent::Data(b"late output".to_vec()));
        app.handle_session_event(id, SshEvent::Disconnected { reason: "late".into(), clean: true });
        assert!(app.overlay.is_none());
        assert_eq!(app.mode, Mode::HostList);
        let rows = render(&mut app);
        assert!(!rows.join("\n").contains("late output"));
        assert_eq!(app.selected_host().unwrap().name, "homelab");
    }

    #[test]
    fn disconnected_shows_session_ended_overlay_with_actions() {
        let (_dir, mut app) = test_app(HOSTS);
        let (id, mut rx) = connect_ready(&mut app, "prod-web-1");
        assert_eq!(app.theme_id(), "dracula");
        app.message = None;

        let reason = "Connection to the remote host was closed.";
        app.handle_session_event(id, SshEvent::Disconnected { reason: reason.into(), clean: true });
        assert!(app.session.is_none());
        assert!(app.active_session_id.is_none());
        assert_eq!(app.mode, Mode::Terminal);
        assert!(!app.terminal.as_ref().unwrap().connected);
        let Some(Overlay::SessionEnded(state)) = &app.overlay else {
            panic!("expected session ended overlay, got {:?}", app.overlay);
        };
        assert_eq!(state.title, "Session ended");
        assert_eq!(state.message, reason);
        assert!(state.clean);
        assert_eq!(state.config.name, "prod-web-1");
        assert_eq!(state.host_theme.as_deref(), Some("dracula"));
        let message = app.visible_message().unwrap();
        assert_eq!(message.kind, MessageKind::Success);
        assert_eq!(message.text, reason);

        let rows = render_at(&mut app, 100, 30);
        let text = rows.join("\n");
        assert!(text.contains("Session ended"), "{text}");
        assert!(text.contains(reason), "{text}");
        assert!(text.contains("Endpoint: deploy@203.0.113.10:22"), "{text}");
        assert!(text.contains("[R] Reconnect   [H] Host list   [Q] Quit"), "{text}");
        assert!(text.contains("Esc returns to the host list."), "{text}");
        assert!(rows[29].contains("disconnected"), "{:?}", rows[29]);

        // Unrelated keys keep the dialog open; Alt+T is not active and input is not forwarded.
        tap(&mut app, key(KeyCode::Char('x')));
        assert!(matches!(app.overlay, Some(Overlay::SessionEnded(_))));
        tap(&mut app, alt('t'));
        assert!(matches!(app.overlay, Some(Overlay::SessionEnded(_))));
        assert_eq!(app.settings.theme, "zack-dark");
        assert_eq!(app.theme_id(), "dracula");
        assert!(drain(&mut rx).is_empty());

        // Esc returns to the host list with the selection on the previous host.
        tap(&mut app, key(KeyCode::Esc));
        assert_eq!(app.mode, Mode::HostList);
        assert!(app.overlay.is_none());
        assert!(app.terminal.is_none());
        assert_eq!(app.selected_host().unwrap().name, "prod-web-1");
        assert_eq!(app.theme_id(), "zack-dark");
        assert!(drain(&mut rx).is_empty());

        // Connecting again and failing shows the failure dialog.
        tap(&mut app, key(KeyCode::Enter));
        let id2 = app.active_session_id().unwrap();
        assert_eq!(id2, id + 1);
        let mut rx2 = app.take_test_session_commands().unwrap();
        app.handle_session_event(id2, SshEvent::Failed { message: "connection refused".into() });
        let Some(Overlay::SessionEnded(state)) = &app.overlay else {
            panic!("expected session ended overlay, got {:?}", app.overlay);
        };
        assert_eq!(state.title, "Connection failed");
        assert!(!state.clean);
        assert_eq!(state.message, "connection refused");
        assert_eq!(state.host_theme.as_deref(), Some("dracula"));
        assert_eq!(state.config.name, "prod-web-1");
        let message = app.visible_message().unwrap();
        assert_eq!(
            (message.kind, message.text.as_str()),
            (MessageKind::Error, "connection refused")
        );
        let rows = render_at(&mut app, 100, 30);
        let text = rows.join("\n");
        assert!(text.contains("Connection failed"), "{text}");
        assert!(text.contains("connection refused"), "{text}");

        // R reconnects with the same config and host theme.
        tap(&mut app, key(KeyCode::Char('r')));
        assert!(app.overlay.is_none());
        assert_eq!(app.mode, Mode::Terminal);
        let id3 = app.active_session_id().unwrap();
        assert_eq!(id3, id2 + 1);
        let _rx3 = app.take_test_session_commands().unwrap();
        let view = app.terminal.as_ref().unwrap();
        assert_eq!(view.config.name, "prod-web-1");
        assert_eq!(view.host_theme.as_deref(), Some("dracula"));
        assert_eq!(view.stage, SessionStage::Connecting);
        assert_eq!(app.theme_id(), "dracula");
        assert_eq!(app.visible_message().unwrap().text, "Connecting to deploy@203.0.113.10:22…");
        assert!(drain(&mut rx2).is_empty());
    }

    #[test]
    fn session_ended_overlay_handles_shifted_letters_and_quit() {
        // Shift+H returns to the host list.
        let (_dir, mut app) = test_app(HOSTS);
        let (id, _rx) = connect_ready(&mut app, "homelab");
        app.handle_session_event(id, SshEvent::Disconnected { reason: "bye".into(), clean: true });
        tap(&mut app, mod_key(KeyCode::Char('H'), KeyModifiers::SHIFT));
        assert_eq!(app.mode, Mode::HostList);
        assert!(app.overlay.is_none());

        // Shift+R reconnects.
        let (_dir, mut app) = test_app(HOSTS);
        let (id, _rx) = connect_ready(&mut app, "homelab");
        app.handle_session_event(id, SshEvent::Disconnected { reason: "bye".into(), clean: true });
        tap(&mut app, mod_key(KeyCode::Char('R'), KeyModifiers::SHIFT));
        assert_eq!(app.mode, Mode::Terminal);
        assert!(app.overlay.is_none());
        assert!(app.active_session_id().is_some());

        // Q quits, lowercase q quits as well.
        for close in
            [KeyEvent::new(KeyCode::Char('Q'), KeyModifiers::SHIFT), key(KeyCode::Char('q'))]
        {
            let (_dir, mut app) = test_app(HOSTS);
            let (id, _rx) = connect_ready(&mut app, "homelab");
            app.handle_session_event(id, SshEvent::Failed { message: "boom".into() });
            tap(&mut app, close);
            assert!(app.should_quit());
        }
    }

    #[test]
    fn alt_c_leaves_terminal_from_overlays_and_disconnects() {
        // From an auth prompt during connection setup.
        let (_dir, mut app) = test_app(HOSTS);
        tap(&mut app, key(KeyCode::Enter));
        let mut rx = app.take_test_session_commands().unwrap();
        let id = app.active_session_id().unwrap();
        app.handle_session_event(
            id,
            SshEvent::AuthPrompt {
                kind: AuthPromptKind::Password,
                host: "homelab".into(),
                user: "root".into(),
                message: "root@homelab's password:".into(),
            },
        );
        assert!(matches!(app.overlay, Some(Overlay::AuthPrompt(_))));
        tap(&mut app, alt('c'));
        assert_eq!(app.mode, Mode::HostList);
        assert!(app.overlay.is_none());
        assert!(app.session.is_none());
        assert!(app.terminal.is_none());
        let commands = drain(&mut rx);
        assert!(commands.contains(&SessionCommand::Disconnect), "{commands:?}");

        // From the session-ended overlay.
        tap(&mut app, key(KeyCode::Enter));
        let id2 = app.active_session_id().unwrap();
        let _rx2 = app.take_test_session_commands().unwrap();
        app.handle_session_event(id2, SshEvent::Failed { message: "x".into() });
        assert!(matches!(app.overlay, Some(Overlay::SessionEnded(_))));
        tap(&mut app, alt('c'));
        assert_eq!(app.mode, Mode::HostList);
        assert!(app.overlay.is_none());
        assert!(app.session.is_none());

        // From the help overlay inside a live terminal session.
        let (_id3, _rx3) = connect_ready(&mut app, "homelab");
        tap(&mut app, key(KeyCode::Char('?')));
        // '?' is typed into the shell, not the help dialog, outside of overlays.
        assert!(app.overlay.is_none());
        tap(&mut app, alt('c'));
        assert_eq!(app.mode, Mode::HostList);
    }

    #[test]
    fn terminal_keys_are_forwarded_with_xterm_encoding() {
        let (_dir, mut app) = test_app(HOSTS);
        let (_id, mut rx) = connect_ready(&mut app, "homelab");
        assert!(drain(&mut rx).is_empty());

        type_text(&mut app, "ls -la");
        assert_eq!(
            inputs(&drain(&mut rx)),
            vec![
                b"l".to_vec(),
                b"s".to_vec(),
                b" ".to_vec(),
                b"-".to_vec(),
                b"l".to_vec(),
                b"a".to_vec()
            ]
        );

        for event in [
            key(KeyCode::Enter),
            key(KeyCode::Tab),
            key(KeyCode::Backspace),
            key(KeyCode::Esc),
            key(KeyCode::Up),
            key(KeyCode::Down),
            key(KeyCode::Right),
            key(KeyCode::Left),
            key(KeyCode::Home),
            key(KeyCode::End),
            key(KeyCode::PageUp),
            key(KeyCode::PageDown),
            key(KeyCode::Delete),
            key(KeyCode::Insert),
            key(KeyCode::F(5)),
            key(KeyCode::F(12)),
        ] {
            tap(&mut app, event);
        }
        assert_eq!(
            inputs(&drain(&mut rx)),
            vec![
                b"\r".to_vec(),
                b"\t".to_vec(),
                vec![0x7f],
                vec![0x1b],
                b"\x1b[A".to_vec(),
                b"\x1b[B".to_vec(),
                b"\x1b[C".to_vec(),
                b"\x1b[D".to_vec(),
                b"\x1b[H".to_vec(),
                b"\x1b[F".to_vec(),
                b"\x1b[5~".to_vec(),
                b"\x1b[6~".to_vec(),
                b"\x1b[3~".to_vec(),
                b"\x1b[2~".to_vec(),
                b"\x1b[15~".to_vec(),
                b"\x1b[24~".to_vec(),
            ]
        );

        // Ctrl keys (including XON/XOFF and Ctrl+C) are forwarded, never treated as quit.
        for ch in ['c', 's', 'q', 'd', 'z', '\\', 'm'] {
            tap(&mut app, ctrl(ch));
        }
        assert!(!app.should_quit());
        assert_eq!(
            inputs(&drain(&mut rx)),
            vec![
                vec![0x03],
                vec![0x13],
                vec![0x11],
                vec![0x04],
                vec![0x1a],
                vec![0x1c],
                vec![0x0d],
            ]
        );

        // Shift+Tab, Alt+letter and Alt-modified control keys.
        tap(&mut app, mod_key(KeyCode::BackTab, KeyModifiers::SHIFT));
        tap(&mut app, alt('x'));
        tap(&mut app, KeyEvent::new(KeyCode::Up, KeyModifiers::CONTROL));
        tap(&mut app, KeyEvent::new(KeyCode::Right, KeyModifiers::ALT));
        assert_eq!(
            inputs(&drain(&mut rx)),
            vec![
                b"\x1b[Z".to_vec(),
                b"\x1bx".to_vec(),
                b"\x1b[1;5A".to_vec(),
                b"\x1b[1;3C".to_vec(),
            ]
        );

        // Release events are ignored; key repeats are delivered like presses.
        app.handle_key(KeyEvent { kind: KeyEventKind::Release, ..key(KeyCode::Char('a')) });
        assert!(drain(&mut rx).is_empty());
        app.handle_key(KeyEvent { kind: KeyEventKind::Repeat, ..key(KeyCode::Char('a')) });
        assert_eq!(inputs(&drain(&mut rx)), vec![b"a".to_vec()]);
    }

    #[test]
    fn input_is_dropped_while_not_connected_and_reports_send_failures() {
        let (_dir, mut app) = test_app(HOSTS);
        tap(&mut app, key(KeyCode::Enter));
        let id = app.active_session_id().unwrap();
        let mut rx = app.take_test_session_commands().unwrap();

        // Typing and pasting before the shell is ready is dropped silently.
        type_text(&mut app, "ls");
        tap(&mut app, key(KeyCode::Enter));
        app.handle_paste("pasted".into());
        assert!(drain(&mut rx).is_empty());
        assert!(app.visible_message().unwrap().text.starts_with("Connecting to "));

        // Macros that send input report "Not connected." while still setting up.
        tap(&mut app, key(KeyCode::F(1)));
        let message = app.visible_message().unwrap();
        assert_eq!((message.kind, message.text.as_str()), (MessageKind::Warning, "Not connected."));
        assert!(drain(&mut rx).is_empty());

        // Once connected, the same macro is delivered.
        let config = app.terminal.as_ref().unwrap().config.clone();
        app.handle_session_event(
            id,
            SshEvent::Connected {
                host: config.address.clone(),
                user: config.user.clone(),
                address: config.address.clone(),
                port: config.port,
                cols: 80,
                rows: 23,
            },
        );
        tap(&mut app, key(KeyCode::F(1)));
        assert_eq!(inputs(&drain(&mut rx)), vec![b"git status --short --branch\r".to_vec()]);

        // If the session task has gone away, input fails with a warning.
        drop(rx);
        tap(&mut app, key(KeyCode::Char('a')));
        let message = app.visible_message().unwrap();
        assert_eq!(
            (message.kind, message.text.as_str()),
            (MessageKind::Warning, "Could not send input: the session has ended.")
        );
        // Pasted data fails the same way (send_input reports it too).
        app.handle_paste("more".into());
        assert_eq!(app.visible_message().unwrap().kind, MessageKind::Warning);
    }

    #[test]
    fn default_macros_fire_before_forwarding() {
        let (_dir, mut app) = test_app(HOSTS);
        let (_id, mut rx) = connect_ready(&mut app, "homelab");
        tap(&mut app, key(KeyCode::F(1)));
        tap(&mut app, key(KeyCode::F(2)));
        tap(&mut app, key(KeyCode::F(3)));
        assert_eq!(
            inputs(&drain(&mut rx)),
            vec![
                b"git status --short --branch\r".to_vec(),
                b"history | tail -20\r".to_vec(),
                b"clear\r".to_vec(),
            ]
        );

        // Function keys without a macro are forwarded instead.
        tap(&mut app, key(KeyCode::F(4)));
        tap(&mut app, key(KeyCode::F(5)));
        tap(&mut app, key(KeyCode::F(12)));
        assert_eq!(
            inputs(&drain(&mut rx)),
            vec![b"\x1bOS".to_vec(), b"\x1b[15~".to_vec(), b"\x1b[24~".to_vec()]
        );
    }

    #[test]
    fn custom_macros_can_swallow_override_shortcuts_and_chain_actions() {
        let toml = r#"
[[macros]]
key = "a"
actions = []

[[macros]]
key = "b"
actions = [
  { type = "send", text = "one" },
  { type = "send", text = "two", newline = true },
]

[[macros]]
key = "Alt+q"
actions = [ { type = "send", text = "override", newline = true } ]
"#;
        let macros = MacroEngine::from_toml(toml).unwrap();
        let (_dir, mut app) = test_app_with(80, 24, HOSTS, Some(macros));
        let (_id, mut rx) = connect_ready(&mut app, "homelab");

        // Empty actions: the key is swallowed and nothing is forwarded.
        tap(&mut app, key(KeyCode::Char('a')));
        assert!(drain(&mut rx).is_empty());

        // Multiple send actions run in order; newline defaults to false.
        tap(&mut app, key(KeyCode::Char('b')));
        assert_eq!(inputs(&drain(&mut rx)), vec![b"one".to_vec(), b"two\r".to_vec()]);

        // A macro bound to Alt+q runs instead of the built-in Alt+Q quit shortcut.
        tap(&mut app, alt('q'));
        assert!(!app.should_quit());
        assert_eq!(inputs(&drain(&mut rx)), vec![b"override\r".to_vec()]);

        // 'a' is still swallowed on the second press.
        tap(&mut app, key(KeyCode::Char('a')));
        assert!(drain(&mut rx).is_empty());
    }

    #[test]
    fn macro_quit_and_show_hosts_stop_following_actions() {
        let make_macros = || {
            MacroEngine::from_bindings(vec![
                binding(
                    "F4",
                    vec![
                        Action::Send { text: "before".into(), newline: false },
                        Action::Quit,
                        Action::Send { text: "after".into(), newline: false },
                    ],
                ),
                binding(
                    "F5",
                    vec![
                        Action::Send { text: "x".into(), newline: false },
                        Action::ShowHosts,
                        Action::Send { text: "y".into(), newline: false },
                    ],
                ),
            ])
        };

        let (_dir, mut app) = test_app_with(80, 24, HOSTS, Some(make_macros()));
        let (_id, mut rx) = connect_ready(&mut app, "homelab");
        tap(&mut app, key(KeyCode::F(4)));
        assert!(app.should_quit());
        assert_eq!(inputs(&drain(&mut rx)), vec![b"before".to_vec()]);

        let (_dir, mut app) = test_app_with(80, 24, HOSTS, Some(make_macros()));
        let (_id, mut rx) = connect_ready(&mut app, "homelab");
        tap(&mut app, key(KeyCode::F(5)));
        assert_eq!(app.mode, Mode::HostList);
        assert!(app.session.is_none());
        let commands = drain(&mut rx);
        assert_eq!(inputs(&commands), vec![b"x".to_vec()], "actions after ShowHosts are dropped");
        assert!(commands.contains(&SessionCommand::Disconnect), "{commands:?}");
    }

    #[test]
    fn auth_prompts_mask_input_and_report_secrets() {
        let (_dir, mut app) = test_app(HOSTS);
        tap(&mut app, key(KeyCode::Enter));
        let id = app.active_session_id().unwrap();
        let mut rx = app.take_test_session_commands().unwrap();
        app.handle_session_event(
            id,
            SshEvent::AuthPrompt {
                kind: AuthPromptKind::Passphrase,
                host: "homelab".into(),
                user: "root".into(),
                message: "Enter passphrase for key '/home/root/.ssh/id_ed25519':".into(),
            },
        );
        let Some(Overlay::AuthPrompt(prompt)) = &app.overlay else {
            panic!("expected auth prompt, got {:?}", app.overlay);
        };
        assert_eq!(prompt.kind, AuthPromptKind::Passphrase);
        assert!(prompt.input.is_empty());

        let rows = render_at(&mut app, 100, 30);
        let text = rows.join("\n");
        assert!(text.contains("SSH key passphrase"), "{text}");
        assert!(text.contains("root@homelab"), "{text}");
        assert!(text.contains("Enter passphrase for key '/home/root/.ssh/id_ed25519':"), "{text}");
        assert!(text.contains("Secret: ▏"), "{text}");
        assert!(text.contains("Enter submit · Esc skip this key"), "{text}");

        type_text(&mut app, "s3cret");
        let rows = render_at(&mut app, 100, 30);
        let text = rows.join("\n");
        assert!(text.contains("Secret: ******▏"), "{text}");
        assert!(!text.contains("s3cret"), "the secret must never be rendered:\n{text}");
        assert!(drain(&mut rx).is_empty(), "prompt typing is never sent as shell input");

        // Backspace and Ctrl+U edit the secret.
        tap(&mut app, key(KeyCode::Backspace));
        type_text(&mut app, "!");
        let Some(Overlay::AuthPrompt(prompt)) = &app.overlay else {
            panic!("prompt closed unexpectedly");
        };
        assert_eq!(prompt.input, "s3cre!");
        tap(&mut app, ctrl('u'));
        let Some(Overlay::AuthPrompt(prompt)) = &app.overlay else {
            panic!("prompt closed unexpectedly");
        };
        assert!(prompt.input.is_empty());
        type_text(&mut app, "pw");
        tap(&mut app, key(KeyCode::Enter));
        assert!(app.overlay.is_none());
        assert_eq!(drain(&mut rx), vec![SessionCommand::Secret("pw".into())]);

        // Password prompt.
        app.handle_session_event(
            id,
            SshEvent::AuthPrompt {
                kind: AuthPromptKind::Password,
                host: "homelab".into(),
                user: "root".into(),
                message: "root@homelab's password:".into(),
            },
        );
        let rows = render_at(&mut app, 100, 30);
        let text = rows.join("\n");
        assert!(text.contains("SSH password"), "{text}");
        assert!(text.contains("root@homelab's password:"), "{text}");
        assert!(text.contains("Enter submit · Esc abort authentication"), "{text}");
        type_text(&mut app, "hunter2");
        let rows = render_at(&mut app, 100, 30);
        assert!(rows.join("\n").contains("Secret: *******▏"), "{rows:#?}");
        // Esc cancels (skips the key / aborts authentication) without submitting.
        tap(&mut app, key(KeyCode::Esc));
        assert!(app.overlay.is_none());
        assert_eq!(drain(&mut rx), vec![SessionCommand::Cancel]);

        // Modifier keys do not count as text in prompts; Enter after the session
        // vanished reports a warning instead of panicking.
        app.handle_session_event(
            id,
            SshEvent::AuthPrompt {
                kind: AuthPromptKind::Password,
                host: "homelab".into(),
                user: "root".into(),
                message: "password:".into(),
            },
        );
        app.session = None;
        type_text(&mut app, "x");
        tap(&mut app, key(KeyCode::Enter));
        let message = app.visible_message().unwrap();
        assert_eq!(
            (message.kind, message.text.as_str()),
            (MessageKind::Warning, "The connection is no longer active.")
        );
        assert!(app.overlay.is_none());
    }

    #[test]
    fn alt_t_cycles_theme_override_and_persists_setting() {
        let (_dir, mut app) = test_app(HOSTS);
        connect_ready(&mut app, "prod-web-1"); // host theme: dracula
        assert_eq!(app.theme_id(), "dracula", "host theme beats the global setting");
        assert_eq!(app.theme().name, "Dracula");

        // Terminal Alt+T overrides the host theme and persists the global setting.
        tap(&mut app, alt('t'));
        assert_eq!(app.theme_id(), "solarized-dark");
        assert_eq!(app.theme().name, "Solarized Dark");
        assert_eq!(app.settings.theme, "solarized-dark");
        assert_eq!(Settings::load(&app.paths.settings_file()).unwrap().theme, "solarized-dark");
        assert_eq!(app.visible_message().unwrap().text, "Theme: Solarized Dark");
        // Once the status message expires the bar shows the new theme name.
        app.expire_status_at(Instant::now() + STATUS_TTL + Duration::from_millis(1));
        let rows = render_at(&mut app, 160, 24);
        assert!(rows[23].contains("theme: Solarized Dark"), "{rows:#?}");
        assert!(rows[23].ends_with("F3 clear"), "{:?}", rows[23]);

        tap(&mut app, alt('t'));
        assert_eq!(app.theme_id(), "zack-dark");
        assert_eq!(Settings::load(&app.paths.settings_file()).unwrap().theme, "zack-dark");
        assert_eq!(app.visible_message().unwrap().text, "Theme: Zack Dark");

        tap(&mut app, alt('t'));
        assert_eq!(app.theme_id(), "dracula");
        assert_eq!(app.theme().name, "Dracula");
        assert_eq!(app.session_theme_override.as_deref(), Some("dracula"));

        tap(&mut app, alt('t'));
        assert_eq!(app.theme_id(), "solarized-dark");
        assert_eq!(Settings::load(&app.paths.settings_file()).unwrap().theme, "solarized-dark");

        // Alt+C goes back to the host list, which uses the persisted global theme.
        tap(&mut app, alt('c'));
        assert_eq!(app.mode, Mode::HostList);
        assert_eq!(app.theme_id(), "solarized-dark");
        assert_eq!(app.session_theme_override, None);
        let rows = render(&mut app);
        assert!(rows[0].ends_with("theme: Solarized Dark"), "{:?}", rows[0]);

        // A host without an override follows the global setting.
        let (_id, _rx) = start_session(&mut app, "homelab");
        assert_eq!(app.theme_id(), "solarized-dark");
        tap(&mut app, alt('c'));

        // Host list Alt+T changes the global theme too.
        tap(&mut app, alt('t'));
        assert_eq!(app.settings.theme, "zack-dark");
        assert_eq!(app.theme_id(), "zack-dark");
        assert_eq!(Settings::load(&app.paths.settings_file()).unwrap().theme, "zack-dark");
    }

    #[test]
    fn theme_change_still_applies_in_memory_when_persist_fails() {
        let (_dir, mut app) = test_app(HOSTS);
        fs::remove_file(app.paths.settings_file()).unwrap();
        fs::create_dir(app.paths.settings_file()).unwrap();

        tap(&mut app, alt('t'));
        assert_eq!(app.settings.theme, "dracula");
        assert_eq!(app.theme_id(), "dracula");
        let message = app.visible_message().unwrap();
        assert_eq!(message.kind, MessageKind::Error);
        assert!(message.text.starts_with("Theme: Dracula (not saved: "), "{}", message.text);
        assert!(!app.paths.settings_file().with_file_name("config.toml.tmp").exists());
    }

    #[test]
    fn unknown_host_theme_falls_back_to_the_default() {
        let hosts = r#"
[[host]]
name = "odd"
address = "10.0.0.1"
user = "u"
auth = { type = "agent" }
theme = "does-not-exist"
"#;
        let (_dir, mut app) = test_app(hosts);
        start_session(&mut app, "odd");
        assert_eq!(app.theme().id, "zack-dark");
        assert_eq!(app.theme().name, "Zack Dark");
        // Alt+T cycles from the theme actually in effect.
        tap(&mut app, alt('t'));
        assert_eq!(app.theme_id(), "dracula");
        assert_eq!(app.theme().name, "Dracula");
    }

    #[test]
    fn status_messages_replace_and_expire() {
        let (_dir, mut app) = test_app(HOSTS);
        assert!(app.visible_message().is_none());

        app.set_status(MessageKind::Info, "first");
        assert_eq!(app.visible_message().unwrap().text, "first");
        app.set_status(MessageKind::Warning, "second");
        let message = app.visible_message().unwrap();
        assert_eq!((message.kind, message.text.as_str()), (MessageKind::Warning, "second"));
        let rows = render(&mut app);
        assert!(rows[23].starts_with("second"), "{:?}", rows[23]);
        assert!(!rows[23].contains("first"), "{:?}", rows[23]);

        app.expire_status_at(Instant::now() + STATUS_TTL - Duration::from_secs(1));
        assert!(app.visible_message().is_some());
        app.expire_status_at(Instant::now() + STATUS_TTL + Duration::from_millis(50));
        assert!(app.visible_message().is_none());
        let rows = render(&mut app);
        assert!(rows[23].contains("Enter connect"), "{:?}", rows[23]);
        app.expire_status(); // no-op without a message

        // Theme warnings collapse into a single warning status.
        app.note_theme_warnings(&[]);
        assert!(app.visible_message().is_none());
        app.note_theme_warnings(&["Theme a was skipped: bad".into()]);
        let message = app.visible_message().unwrap();
        assert_eq!(message.kind, MessageKind::Warning);
        assert_eq!(message.text, "Theme a was skipped: bad");
        app.note_theme_warnings(&[
            "Theme a was skipped: bad".into(),
            "Theme b was skipped: worse".into(),
            "Theme c".into(),
        ]);
        assert_eq!(
            app.visible_message().unwrap().text,
            "Theme a was skipped: bad (+2 more theme warnings)"
        );
    }

    #[test]
    fn scrollback_keys_scroll_without_forwarding_and_typing_returns_to_live() {
        let (_dir, mut app) = test_app(HOSTS);
        let (id, mut rx) = connect_ready(&mut app, "homelab");
        let mut data = String::new();
        for i in 1..=60 {
            data.push_str(&format!("line {i:02}\r\n"));
        }
        app.handle_session_event(id, SshEvent::Data(data.into_bytes()));
        app.message = None;

        let rows = render(&mut app);
        let screen = rows[..23].join("\n");
        assert!(screen.contains("line 60"), "{screen}");
        assert!(!screen.contains("line 01"), "{screen}");
        assert!(!rows[23].contains("scrollback"), "{:?}", rows[23]);
        let max = app.terminal.as_ref().unwrap().emulator.max_scroll_offset();
        assert!(max > 22, "expected scrollback history, got {max}");
        assert_eq!(app.terminal.as_ref().unwrap().emulator.scroll_offset(), 0);

        // Shift+PageUp scrolls one page without sending input.
        tap(&mut app, mod_key(KeyCode::PageUp, KeyModifiers::SHIFT));
        let offset = app.terminal.as_ref().unwrap().emulator.scroll_offset();
        assert_eq!(offset, 22);
        assert!(drain(&mut rx).is_empty());
        let rows = render(&mut app);
        assert!(rows[23].contains(&format!("scrollback +{offset}")), "{:?}", rows[23]);
        let screen = rows[..23].join("\n");
        assert!(!screen.contains("line 60"), "scrolled view hides live output:\n{screen}");

        // Shift+PageDown moves back toward live output.
        tap(&mut app, mod_key(KeyCode::PageDown, KeyModifiers::SHIFT));
        assert_eq!(app.terminal.as_ref().unwrap().emulator.scroll_offset(), 0);
        let rows = render(&mut app);
        assert!(!rows[23].contains("scrollback"), "{:?}", rows[23]);

        // Shift+Home jumps to the oldest line, Shift+End back to live.
        tap(&mut app, mod_key(KeyCode::Home, KeyModifiers::SHIFT));
        let offset = app.terminal.as_ref().unwrap().emulator.scroll_offset();
        assert_eq!(offset, max);
        let rows = render(&mut app);
        assert!(rows[23].contains(&format!("scrollback +{offset}")), "{:?}", rows[23]);
        assert!(rows[..23].join("\n").contains("line 01"), "{rows:#?}");
        tap(&mut app, mod_key(KeyCode::End, KeyModifiers::SHIFT));
        assert_eq!(app.terminal.as_ref().unwrap().emulator.scroll_offset(), 0);
        assert!(drain(&mut rx).is_empty(), "scroll keys are never forwarded");

        // Shift+PageUp then typing: the view snaps to live and the key is sent.
        tap(&mut app, mod_key(KeyCode::PageUp, KeyModifiers::SHIFT));
        assert!(!app.terminal.as_ref().unwrap().emulator.is_at_bottom());
        tap(&mut app, key(KeyCode::Char('x')));
        assert!(app.terminal.as_ref().unwrap().emulator.is_at_bottom());
        assert_eq!(inputs(&drain(&mut rx)), vec![b"x".to_vec()]);
    }

    #[test]
    fn paste_routes_to_the_active_input_context() {
        // Terminal: raw bytes, snapping back to live output first.
        let (_dir, mut app) = test_app(HOSTS);
        let (id, mut rx) = connect_ready(&mut app, "homelab");
        app.handle_session_event(id, SshEvent::Data("a\r\nb\r\nc\r\n".repeat(30).into_bytes()));
        app.terminal.as_mut().unwrap().emulator.scroll_to_top();
        assert!(!app.terminal.as_ref().unwrap().emulator.is_at_bottom());
        app.handle_paste("echo hi\n".into());
        assert!(app.terminal.as_ref().unwrap().emulator.is_at_bottom());
        assert_eq!(inputs(&drain(&mut rx)), vec![b"echo hi\n".to_vec()]);
        // Empty pastes are ignored.
        app.handle_paste(String::new());
        assert!(drain(&mut rx).is_empty());

        // Auth prompt: control characters are stripped; nothing reaches the shell.
        app.handle_session_event(
            id,
            SshEvent::AuthPrompt {
                kind: AuthPromptKind::Passphrase,
                host: "homelab".into(),
                user: "root".into(),
                message: "passphrase:".into(),
            },
        );
        app.handle_paste("sec ret\r\n\x01".into());
        let Some(Overlay::AuthPrompt(prompt)) = &app.overlay else {
            panic!("expected auth prompt, got {:?}", app.overlay);
        };
        assert_eq!(prompt.input, "sec ret");
        assert!(drain(&mut rx).is_empty());

        // '?' while the prompt is open is part of the secret, not help.
        tap(&mut app, key(KeyCode::Char('?')));
        let Some(Overlay::AuthPrompt(prompt)) = &app.overlay else {
            panic!("expected auth prompt, got {:?}", app.overlay);
        };
        assert_eq!(prompt.input, "sec ret?");
        tap(&mut app, key(KeyCode::Esc));
        assert!(app.overlay.is_none());
        let _ = drain(&mut rx);

        // Pastes into overlays that are not text inputs are ignored.
        tap(&mut app, alt('c'));
        tap(&mut app, key(KeyCode::Char('?')));
        app.handle_paste("ignored".into());
        assert_eq!(app.overlay, Some(Overlay::Help));
        tap(&mut app, key(KeyCode::Esc));

        // Host list without search focus ignores paste.
        assert_eq!(app.mode, Mode::HostList);
        app.handle_paste("alsopasted".into());
        assert!(app.host_query.is_empty());

        // Host editor: paste goes into the focused field, control chars stripped.
        tap(&mut app, key(KeyCode::Char('n')));
        app.handle_paste("my host\x07".into());
        assert_eq!(edit_state(&mut app).name, "my host");
        // Port field only keeps digits (and at most five).
        edit_state(&mut app).field = EditField::Port;
        tap(&mut app, ctrl('u'));
        app.handle_paste("22ab222".into());
        assert_eq!(edit_state(&mut app).port, "22222");
        // Non-text rows ignore pastes.
        edit_state(&mut app).field = EditField::Favorite;
        app.handle_paste("x".into());
        assert_eq!(edit_state(&mut app).name, "my host");
        tap(&mut app, key(KeyCode::Esc));

        // Confirm-delete overlay ignores paste.
        tap(&mut app, key(KeyCode::Char('d')));
        app.handle_paste("y".into());
        assert!(matches!(app.overlay, Some(Overlay::ConfirmDelete { .. })));
        tap(&mut app, key(KeyCode::Esc));

        // Host list search: paste appends (minus control chars) and resets selection.
        tap(&mut app, key(KeyCode::Char('/')));
        type_text(&mut app, "a"); // matches all three hosts
        assert_eq!(app.filtered_hosts().len(), 3);
        tap(&mut app, key(KeyCode::Down));
        assert_eq!(app.host_selection, 1);
        app.handle_paste("\x03s".into());
        assert_eq!(app.host_query, "as");
        assert_eq!(app.host_selection, 0);
        assert_eq!(app.filtered_hosts().len(), 1);
        assert_eq!(app.selected_host().unwrap().name, "nas");

        // Terminal paste before connecting is dropped.
        tap(&mut app, key(KeyCode::Enter)); // leave search focus, filter stays
        assert!(!app.search_focus);
        tap(&mut app, key(KeyCode::Enter)); // connect selected host
        assert_eq!(app.mode, Mode::Terminal);
        app.handle_paste("too early".into());
        let mut rx2 = app.take_test_session_commands().unwrap();
        assert!(drain(&mut rx2).is_empty());
    }

    #[test]
    fn session_ended_overlay_ignores_paste() {
        let (_dir, mut app) = test_app(HOSTS);
        let (id, _rx) = connect_ready(&mut app, "homelab");
        app.handle_session_event(id, SshEvent::Failed { message: "boom".into() });
        assert!(matches!(app.overlay, Some(Overlay::SessionEnded(_))));
        app.handle_paste("r".into());
        assert!(matches!(app.overlay, Some(Overlay::SessionEnded(_))));
        assert!(app.session.is_none());
    }

    #[test]
    fn resize_updates_layout_and_notifies_active_session() {
        let (_dir, mut app) = test_app(HOSTS);
        let (_id, mut rx) = connect_ready(&mut app, "homelab");
        let view = app.terminal.as_ref().unwrap();
        assert_eq!((view.cols, view.rows), (80, 23));
        assert_eq!(view.emulator.dimensions(), (23, 80));

        app.handle_resize(100, 40);
        // Wide layout: sidebar + divider take 31 columns, tab bar and status
        // bar take one row each.
        assert_eq!(drain(&mut rx), vec![SessionCommand::Resize { cols: 69, rows: 38 }]);
        let view = app.terminal.as_ref().unwrap();
        assert_eq!((view.cols, view.rows), (69, 38));
        assert_eq!(view.emulator.dimensions(), (38, 69));
        let rows = render_at(&mut app, 100, 40);
        assert!(rows[39].contains("homelab"), "{:?}", rows[39]);

        // A resize that does not change the size is ignored.
        app.handle_resize(100, 40);
        assert!(drain(&mut rx).is_empty());

        // Zero-sized reports are clamped to 1x1 (one terminal row plus status bar).
        app.handle_resize(0, 0);
        let view = app.terminal.as_ref().unwrap();
        assert_eq!((view.cols, view.rows), (1, 1));
        assert_eq!(view.emulator.dimensions(), (1, 1));
        assert_eq!(drain(&mut rx), vec![SessionCommand::Resize { cols: 1, rows: 1 }]);
        let _ = render_at(&mut app, 1, 1);
        let _ = render_at(&mut app, 100, 40);

        // Leaving the terminal drops the session; resizing in host-list mode
        // sends nothing but updates the size used for the next connection.
        tap(&mut app, alt('c'));
        let _ = drain(&mut rx);
        app.handle_resize(90, 30);
        assert!(drain(&mut rx).is_empty());
        let _ = render_at(&mut app, 90, 30);

        tap(&mut app, key(KeyCode::Enter));
        let view = app.terminal.as_ref().unwrap();
        assert_eq!((view.cols, view.rows), (59, 28));
        assert_eq!(view.emulator.dimensions(), (28, 59));
    }

    #[test]
    fn overlays_render_at_tiny_sizes_without_panicking() {
        let (_dir, mut app) = test_app(HOSTS);
        let host = app.hosts.get("prod-web-1").unwrap().clone();

        let mut key_edit = HostEditState::new_host();
        key_edit.auth =
            AuthConfig::Key { path: "~/.ssh/a-very-long-key-path-that-overflows".into() };
        key_edit.field = EditField::KeyPath;
        let mut overlays = vec![
            Overlay::Help,
            Overlay::HostEdit(HostEditState::new_host()),
            Overlay::HostEdit(key_edit),
            Overlay::ConfirmDelete { name: "prod-web-1".into() },
            Overlay::AuthPrompt(AuthPromptState {
                kind: AuthPromptKind::Password,
                host: "homelab".into(),
                user: "root".into(),
                message: "root@homelab's password:".into(),
                input: "secret".into(),
            }),
            Overlay::SessionEnded(SessionEndedState {
                title: "Connection failed",
                message: "a long failure message ".repeat(20),
                endpoint: host.endpoint(),
                clean: false,
                config: SessionConfig::from_host(&host),
                host_theme: host.theme.clone(),
            }),
        ];
        let mut failing_edit = HostEditState::from_host(&host);
        failing_edit.error = Some("E".repeat(300));
        overlays.push(Overlay::HostEdit(failing_edit));

        let sizes =
            [(80, 24), (100, 40), (40, 12), (20, 8), (6, 4), (2, 1), (1, 1), (1, 10), (10, 1)];
        for overlay in &overlays {
            app.overlay = Some(overlay.clone());
            for (width, height) in sizes {
                let rows = render_at(&mut app, width, height);
                assert_eq!(rows.len(), usize::from(height));
            }
        }
        app.overlay = None;
        for (width, height) in sizes {
            let rows = render_at(&mut app, width, height);
            assert_eq!(rows.len(), usize::from(height));
        }
    }

    // ----- wide layout ----------------------------------------------------

    #[test]
    fn wide_host_list_renders_sidebar_dashboard_tabbar_and_details() {
        let (_dir, mut app) = test_app_with(120, 32, HOSTS, None);
        let rows = render_at(&mut app, 120, 32);

        // Tab bar: brand on the left, active Home pill, shortcuts on the right.
        assert!(rows[0].contains("◆ ZackSSH"), "{:?}", rows[0]);
        assert!(rows[0].contains("v0.1"), "{:?}", rows[0]);
        assert!(rows[0].contains(" Home "), "{:?}", rows[0]);
        assert!(rows[0].contains("Alt+T theme"), "{:?}", rows[0]);
        assert!(rows[0].contains("? help"), "{:?}", rows[0]);
        assert!(rows[0].contains("Alt+Q quit"), "{:?}", rows[0]);
        // The divider column separates the 30-column sidebar from the main area.
        assert_eq!(rows[0].chars().nth(30), Some('│'), "{:?}", rows[0]);
        assert_eq!(rows[5].chars().nth(30), Some('│'), "{:?}", rows[5]);

        // Sidebar: search field and favorites/hosts sections with counts.
        assert!(rows[2].starts_with("  / Search hosts…"), "{:?}", rows[2]);
        let sidebar: String = rows
            .iter()
            .map(|row| format!("{}\n", row.chars().take(30).collect::<String>()))
            .collect();
        assert!(sidebar.contains("FAVORITES"), "{sidebar}");
        assert!(sidebar.contains("HOSTS"), "{sidebar}");
        assert!(sidebar.contains("H homelab"), "{sidebar}");
        assert!(sidebar.contains("N nas"), "{sidebar}");
        assert!(sidebar.contains("PW prod-web-1"), "{sidebar}");
        // The selected host row has the accent bar on the left and a star.
        assert!(rows[5].starts_with('▌'), "{:?}", rows[5]);
        assert!(rows[5].contains("★"), "{:?}", rows[5]);
        // Sidebar footer: theme and primary action.
        assert!(rows[31].contains("n  New host"), "{:?}", rows[31]);
        assert!(rows[31].contains("? Help"), "{:?}", rows[31]);
        assert!(rows[30].contains("Theme Zack Dark"), "{:?}", rows[30]);
        assert!(rows[30].contains("Alt+T"), "{:?}", rows[30]);

        // Dashboard header and host cards.
        assert!(rows[2].contains("Hosts"), "{:?}", rows[2]);
        assert!(rows[2].contains("3 of 3 hosts"), "{:?}", rows[2]);
        assert!(rows[3].contains("Select a host and press Enter to connect."), "{:?}", rows[3]);
        assert!(rows[5].contains("homelab"), "{:?}", rows[5]);
        assert!(rows[5].contains("key"), "{:?}", rows[5]);
        assert!(rows[6].contains("root@192.168.1.50:22"), "{:?}", rows[6]);

        // Details panel for the selected host.
        assert!(rows[5].contains("╭ Host"), "{:?}", rows[5]);
        let main: String = rows
            .iter()
            .map(|row| format!("{}\n", row.chars().skip(31).collect::<String>()))
            .collect();
        for expected in [
            "Address",
            "192.168.1.50",
            "User",
            "root",
            "Port",
            "22",
            "Auth",
            "Theme",
            "Favorite",
            "Enter  Connect",
            "e edit · d delete · f favorite",
            "n new · / search · ? help",
        ] {
            assert!(main.contains(expected), "missing {expected:?} in dashboard:\n{main}");
        }
        assert!(main.contains("deploy@203.0.113.10:22"), "{main}");
    }

    #[test]
    fn wide_terminal_keeps_sidebar_tabbar_and_status_bar() {
        let (_dir, mut app) = test_app_with(120, 32, HOSTS, None);
        let (id, _rx) = connect_ready(&mut app, "homelab");
        let view = app.terminal.as_ref().unwrap();
        assert_eq!((view.cols, view.rows), (89, 30));
        assert_eq!(view.emulator.dimensions(), (30, 89));

        app.handle_session_event(id, SshEvent::Data(b"hello from the shell\r\n$ ".to_vec()));
        let rows = render_at(&mut app, 120, 32);

        // Tab bar: Home is inactive, the live session tab is filled.
        assert!(rows[0].contains(" Home "), "{:?}", rows[0]);
        assert!(rows[0].contains("● homelab"), "{:?}", rows[0]);
        assert!(rows[0].contains("Alt+C hosts"), "{:?}", rows[0]);
        assert!(rows[0].contains("Alt+Q quit"), "{:?}", rows[0]);

        // Sidebar stays visible and marks the connected host with a green dot.
        let sidebar_row: String = rows[5].chars().take(30).collect();
        assert!(sidebar_row.contains("homelab"), "{sidebar_row:?}");
        assert!(sidebar_row.contains("★"), "{sidebar_row:?}");
        assert!(sidebar_row.contains("●"), "{sidebar_row:?}");

        // Terminal content starts right of the divider, below the tab bar.
        let content_row1: String = rows[1].chars().skip(31).collect();
        let content_row2: String = rows[2].chars().skip(31).collect();
        assert_eq!(content_row1, "hello from the shell");
        assert!(content_row2.starts_with("$ "), "{content_row2:?}");
        assert!(rows[1].chars().take(30).all(|ch| ch == ' '), "{:?}", rows[1]);
        assert_eq!(rows[1].chars().nth(30), Some('│'), "{:?}", rows[1]);
        assert!(rows[1].starts_with(&format!("{}│hello from the shell", " ".repeat(30))));

        // Status bar at the bottom of the main area.
        let status: String = rows[31].chars().skip(31).collect();
        assert!(status.contains('●'), "{status:?}");
        assert!(status.contains("homelab"), "{status:?}");
        assert!(status.contains("root@192.168.1.50:22"), "{status:?}");
        assert!(status.contains("connected"), "{status:?}");
        assert!(status.contains("Connected to root@192.168.1.50:22."), "{status:?}");
        // ... while the sidebar footer is still on the left of the same row.
        assert!(rows[31].contains("n  New host"), "{:?}", rows[31]);

        // Leaving the terminal returns to the wide dashboard.
        tap(&mut app, alt('c'));
        let rows = render_at(&mut app, 120, 32);
        assert!(rows[0].contains(" Home "), "{:?}", rows[0]);
        assert!(!rows[0].contains("● homelab"), "{:?}", rows[0]);
        assert!(rows[2].contains("Hosts"), "{:?}", rows[2]);
    }

    #[test]
    fn wide_search_filters_sidebar_and_dashboard() {
        let (_dir, mut app) = test_app_with(120, 32, HOSTS, None);
        tap(&mut app, key(KeyCode::Char('/')));
        assert!(app.search_focus);
        type_text(&mut app, "web");
        assert_eq!(app.host_query, "web");
        let rows = render_at(&mut app, 120, 32);
        let text = rows.join("\n");
        assert!(rows[2].contains("/ web"), "{:?}", rows[2]);
        assert!(rows[2].contains("Hosts  / web"), "{:?}", rows[2]);
        assert!(rows[2].contains("1 of 3 hosts"), "{:?}", rows[2]);
        assert!(rows[3].contains("Type to filter"), "{:?}", rows[3]);
        assert!(rows[5].contains("prod-web-1"), "{:?}", rows[5]);
        assert!(rows[5].contains("agent"), "{:?}", rows[5]);
        assert!(text.matches("prod-web-1").count() >= 3, "{text}");
        assert!(!text.contains("homelab"), "{text}");
        assert!(!text.contains("nas"), "{text}");

        // A query without matches shows empty states in both panes.
        type_text(&mut app, "zzz");
        let rows = render_at(&mut app, 120, 32);
        let text = rows.join("\n");
        assert!(rows[2].contains("/ webzzz"), "{:?}", rows[2]);
        assert!(rows[2].contains("0 of 3 hosts"), "{:?}", rows[2]);
        assert!(text.contains("No hosts match your search."), "{text}");
        assert!(text.contains("Press Esc to clear the filter."), "{text}");

        // Esc clears the filter and closes search focus.
        tap(&mut app, key(KeyCode::Esc));
        assert!(!app.search_focus);
        assert!(app.host_query.is_empty());
        let rows = render_at(&mut app, 120, 32);
        assert!(rows[2].contains("3 of 3 hosts"), "{:?}", rows[2]);
    }

    #[test]
    fn wide_chrome_uses_derived_surfaces() {
        let (_dir, mut app) = test_app_with(120, 32, HOSTS, None);
        let theme = app.theme().clone();
        let backend = TestBackend::new(120, 32);
        let mut terminal = Terminal::new(backend).unwrap();
        let completed = terminal.draw(|frame| app.draw(frame)).unwrap();
        let buffer = completed.buffer;
        let ui = &theme.ui;

        // Sidebar and tab bar sit on darker surfaces than the page.
        assert_eq!(buffer.cell((0, 0)).unwrap().bg, crate::ui::sidebar_bg(ui));
        assert_eq!(buffer.cell((5, 10)).unwrap().bg, crate::ui::sidebar_bg(ui));
        assert_eq!(buffer.cell((60, 0)).unwrap().bg, crate::ui::chrome_bg(ui));
        // Unselected host cards use the raised panel surface.
        assert_eq!(buffer.cell((60, 8)).unwrap().bg, crate::ui::panel_bg(ui));
        // Dialog surfaces are raised above the page background.
        assert_ne!(crate::ui::dialog_bg(ui), ui.bg);
        assert_ne!(crate::ui::sidebar_bg(ui), ui.bg);
        assert_ne!(crate::ui::chrome_bg(ui), ui.bg);
    }

    #[test]
    fn wide_empty_state_offers_onboarding() {
        let (_dir, mut app) = test_app_with(120, 32, "", None);
        let rows = render_at(&mut app, 120, 32);
        let text = rows.join("\n");
        assert!(rows[0].contains("◆ ZackSSH"), "{:?}", rows[0]);
        assert!(text.contains("No hosts yet."), "{text}");
        assert!(text.contains("Press n to add your first host"), "{text}");
        assert!(text.contains("n New host"), "{text}");
        assert!(rows[2].contains("0 of 0 hosts"), "{:?}", rows[2]);
    }

    #[test]
    fn wide_layout_survives_tiny_sizes_and_resize_boundaries() {
        let (_dir, mut app) = test_app_with(120, 32, HOSTS, None);
        for (width, height) in
            [(88, 1), (88, 2), (88, 3), (88, 4), (88, 24), (89, 24), (300, 5), (300, 1), (120, 32)]
        {
            let rows = render_at(&mut app, width, height);
            assert_eq!(rows.len(), usize::from(height), "size {width}x{height}");
        }
        // Overlays also survive wide and very short sizes.
        for overlay in [Overlay::Help, Overlay::ConfirmDelete { name: "nas".into() }] {
            app.overlay = Some(overlay);
            for (width, height) in [(88, 1), (88, 3), (120, 32), (300, 5)] {
                let rows = render_at(&mut app, width, height);
                assert_eq!(rows.len(), usize::from(height), "size {width}x{height}");
            }
        }
        app.overlay = None;

        // Cross the breakpoint while connected: the emulator follows the
        // wide and compact viewports.
        let (_id, mut rx) = connect_ready(&mut app, "homelab");
        assert!(drain(&mut rx).is_empty());
        app.handle_resize(87, 24);
        assert_eq!(drain(&mut rx), vec![SessionCommand::Resize { cols: 87, rows: 23 }]);
        let view = app.terminal.as_ref().unwrap();
        assert_eq!((view.cols, view.rows), (87, 23));
        assert_eq!(view.emulator.dimensions(), (23, 87));
        let rows = render_at(&mut app, 87, 24);
        assert!(rows[23].contains("homelab"), "{:?}", rows[23]);
        assert!(!rows[0].contains("ZackSSH"), "compact terminal has no sidebar/tab bar");
        app.handle_resize(88, 24);
        assert_eq!(drain(&mut rx), vec![SessionCommand::Resize { cols: 57, rows: 22 }]);
        let view = app.terminal.as_ref().unwrap();
        assert_eq!(view.emulator.dimensions(), (22, 57));
    }
}
