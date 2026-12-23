//! The plugin manager: the host-side controller that ties the registry, the
//! store index, verified downloads and the wasm runtime together.
//!
//! All network and disk work happens on detached threads and reports back over
//! an `mpsc` channel drained from the egui frame loop (mirroring the app
//! updater), so the UI never blocks. Rendering a plugin's panel is the one
//! synchronous step: the plugin's wasm is executed with fuel/time limits, and
//! its UI primitives are collected into a display list the caller draws.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use zackssh::plugins::{
    DEFAULT_INDEX_URL, DEFAULT_WASM_ASSET, DisableReason, GrantedCapabilities, InstalledPlugin,
    PluginError, PluginIndex, PluginIndexEntry, PluginLimits, PluginManifest, PluginPaths,
    PluginRegistry, PluginStorage, Pricing, download_verified, install_wasm, remove_plugin_dir,
    update_available,
};

use super::runtime::{
    CallOutcome, HostInfo, PluginInstance, PluginRuntime, UiCommand, http_result_err,
    http_result_ok, load_wasm,
};

/// How long a plugin HTTP fetch may take, in seconds.
const HTTP_TIMEOUT: u64 = 20;

/// A message from a background worker.
enum Message {
    /// The store index finished downloading.
    Index(Result<PluginIndex, PluginError>),
    /// A plugin finished downloading and verifying.
    Downloaded { id: String, wasm: Vec<u8>, sha256: String },
    /// A plugin install failed.
    InstallFailed { id: String, message: String },
    /// A `host_http_fetch` finished.
    Http { url: String, result: String },
    /// Release notes for a plugin update finished downloading.
    Notes { id: String, notes: String },
}

/// A side effect a plugin asked for, applied by the app after the frame.
#[derive(Debug, Clone)]
pub enum Effect {
    /// Copy text to the system clipboard.
    Clipboard(String),
    /// Show a desktop notification.
    Notify {
        /// Title.
        title: String,
        /// Body.
        body: String,
    },
}

/// Something the manager wants the app to surface to the user.
#[derive(Debug, Clone)]
pub enum PluginNotice {
    /// An informational toast.
    Info(String),
    /// An error toast.
    Error(String),
    /// A plugin was automatically disabled by the resource limits.
    Disabled {
        /// Display name.
        name: String,
        /// Why it was disabled.
        reason: DisableReason,
    },
}

/// Where the store's install flow currently is.
#[derive(Debug, Clone, PartialEq)]
pub enum InstallState {
    /// Nothing happening.
    Idle,
    /// Fetching `plugins.json`.
    FetchingIndex,
    /// Downloading a plugin's wasm.
    Downloading {
        /// Plugin id.
        id: String,
        /// Bytes received.
        received: u64,
        /// Total bytes, when known.
        total: Option<u64>,
    },
    /// Verifying + writing a downloaded plugin.
    Verifying {
        /// Plugin id.
        id: String,
    },
    /// The last install failed.
    Failed {
        /// Plugin id.
        id: String,
        /// The error message.
        message: String,
    },
}

/// A plugin panel rendered this frame.
#[derive(Debug, Clone)]
pub struct RenderedPanel {
    /// Plugin id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// The UI primitives to draw.
    pub commands: Vec<UiCommand>,
}

/// A plugin-provided tab in the Settings dialog.
#[derive(Debug, Clone)]
pub struct RenderedSettingsTab {
    /// Plugin id.
    pub id: String,
    /// Plugin display name (used as the section heading).
    pub name: String,
    /// Tab caption shown in the Settings tab bar.
    pub label: String,
}

/// A toolbar button a plugin wants to add.
#[derive(Debug, Clone)]
pub struct RenderedToolbar {
    /// Plugin id.
    pub id: String,
    /// Plugin name.
    pub name: String,
    /// The button caption.
    pub label: String,
    /// The button id passed back on click.
    pub button_id: String,
}

/// The plugin manager.
pub struct PluginManager {
    paths: PluginPaths,
    registry: PluginRegistry,
    limits: PluginLimits,
    runtime: Option<PluginRuntime>,
    runtime_error: Option<String>,
    running: HashMap<String, PluginInstance>,
    /// Ids whose `on_load` has already run.
    loaded: HashSet<String>,
    index: Option<PluginIndex>,
    index_url: String,
    rx: Option<Receiver<Message>>,
    /// The grant approved in the consent dialog, awaiting a download.
    pending_grant: Option<(String, GrantedCapabilities)>,
    /// A persistent channel for `host_http_fetch` results.
    http_tx: mpsc::Sender<Message>,
    http_rx: Receiver<Message>,
    state: InstallState,
    notices: Vec<PluginNotice>,
    http_cache: HashMap<String, String>,
    http_inflight: HashSet<String>,
    release_notes: HashMap<String, String>,
    effects: Vec<Effect>,
}

