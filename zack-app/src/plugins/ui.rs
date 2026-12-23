//! The Settings "Plugins" tab and the install-consent dialog.
//!
//! The tab has two sections — "Installed" and "Store" — and is rendered from
//! the app's settings modal. Installing (or updating) a plugin always goes
//! through [`PluginsUi::consent`]: the dialog lists every requested capability
//! and the user must tick each one explicitly, so a blanket "accept" is not
//! possible. A plugin that can both read secrets and reach the network shows the
//! exfiltration warning.

use std::collections::BTreeMap;

use eframe::egui::{
    self, Align, Color32, CornerRadius, Frame, Id, Layout, Margin, RichText, Stroke, Vec2,
};

use zackssh::plugins::{
    Capability, EXFILTRATION_WARNING, GrantedCapabilities, InstalledPlugin, PluginIndexEntry, Risk,
    consent_required, is_exfiltration_risk,
};

use super::manager::{InstallState, PluginManager, RenderedPanel};
use super::runtime::UiCommand;
use crate::theme::{self, Metrics, Palette};
use crate::widgets::{self, ButtonStyle, Icon};

/// Which sub-section of the Plugins tab is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginsSection {
    /// Installed plugins.
    Installed,
    /// The store, from the index.
    Store,
}

/// Severity of a capability/risk badge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeTone {
    /// Harmless.
    Low,
    /// Can change data.
    Medium,
    /// Network access.
    High,
    /// Reads secrets.
    Critical,
    /// The exfiltration combination.
    Alert,
}

/// A rendered badge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Badge {
    /// The text shown.
    pub label: String,
    /// The severity.
    pub tone: BadgeTone,
}

/// The single most important warning badge for a capability set, if any.
///
/// Returns the exfiltration alert when a plugin can read secrets *and* reach the
/// network; otherwise `None` (per-capability risk is shown separately).
pub fn warning_badge(capabilities: &[Capability]) -> Option<Badge> {
    if is_exfiltration_risk(capabilities) {
        Some(Badge { label: EXFILTRATION_WARNING.to_owned(), tone: BadgeTone::Alert })
    } else {
        None
    }
}

/// Colour for a badge tone.
fn tone_color(tone: BadgeTone, palette: &Palette) -> Color32 {
    match tone {
        BadgeTone::Low => palette.dim,
        BadgeTone::Medium => palette.warning,
        BadgeTone::High => palette.accent,
        BadgeTone::Critical => palette.error,
        BadgeTone::Alert => palette.error,
    }
}

/// The pending install/update consent.
pub struct ConsentState {
    /// The index entry being installed.
    pub entry: PluginIndexEntry,
    /// Which capabilities the user has ticked.
    pub approved: BTreeMap<Capability, bool>,
    /// Capabilities already granted by an earlier install.
    pub previously_granted: GrantedCapabilities,
    /// Whether this is an update of an installed plugin.
    pub is_update: bool,
    /// Whether the release-notes panel is expanded.
    pub show_notes: bool,
    /// A validation error shown in the dialog.
    pub error: Option<String>,
}

impl ConsentState {
    /// The capabilities that still require explicit approval.
    pub fn missing(&self) -> Vec<Capability> {
        consent_required(&self.entry.capabilities, &self.previously_granted)
    }

    /// Whether every capability requiring approval has been ticked.
    pub fn all_approved(&self) -> bool {
        self.missing().iter().all(|cap| self.approved.get(cap).copied().unwrap_or(false))
    }

    /// The grant to persist once the user confirms.
    pub fn grant(&self) -> GrantedCapabilities {
        let caps = self.entry.capabilities.iter().copied().filter(|cap| {
            self.previously_granted.allows(*cap) || self.approved.get(cap).copied().unwrap_or(false)
        });
        GrantedCapabilities::from_iter_caps(caps)
    }
}

/// The Plugins tab's UI state.
pub struct PluginsUi {
    /// Active sub-section.
    pub section: PluginsSection,
    /// Store search query.
    pub search: String,
    /// Pending consent dialog.
    pub consent: Option<ConsentState>,
    /// A status message shown in the tab: `(text, is_error)`.
    pub message: Option<(String, bool)>,
    /// Whether the index was requested once when the tab was first opened.
    pub requested_index: bool,
}

