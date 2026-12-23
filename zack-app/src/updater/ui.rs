//! The egui side of the updater: the "update available" popup, the release
//! notes view, and the background work that drives `zackssh::updater`.
//!
//! All network and filesystem work happens on a detached thread; results come
//! back over an `mpsc` channel and are drained from the egui frame loop by
//! [`UpdateUi::poll`], so the UI never blocks and never shows a result twice.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use eframe::egui::{
    self, Align, Color32, CornerRadius, Frame, Id, Layout, Margin, RichText, ScrollArea, Stroke,
    Vec2,
};

use zackssh::updater::apply::{self, StartupOutcome, WriteScope};
use zackssh::updater::{ReleaseInfo, UpdateConfig, UpdateError, Version, check, download, verify};

use crate::theme::{self, Metrics, Palette};
use crate::widgets::{self, ButtonStyle};

/// Sub-directory (under the OS temp dir) where downloads are staged.
const TEMP_SUBDIR: &str = "zackssh-update";

/// Messages sent from the background worker to the UI thread.
enum Message {
    Checked(Result<Option<ReleaseInfo>, UpdateError>),
    Progress(u64, Option<u64>),
    Downloaded(PathBuf),
    Failed(String),
}

/// Something the popup wants the application to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Notice {
    /// Show an informational toast.
    Info(String),
    /// Show an error toast.
    Error(String),
    /// Persist `skipped_version` in the settings.
    SkipVersion(Version),
    /// The user pressed "Update now" / "Try again": start the download.
    StartDownload(ReleaseInfo),
    /// The user confirmed: clean up and restart into the downloaded binary.
    Restart { path: PathBuf, version: Version },
    /// Close the popup.
    Dismiss,
}

/// The step the update is currently on.
#[derive(Clone, PartialEq)]
pub enum Phase {
    /// Nothing to show.
    Idle,
    /// A check is running (silent).
    Checking,
    /// A newer release is ready to install.
    Available(ReleaseInfo),
    /// Downloading the release asset.
    Downloading { received: u64, total: Option<u64>, release: ReleaseInfo },
    /// Downloaded and signature-verified; waiting for the user to restart.
    Ready { path: PathBuf, release: ReleaseInfo },
    /// Something failed; the current version is untouched.
    Error { message: String, release: Option<ReleaseInfo> },
}

/// The updater's presentation state plus the background worker channel.
pub struct UpdateUi {
    config: UpdateConfig,
    scope: Option<WriteScope>,
    rx: Option<Receiver<Message>>,
    phase: Phase,
    auto: bool,
    skipped: Option<Version>,
    checked_this_session: bool,
    manual_pending: bool,
    dismissed: bool,
    pending: Vec<Notice>,
}

impl UpdateUi {
    /// Build the controller and finalise any update that is waiting to complete
    /// (backup cleanup / rollback hint).
    pub fn new(
        data_dir: &Path,
        current_version: Version,
        auto: bool,
        skipped: Option<Version>,
    ) -> Self {
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("zack-app.exe"));
        let install_dir = exe.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
        let temp_dir = std::env::temp_dir().join(TEMP_SUBDIR);
        let scope = WriteScope::new(&install_dir, &temp_dir, data_dir).ok();

        let mut pending = Vec::new();
        if let Some(scope) = &scope {
            match apply::finalize_on_startup(scope, &exe, env!("CARGO_PKG_VERSION")) {
                Ok(StartupOutcome::Completed { version }) => {
                    pending.push(Notice::Info(format!("Updated to v{version}")));
                }
                Ok(StartupOutcome::RollbackRecommended { backup, .. }) => {
                    pending.push(Notice::Error(format!(
                        "The last update did not start cleanly. You can restore {} by hand.",
                        backup.display()
                    )));
                }
                Ok(StartupOutcome::None) | Err(_) => {}
            }
        }

