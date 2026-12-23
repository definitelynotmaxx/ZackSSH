//! The sandboxed WebAssembly runtime for plugins.
//!
//! Each installed plugin is a core wasm module run by `wasmtime`. This module
//! owns the [`wasmtime::Engine`], compiles modules, wires up the host-function
//! imports and enforces the resource limits:
//!
//! * **Fuel** — [`wasmtime::Config::consume_fuel`] plus a per-call budget; an
//!   exhausted budget aborts the call cleanly and is reported as an overrun.
//! * **Memory** — a [`wasmtime::StoreLimits`] cap on linear memory.
//! * **Timeout** — epoch interruption with a small watchdog thread, so a plugin
//!   that spins cannot freeze the UI.
//! * **Capabilities** — every capability-guarded host function calls
//!   [`GrantedCapabilities::require`] *at call time* and traps when the user has
//!   not granted it.
//!
//! ## Frame model
//!
//! The plugin's `render_*` exports are called once per frame. Because egui is
//! immediate-mode and we cannot re-enter it from inside a wasm call, the host
//! functions append to a [`HostIo`] display list; the caller renders that list
//! afterwards. Button clicks are fed back on the *next* frame, which keeps the
//! ABI simple (a button reports the click that landed since the last frame).
//!
//! ## ABI
//!
//! Strings cross the boundary as `(ptr, len)` pairs into the plugin's exported
//! `memory`. String *results* are written back via the plugin's exported
//! `host_alloc(len) -> ptr` as a 4-byte little-endian length followed by the
//! UTF-8 bytes; the host returns the pointer. A pointer of `0` means "absent".

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use wasmtime::{
    Caller, Config, Engine, Extern, Instance, Linker, Memory, Module, Store, StoreLimits,
    StoreLimitsBuilder, Trap, Val,
};

use zackssh::plugins::{
    Capability, DisableReason, GrantedCapabilities, OverrunTracker, PluginError, PluginLimits,
    PluginStorage,
};

/// How often the watchdog ticks the engine epoch, in milliseconds.
const EPOCH_TICK_MS: u64 = 4;

/// The "pending" sentinel returned while an HTTP fetch is in flight.
pub const HTTP_PENDING: &str = "pending";

/// The host-visible summary of one saved host (for `hosts:read`).
///
/// Deliberately excludes any secret material: no passwords, no key paths.
#[derive(Debug, Clone, serde::Serialize)]
pub struct HostInfo {
    /// Display name.
    pub name: String,
    /// Hostname or IP.
    pub address: String,
    /// SSH port.
    pub port: u16,
    /// Login user.
    pub user: String,
    /// Auth method kind (`agent`, `key` or `password`).
    pub auth: String,
}

/// A UI primitive emitted by a plugin's `render_*` call, drawn by the host
/// after the wasm call returns.
#[derive(Debug, Clone, PartialEq)]
pub enum UiCommand {
    /// A text label.
    Label(String),
    /// A button; `index` is its position in the display list.
    Button {
        /// Position in the display list.
        index: usize,
        /// Button caption.
        label: String,
    },
    /// A text input bound to `id`.
    TextInput {
        /// Stable field id.
        id: String,
        /// Current value.
        value: String,
    },
    /// A checkbox.
    Checkbox {
        /// Caption.
        label: String,
        /// Current state.
        checked: bool,
    },
    /// A horizontal separator.
    Separator,
    /// Begin a horizontal row.
    HorizontalBegin,
    /// End a horizontal row.
    HorizontalEnd,
}

