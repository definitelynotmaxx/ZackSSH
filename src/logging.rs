//! File-only logging, terminal restoration and the panic hook.
//!
//! Logs are written to `<config>/logs/zackssh.log` (never to stdout/stderr,
//! which would corrupt the TUI). The filter is taken from `ZACKSSH_LOG`, then
//! `RUST_LOG`, and otherwise defaults to `info,russh=warn,russh_util=warn`.
//! Secrets entered at auth prompts are never logged.

use std::io;
use std::path::Path;

use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::EnvFilter;

/// Name of the log file inside the logs directory.
pub const LOG_FILE_NAME: &str = "zackssh.log";

/// Default tracing filter when neither `ZACKSSH_LOG` nor `RUST_LOG` is set.
pub const DEFAULT_LOG_FILTER: &str = "info,russh=warn,russh_util=warn";

/// Keeps the non-blocking log writer alive; dropping it flushes pending logs.
pub struct LogGuard {
    _worker: WorkerGuard,
}

/// Initialise file logging in `logs_dir`. The log file is appended to across
/// runs and never rotated in v0.1.
pub fn init(logs_dir: &Path) -> anyhow::Result<LogGuard> {
    use anyhow::Context;

    std::fs::create_dir_all(logs_dir)
        .with_context(|| format!("could not create log directory {}", logs_dir.display()))?;
    let appender = tracing_appender::rolling::never(logs_dir, LOG_FILE_NAME);
    let (writer, worker) = tracing_appender::non_blocking(appender);
    tracing_subscriber::fmt()
        .with_env_filter(env_filter())
        .with_writer(writer)
        .with_ansi(false)
        .with_target(true)
        .try_init()
        .map_err(|err| anyhow::anyhow!("could not install the log subscriber: {err}"))?;
    Ok(LogGuard { _worker: worker })
}

fn env_filter() -> EnvFilter {
    for key in ["ZACKSSH_LOG", "RUST_LOG"] {
        let Ok(value) = std::env::var(key) else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match EnvFilter::try_new(value) {
            Ok(filter) => return filter,
            Err(_) => eprintln!("zack: warning: ignoring invalid {key} filter {value:?}"),
        }
    }
    EnvFilter::new(DEFAULT_LOG_FILTER)
}

/// Restore the user's terminal after the TUI ran (or panicked): disable raw
/// mode, leave the alternate screen, disable bracketed paste and show the
/// cursor. Every step is attempted even if an earlier one fails, so this is
/// safe to call from `Drop`, error paths and the panic hook.
pub fn restore_terminal_best_effort() {
    use crossterm::cursor::Show;
    use crossterm::event::DisableBracketedPaste;
    use crossterm::execute;
    use crossterm::terminal::{LeaveAlternateScreen, disable_raw_mode};

    let _ = disable_raw_mode();
    let mut stdout = io::stdout();
    let _ = execute!(stdout, DisableBracketedPaste, LeaveAlternateScreen, Show);
}

/// Install a panic hook that restores the terminal and logs the panic before
/// delegating to the previously installed hook (so the panic message still
/// reaches the user on a clean screen).
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal_best_effort();
        tracing::error!(panic = %info, "panic");
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_appends_log_lines_to_the_log_file() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        let guard = init(&logs).unwrap();
        tracing::info!(marker = "zackssh-logging-test", "hello from the test");
        drop(guard);

        let content = std::fs::read_to_string(logs.join(LOG_FILE_NAME)).unwrap();
        assert!(content.contains("hello from the test"), "{content}");
        assert!(content.contains("zackssh-logging-test"), "{content}");
    }
}
