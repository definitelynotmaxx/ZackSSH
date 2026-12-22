//! Hard resource limits for a running plugin.
//!
//! These are enforced by the host runtime (see `zack-app`'s plugin runtime):
//!
//! * **Fuel** — a wasmtime instruction budget per `render_*` / lifecycle call.
//!   Exhausting it skips the call for that frame; repeated exhaustion disables
//!   the plugin (see [`OverrunTracker`]).
//! * **Memory** — a per-instance linear-memory cap.
//! * **Timeout** — a wall-clock cap per call so a plugin cannot freeze the UI.
//! * **Storage** — a per-plugin quota for the isolated `storage:plugin` store.

use std::time::Duration;

/// Default fuel budget per plugin call.
pub const DEFAULT_FUEL: u64 = 50_000_000;
/// Default per-instance linear-memory cap (32 MiB).
pub const DEFAULT_MEMORY_BYTES: usize = 32 * 1024 * 1024;
/// Default wall-clock timeout per lifecycle/render call (16 ms ≈ one 60 FPS frame).
pub const DEFAULT_CALL_TIMEOUT: Duration = Duration::from_millis(16);
/// Default `storage:plugin` quota (1 MiB).
pub const DEFAULT_STORAGE_BYTES: u64 = 1024 * 1024;
/// Default number of consecutive fuel overruns before a plugin is disabled.
pub const DEFAULT_MAX_OVERRUNS: u32 = 5;

/// The limits applied to a single plugin instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PluginLimits {
    /// Maximum wasmtime fuel for one call.
    pub fuel_per_call: u64,
    /// Maximum linear-memory bytes per instance.
    pub memory_bytes: usize,
    /// Maximum wall-clock time per call.
    pub call_timeout: Duration,
    /// Maximum bytes the plugin may store under `storage:plugin`.
    pub storage_bytes: u64,
    /// Consecutive fuel overruns tolerated before the plugin is disabled.
    pub max_consecutive_overruns: u32,
}

impl Default for PluginLimits {
    fn default() -> Self {
        Self {
            fuel_per_call: DEFAULT_FUEL,
            memory_bytes: DEFAULT_MEMORY_BYTES,
            call_timeout: DEFAULT_CALL_TIMEOUT,
            storage_bytes: DEFAULT_STORAGE_BYTES,
            max_consecutive_overruns: DEFAULT_MAX_OVERRUNS,
        }
    }
}

impl PluginLimits {
    /// Clamp every field into a sane range, so a bad config value can never
    /// remove a limit entirely.
    pub fn sanitized(self) -> Self {
        Self {
            fuel_per_call: self.fuel_per_call.max(1_000),
            memory_bytes: self.memory_bytes.clamp(256 * 1024, 1024 * 1024 * 1024),
            call_timeout: self.call_timeout.clamp(Duration::from_millis(1), Duration::from_secs(2)),
            storage_bytes: self.storage_bytes.clamp(1024, 1024 * 1024 * 1024),
            max_consecutive_overruns: self.max_consecutive_overruns.clamp(1, 100),
        }
    }
}

/// Why a plugin was automatically disabled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisableReason {
    /// It burned its fuel budget on too many consecutive calls.
    FuelOverruns {
        /// How many calls in a row overran before it was disabled.
        consecutive: u32,
    },
    /// It hit the memory cap.
    Memory,
    /// It timed out on too many consecutive calls.
    Timeouts {
        /// How many calls in a row timed out before it was disabled.
        consecutive: u32,
    },
}

impl DisableReason {
    /// A message for the notification shown when a plugin is disabled.
    pub fn message(&self, plugin_name: &str) -> String {
        match self {
            DisableReason::FuelOverruns { consecutive } => format!(
                "{plugin_name} was disabled: it kept exceeding its CPU budget \
                 ({consecutive} times in a row)."
            ),
            DisableReason::Memory => {
                format!("{plugin_name} was disabled: it exceeded its memory limit.")
            }
            DisableReason::Timeouts { consecutive } => format!(
                "{plugin_name} was disabled: it kept freezing the UI \
                 ({consecutive} calls in a row timed out)."
            ),
        }
    }
}

/// Counts consecutive resource overruns and decides when to disable a plugin.
///
/// A single overrun is tolerated (the frame is simply skipped). A *successful*
/// call resets the counter, so a plugin that occasionally spikes is not killed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverrunTracker {
    limit: u32,
    consecutive: u32,
}

impl OverrunTracker {
    /// A tracker that disables the plugin after `limit` consecutive overruns.
    pub fn new(limit: u32) -> Self {
        Self { limit: limit.max(1), consecutive: 0 }
    }

    /// Record a successful call, resetting the streak.
    pub fn record_success(&mut self) {
        self.consecutive = 0;
    }

    /// Record an overrun. Returns `true` when the plugin should now be disabled.
    pub fn record_overrun(&mut self) -> bool {
        self.consecutive = self.consecutive.saturating_add(1);
        self.consecutive >= self.limit
    }

    /// The current consecutive-overrun streak.
    pub fn consecutive(&self) -> u32 {
        self.consecutive
    }

    /// The configured limit.
    pub fn limit(&self) -> u32 {
        self.limit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sane_and_survive_sanitizing() {
        let limits = PluginLimits::default();
        assert_eq!(limits, limits.sanitized());
        assert_eq!(limits.memory_bytes, 32 * 1024 * 1024);
        assert_eq!(limits.storage_bytes, 1024 * 1024);
    }

    #[test]
    fn sanitize_never_removes_a_limit() {
        let broken = PluginLimits {
            fuel_per_call: 0,
            memory_bytes: 0,
            call_timeout: Duration::ZERO,
            storage_bytes: 0,
            max_consecutive_overruns: 0,
        }
        .sanitized();
        assert!(broken.fuel_per_call >= 1_000);
        assert!(broken.memory_bytes >= 256 * 1024);
        assert!(broken.call_timeout >= Duration::from_millis(1));
        assert!(broken.storage_bytes >= 1024);
        assert!(broken.max_consecutive_overruns >= 1);
    }

    #[test]
    fn tracker_disables_only_after_the_limit_and_resets_on_success() {
        let mut tracker = OverrunTracker::new(3);
        assert!(!tracker.record_overrun());
        assert!(!tracker.record_overrun());
        // A successful call resets the streak...
        tracker.record_success();
        assert_eq!(tracker.consecutive(), 0);
        assert!(!tracker.record_overrun());
        assert!(!tracker.record_overrun());
        // ...so the third overrun in a row is the one that trips it.
        assert!(tracker.record_overrun());
        assert_eq!(tracker.consecutive(), 3);
    }

    #[test]
    fn disable_message_mentions_the_plugin() {
        let reason = DisableReason::FuelOverruns { consecutive: 5 };
        assert!(reason.message("Cool Plugin").contains("Cool Plugin"));
        assert!(DisableReason::Memory.message("X").contains("memory"));
        assert!(DisableReason::Timeouts { consecutive: 4 }.message("X").contains("freezing"));
    }
}