/// The scratch space shared between the host functions and the caller.
#[derive(Debug, Default)]
pub struct HostIo {
    /// JSON snapshot of the saved hosts, for `hosts:read`.
    pub hosts_json: String,
    /// Display list produced during the current call.
    pub commands: Vec<UiCommand>,
    /// Text the plugin asked to copy to the clipboard.
    pub clipboard: Vec<String>,
    /// Notifications the plugin asked to show.
    pub notifications: Vec<(String, String)>,
    /// Completed HTTP fetches keyed by URL, injected by the caller.
    pub http_cache: HashMap<String, String>,
    /// URLs the plugin requested that are not cached yet.
    pub http_requests: Vec<String>,
    /// URLs already requested (pending), so we do not enqueue twice.
    pub http_pending: HashSet<String>,
    /// Text-input state keyed by field id.
    pub fields: HashMap<String, String>,
    /// Checkbox state keyed by label.
    pub checks: HashMap<String, bool>,
    /// Button clicks from the previous frame, keyed by display-list index.
    pub button_clicks: HashMap<u32, bool>,
    /// Button clicks recorded while rendering this frame.
    pub next_clicks: HashMap<u32, bool>,
    /// Capability violations observed during the call.
    pub violations: Vec<Capability>,
}

impl HostIo {
    /// Reset the per-call output (display list) but keep the persistent field
    /// state and the click feedback.
    pub fn begin_render(&mut self) {
        self.commands.clear();
        self.clipboard.clear();
        self.notifications.clear();
        self.violations.clear();
        self.http_requests.clear();
        // Promote last frame's recorded clicks into this frame's feedback.
        self.button_clicks = std::mem::take(&mut self.next_clicks);
    }
}

/// The `Store` data for a running plugin.
pub struct HostState {
    /// The user-granted capabilities enforced at every call.
    pub granted: GrantedCapabilities,
    /// Shared IO scratch space.
    pub io: HostIo,
    /// The plugin's isolated storage.
    pub storage: PluginStorage,
    /// The linear-memory cap.
    pub limits: StoreLimits,
}

impl HostState {
    fn require(&mut self, cap: Capability) -> anyhow::Result<()> {
        if self.granted.allows(cap) {
            Ok(())
        } else {
            self.io.violations.push(cap);
            Err(anyhow::anyhow!("capability {cap} is not granted"))
        }
    }
}

/// Which resource limit a call hit.
#[derive(Debug, Clone, Copy)]
enum LimitHit {
    Fuel,
    Timeout,
}

/// Owns the wasmtime engine and the epoch watchdog.
pub struct PluginRuntime {
    engine: Engine,
    stop: Arc<AtomicBool>,
    watchdog: Option<JoinHandle<()>>,
    limits: PluginLimits,
}

impl PluginRuntime {
    /// Build a runtime with the given limits.
    pub fn new(limits: PluginLimits) -> anyhow::Result<Self> {
        let limits = limits.sanitized();
        let mut config = Config::new();
        config.consume_fuel(true);
        config.epoch_interruption(true);
        let engine = Engine::new(&config)?;

        // The watchdog ticks the epoch so a runaway call is interrupted.
        let stop = Arc::new(AtomicBool::new(false));
        let ticker = engine.clone();
        let stop_flag = stop.clone();
        let watchdog = std::thread::Builder::new()
            .name("zack-plugin-epoch".to_owned())
            .spawn(move || {
                while !stop_flag.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(EPOCH_TICK_MS));
                    ticker.increment_epoch();
                }
            })
            .ok();

        Ok(Self { engine, stop, watchdog, limits })
    }

    /// Compile a module from wasm bytes.
    pub fn compile(&self, wasm: &[u8]) -> Result<Module, PluginError> {
        Module::new(&self.engine, wasm)
            .map_err(|err| PluginError::Wasm(format!("could not compile plugin: {err}")))
    }

    /// Instantiate `wasm` with `granted` capabilities and its isolated storage.
    pub fn instantiate(
        &self,
        wasm: &[u8],
        granted: GrantedCapabilities,
        storage: PluginStorage,
    ) -> Result<PluginInstance, PluginError> {
        let module = self.compile(wasm)?;
        let mut linker: Linker<HostState> = Linker::new(&self.engine);
        define_host_functions(&mut linker)?;

        let limits = StoreLimitsBuilder::new().memory_size(self.limits.memory_bytes).build();
        let state = HostState { granted, io: HostIo::default(), storage, limits };
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        store
            .set_fuel(self.limits.fuel_per_call)
            .map_err(|err| PluginError::Wasm(format!("could not enable fuel metering: {err}")))?;
        store.set_epoch_deadline(epoch_ticks(self.limits.call_timeout));

        let instance = linker
            .instantiate(&mut store, &module)
            .map_err(|err| PluginError::Wasm(format!("could not instantiate plugin: {err}")))?;

        Ok(PluginInstance {
            store,
            instance,
            tracker: OverrunTracker::new(self.limits.max_consecutive_overruns),
            fuel_budget: self.limits.fuel_per_call,
            epoch_deadline: epoch_ticks(self.limits.call_timeout),
        })
    }
}