impl Default for PluginsUi {
    fn default() -> Self {
        Self::new()
    }
}

impl PluginsUi {
    /// A fresh UI state.
    pub fn new() -> Self {
        Self {
            section: PluginsSection::Installed,
            search: String::new(),
            consent: None,
            message: None,
            requested_index: false,
        }
    }

    /// Whether the consent dialog is open.
    #[allow(dead_code)] // the app draws the modal unconditionally; kept as public API.
    pub fn consent_open(&self) -> bool {
        self.consent.is_some()
    }

    /// Open the consent dialog to install `entry` fresh.
    pub fn open_install(&mut self, entry: PluginIndexEntry) {
        let approved = entry.capabilities.iter().map(|cap| (*cap, false)).collect();
        self.consent = Some(ConsentState {
            entry,
            approved,
            previously_granted: GrantedCapabilities::new(),
            is_update: false,
            show_notes: false,
            error: None,
        });
    }

    /// Open the consent dialog to update to `entry`, carrying over the
    /// capabilities already granted.
    pub fn open_update(&mut self, entry: PluginIndexEntry, granted: GrantedCapabilities) {
        let approved = entry.capabilities.iter().map(|cap| (*cap, granted.allows(*cap))).collect();
        self.consent = Some(ConsentState {
            entry,
            approved,
            previously_granted: granted,
            is_update: true,
            show_notes: false,
            error: None,
        });
    }

    /// Render the Plugins tab inside the settings modal.
    pub fn tab(&mut self, ui: &mut egui::Ui, manager: &mut PluginManager, palette: &Palette) {
        ui.allocate_ui_with_layout(
            Vec2::new(ui.available_width(), 30.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                widgets::segmented(
                    ui,
                    &mut self.section,
                    &[(PluginsSection::Installed, "Installed"), (PluginsSection::Store, "Store")],
                    palette,
                );
            },
        );
        ui.add_space(6.0);

        if let Some((message, is_error)) = &self.message {
            let color = if *is_error { palette.error } else { palette.success };
            ui.label(RichText::new(message.clone()).font(theme::regular(12.0)).color(color));
            ui.add_space(4.0);
        }

        if let Some(error) = manager.runtime_error() {
            ui.label(RichText::new(error).font(theme::regular(12.0)).color(palette.error));
            ui.add_space(4.0);
        }

        match self.section {
            PluginsSection::Installed => self.installed_section(ui, manager, palette),
            PluginsSection::Store => self.store_section(ui, manager, palette),
        }
    }