impl PluginManager {
    /// Build the manager and load the registry from disk.
    pub fn new(paths: PluginPaths, limits: PluginLimits, index_url: Option<String>) -> Self {
        let mut notices = Vec::new();
        if let Err(err) = paths.ensure_dirs() {
            notices.push(PluginNotice::Error(format!(
                "Could not prepare the plugin directory: {err}"
            )));
        }
        let registry = match PluginRegistry::load(&paths.registry_file()) {
            Ok(registry) => registry,
            Err(err) => {
                notices.push(PluginNotice::Error(format!(
                    "Could not read the plugin registry: {err}"
                )));
                PluginRegistry::new()
            }
        };
        let (runtime, runtime_error) = match PluginRuntime::new(limits) {
            Ok(runtime) => (Some(runtime), None),
            Err(err) => (None, Some(format!("The plugin runtime is unavailable: {err}"))),
        };
        let (http_tx, http_rx) = mpsc::channel();
        Self {
            paths,
            registry,
            limits: limits.sanitized(),
            runtime,
            runtime_error,
            running: HashMap::new(),
            loaded: HashSet::new(),
            index: None,
            index_url: index_url.unwrap_or_else(|| DEFAULT_INDEX_URL.to_owned()),
            rx: None,
            pending_grant: None,
            http_tx,
            http_rx,
            state: InstallState::Idle,
            notices,
            http_cache: HashMap::new(),
            http_inflight: HashSet::new(),
            release_notes: HashMap::new(),
            effects: Vec::new(),
        }
    }

    /// The store index, when it has been fetched.
    pub fn index(&self) -> Option<&PluginIndex> {
        self.index.as_ref()
    }

    /// The current install state.
    pub fn install_state(&self) -> &InstallState {
        &self.state
    }

    /// The installed plugins, in registry order.
    pub fn installed(&self) -> &[InstalledPlugin] {
        self.registry.plugins()
    }

    /// A runtime error message, when the wasm engine could not start.
    pub fn runtime_error(&self) -> Option<&str> {
        self.runtime_error.as_deref()
    }

    /// Whether a background operation (index fetch or download) is running.
    pub fn is_busy(&self) -> bool {
        matches!(self.state, InstallState::FetchingIndex | InstallState::Downloading { .. })
    }

    /// Persist the registry.
    fn save(&mut self) {
        if let Err(err) = self.registry.save(&self.paths.registry_file()) {
            self.notices.push(PluginNotice::Error(format!("Could not save plugins: {err}")));
        }
    }

    /// Drain background results, returning anything to surface to the user.
    pub fn poll(&mut self) -> Vec<PluginNotice> {
        let mut notices = std::mem::take(&mut self.notices);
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
        // Drain the always-present HTTP channel.
        loop {
            match self.http_rx.try_recv() {
                Ok(message) => self.handle(message, &mut notices),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break,
            }
        }
        notices
    }

    fn handle(&mut self, message: Message, notices: &mut Vec<PluginNotice>) {
        match message {
            Message::Index(Ok(index)) => {
                let count = index.len();
                self.index = Some(index);
                self.state = InstallState::Idle;
                notices
                    .push(PluginNotice::Info(format!("Plugin store refreshed ({count} plugins).")));
            }
            Message::Index(Err(err)) => {
                self.state = InstallState::Idle;
                notices
                    .push(PluginNotice::Error(format!("Could not load the plugin store: {err}")));
            }
            Message::Downloaded { id, wasm, sha256 } => {
                self.finish_install(&id, wasm, sha256, notices)
            }
            Message::InstallFailed { id, message } => {
                self.state = InstallState::Failed { id: id.clone(), message: message.clone() };
                notices.push(PluginNotice::Error(format!("Install failed: {message}")));
            }
            Message::Http { url, result } => {
                self.http_inflight.remove(&url);
                self.http_cache.insert(url, result);
            }
            Message::Notes { id, notes } => {
                self.release_notes.insert(id, notes);
            }
        }
    }

    /// Fetch the store index in the background.
    pub fn refresh_index(&mut self) {
        if matches!(self.state, InstallState::FetchingIndex) {
            return;
        }
        let url = self.index_url.clone();
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.state = InstallState::FetchingIndex;
        std::thread::spawn(move || {
            let result = fetch_index(&url);
            let _ = tx.send(Message::Index(result));
        });
    }