impl Drop for PluginRuntime {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.watchdog.take() {
            let _ = handle.join();
        }
    }
}

/// Number of epoch ticks for `timeout` at [`EPOCH_TICK_MS`].
fn epoch_ticks(timeout: Duration) -> u64 {
    let millis = timeout.as_millis().max(1) as u64;
    (millis / EPOCH_TICK_MS).max(1)
}

/// The outcome of one plugin call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallOutcome {
    /// The call completed.
    Ok,
    /// The call was skipped because a limit was hit; the plugin stays enabled.
    Skipped(DisableReason),
    /// The plugin exceeded its budget too often and must be disabled.
    Disabled(DisableReason),
}

/// A single instantiated plugin.
pub struct PluginInstance {
    store: Store<HostState>,
    instance: Instance,
    tracker: OverrunTracker,
    fuel_budget: u64,
    epoch_deadline: u64,
}

impl PluginInstance {
    /// Replace the granted capabilities (after a re-consent).
    #[allow(dead_code)] // exercised by tests; also the hook a re-consent will use.
    pub fn set_granted(&mut self, granted: GrantedCapabilities) {
        self.store.data_mut().granted = granted;
    }

    /// Mutable access to the IO scratch space.
    pub fn io_mut(&mut self) -> &mut HostIo {
        &mut self.store.data_mut().io
    }

    /// Immutable access to the IO scratch space.
    pub fn io(&self) -> &HostIo {
        &self.store.data().io
    }

    /// Mutable access to the plugin's storage.
    #[allow(dead_code)] // used by tests to seed and inspect the isolated store.
    pub fn storage_mut(&mut self) -> &mut PluginStorage {
        &mut self.store.data_mut().storage
    }

    /// Whether the module exports an item under `name`.
    ///
    /// Used to tell plugins that provide a Settings tab from plugins that only
    /// draw the sidebar panel, without calling a missing hook.
    pub fn has_export(&mut self, name: &str) -> bool {
        self.instance.get_export(&mut self.store, name).is_some()
    }

    /// Call a hook that takes no arguments and returns nothing.
    pub fn call_void(&mut self, name: &str) -> CallOutcome {
        let mut out: Option<()> = None;
        self.run(name, &mut out, |instance, store| {
            let func = match instance.get_typed_func::<(), ()>(&mut *store, name) {
                Ok(func) => func,
                // A plugin need not implement every hook.
                Err(_) => return Ok(None),
            };
            func.call(&mut *store, ())?;
            Ok(Some(()))
        })
    }

    /// Call `name` with a single string argument, e.g. `on_connect(host_id)`.
    pub fn call_with_str(&mut self, name: &str, arg: &str) -> CallOutcome {
        let Ok((ptr, len)) = self.alloc_string(arg) else {
            return CallOutcome::Skipped(DisableReason::Memory);
        };
        let mut out: Option<()> = None;
        self.run(name, &mut out, move |instance, store| {
            let func = match instance.get_typed_func::<(i32, i32), ()>(&mut *store, name) {
                Ok(func) => func,
                Err(_) => return Ok(None),
            };
            func.call(&mut *store, (ptr, len))?;
            Ok(Some(()))
        })
    }

