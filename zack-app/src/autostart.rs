//! Windows sign-in autostart ("Start with Windows").
//!
//! The entry lives in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
//! and launches the current executable with `--minimized`.

/// Whether autostart can be configured on this platform.
pub const SUPPORTED: bool = cfg!(windows);

/// Enable or disable the per-user autostart entry for the current executable.
#[cfg(windows)]
pub fn apply(enabled: bool) -> Result<(), String> {
    use winreg::enums::{KEY_QUERY_VALUE, KEY_SET_VALUE};

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE_NAME: &str = "ZackSSH";

    let key = winreg::HKCU
        .open_subkey_with_flags(RUN_KEY, KEY_QUERY_VALUE | KEY_SET_VALUE)
        .map_err(|err| format!("Could not open the Windows startup settings: {err}"))?;
    if enabled {
        let exe = std::env::current_exe()
            .map_err(|err| format!("Could not locate the ZackSSH executable: {err}"))?;
        let command = format!("\"{}\" --minimized", exe.display());
        key.set_value(VALUE_NAME, &command)
            .map_err(|err| format!("Could not enable Start with Windows: {err}"))?;
        Ok(())
    } else {
        match key.delete_value(VALUE_NAME) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(format!("Could not disable Start with Windows: {err}")),
        }
    }
}

/// Autostart is only implemented for Windows.
#[cfg(not(windows))]
pub fn apply(_enabled: bool) -> Result<(), String> {
    Err("Start with Windows is only available on Windows.".to_owned())
}