    fn installed_section(
        &mut self,
        ui: &mut egui::Ui,
        manager: &mut PluginManager,
        palette: &Palette,
    ) {
        if manager.installed().is_empty() {
            ui.add_space(8.0);
            ui.label(
                RichText::new("No plugins installed yet. Open the Store to browse.")
                    .font(theme::regular(12.5))
                    .color(palette.faint),
            );
            return;
        }

        // Snapshot what we need so we can mutate the manager after drawing.
        struct Row {
            id: String,
            name: String,
            version: String,
            author: String,
            enabled: bool,
            runnable: bool,
            capabilities: Vec<Capability>,
            pending: Vec<Capability>,
            update: bool,
        }
        let rows: Vec<Row> = manager
            .installed()
            .iter()
            .map(|plugin: &InstalledPlugin| Row {
                id: plugin.id().to_owned(),
                name: plugin.manifest.name.clone(),
                version: plugin.manifest.version.clone(),
                author: plugin.manifest.author.clone(),
                enabled: plugin.enabled,
                runnable: plugin.is_runnable(),
                capabilities: plugin.capabilities().to_vec(),
                pending: plugin.pending_consent(),
                update: manager.update_available(plugin.id()),
            })
            .collect();

        let mut toggle: Option<(String, bool)> = None;
        let mut uninstall: Option<String> = None;
        let mut update: Option<String> = None;

        for row in &rows {
            Frame::NONE
                .fill(palette.bg)
                .stroke(Stroke::new(1.0, palette.border))
                .corner_radius(CornerRadius::same(Metrics::RADIUS_CONTROL))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(&row.name).font(theme::semibold(14.0)).color(palette.fg),
                        );
                        ui.label(
                            RichText::new(format!("v{}", row.version))
                                .font(theme::regular(11.5))
                                .color(palette.faint),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let mut enabled = row.enabled;
                            if widgets::toggle(ui, &mut enabled, true, palette) {
                                toggle = Some((row.id.clone(), enabled));
                            }
                        });
                    });
                    ui.label(
                        RichText::new(format!("by {}", row.author))
                            .font(theme::regular(11.5))
                            .color(palette.dim),
                    );
                    capability_list(ui, &row.capabilities, palette);

                    if !row.runnable && row.enabled {
                        ui.label(
                            RichText::new("Waiting for permission approval.")
                                .font(theme::regular(11.5))
                                .color(palette.warning),
                        );
                    }
                    let _ = &row.pending;

                    ui.horizontal(|ui| {
                        if row.update
                            && widgets::button(ui, "Update", ButtonStyle::Primary, palette)
                                .clicked()
                        {
                            update = Some(row.id.clone());
                        }
                        if widgets::button(ui, "Uninstall", ButtonStyle::Danger, palette).clicked()
                        {
                            uninstall = Some(row.id.clone());
                        }
                    });
                });
            ui.add_space(6.0);
        }

        if let Some((id, enabled)) = toggle {
            manager.set_enabled(&id, enabled);
        }
        if let Some(id) = uninstall {
            manager.uninstall(&id);
            self.message = Some((format!("Uninstalled {id}."), false));
        }
        if let Some(id) = update {
            self.begin_update(manager, &id);
        }
    }

    fn begin_update(&mut self, manager: &mut PluginManager, id: &str) {
        let Some(entry) = manager.index().and_then(|index| index.find(id)).cloned() else {
            self.message = Some(("The store index is not loaded yet.".to_owned(), true));
            return;
        };
        let granted = manager
            .installed()
            .iter()
            .find(|plugin| plugin.id() == id)
            .map(|plugin| plugin.granted.clone())
            .unwrap_or_default();
        manager.start_release_notes(id, &entry.repo_url, &entry.latest_version);
        self.open_update(entry, granted);
    }

    fn store_section(&mut self, ui: &mut egui::Ui, manager: &mut PluginManager, palette: &Palette) {
        if !self.requested_index {
            self.requested_index = true;
            manager.refresh_index();
        }
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 90.0).max(120.0);
            ui.allocate_ui_with_layout(
                Vec2::new(width, 30.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    widgets::text_edit(ui, &mut self.search, "Search plugins…", palette);
                },
            );
            if widgets::button_with_icon(
                ui,
                "Refresh",
                Icon::Search,
                ButtonStyle::Secondary,
                palette,
            )
            .clicked()
            {
                manager.refresh_index();
            }
        });
        ui.add_space(6.0);

        match manager.install_state().clone() {
            InstallState::FetchingIndex => {
                ui.label(
                    RichText::new("Loading the store…")
                        .font(theme::regular(12.0))
                        .color(palette.dim),
                );
            }
            InstallState::Downloading { id, received, total } => {
                let text = match total.filter(|total| *total > 0) {
                    Some(total) => format!(
                        "Downloading {id}… {:.0}%",
                        (received as f64 / total as f64 * 100.0).clamp(0.0, 100.0)
                    ),
                    None => format!("Downloading {id}…"),
                };
                ui.label(RichText::new(text).font(theme::regular(12.0)).color(palette.dim));
            }
            InstallState::Verifying { id } => {
                ui.label(
                    RichText::new(format!("Verifying {id}…"))
                        .font(theme::regular(12.0))
                        .color(palette.dim),
                );
            }
            InstallState::Failed { message, .. } => {
                ui.label(RichText::new(message).font(theme::regular(12.0)).color(palette.error));
            }
            InstallState::Idle => {}
        }

        let Some(index) = manager.index() else {
            ui.add_space(8.0);
            ui.label(
                RichText::new("The store has not been loaded yet.")
                    .font(theme::regular(12.5))
                    .color(palette.faint),
            );
            return;
        };

        let entries: Vec<PluginIndexEntry> =
            index.search(&self.search).into_iter().cloned().collect();
        if entries.is_empty() {
            ui.add_space(8.0);
            ui.label(
                RichText::new("No plugins match your search.")
                    .font(theme::regular(12.5))
                    .color(palette.faint),
            );
            return;
        }

        let installed: BTreeMap<String, GrantedCapabilities> = manager
            .installed()
            .iter()
            .map(|plugin| (plugin.id().to_owned(), plugin.granted.clone()))
            .collect();

        let mut install: Option<PluginIndexEntry> = None;
        let mut update: Option<PluginIndexEntry> = None;

        for entry in &entries {
            let already = installed.contains_key(&entry.id);
            let is_update = already && manager.update_available(&entry.id);
            Frame::NONE
                .fill(palette.bg)
                .stroke(Stroke::new(1.0, palette.border))
                .corner_radius(CornerRadius::same(Metrics::RADIUS_CONTROL))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(&entry.name)
                                .font(theme::semibold(14.0))
                                .color(palette.fg),
                        );
                        ui.label(
                            RichText::new(format!("v{}", entry.latest_version))
                                .font(theme::regular(11.5))
                                .color(palette.faint),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if is_update {
                                if widgets::button(ui, "Update", ButtonStyle::Primary, palette)
                                    .clicked()
                                {
                                    update = Some(entry.clone());
                                }
                            } else if already {
                                ui.label(
                                    RichText::new("Installed")
                                        .font(theme::medium(12.0))
                                        .color(palette.success),
                                );
                            } else if widgets::button(ui, "Install", ButtonStyle::Primary, palette)
                                .clicked()
                            {
                                install = Some(entry.clone());
                            }
                        });
                    });
                    ui.label(
                        RichText::new(format!("by {}", entry.author))
                            .font(theme::regular(11.5))
                            .color(palette.dim),
                    );
                    capability_list(ui, &entry.capabilities, palette);
                });
            ui.add_space(6.0);
        }

        if let Some(entry) = install {
            self.open_install(entry);
        }
        if let Some(entry) = update {
            let granted = installed.get(&entry.id).cloned().unwrap_or_default();
            manager.start_release_notes(&entry.id, &entry.repo_url, &entry.latest_version);
            self.open_update(entry, granted);
        }
    }

    /// Render the consent dialog, returning `true` while it is open.
    pub fn consent_modal(
        &mut self,
        ctx: &egui::Context,
        manager: &mut PluginManager,
        palette: &Palette,
    ) -> bool {
        if self.consent.is_none() {
            return false;
        }
        let mut confirm = false;
        let mut cancel = false;
        let mut toggle_cap: Option<Capability> = None;
        let mut toggle_notes = false;

        // Read-only snapshot for drawing.
        let (entry, is_update, missing, notes) = {
            let consent = match self.consent.as_ref() {
                Some(consent) => consent,
                None => return false,
            };
            let notes = manager.release_notes(&consent.entry.id).map(str::to_owned);
            (consent.entry.clone(), consent.is_update, consent.missing(), notes)
        };

        let frame = Frame::NONE
            .fill(palette.surface)
            .stroke(Stroke::new(1.0, palette.border))
            .corner_radius(CornerRadius::same(Metrics::RADIUS_OVERLAY))
            .inner_margin(Margin::same(20))
            .shadow(egui::Shadow {
                offset: [0, 12],
                blur: 32,
                spread: 0,
                color: Color32::from_black_alpha(110),
            });

        let response = egui::Modal::new(Id::unique("zack-plugin-consent"))
            .frame(frame)
            .backdrop_color(Color32::from_black_alpha(130))
            .show(ctx, |ui| {
                ui.set_width(460.0);
                let title = if is_update {
                    format!("Update {} to v{}", entry.name, entry.latest_version)
                } else {
                    format!("Install {}", entry.name)
                };
                ui.label(RichText::new(title).font(theme::semibold(19.0)).color(palette.fg));
                ui.add_space(2.0);
                ui.label(
                    RichText::new(format!("by {} · {}", entry.author, entry.repo_url))
                        .font(theme::regular(11.5))
                        .color(palette.dim),
                );
                ui.add_space(10.0);

                if let Some(badge) = warning_badge(&entry.capabilities) {
                    Frame::NONE
                        .fill(palette.error_soft)
                        .stroke(Stroke::new(1.0, palette.error))
                        .corner_radius(CornerRadius::same(Metrics::RADIUS_CONTROL))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(badge.label)
                                    .font(theme::medium(12.5))
                                    .color(palette.error),
                            );
                        });
                    ui.add_space(8.0);
                }

                ui.label(
                    RichText::new(if missing.is_empty() {
                        "This plugin requests the following permissions:"
                    } else {
                        "This plugin requests the following permissions. Tick each one to allow it:"
                    })
                    .font(theme::regular(12.5))
                    .color(palette.dim),
                );
                ui.add_space(6.0);

                if entry.capabilities.is_empty() {
                    ui.label(
                        RichText::new("No permissions requested.")
                            .font(theme::regular(12.0))
                            .color(palette.faint),
                    );
                }

                for cap in &entry.capabilities {
                    let already =
                        self.consent.as_ref().is_some_and(|c| c.previously_granted.allows(*cap));
                    let checked = self
                        .consent
                        .as_ref()
                        .and_then(|c| c.approved.get(cap).copied())
                        .unwrap_or(false);
                    ui.horizontal(|ui| {
                        let mut value = checked;
                        if widgets::toggle(ui, &mut value, !already, palette) && !already {
                            toggle_cap = Some(*cap);
                        }
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new(cap.as_str())
                                    .font(theme::medium(12.5))
                                    .color(palette.fg),
                            );
                            ui.label(
                                RichText::new(format!(
                                    "{}{}",
                                    cap.description(),
                                    if already { " (already granted)" } else { "" }
                                ))
                                .font(theme::regular(11.5))
                                .color(palette.dim),
                            );
                        });
                    });
                }

                if is_update && notes.is_some() {
                    ui.add_space(8.0);
                    if widgets::button(ui, "What changed?", ButtonStyle::Ghost, palette).clicked() {
                        toggle_notes = true;
                    }
                    let show = self.consent.as_ref().is_some_and(|c| c.show_notes);
                    if show && let Some(notes) = &notes {
                        Frame::NONE
                            .fill(palette.bg)
                            .stroke(Stroke::new(1.0, palette.border))
                            .corner_radius(CornerRadius::same(Metrics::RADIUS_CONTROL))
                            .inner_margin(Margin::same(10))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(notes)
                                        .font(theme::regular(11.5))
                                        .color(palette.dim),
                                );
                            });
                    }
                }

                if let Some(error) = self.consent.as_ref().and_then(|c| c.error.clone()) {
                    ui.add_space(6.0);
                    ui.label(RichText::new(error).font(theme::regular(12.0)).color(palette.error));
                }

                ui.add_space(12.0);
                let ready = self.consent.as_ref().is_some_and(ConsentState::all_approved);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let label = if is_update { "Update" } else { "Install" };
                    if ui
                        .add_enabled(
                            ready,
                            egui::Button::new(RichText::new(label).color(palette.on_accent))
                                .fill(if ready { palette.accent } else { palette.raised }),
                        )
                        .clicked()
                    {
                        confirm = true;
                    }
                    if widgets::button(ui, "Cancel", ButtonStyle::Ghost, palette).clicked() {
                        cancel = true;
                    }
                });
            });

        if let Some(cap) = toggle_cap
            && let Some(consent) = self.consent.as_mut()
        {
            let entry = consent.approved.entry(cap).or_insert(false);
            *entry = !*entry;
        }
        if toggle_notes && let Some(consent) = self.consent.as_mut() {
            consent.show_notes = true;
        }

        if response.should_close() {
            cancel = true;
        }
        if confirm {
            let grant = self.consent.as_ref().map(ConsentState::grant);
            let entry = self.consent.as_ref().map(|c| c.entry.clone());
            if let (Some(grant), Some(entry)) = (grant, entry) {
                manager.start_install(entry, grant);
                self.consent = None;
                self.message = Some(("Downloading and verifying…".to_owned(), false));
            }
        } else if cancel {
            self.consent = None;
        }
        true
    }
}