    /// Call a hook that returns a pointer to a length-prefixed string (or `0`
    /// for none), such as `render_toolbar_button`. Returns the outcome and the
    /// decoded string, if any.
    pub fn call_string(&mut self, name: &str) -> (CallOutcome, Option<String>) {
        let mut out: Option<i32> = None;
        let outcome = self.run(name, &mut out, |instance, store| {
            let func = match instance.get_typed_func::<(), i32>(&mut *store, name) {
                Ok(func) => func,
                Err(_) => return Ok(None),
            };
            let ptr = func.call(&mut *store, ())?;
            Ok(Some(ptr))
        });
        let text = out.and_then(|ptr| self.read_result(ptr));
        (outcome, text)
    }

    /// Read a string previously written at `ptr` (4-byte LE length prefix).
    fn read_result(&mut self, ptr: i32) -> Option<String> {
        if ptr == 0 {
            return None;
        }
        let memory = self.instance.get_memory(&mut self.store, "memory")?;
        let data = memory.data(&self.store);
        let start = ptr as usize;
        if start + 4 > data.len() {
            return None;
        }
        let len =
            u32::from_le_bytes([data[start], data[start + 1], data[start + 2], data[start + 3]])
                as usize;
        let from = start + 4;
        if from + len > data.len() {
            return None;
        }
        String::from_utf8(data[from..from + len].to_vec()).ok()
    }

    /// Allocate `text` inside the plugin's memory, returning `(ptr, len)`.
    fn alloc_string(&mut self, text: &str) -> anyhow::Result<(i32, i32)> {
        let ptr = write_string(&mut self.store, &self.instance, text)?;
        Ok((ptr, text.len() as i32))
    }

    /// Run one guest call with fuel + epoch limits, updating the tracker.
    fn run<R>(
        &mut self,
        _name: &str,
        out: &mut Option<R>,
        f: impl FnOnce(&Instance, &mut Store<HostState>) -> anyhow::Result<Option<R>>,
    ) -> CallOutcome {
        if self.store.set_fuel(self.fuel_budget).is_err() {
            return CallOutcome::Skipped(DisableReason::FuelOverruns { consecutive: 1 });
        }
        self.store.set_epoch_deadline(self.epoch_deadline);

        match f(&self.instance, &mut self.store) {
            Ok(value) => {
                *out = value;
                self.tracker.record_success();
                CallOutcome::Ok
            }
            Err(err) => match classify_trap(&err) {
                Some(hit) => {
                    let over = self.tracker.record_overrun();
                    let consecutive = self.tracker.consecutive();
                    let reason = match hit {
                        LimitHit::Fuel => DisableReason::FuelOverruns { consecutive },
                        LimitHit::Timeout => DisableReason::Timeouts { consecutive },
                    };
                    if over { CallOutcome::Disabled(reason) } else { CallOutcome::Skipped(reason) }
                }
                // A capability violation or a plugin bug: skip this frame.
                None => CallOutcome::Skipped(DisableReason::FuelOverruns { consecutive: 0 }),
            },
        }
    }
}

/// Classify a call error as a limit overrun, if it is one.
fn classify_trap(err: &anyhow::Error) -> Option<LimitHit> {
    let trap = err.downcast_ref::<Trap>()?;
    match trap {
        Trap::OutOfFuel => Some(LimitHit::Fuel),
        Trap::Interrupt => Some(LimitHit::Timeout),
        _ => None,
    }
}

// -- host function plumbing --------------------------------------------------