        Self {
            config: UpdateConfig::new(current_version),
            scope,
            rx: None,
            phase: Phase::Idle,
            auto,
            skipped,
            checked_this_session: false,
            manual_pending: false,
            dismissed: false,
            pending,
        }
    }

    /// Update the preferences from the settings dialog.
    pub fn set_preferences(&mut self, auto: bool, skipped: Option<Version>) {
        self.auto = auto;
        self.skipped = skipped;
    }

    /// Run the start-of-session check once, if the user has it enabled.
    pub fn maybe_auto_check(&mut self) {
        if self.auto && !self.checked_this_session {
            self.start_check(false);
        }
    }

    /// Start a check. `manual` checks surface their result (even "up to date")
    /// while automatic ones stay silent unless an update is found.
    pub fn start_check(&mut self, manual: bool) {
        if matches!(&self.phase, Phase::Checking | Phase::Downloading { .. }) {
            return;
        }
        self.checked_this_session = true;
        self.manual_pending = manual;
        self.dismissed = false;
        let config = self.config.clone();
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.phase = Phase::Checking;
        std::thread::spawn(move || {
            let result = check::fetch_latest(&config);
            let _ = tx.send(Message::Checked(result));
        });
    }

    /// Start downloading and verifying the chosen release.
    pub fn start_download(&mut self, release: ReleaseInfo) {
        let Some(scope) = self.scope.clone() else {
            self.phase = Phase::Error {
                message: "Updates are unavailable: the install directory is not writable."
                    .to_owned(),
                release: Some(release),
            };
            return;
        };
        let candidates = check::binary_asset_candidates();
        let Some(binary) = release.select_binary(&candidates).cloned() else {
            self.phase = Phase::Error {
                message: "This release has no download for your platform.".to_owned(),
                release: Some(release),
            };
            return;
        };
        let Some(signature) = release.signature_asset(&binary).cloned() else {
            self.phase = Phase::Error {
                message: "This release is not signed, so it cannot be installed automatically. \
                          Download it manually from GitHub."
                    .to_owned(),
                release: Some(release),
            };
            return;
        };

        self.dismissed = false;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.phase = Phase::Downloading {
            received: 0,
            total: (binary.size > 0).then_some(binary.size),
            release,
        };
        let temp_dir = scope.temp_dir().to_path_buf();
        std::thread::spawn(move || {
            let progress = |received: u64, total: Option<u64>| {
                let _ = tx.send(Message::Progress(received, total));
            };
            let binary_path = match download::download(&scope, &binary, &temp_dir, |p| {
                progress(p.received, p.total)
            }) {
                Ok(path) => path,
                Err(err) => {
                    let _ = tx.send(Message::Failed(format!("Download failed: {err}")));
                    return;
                }
            };
            let signature_path = match download::download(&scope, &signature, &temp_dir, |_| {}) {
                Ok(path) => path,
                Err(err) => {
                    let _ = tx
                        .send(Message::Failed(format!("Could not download the signature: {err}")));
                    return;
                }
            };
            match verify::verify_file(&binary_path, &signature_path, verify::UPDATE_PUBKEY) {
                Ok(()) => {
                    let _ = tx.send(Message::Downloaded(binary_path));
                }
                Err(err) => {
                    let _ = std::fs::remove_file(&binary_path);
                    let _ = std::fs::remove_file(&signature_path);
                    let _ = tx.send(Message::Failed(format!(
                        "The update could not be verified ({err}). Your current version is \
                         unchanged; you can download the update manually from GitHub."
                    )));
                }
            }
        });
    }

    /// Drain background results and return anything the app must act on.
    pub fn poll(&mut self) -> Vec<Notice> {
        let mut notices = std::mem::take(&mut self.pending);
        while let Some(rx) = self.rx.as_ref() {
            match rx.try_recv() {
                Ok(message) => self.handle(message, &mut notices),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.rx = None;
                    break;
                }
            }
        }
        notices
    }

    fn handle(&mut self, message: Message, notices: &mut Vec<Notice>) {
        match message {
            Message::Checked(Ok(Some(release))) => {
                if check::should_offer(&self.config, &release, self.skipped.as_ref()) {
                    self.phase = Phase::Available(release);
                } else {
                    self.finish_quiet_check(notices);
                }
            }
            Message::Checked(Ok(None)) => self.finish_quiet_check(notices),
            Message::Checked(Err(err)) => {
                self.rx = None;
                self.phase = Phase::Idle;
                if self.manual_pending {
                    notices.push(Notice::Error(format!("Update check failed: {err}")));
                }
                self.manual_pending = false;
            }
            Message::Progress(received, total) => {
                if let Phase::Downloading { received: current, total: current_total, .. } =
                    &mut self.phase
                {
                    *current = received;
                    if total.is_some() {
                        *current_total = total;
                    }
                }
            }
            Message::Downloaded(path) => {
                self.rx = None;
                let release = match &self.phase {
                    Phase::Downloading { release, .. } => release.clone(),
                    Phase::Available(release) => release.clone(),
                    _ => {
                        self.phase = Phase::Idle;
                        return;
                    }
                };
                self.phase = Phase::Ready { path, release };
            }
            Message::Failed(message) => {
                self.rx = None;
                let release = match &self.phase {
                    Phase::Downloading { release, .. } => Some(release.clone()),
                    _ => None,
                };
                self.phase = Phase::Error { message, release };
            }
        }
    }

    fn finish_quiet_check(&mut self, notices: &mut Vec<Notice>) {
        self.rx = None;
        self.phase = Phase::Idle;
        if self.manual_pending {
            notices.push(Notice::Info("ZackSSH is up to date.".to_owned()));
        }
        self.manual_pending = false;
    }

    /// Back up, swap and restart into `path`. The caller must have already
    /// disconnected sessions and flushed settings.
    pub fn perform_restart(&mut self, path: &Path, version: &Version) -> Result<(), UpdateError> {
        let scope = self.scope.as_ref().ok_or_else(|| {
            UpdateError::Apply("the install directory is not writable".to_owned())
        })?;
        let exe = std::env::current_exe().map_err(|err| {
            UpdateError::Apply(format!("cannot locate the running executable: {err}"))
        })?;
        apply::backup_current(scope, &exe)?;
        apply::write_marker(scope, &exe, &version.to_string())?;
        apply::replace_running(scope, path)?;
        apply::spawn_restart(&exe, &apply::current_args())?;
        Ok(())
    }

    /// Whether the popup is currently visible.
    pub fn is_visible(&self) -> bool {
        !self.dismissed
            && matches!(
                &self.phase,
                Phase::Available(_)
                    | Phase::Downloading { .. }
                    | Phase::Ready { .. }
                    | Phase::Error { .. }
            )
    }

    /// Close the popup without changing the phase.
    pub fn dismiss(&mut self) {
        self.dismissed = true;
    }

    /// Whether a check or a download is currently running, so the app keeps
    /// repainting to drain the worker channel.
    pub fn is_busy(&self) -> bool {
        matches!(&self.phase, Phase::Checking | Phase::Downloading { .. })
    }

    /// Whether a version check (not a download) is running.
    pub fn is_checking(&self) -> bool {
        matches!(&self.phase, Phase::Checking)
    }

    /// Draw the popup, returning any notices produced by its buttons.
    pub fn show(&mut self, ctx: &egui::Context, palette: &Palette) -> Vec<Notice> {
        let mut notices = Vec::new();
        if !self.is_visible() {
            return notices;
        }
        let response = egui::Modal::new(Id::unique("zack-update"))
            .frame(Self::frame(palette))
            .backdrop_color(Color32::from_black_alpha(130))
            .show(ctx, |ui| {
                ui.set_width(560.0);
                self.body(ui, palette, &mut notices);
            });
        if response.should_close()
            && matches!(
                &self.phase,
                Phase::Available(_) | Phase::Ready { .. } | Phase::Error { .. }
            )
        {
            self.dismissed = true;
        }
        notices
    }

    fn frame(palette: &Palette) -> Frame {
        Frame::NONE
            .fill(palette.surface)
            .stroke(Stroke::new(1.0, palette.border))
            .corner_radius(CornerRadius::same(Metrics::RADIUS_OVERLAY))
            .inner_margin(Margin::same(20))
            .shadow(egui::Shadow {
                offset: [0, 12],
                blur: 32,
                spread: 0,
                color: Color32::from_black_alpha(110),
            })
    }

    fn body(&mut self, ui: &mut egui::Ui, palette: &Palette, notices: &mut Vec<Notice>) {
        match self.phase.clone() {
            Phase::Available(release) => self.available_body(ui, palette, &release, notices),
            Phase::Downloading { received, total, release } => {
                self.downloading_body(ui, palette, received, total, &release, notices);
            }
            Phase::Ready { path, release } => {
                self.ready_body(ui, palette, &path, &release, notices)
            }
            Phase::Error { message, release } => {
                self.error_body(ui, palette, &message, release.as_ref(), notices);
            }
            Phase::Idle | Phase::Checking => {}
        }
    }

    fn heading(&self, ui: &mut egui::Ui, palette: &Palette, release: &ReleaseInfo) {
        ui.label(
            RichText::new(format!("Update available: v{}", release.version))
                .font(theme::semibold(20.0))
                .color(palette.fg),
        );
        ui.add_space(2.0);
        ui.label(
            RichText::new(format!(
                "You have v{}. Newer release {}.",
                self.config.current_version, release.tag
            ))
            .font(theme::regular(12.0))
            .color(palette.dim),
        );
        ui.add_space(10.0);
    }

    fn notes_view(&self, ui: &mut egui::Ui, palette: &Palette, release: &ReleaseInfo) {
        let height = (ui.ctx().content_rect().height() - 320.0).clamp(120.0, 300.0);
        Frame::NONE
            .fill(palette.bg)
            .stroke(Stroke::new(1.0, palette.border))
            .corner_radius(CornerRadius::same(Metrics::RADIUS_CONTROL))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ScrollArea::vertical()
                    .id_salt("zack-update-notes")
                    .max_height(height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if release.notes.trim().is_empty() {
                            ui.label(
                                RichText::new("No release notes were provided.")
                                    .font(theme::regular(12.0))
                                    .color(palette.faint),
                            );
                        } else {
                            render_markdown(ui, palette, &release.notes);
                        }
                    });
            });
    }

    fn available_body(
        &mut self,
        ui: &mut egui::Ui,
        palette: &Palette,
        release: &ReleaseInfo,
        notices: &mut Vec<Notice>,
    ) {
        self.heading(ui, palette, release);
        self.notes_view(ui, palette, release);
        ui.add_space(12.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::button(ui, "Update now", ButtonStyle::Primary, palette).clicked() {
                notices.push(Notice::StartDownload(release.clone()));
            }
            if widgets::button(ui, "Skip this version", ButtonStyle::Secondary, palette).clicked() {
                notices.push(Notice::SkipVersion(release.version.clone()));
                self.dismissed = true;
            }
            if widgets::button(ui, "Later", ButtonStyle::Ghost, palette).clicked() {
                self.dismissed = true;
            }
        });
    }

    fn downloading_body(
        &mut self,
        ui: &mut egui::Ui,
        palette: &Palette,
        received: u64,
        total: Option<u64>,
        release: &ReleaseInfo,
        notices: &mut Vec<Notice>,
    ) {
        self.heading(ui, palette, release);
        let fraction = total
            .filter(|total| *total > 0)
            .map(|total| (received as f64 / total as f64).clamp(0.0, 1.0) as f32);
        ui.label(
            RichText::new(match (fraction, total) {
                (Some(fraction), Some(total)) => format!(
                    "Downloading… {:.0}%  ({} / {})",
                    fraction * 100.0,
                    human_bytes(received),
                    human_bytes(total)
                ),
                _ => format!("Downloading… {}", human_bytes(received)),
            })
            .font(theme::regular(12.5))
            .color(palette.dim),
        );
        ui.add_space(8.0);
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 10.0), egui::Sense::hover());
        ui.painter().rect_filled(rect, CornerRadius::same(5), palette.raised);
        if let Some(fraction) = fraction {
            let filled = egui::Rect::from_min_size(
                rect.min,
                Vec2::new((rect.width() * fraction).max(2.0), rect.height()),
            );
            ui.painter().rect_filled(filled, CornerRadius::same(5), palette.accent);
        }
        ui.add_space(12.0);
        ui.label(
            RichText::new("Verifying the signature before anything is installed…")
                .font(theme::regular(11.5))
                .color(palette.faint),
        );
        ui.add_space(10.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::button(ui, "Hide", ButtonStyle::Ghost, palette).clicked() {
                self.dismissed = true;
            }
        });
        let _ = notices;
    }

    fn ready_body(
        &mut self,
        ui: &mut egui::Ui,
        palette: &Palette,
        _path: &Path,
        release: &ReleaseInfo,
        notices: &mut Vec<Notice>,
    ) {
        self.heading(ui, palette, release);
        ui.label(
            RichText::new("The download is verified. Restart now to finish updating.")
                .font(theme::regular(12.5))
                .color(palette.success),
        );
        ui.add_space(12.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::button(ui, "Restart now", ButtonStyle::Primary, palette).clicked()
                && let Phase::Ready { path, release } = &self.phase
            {
                notices
                    .push(Notice::Restart { path: path.clone(), version: release.version.clone() });
            }
            if widgets::button(ui, "Later", ButtonStyle::Ghost, palette).clicked() {
                self.dismissed = true;
            }
        });
    }

    fn error_body(
        &mut self,
        ui: &mut egui::Ui,
        palette: &Palette,
        message: &str,
        release: Option<&ReleaseInfo>,
        notices: &mut Vec<Notice>,
    ) {
        ui.label(RichText::new("Update failed").font(theme::semibold(20.0)).color(palette.fg));
        ui.add_space(6.0);
        ui.add(
            egui::Label::new(
                RichText::new(message).font(theme::regular(12.5)).color(palette.error),
            )
            .wrap(),
        );
        if let Some(release) = release {
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!("Release {} is still available.", release.tag))
                    .font(theme::regular(11.5))
                    .color(palette.dim),
            );
        }
        ui.add_space(12.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some(release) = release
                && widgets::button(ui, "Try again", ButtonStyle::Primary, palette).clicked()
            {
                notices.push(Notice::StartDownload(release.clone()));
            }
            if widgets::button(ui, "Close", ButtonStyle::Ghost, palette).clicked() {
                notices.push(Notice::Dismiss);
            }
        });
    }
}