/// Draw a plugin's permissions as a plain list: each capability with the reason
/// it is requested. Risk colours the permission name; there is no pill wall.
fn capability_list(ui: &mut egui::Ui, capabilities: &[Capability], palette: &Palette) {
    if capabilities.is_empty() {
        ui.label(RichText::new("No permissions").font(theme::regular(11.0)).color(palette.faint));
        return;
    }
    if let Some(badge) = warning_badge(capabilities) {
        ui.label(RichText::new(badge.label).font(theme::medium(11.5)).color(palette.error));
    }
    for cap in capabilities {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(
                RichText::new(cap.as_str())
                    .font(theme::medium(11.5))
                    .color(tone_color(tone_for(cap.risk()), palette)),
            );
            ui.label(
                RichText::new(cap.description()).font(theme::regular(11.0)).color(palette.dim),
            );
        });
    }
}

/// The badge tone for a capability risk tier.
fn tone_for(risk: Risk) -> BadgeTone {
    match risk {
        Risk::Low => BadgeTone::Low,
        Risk::Medium => BadgeTone::Medium,
        Risk::High => BadgeTone::High,
        Risk::Critical => BadgeTone::Critical,
    }
}

/// Draw a plugin's sidebar panel and feed any interaction back to the manager.
///
/// Buttons report their click on the next frame, so this only records it here.
pub fn render_panel(
    ui: &mut egui::Ui,
    panel: &RenderedPanel,
    manager: &mut PluginManager,
    palette: &Palette,
) {
    let mut acc = Interactions::default();
    render_commands(ui, &panel.commands, &mut acc, palette);
    if let Some(index) = acc.click {
        manager.record_button_click(&panel.id, index);
    }
    if let Some((field, value)) = acc.field {
        manager.set_field(&panel.id, &field, &value);
    }
    if let Some((label, checked)) = acc.check {
        manager.set_check(&panel.id, &label, checked);
    }
}