    /// Fetch the release notes for a plugin's latest version, in the background.
    pub fn start_release_notes(&mut self, id: &str, repo_url: &str, version: &str) {
        if self.release_notes.contains_key(id) {
            return;
        }
        let Some(api_url) = github_release_api_url(repo_url, version) else {
            return;
        };
        let id = id.to_owned();
        let tx = self.http_tx.clone();
        std::thread::spawn(move || {
            if let Ok(response) = minreq::get(&api_url).with_timeout(20).send()
                && response.status_code == 200
                && let Ok(body) = response.as_str()
                && let Ok(json) = serde_json::from_str::<serde_json::Value>(body)
                && let Some(notes) = json.get("body").and_then(|value| value.as_str())
            {
                let _ = tx.send(Message::Notes { id, notes: notes.to_owned() });
            }
        });
    }

    /// The release notes for a plugin, when fetched.
    pub fn release_notes(&self, id: &str) -> Option<&str> {
        self.release_notes.get(id).map(String::as_str)
    }

    /// Begin installing (or updating to) the plugin described by `entry`.
    ///
    /// `granted` is the set the user just approved in the consent dialog; it is
    /// stored so the runtime enforces exactly that set.
    pub fn start_install(&mut self, entry: PluginIndexEntry, granted: GrantedCapabilities) {
        if self.runtime.is_none() {
            self.state = InstallState::Failed {
                id: entry.id.clone(),
                message: self
                    .runtime_error
                    .clone()
                    .unwrap_or_else(|| "the plugin runtime is unavailable".to_owned()),
            };
            return;
        }
        let id = entry.id.clone();
        let url = entry.wasm_download_url();
        let sha256 = entry.sha256.clone();
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.state = InstallState::Downloading { id: id.clone(), received: 0, total: None };
        // Stash the approved grant so `finish_install` can persist it.
        self.pending_grant = Some((id.clone(), granted));
        std::thread::spawn(move || match download_verified(&url, &sha256, |_progress| {}) {
            Ok(wasm) => {
                let _ = tx.send(Message::Downloaded { id, wasm, sha256 });
            }
            Err(err) => {
                let _ = tx.send(Message::InstallFailed { id, message: err.to_string() });
            }
        });
    }

    /// Complete an install: write the wasm, update the registry, drop any stale
    /// running instance.
    fn finish_install(
        &mut self,
        id: &str,
        wasm: Vec<u8>,
        sha256: String,
        notices: &mut Vec<PluginNotice>,
    ) {
        self.state = InstallState::Verifying { id: id.to_owned() };
        let Some(entry) = self.index.as_ref().and_then(|index| index.find(id)).cloned() else {
            self.state = InstallState::Failed {
                id: id.to_owned(),
                message: "the plugin vanished from the index".to_owned(),
            };
            return;
        };
        let manifest = match manifest_from_entry(&entry) {
            Ok(manifest) => manifest,
            Err(err) => {
                self.state = InstallState::Failed { id: id.to_owned(), message: err.to_string() };
                return;
            }
        };

        let plugin_dir = self.paths.plugin_dir(id);
        if let Err(err) = install_wasm(&plugin_dir, &manifest.wasm_entry, &wasm) {
            self.state = InstallState::Failed { id: id.to_owned(), message: err.to_string() };
            return;
        }

        // Build the entry, carrying over the approved grant and pruning stale
        // ones when this is an update.
        let granted = self
            .pending_grant
            .take()
            .filter(|(grant_id, _)| grant_id == id)
            .map(|(_, granted)| granted)
            .unwrap_or_default();
        let mut installed = InstalledPlugin::new(manifest);
        let caps = installed.manifest.capabilities.clone();
        installed.granted = granted.intersect(&caps);
        installed.installed_sha256 = Some(sha256);
        installed.source_repo = Some(entry.repo_url.clone());
        let was_update = self.registry.contains(id);
        self.registry.put(installed);
        self.save();
        self.unload_instance(id);
        self.state = InstallState::Idle;
        notices.push(PluginNotice::Info(format!(
            "{} {}.",
            if was_update { "Updated" } else { "Installed" },
            entry.name
        )));
    }

    /// Uninstall a plugin: remove its files, storage and registry entry.
    pub fn uninstall(&mut self, id: &str) {
        self.unload_instance(id);
        self.registry.remove(id);
        self.save();
        if let Err(err) = remove_plugin_dir(self.paths.root(), id) {
            self.notices.push(PluginNotice::Error(format!("Could not remove plugin files: {err}")));
        }
        // The isolated store is removed with the plugin's data directory.
        let data_dir = self.paths.data_root().join(id);
        let _ = std::fs::remove_dir_all(data_dir);
    }