/// Human-readable byte count.
fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 { format!("{bytes} B") } else { format!("{value:.1} {}", UNITS[unit]) }
}

// -- a tiny markdown renderer ------------------------------------------------
//
// Release notes are Markdown. We deliberately avoid pulling in a Markdown
// crate (the app targets an older MSRV than the egui markdown crates require)
// and render the small subset that release notes actually use: headings,
// bullet lists, quotes, fenced code blocks and inline bold/italic/code/links.
// Anything it does not understand is shown as plain text, so it never fails.

fn render_markdown(ui: &mut egui::Ui, palette: &Palette, source: &str) {
    let mut in_code = false;
    let mut first = true;
    for raw in source.lines() {
        let line = raw.trim_end();
        if line.trim_start().starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            if !first {
                ui.add_space(1.0);
            }
            ui.label(RichText::new(line).font(theme::mono(11.0)).color(palette.dim));
            first = false;
            continue;
        }
        let trimmed = line.trim_start();
        if trimmed.is_empty() {
            ui.add_space(6.0);
            first = true;
            continue;
        }
        if !first {
            ui.add_space(3.0);
        }
        first = false;

        if let Some((level, text)) = heading(trimmed) {
            let size = match level {
                1 => 16.0,
                2 => 14.5,
                _ => 13.0,
            };
            ui.add_space(2.0);
            ui.label(RichText::new(text).font(theme::semibold(size)).color(palette.fg));
        } else if let Some(text) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* "))
        {
            ui.horizontal_top(|ui| {
                ui.add_space(4.0);
                ui.label(RichText::new("•").font(theme::regular(12.5)).color(palette.accent));
                ui.add_space(2.0);
                ui.vertical(|ui| inline(ui, palette, text));
            });
        } else if let Some(text) = trimmed.strip_prefix("> ") {
            ui.horizontal_top(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::new(3.0, 16.0), egui::Sense::hover());
                ui.painter().rect_filled(rect, CornerRadius::same(2), palette.border_strong);
                ui.add_space(6.0);
                ui.vertical(|ui| inline(ui, palette, text));
            });
        } else {
            inline(ui, palette, trimmed);
        }
    }
}