/// Read a UTF-8 string from the guest memory at `(ptr, len)`.
fn read_string(
    caller: &Caller<'_, HostState>,
    memory: Option<&Memory>,
    ptr: i32,
    len: i32,
) -> anyhow::Result<String> {
    if len <= 0 {
        return Ok(String::new());
    }
    let memory = memory.ok_or_else(|| anyhow::anyhow!("plugin does not export `memory`"))?;
    let data = memory.data(caller);
    let start = ptr.max(0) as usize;
    let end = start + len as usize;
    if end > data.len() {
        anyhow::bail!("string read out of bounds");
    }
    String::from_utf8(data[start..end].to_vec())
        .map_err(|err| anyhow::anyhow!("invalid UTF-8: {err}"))
}

/// Allocate `text` in the guest via `host_alloc` and write `[len][bytes]`.
fn write_string(
    store: &mut Store<HostState>,
    instance: &Instance,
    text: &str,
) -> anyhow::Result<i32> {
    let alloc = instance
        .get_func(&mut *store, "host_alloc")
        .ok_or_else(|| anyhow::anyhow!("plugin does not export `host_alloc`"))?;
    let memory = instance
        .get_memory(&mut *store, "memory")
        .ok_or_else(|| anyhow::anyhow!("plugin does not export `memory`"))?;
    let total = (text.len() + 4) as i32;
    let mut results = [Val::I32(0)];
    alloc.call(&mut *store, &[Val::I32(total)], &mut results)?;
    let ptr = results[0].i32().ok_or_else(|| anyhow::anyhow!("host_alloc returned no value"))?;
    if ptr < 0 {
        anyhow::bail!("host_alloc returned a negative pointer");
    }
    let start = ptr as usize;
    let data = memory.data_mut(&mut *store);
    if start + total as usize > data.len() {
        anyhow::bail!("host_alloc returned an out-of-bounds pointer");
    }
    data[start..start + 4].copy_from_slice(&(text.len() as u32).to_le_bytes());
    data[start + 4..start + 4 + text.len()].copy_from_slice(text.as_bytes());
    Ok(ptr)
}

/// Write a string result from within a host call and return its pointer.
fn reply(caller: &mut Caller<'_, HostState>, text: &str) -> anyhow::Result<i32> {
    let alloc = caller
        .get_export("host_alloc")
        .and_then(Extern::into_func)
        .ok_or_else(|| anyhow::anyhow!("plugin does not export `host_alloc`"))?;
    let memory = caller
        .get_export("memory")
        .and_then(Extern::into_memory)
        .ok_or_else(|| anyhow::anyhow!("plugin does not export `memory`"))?;
    let total = (text.len() + 4) as i32;
    let mut results = [Val::I32(0)];
    alloc.call(&mut *caller, &[Val::I32(total)], &mut results)?;
    let ptr = results[0].i32().ok_or_else(|| anyhow::anyhow!("host_alloc returned no value"))?;
    if ptr < 0 {
        anyhow::bail!("host_alloc returned a negative pointer");
    }
    let start = ptr as usize;
    let data = memory.data_mut(caller);
    if start + total as usize > data.len() {
        anyhow::bail!("host_alloc returned an out-of-bounds pointer");
    }
    data[start..start + 4].copy_from_slice(&(text.len() as u32).to_le_bytes());
    data[start + 4..start + 4 + text.len()].copy_from_slice(text.as_bytes());
    Ok(ptr)
}