    /// Enable or disable a plugin.
    pub fn set_enabled(&mut self, id: &str, enabled: bool) {
        if self.registry.set_enabled(id, enabled) {
            if !enabled {
                self.unload_instance(id);
            }
            self.save();
        }
    }

    /// Grant a set of capabilities to a plugin (after the consent dialog).
    ///
    /// The install/update consent flow persists the grant directly, so this is
    /// the programmatic entry point used by tests and by a future
    /// "review permissions" action.
    #[allow(dead_code)]
    pub fn grant(&mut self, id: &str, granted: GrantedCapabilities) {
        if let Some(plugin) = self.registry.get_mut(id) {
            plugin.set_granted(granted);
            if let Some(instance) = self.running.get_mut(id) {
                instance.set_granted(plugin.granted.clone());
            }
        }
        self.save();
    }

    /// Whether the index offers a newer version than what is installed.
    pub fn update_available(&self, id: &str) -> bool {
        let Some(plugin) = self.registry.get(id) else {
            return false;
        };
        let Some(entry) = self.index.as_ref().and_then(|index| index.find(id)) else {
            return false;
        };
        let Ok(installed) = plugin.manifest.parsed_version() else {
            return false;
        };
        update_available(&installed, entry).unwrap_or(false)
    }

    /// Take the accumulated side effects (clipboard, notifications).
    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    /// Record that a plugin's sidebar button at `index` was clicked, to be fed
    /// back on the next render.
    pub fn record_button_click(&mut self, id: &str, index: usize) {
        if let Some(instance) = self.running.get_mut(id) {
            instance.io_mut().next_clicks.insert(index as u32, true);
        }
    }

    /// Persist a plugin text-input value so it survives the next frame.
    pub fn set_field(&mut self, id: &str, field: &str, value: &str) {
        if let Some(instance) = self.running.get_mut(id) {
            instance.io_mut().fields.insert(field.to_owned(), value.to_owned());
        }
    }

    /// Persist a plugin checkbox value.
    pub fn set_check(&mut self, id: &str, label: &str, checked: bool) {
        if let Some(instance) = self.running.get_mut(id) {
            instance.io_mut().checks.insert(label.to_owned(), checked);
        }
    }

    /// The `hosts:read` snapshot as JSON.
    fn hosts_json(hosts: &[HostInfo]) -> String {
        serde_json::to_string(hosts).unwrap_or_else(|_| "[]".to_owned())
    }

    /// Ensure a runnable instance exists for `id`, instantiating on demand.
    fn ensure_instance(&mut self, id: &str, hosts_json: &str) -> Option<&mut PluginInstance> {
        if !self.running.contains_key(id) {
            let plugin = self.registry.get(id)?;
            if !plugin.is_runnable() {
                return None;
            }
            let runtime = self.runtime.as_ref()?;
            let wasm_path = self.paths.plugin_dir(id).join(&plugin.manifest.wasm_entry);
            let wasm = match load_wasm(&wasm_path) {
                Ok(wasm) => wasm,
                Err(err) => {
                    self.notices.push(PluginNotice::Error(format!("Could not read {id}: {err}")));
                    return None;
                }
            };
            // Tamper check: the module on disk must match what was installed.
            if let Some(expected) = &plugin.installed_sha256 {
                let actual = zackssh::plugins::sha256_hex(&wasm);
                if !actual.eq_ignore_ascii_case(expected) {
                    self.notices.push(PluginNotice::Error(format!(
                        "Plugin {id} was modified on disk and will not be loaded."
                    )));
                    return None;
                }
            }
            let storage =
                match PluginStorage::open(&self.paths.data_root(), id, self.limits.storage_bytes) {
                    Ok(storage) => storage,
                    Err(err) => {
                        self.notices.push(PluginNotice::Error(format!(
                            "Could not open {id} storage: {err}"
                        )));
                        return None;
                    }
                };
            match runtime.instantiate(&wasm, plugin.granted.clone(), storage) {
                Ok(instance) => {
                    self.running.insert(id.to_owned(), instance);
                }
                Err(err) => {
                    self.notices.push(PluginNotice::Error(format!("Could not start {id}: {err}")));
                    return None;
                }
            }
        }
        let instance = self.running.get_mut(id)?;
        instance.io_mut().hosts_json = hosts_json.to_owned();
        instance.io_mut().http_cache = self.http_cache.clone();
        Some(instance)
    }

    /// Call `on_load` on every runnable plugin that has not been loaded yet.
    pub fn load_enabled(&mut self, hosts: &[HostInfo]) {
        let hosts_json = Self::hosts_json(hosts);
        let ids: Vec<String> =
            self.registry.runnable().map(|plugin| plugin.id().to_owned()).collect();
        for id in ids {
            if self.loaded.contains(&id) {
                continue;
            }
            if let Some(instance) = self.ensure_instance(&id, &hosts_json) {
                let outcome = instance.call_void("on_load");
                self.loaded.insert(id.clone());
                self.react(&id, outcome);
            }
        }
        self.collect_effects();
    }