/// Parse `#`, `##`, ... heading prefixes.
fn heading(line: &str) -> Option<(usize, &str)> {
    let hashes = line.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&hashes) {
        let text = line[hashes..].trim_start();
        if !text.is_empty() {
            return Some((hashes, text));
        }
    }
    None
}

/// One inline run of text with formatting.
struct Inline {
    text: String,
    bold: bool,
    italic: bool,
    code: bool,
    link: Option<String>,
}

/// Render inline formatting on a wrapped row.
fn inline(ui: &mut egui::Ui, palette: &Palette, text: &str) {
    let segments = parse_inline(text);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for segment in segments {
            let font = if segment.code {
                theme::mono(11.5)
            } else if segment.bold {
                theme::semibold(12.5)
            } else {
                theme::regular(12.5)
            };
            let color = if segment.code {
                palette.accent
            } else if segment.italic {
                palette.dim
            } else {
                palette.fg
            };
            if let Some(url) = &segment.link {
                ui.hyperlink_to(RichText::new(&segment.text).font(font).color(palette.accent), url);
            } else if segment.code {
                ui.label(
                    RichText::new(format!(" {} ", segment.text))
                        .font(font)
                        .color(color)
                        .background_color(palette.raised),
                );
            } else {
                ui.label(RichText::new(&segment.text).font(font).color(color));
            }
        }
    });
}