/// Register every host import on `linker`.
fn define_host_functions(linker: &mut Linker<HostState>) -> Result<(), PluginError> {
    let wasm = |err: anyhow::Error| PluginError::Wasm(err.to_string());

    // -- UI primitives ----------------------------------------------------

    linker
        .func_wrap("host", "host_label", |mut caller: Caller<'_, HostState>, ptr: i32, len: i32| {
            let memory = caller.get_export("memory").and_then(Extern::into_memory);
            let text = read_string(&caller, memory.as_ref(), ptr, len)?;
            caller.data_mut().io.commands.push(UiCommand::Label(text));
            Ok(())
        })
        .map_err(wasm)?;

    linker
        .func_wrap(
            "host",
            "host_button",
            |mut caller: Caller<'_, HostState>, ptr: i32, len: i32| -> anyhow::Result<i32> {
                let memory = caller.get_export("memory").and_then(Extern::into_memory);
                let label = read_string(&caller, memory.as_ref(), ptr, len)?;
                let io = &mut caller.data_mut().io;
                let index = io.commands.len();
                io.commands.push(UiCommand::Button { index, label });
                let clicked = io.button_clicks.get(&(index as u32)).copied().unwrap_or(false);
                Ok(if clicked { 1 } else { 0 })
            },
        )
        .map_err(wasm)?;

    linker
        .func_wrap(
            "host",
            "host_text_input",
            |mut caller: Caller<'_, HostState>,
             id_ptr: i32,
             id_len: i32,
             val_ptr: i32,
             val_len: i32|
             -> anyhow::Result<i32> {
                let memory = caller.get_export("memory").and_then(Extern::into_memory);
                let id = read_string(&caller, memory.as_ref(), id_ptr, id_len)?;
                let hint = read_string(&caller, memory.as_ref(), val_ptr, val_len)?;
                let value = {
                    let io = &mut caller.data_mut().io;
                    io.fields.entry(id.clone()).or_insert(hint).clone()
                };
                caller
                    .data_mut()
                    .io
                    .commands
                    .push(UiCommand::TextInput { id, value: value.clone() });
                reply(&mut caller, &value)
            },
        )
        .map_err(wasm)?;

    linker
        .func_wrap(
            "host",
            "host_checkbox",
            |mut caller: Caller<'_, HostState>,
             ptr: i32,
             len: i32,
             checked: i32|
             -> anyhow::Result<i32> {
                let memory = caller.get_export("memory").and_then(Extern::into_memory);
                let label = read_string(&caller, memory.as_ref(), ptr, len)?;
                let value = {
                    let io = &mut caller.data_mut().io;
                    *io.checks.entry(label.clone()).or_insert(checked != 0)
                };
                caller.data_mut().io.commands.push(UiCommand::Checkbox { label, checked: value });
                Ok(if value { 1 } else { 0 })
            },
        )
        .map_err(wasm)?;

    linker
        .func_wrap("host", "host_separator", |mut caller: Caller<'_, HostState>| {
            caller.data_mut().io.commands.push(UiCommand::Separator);
        })
        .map_err(wasm)?;

    linker
        .func_wrap("host", "host_horizontal_begin", |mut caller: Caller<'_, HostState>| {
            caller.data_mut().io.commands.push(UiCommand::HorizontalBegin);
        })
        .map_err(wasm)?;

    linker
        .func_wrap("host", "host_horizontal_end", |mut caller: Caller<'_, HostState>| {
            caller.data_mut().io.commands.push(UiCommand::HorizontalEnd);
        })
        .map_err(wasm)?;

    // -- Data / actions ---------------------------------------------------

    linker
        .func_wrap(
            "host",
            "host_hosts_list",
            |mut caller: Caller<'_, HostState>| -> anyhow::Result<i32> {
                caller.data_mut().require(Capability::HostsRead)?;
                let json = caller.data().io.hosts_json.clone();
                reply(&mut caller, &json)
            },
        )
        .map_err(wasm)?;

    linker
        .func_wrap(
            "host",
            "host_clipboard_write",
            |mut caller: Caller<'_, HostState>, ptr: i32, len: i32| {
                caller.data_mut().require(Capability::ClipboardWrite)?;
                let memory = caller.get_export("memory").and_then(Extern::into_memory);
                let text = read_string(&caller, memory.as_ref(), ptr, len)?;
                caller.data_mut().io.clipboard.push(text);
                Ok(())
            },
        )
        .map_err(wasm)?;

    linker
        .func_wrap(
            "host",
            "host_http_fetch",
            |mut caller: Caller<'_, HostState>, ptr: i32, len: i32| -> anyhow::Result<i32> {
                caller.data_mut().require(Capability::NetworkHttp)?;
                let memory = caller.get_export("memory").and_then(Extern::into_memory);
                let url = read_string(&caller, memory.as_ref(), ptr, len)?;
                let cached = caller.data_mut().io.http_cache.remove(&url);
                if let Some(result) = cached {
                    return reply(&mut caller, &result);
                }
                let io = &mut caller.data_mut().io;
                if io.http_pending.insert(url.clone()) {
                    io.http_requests.push(url);
                }
                reply(&mut caller, HTTP_PENDING)
            },
        )
        .map_err(wasm)?;

    linker
        .func_wrap(
            "host",
            "host_storage_get",
            |mut caller: Caller<'_, HostState>, ptr: i32, len: i32| -> anyhow::Result<i32> {
                caller.data_mut().require(Capability::StoragePlugin)?;
                let memory = caller.get_export("memory").and_then(Extern::into_memory);
                let key = read_string(&caller, memory.as_ref(), ptr, len)?;
                let value = caller.data().storage.get(&key).map(str::to_owned);
                match value {
                    Some(value) => reply(&mut caller, &value),
                    None => Ok(0),
                }
            },
        )
        .map_err(wasm)?;

    linker
        .func_wrap(
            "host",
            "host_storage_set",
            |mut caller: Caller<'_, HostState>,
             k_ptr: i32,
             k_len: i32,
             v_ptr: i32,
             v_len: i32|
             -> anyhow::Result<i32> {
                caller.data_mut().require(Capability::StoragePlugin)?;
                let memory = caller.get_export("memory").and_then(Extern::into_memory);
                let key = read_string(&caller, memory.as_ref(), k_ptr, k_len)?;
                let value = read_string(&caller, memory.as_ref(), v_ptr, v_len)?;
                match caller.data_mut().storage.set(&key, &value) {
                    Ok(()) => Ok(0),
                    // Quota exceeded is reported to the plugin as a non-zero code
                    // rather than a trap, so it can handle it gracefully.
                    Err(PluginError::StorageQuota { .. }) => Ok(1),
                    Err(err) => Err(anyhow::anyhow!(err.to_string())),
                }
            },
        )
        .map_err(wasm)?;

    linker
        .func_wrap(
            "host",
            "host_notify",
            |mut caller: Caller<'_, HostState>, t_ptr: i32, t_len: i32, b_ptr: i32, b_len: i32| {
                caller.data_mut().require(Capability::NotificationsShow)?;
                let memory = caller.get_export("memory").and_then(Extern::into_memory);
                let title = read_string(&caller, memory.as_ref(), t_ptr, t_len)?;
                let body = read_string(&caller, memory.as_ref(), b_ptr, b_len)?;
                caller.data_mut().io.notifications.push((title, body));
                Ok(())
            },
        )
        .map_err(wasm)?;

    Ok(())
}