    /// Render every runnable plugin's sidebar panel.
    pub fn render_panels(&mut self, hosts: &[HostInfo]) -> Vec<RenderedPanel> {
        let hosts_json = Self::hosts_json(hosts);
        let ids: Vec<String> =
            self.registry.runnable().map(|plugin| plugin.id().to_owned()).collect();
        let mut panels = Vec::new();
        let mut disabled: Vec<(String, DisableReason)> = Vec::new();
        for id in ids {
            let name = self
                .registry
                .get(&id)
                .map(|plugin| plugin.manifest.name.clone())
                .unwrap_or_else(|| id.clone());
            let Some(instance) = self.ensure_instance(&id, &hosts_json) else {
                continue;
            };
            // Plugins that provide a Settings tab belong there, not in the
            // sidebar. This also keeps older plugins that export both hooks
            // from appearing twice.
            if instance.has_export("render_settings_panel") {
                continue;
            }
            instance.io_mut().begin_render();
            let outcome = instance.call_void("render_sidebar_panel");
            match outcome {
                CallOutcome::Ok => {
                    let commands = instance.io().commands.clone();
                    if !commands.is_empty() {
                        panels.push(RenderedPanel { id: id.clone(), name, commands });
                    }
                }
                CallOutcome::Skipped(_) => {}
                CallOutcome::Disabled(reason) => disabled.push((id.clone(), reason)),
            }
        }
        for (id, reason) in disabled {
            self.disable(&id, reason);
        }
        self.collect_effects();
        self.spawn_http_fetches();
        panels
    }

    /// List the runnable plugins that provide a tab in the Settings dialog.
    ///
    /// A plugin opts in by exporting `render_settings_panel`. Its caption comes
    /// from the optional `settings_tab_label` hook (falling back to the plugin
    /// name), so plugins can present a short, task-focused tab title.
    pub fn settings_tabs(&mut self, hosts: &[HostInfo]) -> Vec<RenderedSettingsTab> {
        let hosts_json = Self::hosts_json(hosts);
        let ids: Vec<String> =
            self.registry.runnable().map(|plugin| plugin.id().to_owned()).collect();
        let mut tabs = Vec::new();
        let mut disabled: Vec<(String, DisableReason)> = Vec::new();
        for id in ids {
            let name = self
                .registry
                .get(&id)
                .map(|plugin| plugin.manifest.name.clone())
                .unwrap_or_else(|| id.clone());
            let Some(instance) = self.ensure_instance(&id, &hosts_json) else {
                continue;
            };
            if !instance.has_export("render_settings_panel") {
                continue;
            }
            let (outcome, label) = if instance.has_export("settings_tab_label") {
                instance.call_string("settings_tab_label")
            } else {
                (CallOutcome::Ok, None)
            };
            match outcome {
                CallOutcome::Ok => {
                    let label = label
                        .map(|text| text.trim().to_owned())
                        .filter(|text| !text.is_empty())
                        .unwrap_or_else(|| name.clone());
                    tabs.push(RenderedSettingsTab { id: id.clone(), name, label });
                }
                CallOutcome::Skipped(_) => {}
                CallOutcome::Disabled(reason) => disabled.push((id.clone(), reason)),
            }
        }
        for (id, reason) in disabled {
            self.disable(&id, reason);
        }
        self.collect_effects();
        tabs
    }

    /// Render one plugin's Settings tab contents.
    ///
    /// Only the selected tab is rendered, so plugins keep their own field and
    /// click state isolated from the rest of the Settings dialog.
    pub fn render_settings_panel(
        &mut self,
        plugin_id: &str,
        hosts: &[HostInfo],
    ) -> Option<RenderedPanel> {
        let hosts_json = Self::hosts_json(hosts);
        let name = self
            .registry
            .get(plugin_id)
            .map(|plugin| plugin.manifest.name.clone())
            .unwrap_or_else(|| plugin_id.to_owned());
        let (outcome, commands) = {
            let instance = self.ensure_instance(plugin_id, &hosts_json)?;
            instance.io_mut().begin_render();
            let outcome = instance.call_void("render_settings_panel");
            (outcome, instance.io().commands.clone())
        };
        let panel = match outcome {
            CallOutcome::Ok => {
                if commands.is_empty() {
                    None
                } else {
                    Some(RenderedPanel { id: plugin_id.to_owned(), name, commands })
                }
            }
            CallOutcome::Skipped(_) => None,
            CallOutcome::Disabled(reason) => {
                self.disable(plugin_id, reason);
                None
            }
        };
        self.collect_effects();
        self.spawn_http_fetches();
        panel
    }