/// Split a line into formatted segments. Unclosed markers are treated as
/// literal text so malformed notes still render.
fn parse_inline(text: &str) -> Vec<Inline> {
    let mut segments = Vec::new();
    let mut buffer = String::new();
    let mut chars = text.chars().peekable();
    let mut bold = false;
    let mut italic = false;

    let flush = |buffer: &mut String, segments: &mut Vec<Inline>, bold, italic| {
        if !buffer.is_empty() {
            segments.push(Inline {
                text: std::mem::take(buffer),
                bold,
                italic,
                code: false,
                link: None,
            });
        }
    };

    while let Some(c) = chars.next() {
        match c {
            '`' => {
                let mut code = String::new();
                let mut closed = false;
                for next in chars.by_ref() {
                    if next == '`' {
                        closed = true;
                        break;
                    }
                    code.push(next);
                }
                if closed {
                    flush(&mut buffer, &mut segments, bold, italic);
                    segments.push(Inline {
                        text: code,
                        bold: false,
                        italic: false,
                        code: true,
                        link: None,
                    });
                } else {
                    buffer.push('`');
                    buffer.push_str(&code);
                }
            }
            '*' | '_' => {
                let marker = c;
                let double = chars.peek() == Some(&marker);
                flush(&mut buffer, &mut segments, bold, italic);
                if double {
                    chars.next();
                    bold = !bold;
                } else {
                    italic = !italic;
                }
            }
            '[' => {
                let mut label = String::new();
                let mut url = String::new();
                let mut closed = false;
                let mut nested = 0usize;
                while let Some(next) = chars.next() {
                    match next {
                        '[' => nested += 1,
                        ']' if nested == 0 => {
                            if chars.peek() == Some(&'(') {
                                chars.next();
                                for url_char in chars.by_ref() {
                                    if url_char == ')' {
                                        closed = true;
                                        break;
                                    }
                                    url.push(url_char);
                                }
                            }
                            break;
                        }
                        ']' => nested -= 1,
                        other => label.push(other),
                    }
                }
                if closed {
                    flush(&mut buffer, &mut segments, bold, italic);
                    segments.push(Inline {
                        text: label,
                        bold,
                        italic,
                        code: false,
                        link: Some(url),
                    });
                } else {
                    buffer.push('[');
                    buffer.push_str(&label);
                }
            }
            other => buffer.push(other),
        }
    }
    flush(&mut buffer, &mut segments, bold, italic);
    segments
}

/// A small settings-row widget for the update section.
pub fn update_settings_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    auto: &mut bool,
    checking: bool,
) -> bool {
    let mut check_now = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        ui.vertical(|ui| {
            ui.set_max_width(300.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(
                RichText::new("Automatic updates").font(theme::medium(12.5)).color(palette.fg),
            );
            ui.add(
                egui::Label::new(
                    RichText::new("Check GitHub for a newer release every time ZackSSH starts.")
                        .font(theme::regular(11.0))
                        .color(palette.dim),
                )
                .wrap(),
            );
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let label = if checking { "Checking…" } else { "Check now" };
            if widgets::button(ui, label, ButtonStyle::Secondary, palette).clicked() {
                check_now = true;
            }
            widgets::toggle(ui, auto, true, palette);
        });
    });
    check_now
}