/// Format a successful HTTP result string.
pub fn http_result_ok(status: i32, body: &str) -> String {
    format!("ok:{status}\n{body}")
}

/// Format an HTTP error result string.
pub fn http_result_err(message: &str) -> String {
    format!("err:{message}")
}

/// Load a plugin module from disk.
pub fn load_wasm(path: &Path) -> Result<Vec<u8>, PluginError> {
    std::fs::read(path).map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plugin that spins forever in `render_sidebar_panel`, to exercise the
    /// fuel limit.
    const FUEL_LOOP: &str = r#"
        (module
          (memory (export "memory") 1)
          (global $next (mut i32) (i32.const 1024))
          (func (export "host_alloc") (param $len i32) (result i32)
            (local $p i32)
            (local.set $p (global.get $next))
            (global.set $next (i32.add (global.get $next) (local.get $len)))
            (local.get $p))
          (func (export "on_load"))
          (func (export "render_sidebar_panel")
            (loop $l (br $l))))
    "#;

    /// A plugin that calls `host_clipboard_write` without the capability.
    const CLIPBOARD_PROBE: &str = r#"
        (module
          (import "host" "host_clipboard_write" (func $cw (param i32 i32)))
          (memory (export "memory") 1)
          (global $next (mut i32) (i32.const 1024))
          (func (export "host_alloc") (param $len i32) (result i32)
            (local $p i32)
            (local.set $p (global.get $next))
            (global.set $next (i32.add (global.get $next) (local.get $len)))
            (local.get $p))
          (func (export "render_sidebar_panel")
            (call $cw (i32.const 0) (i32.const 5))))
    "#;

    fn runtime() -> PluginRuntime {
        PluginRuntime::new(PluginLimits { fuel_per_call: 5_000_000, ..PluginLimits::default() })
            .expect("runtime")
    }

    fn storage(dir: &Path, id: &str) -> PluginStorage {
        PluginStorage::open(dir, id, 4096).expect("storage")
    }

    #[test]
    fn fuel_limit_stops_an_endless_loop_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let rt = runtime();
        let mut instance = rt
            .instantiate(
                FUEL_LOOP.as_bytes(),
                GrantedCapabilities::new(),
                storage(dir.path(), "com.example.loop"),
            )
            .expect("instantiate");

        // on_load returns immediately.
        assert_eq!(instance.call_void("on_load"), CallOutcome::Ok);

        // The looping hook burns its fuel and is reported as skipped, not a
        // panic and not a hang.
        let outcome = instance.call_void("render_sidebar_panel");
        assert!(
            matches!(outcome, CallOutcome::Skipped(DisableReason::FuelOverruns { .. })),
            "expected a fuel overrun, got {outcome:?}"
        );

        // Repeated overruns eventually disable the plugin.
        let mut disabled = false;
        for _ in 0..10 {
            if let CallOutcome::Disabled(_) = instance.call_void("render_sidebar_panel") {
                disabled = true;
                break;
            }
        }
        assert!(disabled, "the plugin should be disabled after repeated overruns");
    }

    #[test]
    fn capability_is_enforced_at_runtime() {
        let dir = tempfile::tempdir().unwrap();
        let rt = runtime();
        // No capabilities granted.
        let mut instance = rt
            .instantiate(
                CLIPBOARD_PROBE.as_bytes(),
                GrantedCapabilities::new(),
                storage(dir.path(), "com.example.probe"),
            )
            .expect("instantiate");

        instance.io_mut().begin_render();
        let outcome = instance.call_void("render_sidebar_panel");
        // The denied call trapped, so nothing was written.
        assert!(matches!(outcome, CallOutcome::Skipped(_)), "got {outcome:?}");
        assert!(instance.io().clipboard.is_empty());
        assert!(instance.io().violations.contains(&Capability::ClipboardWrite));

        // Granting the capability lets the very same call succeed.
        instance.set_granted(GrantedCapabilities::from_iter_caps([Capability::ClipboardWrite]));
        instance.io_mut().begin_render();
        assert_eq!(instance.call_void("render_sidebar_panel"), CallOutcome::Ok);
        assert_eq!(instance.io().clipboard.len(), 1);
    }

    #[test]
    fn storage_is_isolated_between_instances() {
        let dir = tempfile::tempdir().unwrap();
        let rt = runtime();
        let grant = GrantedCapabilities::from_iter_caps([Capability::StoragePlugin]);
        let mut a = rt
            .instantiate(
                CLIPBOARD_PROBE.as_bytes(),
                grant.clone(),
                storage(dir.path(), "com.example.a"),
            )
            .expect("a");
        let mut b = rt
            .instantiate(CLIPBOARD_PROBE.as_bytes(), grant, storage(dir.path(), "com.example.b"))
            .expect("b");

        a.storage_mut().set("secret", "A-only").unwrap();
        b.storage_mut().set("secret", "B-only").unwrap();
        assert_eq!(a.storage_mut().get("secret"), Some("A-only"));
        assert_eq!(b.storage_mut().get("secret"), Some("B-only"));
    }
}