    /// Call `on_connect(host_id)` on every runnable plugin.
    pub fn notify_connect(&mut self, host_id: &str) {
        self.call_all_with_str("on_connect", host_id);
    }

    /// Call `on_disconnect(host_id)` on every runnable plugin.
    pub fn notify_disconnect(&mut self, host_id: &str) {
        self.call_all_with_str("on_disconnect", host_id);
    }

    /// Render every runnable plugin's toolbar button.
    ///
    /// A plugin that wants a toolbar button exports `render_toolbar_button`,
    /// which returns the button caption (or nothing). The returned
    /// [`RenderedToolbar`] is drawn by the app; a click is delivered back
    /// through [`PluginManager::toolbar_click`].
    pub fn render_toolbars(&mut self, hosts: &[HostInfo]) -> Vec<RenderedToolbar> {
        let hosts_json = Self::hosts_json(hosts);
        let ids: Vec<String> =
            self.registry.runnable().map(|plugin| plugin.id().to_owned()).collect();
        let mut buttons = Vec::new();
        let mut disabled: Vec<(String, DisableReason)> = Vec::new();
        for id in ids {
            let name = self
                .registry
                .get(&id)
                .map(|plugin| plugin.manifest.name.clone())
                .unwrap_or_else(|| id.clone());
            let Some(instance) = self.ensure_instance(&id, &hosts_json) else {
                continue;
            };
            let (outcome, label) = instance.call_string("render_toolbar_button");
            match outcome {
                CallOutcome::Ok => {
                    if let Some(label) = label.filter(|label| !label.trim().is_empty()) {
                        buttons.push(RenderedToolbar {
                            id: id.clone(),
                            name,
                            label,
                            button_id: id.clone(),
                        });
                    }
                }
                CallOutcome::Skipped(_) => {}
                CallOutcome::Disabled(reason) => disabled.push((id.clone(), reason)),
            }
        }
        for (id, reason) in disabled {
            self.disable(&id, reason);
        }
        self.collect_effects();
        buttons
    }

    /// Deliver a toolbar-button click to its plugin's `on_toolbar_click` hook.
    pub fn toolbar_click(&mut self, plugin_id: &str, button_id: &str) {
        if let Some(instance) = self.running.get_mut(plugin_id) {
            let outcome = instance.call_with_str("on_toolbar_click", button_id);
            self.react(plugin_id, outcome);
        }
        self.collect_effects();
    }

    fn call_all_with_str(&mut self, hook: &str, arg: &str) {
        let ids: Vec<String> = self.running.keys().cloned().collect();
        for id in ids {
            let outcome = match self.running.get_mut(&id) {
                Some(instance) => instance.call_with_str(hook, arg),
                None => continue,
            };
            self.react(&id, outcome);
        }
        self.collect_effects();
    }

    /// Handle the outcome of a call, disabling the plugin when required.
    fn react(&mut self, id: &str, outcome: CallOutcome) {
        if let CallOutcome::Disabled(reason) = outcome {
            self.disable(id, reason);
        }
    }

    /// Disable a plugin after repeated overruns and notify the user.
    fn disable(&mut self, id: &str, reason: DisableReason) {
        self.unload_instance(id);
        self.registry.set_enabled(id, false);
        self.save();
        let name = self
            .registry
            .get(id)
            .map(|plugin| plugin.manifest.name.clone())
            .unwrap_or_else(|| id.to_owned());
        self.notices.push(PluginNotice::Disabled { name, reason });
    }

    /// Call `on_unload` (best effort) and drop a running instance.
    ///
    /// Used whenever a plugin stops running — disabled, uninstalled or replaced
    /// by an update — so plugins always get a chance to flush their state.
    fn unload_instance(&mut self, id: &str) {
        if let Some(instance) = self.running.get_mut(id) {
            let _ = instance.call_void("on_unload");
        }
        self.collect_effects();
        self.running.remove(id);
        self.loaded.remove(id);
    }

    /// Drain clipboard/notification requests from the running instances.
    fn collect_effects(&mut self) {
        let mut effects = Vec::new();
        for instance in self.running.values() {
            for text in &instance.io().clipboard {
                effects.push(Effect::Clipboard(text.clone()));
            }
            for (title, body) in &instance.io().notifications {
                effects.push(Effect::Notify { title: title.clone(), body: body.clone() });
            }
        }
        // Clear so the next frame does not repeat them.
        for instance in self.running.values_mut() {
            instance.io_mut().clipboard.clear();
            instance.io_mut().notifications.clear();
        }
        self.effects.extend(effects);
    }