/// Interactions recorded while drawing a panel.
#[derive(Default)]
struct Interactions {
    click: Option<usize>,
    field: Option<(String, String)>,
    check: Option<(String, bool)>,
}

/// Render a run of UI commands, honouring horizontal grouping.
fn render_commands(
    ui: &mut egui::Ui,
    commands: &[UiCommand],
    acc: &mut Interactions,
    palette: &Palette,
) {
    let mut i = 0;
    while i < commands.len() {
        match &commands[i] {
            UiCommand::HorizontalBegin => {
                // Find the matching end at the same nesting level.
                let mut depth = 1usize;
                let mut j = i + 1;
                while j < commands.len() {
                    match &commands[j] {
                        UiCommand::HorizontalBegin => depth += 1,
                        UiCommand::HorizontalEnd => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    j += 1;
                }
                let inner = &commands[i + 1..j.min(commands.len())];
                ui.horizontal(|ui| render_commands(ui, inner, acc, palette));
                i = j + 1;
            }
            UiCommand::HorizontalEnd => i += 1,
            other => {
                render_command(ui, other, acc, palette);
                i += 1;
            }
        }
    }
}

/// Render a single UI command.
fn render_command(
    ui: &mut egui::Ui,
    command: &UiCommand,
    acc: &mut Interactions,
    palette: &Palette,
) {
    match command {
        UiCommand::Label(text) => {
            ui.label(RichText::new(text).font(theme::regular(12.0)).color(palette.fg));
        }
        UiCommand::Button { index, label } => {
            if widgets::button(ui, label, ButtonStyle::Secondary, palette).clicked() {
                acc.click = Some(*index);
            }
        }
        UiCommand::TextInput { id, value } => {
            let mut edited = value.clone();
            widgets::text_edit(ui, &mut edited, id, palette);
            if &edited != value {
                acc.field = Some((id.clone(), edited));
            }
        }
        UiCommand::Checkbox { label, checked } => {
            let mut value = *checked;
            if widgets::toggle(ui, &mut value, true, palette) {
                acc.check = Some((label.clone(), value));
            }
            ui.label(RichText::new(label).font(theme::regular(12.0)).color(palette.fg));
        }
        UiCommand::Separator => {
            ui.separator();
        }
        UiCommand::HorizontalBegin | UiCommand::HorizontalEnd => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zackssh::plugins::highest_risk;

    #[test]
    fn exfiltration_badge_appears_only_for_secrets_plus_network() {
        let danger = [Capability::SecretsRead, Capability::NetworkHttp];
        let badge = warning_badge(&danger).expect("badge");
        assert_eq!(badge.tone, BadgeTone::Alert);
        assert_eq!(badge.label, EXFILTRATION_WARNING);

        // Either alone is not an exfiltration risk.
        assert!(warning_badge(&[Capability::SecretsRead]).is_none());
        assert!(warning_badge(&[Capability::NetworkHttp]).is_none());
        assert!(warning_badge(&[Capability::HostsRead, Capability::ClipboardWrite]).is_none());
        assert!(warning_badge(&[]).is_none());
    }

    #[test]
    fn risk_tone_maps_the_highest_tier_of_a_capability_set() {
        // The tone is driven by the highest risk in the set.
        assert_eq!(tone_for(highest_risk(&[Capability::HostsRead])), BadgeTone::Low);
        assert_eq!(tone_for(highest_risk(&[Capability::HostsWrite])), BadgeTone::Medium);
        assert_eq!(tone_for(highest_risk(&[Capability::NetworkHttp])), BadgeTone::High);
        assert_eq!(tone_for(highest_risk(&[Capability::SecretsRead])), BadgeTone::Critical);
        // Reading secrets dominates a mixed set...
        assert_eq!(
            tone_for(highest_risk(&[Capability::HostsRead, Capability::SecretsRead])),
            BadgeTone::Critical
        );
        // ...and the exfiltration warning overrides even that.
        assert_eq!(
            warning_badge(&[Capability::SecretsRead, Capability::NetworkHttp])
                .map(|badge| badge.tone),
            Some(BadgeTone::Alert)
        );
    }

    #[test]
    fn consent_requires_explicit_approval_of_each_capability() {
        let entry = PluginIndexEntry {
            id: "com.example.cool".to_owned(),
            name: "Cool".to_owned(),
            repo_url: "https://github.com/example/cool".to_owned(),
            latest_version: "1.0.0".to_owned(),
            capabilities: vec![Capability::HostsRead, Capability::ClipboardWrite],
            sha256: "0".repeat(64),
            author: "A".to_owned(),
        };
        let mut ui = PluginsUi::new();
        ui.open_install(entry);
        let consent = ui.consent.as_ref().unwrap();
        // Nothing is approved up front.
        assert!(!consent.all_approved());
        assert_eq!(consent.missing().len(), 2);

        // Approving one is not enough.
        ui.consent.as_mut().unwrap().approved.insert(Capability::HostsRead, true);
        assert!(!ui.consent.as_ref().unwrap().all_approved());
        // Approving both completes it, and the grant reflects exactly those.
        ui.consent.as_mut().unwrap().approved.insert(Capability::ClipboardWrite, true);
        let consent = ui.consent.as_ref().unwrap();
        assert!(consent.all_approved());
        let grant = consent.grant();
        assert!(grant.allows(Capability::HostsRead));
        assert!(grant.allows(Capability::ClipboardWrite));
    }

    #[test]
    fn update_requires_approval_only_for_new_capabilities() {
        let entry = PluginIndexEntry {
            id: "com.example.cool".to_owned(),
            name: "Cool".to_owned(),
            repo_url: "https://github.com/example/cool".to_owned(),
            latest_version: "2.0.0".to_owned(),
            capabilities: vec![Capability::HostsRead, Capability::SecretsRead],
            sha256: "0".repeat(64),
            author: "A".to_owned(),
        };
        let granted = GrantedCapabilities::from_iter_caps([Capability::HostsRead]);
        let mut ui = PluginsUi::new();
        ui.open_update(entry, granted);
        let consent = ui.consent.as_ref().unwrap();
        // Only the new capability needs approval.
        assert_eq!(consent.missing(), vec![Capability::SecretsRead]);
        assert!(!consent.all_approved());

        ui.consent.as_mut().unwrap().approved.insert(Capability::SecretsRead, true);
        assert!(ui.consent.as_ref().unwrap().all_approved());
        let grant = ui.consent.as_ref().unwrap().grant();
        assert!(grant.allows(Capability::HostsRead));
        assert!(grant.allows(Capability::SecretsRead));
    }
}