    /// Spawn background fetches for any HTTP requests the plugins made.
    fn spawn_http_fetches(&mut self) {
        let mut requested: Vec<String> = Vec::new();
        for instance in self.running.values_mut() {
            for url in &instance.io().http_requests {
                if !self.http_inflight.contains(url) && !self.http_cache.contains_key(url) {
                    requested.push(url.clone());
                }
            }
        }
        for url in requested {
            self.http_inflight.insert(url.clone());
            let tx = self.http_tx.clone();
            std::thread::spawn(move || {
                let result = match minreq::get(&url).with_timeout(HTTP_TIMEOUT).send() {
                    Ok(response) => {
                        let body = response.as_str().unwrap_or("").to_owned();
                        http_result_ok(response.status_code, &body)
                    }
                    Err(err) => http_result_err(&err.to_string()),
                };
                let _ = tx.send(Message::Http { url, result });
            });
        }
    }

    /// Install a plugin from a local wasm file (used by tests and by "install
    /// from file"). Skips the store and the checksum.
    #[allow(dead_code)] // exercised by tests; also the hook "install from file" will use.
    pub fn install_local(
        &mut self,
        manifest: PluginManifest,
        wasm: &[u8],
        granted: GrantedCapabilities,
    ) -> Result<(), PluginError> {
        let plugin_dir = self.paths.plugin_dir(&manifest.id);
        install_wasm(&plugin_dir, &manifest.wasm_entry, wasm)?;
        let mut installed = InstalledPlugin::new(manifest);
        let caps = installed.manifest.capabilities.clone();
        installed.granted = granted.intersect(&caps);
        installed.installed_sha256 = Some(zackssh::plugins::sha256_hex(wasm));
        self.registry.put(installed);
        self.save();
        Ok(())
    }

    /// The path of a plugin's wasm module.
    #[allow(dead_code)] // used by tests to assert the install landed on disk.
    pub fn wasm_path(&self, id: &str) -> Option<PathBuf> {
        let plugin = self.registry.get(id)?;
        Some(self.paths.plugin_dir(id).join(&plugin.manifest.wasm_entry))
    }
}

/// Build a manifest from a reviewed store-index entry.
///
/// For store installs the index is the reviewed source of truth for the
/// plugin's identity and capabilities; the manifest inside the release is
/// metadata the index mirrors.
pub fn manifest_from_entry(entry: &PluginIndexEntry) -> Result<PluginManifest, PluginError> {
    let manifest = PluginManifest {
        id: entry.id.clone(),
        name: entry.name.clone(),
        version: entry.latest_version.clone(),
        author: entry.author.clone(),
        // The reviewed index carries no prose description, but a manifest must
        // have a non-empty one; the display name is the natural stand-in.
        description: entry.name.clone(),
        min_host_version: "0.0.0".to_owned(),
        wasm_entry: DEFAULT_WASM_ASSET.to_owned(),
        icon: None,
        capabilities: entry.capabilities.clone(),
        pricing: Pricing::Free,
    };
    manifest.validate(&semver::Version::new(0, 0, 0))?;
    Ok(manifest)
}

/// Build the GitHub release API URL for a repository and version tag.
fn github_release_api_url(repo_url: &str, version: &str) -> Option<String> {
    let trimmed = repo_url.trim().trim_end_matches('/');
    let path = trimmed
        .strip_prefix("https://github.com/")
        .or_else(|| trimmed.strip_prefix("http://github.com/"))?;
    let path = path.strip_suffix(".git").unwrap_or(path);
    if path.split('/').count() != 2 {
        return None;
    }
    Some(format!("https://api.github.com/repos/{path}/releases/tags/v{}", version.trim()))
}

/// Fetch and parse the store index.
fn fetch_index(url: &str) -> Result<PluginIndex, PluginError> {
    let response = minreq::get(url)
        .with_timeout(20)
        .send()
        .map_err(|err| PluginError::Network(err.to_string()))?;
    if response.status_code != 200 {
        return Err(PluginError::Http { status: response.status_code });
    }
    let body = response.as_str().map_err(|err| PluginError::Network(err.to_string()))?;
    PluginIndex::parse(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zackssh::plugins::Capability;

    #[test]
    fn manifest_from_entry_mirrors_the_index() {
        let entry = PluginIndexEntry {
            id: "com.example.cool".to_owned(),
            name: "Cool".to_owned(),
            repo_url: "https://github.com/example/cool".to_owned(),
            latest_version: "1.2.0".to_owned(),
            capabilities: vec![Capability::HostsRead, Capability::SecretsRead],
            sha256: "0".repeat(64),
            author: "Author".to_owned(),
        };
        let manifest = manifest_from_entry(&entry).unwrap();
        assert_eq!(manifest.id, "com.example.cool");
        assert_eq!(manifest.parsed_version().unwrap(), semver::Version::new(1, 2, 0));
        assert_eq!(manifest.wasm_entry, DEFAULT_WASM_ASSET);
        assert!(manifest.capabilities.contains(&Capability::SecretsRead));
    }

    #[test]
    fn github_release_api_url_parses_repo_urls() {
        assert_eq!(
            github_release_api_url("https://github.com/example/cool", "1.2.0").as_deref(),
            Some("https://api.github.com/repos/example/cool/releases/tags/v1.2.0")
        );
        assert_eq!(
            github_release_api_url("https://github.com/example/cool.git", "1.2.0").as_deref(),
            Some("https://api.github.com/repos/example/cool/releases/tags/v1.2.0")
        );
        assert!(github_release_api_url("https://gitlab.com/x/y", "1.0.0").is_none());
    }

    #[test]
    fn plugins_with_settings_panels_move_out_of_the_sidebar() {
        let dir = tempfile::tempdir().unwrap();
        let paths = PluginPaths::new(dir.path());
        paths.ensure_dirs().unwrap();
        let mut manager = PluginManager::new(paths, PluginLimits::default(), None);

        let manifest = PluginManifest {
            id: "com.example.settings".to_owned(),
            name: "Settings Plugin".to_owned(),
            version: "1.0.0".to_owned(),
            author: "a".to_owned(),
            description: "d".to_owned(),
            min_host_version: "0.0.0".to_owned(),
            wasm_entry: "plugin.wasm".to_owned(),
            icon: None,
            capabilities: Vec::new(),
            pricing: Pricing::Free,
        };
        // Exports both panel hooks plus a custom Settings tab caption. The host
        // must prefer the Settings tab and suppress the sidebar panel.
        let wat = r#"
            (module
              (import "host" "host_label" (func $label (param i32 i32)))
              (memory (export "memory") 1)
              (data (i32.const 64) "sidebar")
              (data (i32.const 96) "settings")
              (data (i32.const 128) "\0c\00\00\00Theme Editor")
              (func (export "render_sidebar_panel")
                (call $label (i32.const 64) (i32.const 7)))
              (func (export "render_settings_panel")
                (call $label (i32.const 96) (i32.const 8)))
              (func (export "settings_tab_label") (result i32)
                (i32.const 128)))
        "#;
        manager.install_local(manifest, wat.as_bytes(), GrantedCapabilities::new()).unwrap();
        let hosts: Vec<HostInfo> = Vec::new();
        manager.load_enabled(&hosts);

        assert!(
            manager.render_panels(&hosts).is_empty(),
            "a plugin with a Settings tab must not draw in the sidebar"
        );

        let tabs = manager.settings_tabs(&hosts);
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[0].id, "com.example.settings");
        assert_eq!(tabs[0].name, "Settings Plugin");
        assert_eq!(tabs[0].label, "Theme Editor");

        let panel = manager.render_settings_panel(&tabs[0].id, &hosts).expect("panel");
        assert_eq!(panel.commands, vec![UiCommand::Label("settings".to_owned())]);
    }

    #[test]
    fn install_local_roundtrips_and_is_runnable_after_grant() {
        let dir = tempfile::tempdir().unwrap();
        let paths = PluginPaths::new(dir.path());
        paths.ensure_dirs().unwrap();
        let mut manager = PluginManager::new(paths, PluginLimits::default(), None);

        let manifest = PluginManifest {
            id: "com.example.a".to_owned(),
            name: "A".to_owned(),
            version: "1.0.0".to_owned(),
            author: "a".to_owned(),
            description: "d".to_owned(),
            min_host_version: "0.0.0".to_owned(),
            wasm_entry: "plugin.wasm".to_owned(),
            icon: None,
            capabilities: vec![Capability::HostsRead],
            pricing: Pricing::Free,
        };
        // A minimal module.
        let wasm = b"\0asm\x01\0\0\0";
        manager.install_local(manifest, wasm, GrantedCapabilities::new()).unwrap();
        let installed = manager.installed();
        assert_eq!(installed.len(), 1);
        // No grant yet, so it is not runnable.
        assert!(!installed[0].is_runnable());
        assert!(manager.wasm_path("com.example.a").unwrap().exists());

        manager
            .grant("com.example.a", GrantedCapabilities::from_iter_caps([Capability::HostsRead]));
        assert!(manager.installed()[0].is_runnable());
    }
}
