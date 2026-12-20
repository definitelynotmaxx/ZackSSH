<div align="center">

# ZackSSH

**A fast, minimal SSH client — a native desktop app and a full-screen terminal UI sharing one configuration.**

[![Latest release](https://img.shields.io/github/v/release/definitelynotmaxx/ZackSSH?style=flat-square&color=7aa2f7&label=release)](https://github.com/definitelynotmaxx/ZackSSH/releases/latest)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-7aa2f7?style=flat-square)](#license)
[![Rust](https://img.shields.io/badge/rust-1.89%2B-7aa2f7?style=flat-square&logo=rust&logoColor=white)](#build-from-source)
[![Platform](https://img.shields.io/badge/platform-Windows%20%C2%B7%20macOS%20%C2%B7%20Linux-7aa2f7?style=flat-square)](#install)

<br>

[![Download ZackSSH-Setup.exe](https://img.shields.io/badge/Download-ZackSSH--Setup.exe-7aa2f7?style=for-the-badge&logo=windows11&logoColor=white)](https://github.com/definitelynotmaxx/ZackSSH/raw/main/dist/ZackSSH-Setup.exe)
&nbsp;
[![Latest release](https://img.shields.io/badge/Latest_release-Releases-2b3040?style=for-the-badge&logo=github&logoColor=white)](https://github.com/definitelynotmaxx/ZackSSH/releases/latest)

**Windows installer** — sets up the desktop app and the `zack` CLI for your user, no admin prompt.

<sub>Portable: <a href="https://github.com/definitelynotmaxx/ZackSSH/raw/main/dist/zack-app.exe">zack-app.exe</a> · <a href="https://github.com/definitelynotmaxx/ZackSSH/raw/main/dist/zack.exe">zack.exe</a> · <a href="#build-from-source">build from source</a></sub>

<br>
<br>

<img src="assets/screenshot-dashboard.png" alt="ZackSSH desktop app: sidebar, host cards and status bar in the Zack Dark theme" width="100%">

</div>

---

## Why ZackSSH

- **Two front-ends, one config.** The desktop app (`zack-app`) and the terminal client (`zack`)
  are built on the same library and read the same `hosts.toml`, `macros.toml` and themes.
  Add a host in one, connect to it from the other.
- **A window per connection.** Double-click a host in the dashboard and its SSH terminal opens
  in its own window right away with the connection already starting. Turn on **Ready mode** to
  keep ZackSSH in the Windows tray and open any saved host straight from the tray menu, even
  when the main window is closed.
- **Hotkey macros that type for you.** Bind `F1`–`F12`, `Ctrl`/`Alt` chords to commands and
  send them to the remote shell without leaving the keyboard. Defaults: `F3` = `clear`,
  `F1` = `git status --short --branch`, `F2` = `history | tail -20`.
- **Real SSH-2 with a clean auth chain.** `ssh-agent` → key file (Ed25519, ECDSA, RSA;
  encrypted keys prompt for the passphrase in the UI) → password prompt.
- **A full terminal, not a text box.** 16/256/truecolor, bold, underline, reverse, cursor
  movement, alt screen, scroll regions, 5000-line scrollback, PTY resize on window resize.
- **Themes as plain TOML.** Three built-ins (`zack-dark`, `dracula`, `solarized-dark`), your
  own themes in `themes/*.toml`, optional per-host override.
- **No cloud, no account, no telemetry.** Hosts and settings are readable TOML files on your
  machine. Secrets are never logged.

---

## Install

### Windows installer (recommended)

**[Download `ZackSSH-Setup.exe`](https://github.com/definitelynotmaxx/ZackSSH/raw/main/dist/ZackSSH-Setup.exe)**
(or grab it from the [latest release](https://github.com/definitelynotmaxx/ZackSSH/releases/latest)).

The installer is a per-user install — no UAC prompt, no admin rights:

- Installs to `%LOCALAPPDATA%\Programs\ZackSSH`.
- Adds a **Start Menu** entry (optional desktop shortcut on the tasks page) and an
  **Apps & Features** uninstaller.
- Ships both `zack-app.exe` (GUI) and `zack.exe` (CLI) and adds the install folder to your
  user `PATH`, so a new terminal can run `zack` right away. Uninstalling removes the `PATH`
  entry.
- Your config lives in `%APPDATA%\zackssh`. The uninstall and `PATH` entries are the only
  registry writes unless you enable **Start with Windows** in Settings, which adds one
  per-user autostart value under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
- Wizard in English and German. At the end only the GUI is launched — no console window.

Unattended install:

```powershell
ZackSSH-Setup.exe /VERYSILENT /NORESTART
ZackSSH-Setup.exe /VERYSILENT /NORESTART /MERGETASKS=desktopicon
```

### Portable binaries

No installation needed — copy a single `.exe` anywhere on your `PATH`:

| File | What it is |
|---|---|
| [`dist/zack-app.exe`](https://github.com/definitelynotmaxx/ZackSSH/raw/main/dist/zack-app.exe) | Desktop app (Windows GUI subsystem, no console) |
| [`dist/zack.exe`](https://github.com/definitelynotmaxx/ZackSSH/raw/main/dist/zack.exe) | ZackSSH-CLI (Windows x64 console) |
| [`dist/ZackSSH-Setup.exe`](https://github.com/definitelynotmaxx/ZackSSH/raw/main/dist/ZackSSH-Setup.exe) | Windows installer |

Both binaries are self-contained: no installer needed, and the desktop app and the CLI share
the same config directory, so they can be used side by side.

### Build from source

Requirements: **Rust 1.89 or newer** (edition 2024; developed on 1.100.1), an
OpenSSH-compatible `ssh-agent` for agent auth, and a GPU with OpenGL 3.2+ for the desktop
app. The CLI needs any ANSI-capable terminal.

```sh
git clone https://github.com/definitelynotmaxx/ZackSSH.git
cd ZackSSH
cargo build --workspace --release
./target/release/zack-app      # desktop app  (zack-app.exe on Windows)
./target/release/zack          # CLI         (zack.exe on Windows)
```

Or install just the CLI into `~/.cargo/bin`:

```sh
cargo install --path .
```

---

## Quickstart

**Desktop app:** launch `zack-app` (or **ZackSSH** from the Start Menu). Click **New host**,
fill in name, address, port, user and auth method, save. **Double-click a host card** (or a row
in the sidebar, or use its **...** menu) to open a dedicated terminal window for that host — it
starts connecting immediately and can be tiled next to other sessions. Type in the terminal;
`F3` runs `clear`. When a session drops, **Reconnect** re-opens it with the same host and size.
The gear button opens **Settings** (theme, terminal text size, Ready mode, Start with Windows).
With **Ready mode** on, closing the dashboard keeps ZackSSH in the system tray; click the tray
icon for a menu of all hosts that opens terminals directly, plus **Open ZackSSH**, **Settings**
and **Quit**. **Start with Windows** launches the app hidden in the tray when you sign in.

**CLI:**

```sh
zack                                  # open the host list
zack prod-web-1                       # connect to a saved host
zack deploy@203.0.113.10              # ad-hoc connection (auth: agent → keys → password)
zack deploy@203.0.113.10:2222         # ad-hoc with a custom port
zack deploy@[2001:db8::10]:2222       # bracketed IPv6
zack --list                           # print saved hosts and exit
```

First run creates the configuration directory and writes starter `hosts.toml`, `macros.toml`
and `config.toml` (existing files are never overwritten). Then:

1. Press `n`, fill in Name, Address, Port, User and Auth, press `Enter`.
2. Select the host with `↑`/`↓` (or `/` to search) and press `Enter` to connect.
3. Inside the session: `F1` = git status, `F2` = history, `F3` = clear, `Alt+T` cycles
   themes, `Shift+PageUp` scrolls back, `Alt+C` returns to the host list, `Alt+Q` quits.

---

## Hotkey macros

Macros are checked **before** keys are forwarded to the shell — a macro always wins over a
built-in shortcut. They only apply while the terminal is focused.

Default `macros.toml` (written on first run):

```toml
[[macros]]
key = "F1"
label = "git status"
actions = [ { type = "send", text = "git status --short --branch", newline = true } ]

[[macros]]
key = "F2"
label = "history"
actions = [ { type = "send", text = "history | tail -20", newline = true } ]

[[macros]]
key = "F3"
label = "clear"
actions = [ { type = "send", text = "clear", newline = true } ]
```

More examples:

```toml
[[macros]]
key = "Ctrl+Shift+R"
label = "reload shell"
actions = [ { type = "send", text = "exec $SHELL -l", newline = true } ]

[[macros]]
key = "Alt+1"
label = "nginx status"
actions = [ { type = "send", text = "systemctl status nginx", newline = true } ]

[[macros]]
key = "Alt+x"
label = "swallow"
actions = []                  # matched, does nothing, key is not forwarded
```

Rules:

- `key` uses crossterm chord syntax: modifiers `Ctrl`, `Alt`, `Shift`, `Super` joined with
  `+`, then a key name (`F1`–`F12`, `Enter`, `Tab`, `Esc`, `Backspace`, arrows, `PageUp`,
  `PageDown`, `Home`, `End`, `Insert`, `Delete`, or a single character).
- `actions` is required; an empty list makes the binding a key sink.
- `send` types `text` byte-for-byte. `newline = true` appends a carriage return (`\r`);
  **`newline` defaults to `false`**, so commands that should run must set it.
- **Shift normalization:** an uppercase letter implies `Shift`. `"Alt+Q"` and
  `"Alt+Shift+q"` are the same chord; `"Alt+q"` is Alt + lowercase q. The built-in quit
  shortcut is plain `Alt+q`, so a macro that *replaces* quit is written `key = "Alt+q"`.
- Active macros are shown in the status bar hints and in the `?` help dialog (CLI).

---

## Configuration reference

Everything lives in one directory:

| Platform | Default configuration directory |
|---|---|
| Linux | `$XDG_CONFIG_HOME/zackssh` or `~/.config/zackssh` |
| macOS | `~/Library/Application Support/zackssh` |
| Windows | `%APPDATA%\zackssh` |
| Any | `$ZACKSSH_CONFIG_DIR`, or `--config-dir <DIR>` |

| File | Purpose |
|---|---|
| `hosts.toml` | Saved hosts (managed by the UI, safe to edit by hand) |
| `macros.toml` | Hotkey macro definitions |
| `config.toml` | Global settings |
| `themes/*.toml` | Custom themes, one file per theme |
| `logs/zackssh.log` | Diagnostic log (append-only, file only) |

All TOML files are parsed strictly (`deny_unknown_fields`): a typo fails loudly with the file
path in the message. A broken `hosts.toml`, `macros.toml` or `config.toml` stops startup; a
broken custom theme is skipped with a warning and never blocks startup. Writes are atomic
(temp file + rename).

### `hosts.toml`

```toml
# ZackSSH hosts - managed by `zack` and safe to edit by hand.
[[host]]
name = "prod-web-1"
address = "203.0.113.10"
port = 22                  # optional, defaults to 22
user = "deploy"
auth = { type = "agent" }  # or { type = "key", path = "~/.ssh/id_ed25519" } / { type = "password" }
theme = "dracula"          # optional per-host theme override
favorite = true            # optional, sorted first and shown with a star
```

- `name` must be unique (case-insensitively) and non-empty.
- `address` and `user` must be non-empty and contain no spaces.
- `port` must be 1–65535.
- `auth` is one of:
  - `{ type = "agent" }` — full auth chain: agent → default key files
    (`~/.ssh/id_ed25519`, `~/.ssh/id_ecdsa`, `~/.ssh/id_rsa`) → password prompt.
  - `{ type = "key", path = "~/.ssh/id_ed25519" }` — full auth chain: agent → that key file
    → password prompt. `~` expands to your home directory.
  - `{ type = "password" }` — password prompt only.
- `theme` empty or omitted means "use the global theme".
- There is no password field — secrets are never stored in `hosts.toml`.

### `macros.toml`

See [Hotkey macros](#hotkey-macros). The file shipped on first run (and rebuilt from the
embedded default if missing) binds `F1`, `F2` and `F3`.

### Themes

Built-in themes (embedded in the binary): `zack-dark` (default), `dracula`,
`solarized-dark`. Themes are identified by their **id**: the built-in name, or the file stem
for custom themes (`themes/nord.toml` → id `nord`). A custom theme whose stem matches a
built-in id replaces that built-in.

```toml
name = "My Theme"          # optional display name (defaults to the id)
fg = "#d8dee9"             # default terminal foreground
bg = "#161821"             # default terminal background
cursor = "#7aa2f7"         # optional, defaults to accent
accent = "#7aa2f7"

palette = [                # exactly 16 ANSI colors; SGR 30-37 / 90-97 / 40-47 / 100-107
  "#1b1e2b", "#f07178", "#c3e88d", "#ffcb6b",
  "#82aaff", "#c792ea", "#89ddff", "#d8dee9",
  "#3b4055", "#ff8b92", "#d5f0a3", "#ffe0a3",
  "#9bb8ff", "#dbb3f5", "#a6e9ff", "#ffffff",
]

# Chrome (desktop app surfaces, status bar, host list, dialogs)
ui_bg = "#1b1e2b"
ui_fg = "#c8d0e0"
ui_dim = "#6b7394"
ui_accent = "#7aa2f7"       # optional, defaults to accent
ui_border = "#343a55"
ui_selection_bg = "#2e3a5c"
ui_selection_fg = "#ffffff" # optional, defaults to #ffffff
ui_error = "#f07178"
ui_success = "#c3e88d"
ui_warning = "#ffcb6b"
```

All colors are `#rrggbb` or `#rgb`. **Resolution order:**
session override (`Alt+T` while connected) → host `theme` override → global `config.toml`
`theme` → default (`zack-dark`). Unknown ids fall back down this chain.

In the CLI host list `Alt+T` cycles the global theme and persists it to `config.toml`. In a
session `Alt+T` cycles the session override *and* saves the choice globally. In the desktop
app **Settings** chooses the global theme (previewed live, kept on Save, reverted on Cancel);
the per-host override lives in the host editor. If saving fails, the theme still changes in
memory and the CLI status bar reports `Theme: <name> (not saved: <error>)`.

### `config.toml`

```toml
theme = "zack-dark"           # active theme id (built-in or custom file stem)
terminal_font_size = 14.0     # terminal text size in points, 8.0..=32.0
ready_mode = false            # keep running in the Windows tray after closing the window
autostart = false             # start hidden in the tray at sign-in (requires ready_mode)
```

Older files that only contain `theme` still load; omitted fields use the defaults shown above.
Unknown keys are rejected, and `terminal_font_size` must be finite and within `8.0..=32.0`.
The desktop app's **Settings** dialog edits all four fields and writes the file atomically. A
missing file means defaults.

### Logging

Logs go to file only, never to stdout/stderr (which would corrupt the TUI):
`<config>/logs/zackssh.log`, appended across runs and not rotated in v0.1.

- Default filter: `info,russh=warn,russh_util=warn`.
- Override with `ZACKSSH_LOG`, then `RUST_LOG` (standard `tracing` env-filter syntax). An
  invalid value prints a warning and is ignored.
- Secrets typed at auth prompts are never logged; password and key material are never
  written.
- A panic hook restores the terminal (raw mode off, leave alternate screen, show cursor)
  before logging and running the previous hook.
- If logging cannot be initialised, `zack` prints a warning and keeps running.

---

## Keybindings

### Desktop app

| Input | Action |
|---|---|
| Double-click a host card / sidebar row | Open a dedicated terminal window for that host |
| Single click a host | Select it (highlight) |
| Card star button | Toggle favorite (favorites sort first and appear in the tray menu first) |
| Card **...** menu | Open terminal / Edit host / favorite toggle / Delete host |
| Filter pills **All / Favorites / Other** | Filter the host grid |
| **New host** / **Edit host** | Host editor (name, address, port, user, auth, key path, favorite, theme override) |
| **Delete host** | Delete confirmation |
| Search field | Filter hosts live (name, address, user, auth, theme; favorites first) |
| Sidebar gear | Settings: global theme, terminal text size, Ready mode, Start with Windows |
| Terminal window **Reconnect** / **Close window** | On a dropped session: reconnect with the same config, or close the window |
| Terminal window **Cancel** | Abort a connection attempt or a pending auth prompt |
| `Enter` in terminal auth prompt | Submit passphrase / password (masked field; `Esc` cancels) |
| Mouse wheel in terminal | Scroll back / forward through the 5000-line scrollback |
| Close the dashboard with Ready mode on | Hide to the system tray; pick a host or **Quit ZackSSH** from the tray menu |

Each terminal window is a separate OS process (`zack-app --connect <HOST>`) with its own Tokio
runtime and PTY. The SSH session is created in the window constructor, so the connection is
already being negotiated while the first frame is laid out. The dashboard never blocks on
network I/O; in Ready mode closing it sends `CancelClose` and hides the window, and tray menu
clicks are handled in `egui`'s logic pass even while hidden. Resizing a terminal window
resizes the emulator and sends a PTY `window-change` to the server using the visible viewport.

### CLI

Keys are interpreted by the UI only when they are not forwarded to the shell. In the
terminal view every key other than a macro match or an app shortcut is encoded as an xterm
sequence (including `Ctrl+C`, `Ctrl+S`, `Ctrl+Q`, so shell SIGINT and XON/XOFF work) and sent
to the remote PTY.

**Host list** (`Alt+C` in a session, or when `zack` starts):

| Key | Action |
|---|---|
| `↑` / `↓` | Move selection |
| `PageUp` / `PageDown` | Move one page |
| `Home` / `End` | First / last host |
| `Enter` | Connect to selected host |
| `/` | Focus the search box (multi-word, case-insensitive, AND across name, address, user, auth, theme) |
| `n` / `e` / `d` / `f` | New / edit / delete / toggle favorite |
| `Esc` | Leave search; otherwise clear active filter |
| `Alt+T` | Cycle global theme and persist it |
| `Alt+C` | Return to host list |
| `Alt+Q`, `Ctrl+C`, `q` | Quit |
| `?` | Help dialog |

In the search box: `Enter` leaves the box keeping the query, `Esc` clears it, `Ctrl+U`
clears it, typing extends the query and resets selection to the top.

**Host editor** (`n` / `e`): `Tab` / `Shift+Tab` move between Name, Address, Port, User,
Auth, Key path, Theme, Favorite. `←` / `→` (and `Space`) cycle Auth, Theme and Favorite.
`Enter` validates and saves (errors are shown inline, the dialog stays open); `Esc` cancels.
Editing a host's name renames it.

**Terminal view** (connected, connecting or authenticating):

| Key | Action |
|---|---|
| *macro keys* | Run the matching macro from `macros.toml` (checked first) |
| `F1` / `F2` / `F3` (default macros) | `git status --short --branch`↵ / `history \| tail -20`↵ / `clear`↵ |
| `Alt+T` | Cycle theme for this session and persist it globally |
| `Alt+C` | Disconnect and return to the host list |
| `Alt+Q` | Quit (disconnects) |
| `Shift+PageUp` / `Shift+PageDown` | Scroll back / forward one page |
| `Shift+Home` / `Shift+End` | Jump to oldest line / back to live output |
| everything else | Forwarded to the remote shell (arrows, function keys, `Tab`, `Esc`, `Ctrl+.`, UTF-8, bracketed paste) |

Pasting jumps back to live output and sends the bytes unchanged. Typing while scrolled back
returns to the live view first. The status bar shows `scrollback +N` while scrolled back and
the macro hints while macros are configured.

**Auth prompts:** printable characters append to the secret (rendered as `*`), `Backspace`
deletes, `Ctrl+U` clears, `Enter` submits, `Esc` cancels (passphrase: skip that key and
continue the chain; password: abort). Passphrases may be retried up to 3 times; passwords
allow up to 3 attempts.

**Session ended / connection failed:** `R` reconnects with the same host config, `H`/`Esc`
returns to the host list, `Q` quits. `Alt+Q` and `Alt+C` work here too.

### CLI reference

| Argument / flag | Meaning |
|---|---|
| `HOST` | Saved host name (exact, then case-insensitive) **or** ad-hoc `[user@]host[:port]`. IPv6 needs brackets: `[::1]` or `[::1]:2222`. Ad-hoc user defaults to `$USER` / `%USERNAME%`. |
| `--port <PORT>` | Overrides `:port` in `HOST` and the saved host's port |
| `--user <USER>` | Overrides `user@` in `HOST` and the saved host's user |
| `--config-dir <DIR>` | Configuration directory (overrides `ZACKSSH_CONFIG_DIR`) |
| `--list` | Print saved hosts (`*` marks favorites; tab-separated: marker, name, `user@address:port`, auth label, `theme=<id or ->`) and exit |

`zack-app` also accepts `--config-dir <DIR>` and `--config-dir=<DIR>`, `--connect <HOST>` (or
`--connect=<HOST>`) to open a terminal window for a saved host, and `--minimized` to start
hidden in the tray when Ready mode is enabled (the autostart entry uses this). Errors in
arguments or configuration are printed before the terminal is touched.

---

## How it fits together

```
src/          library `zackssh`: config (hosts/macros/themes), ssh, term, macros, TUI
zack-app/     desktop app `zack-app` on egui/eframe (reuses the library)
installer/    Inno Setup script + build and icon scripts
dist/         prebuilt Windows binaries (also on the Releases page)
assets/       README images
```

- **Desktop app on `egui`/`eframe`** (`glow` backend): a native GPU-rendered window, no web
  view, no bundled browser. It reuses `zackssh::config`, `zackssh::ssh` and
  `zackssh::term::TerminalEmulator` unchanged, so the CLI and the GUI never drift. Every
  button, icon, card and dialog is painted with vector shapes and the bundled **Inter**
  font (SIL OFL), so the UI looks the same on every machine and never depends on symbol
  fonts or emoji.
- **One process per terminal:** the dashboard spawns `zack-app --connect <HOST>` for every
  session instead of hosting tabs. Windows are independent (close one without touching the
  others), the connection starts during construction, and the tray menu opens terminals the
  same way. The cost is one Tokio runtime per window, negligible next to the GPU context.
  The tray icon uses `tray-icon` 0.24 (with `muda` menus) and the autostart entry uses
  `winreg` 0.56 directly, so no extra shell process is needed. Both are Windows-only
  dependencies; elsewhere Ready mode is disabled and the helpers are no-ops, so the crate
  still builds on macOS and Linux.
- **Terminal emulation:** `vt100` 0.18 directly with a small renderer (`src/term/renderer.rs`)
  for 16/256/truecolor, bold, dim, italic, underline, reverse, cursor, alt screen and scroll
  regions, plus a 5000-line scrollback ring. `tui-term` was evaluated and rejected: its
  release pins `vt100` 0.16, which lacks resize and scrollback-length APIs.
- **Auth chain:** `agent` and `key` run ssh-agent → key file → password prompt. Missing
  agents, unreadable keys and unloaded keys are skipped. A wrong passphrase may be retried
  up to 3 times, then the key is skipped; `Esc` skips the key. `password` goes straight to
  the prompt. Disconnecting during authentication stops it cleanly.
- **Host keys are checked read-only** against `~/.ssh/known_hosts`. A matching key is
  accepted; an unknown host is accepted with a trust-on-first-use warning in the log, and
  nothing is written back to `known_hosts`. A *changed* host key refuses the connection.
  With no home directory the check is skipped with a warning.
- **Macros come first:** macro match → built-in shortcut → scroll-to-bottom → key encoding
  and forwarding. Built-in shortcuts use only `Alt` and `Shift`, leaving `F1`–`F12` and
  every `Ctrl` combination free for macros and the remote shell.
- **Decoupled event loop:** input, session I/O and UI communicate through Tokio `mpsc`
  channels; nothing blocks the UI thread. User-visible effects go through one central
  `Action` enum, so macros and shortcuts share a single dispatch path and new features add
  actions without touching the event loop.
- **Config split by concern:** `hosts.toml`, `macros.toml`, `config.toml` and
  `themes/*.toml` are separate, strictly parsed files. Bootstrap never overwrites user
  files.

---

## Development

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The workspace covers both crates. The test suite is grouped by the property it protects:

- **Functionality** — the SSH client task against an in-process `russh` mock server
  (auth chain, passphrase prompting, PTY request, shell echo/data round-trips, window
  resize, clean disconnect, auth failure/cancel); the `App` state machine driven headlessly
  against a ratatui `TestBackend`; config bootstrap, round-trips and strict validation;
  macro parsing, xterm key encoding, the `vt100` emulator/renderer and logging.
- **Usability** — responsive wide/compact geometry at the 88-column boundary, dashboard,
  sidebar, tab bar, status bar, onboarding, live search, inline editor validation, help
  overlay and resize handling.
- **Desktop app** — unit tests for key encoding in the embedded terminal and the shared app
  icon generator; the GUI, tray and installer are verified by compilation, clippy, a
  headless release build and manual testing in a real window.
- **Security** — auth prompts mask input and never render the secret; a rejected password
  never appears in a prompt or failure message; saved hosts have no secret field; the crate
  is `#![forbid(unsafe_code)]` and secrets are never written to the log.

Opt-in tools against a real OpenSSH server:

```sh
cargo run --example pty_smoke -- --host user@host
ZACKSSH_REAL_HOST=user@host cargo test --test ssh_integration -- --ignored real_host
cargo run --example ui_preview -- 120 32     # print the wide CLI dashboard as text
```

### Rebuilding the Windows installer

The installer is compiled with **Inno Setup 6** from `installer/zackssh.iss`:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File installer\build-installer.ps1
```

The script builds the workspace in release mode, copies both binaries into `dist\`,
regenerates the icon and wizard artwork (`installer\make-icon.ps1`) and invokes `ISCC.exe`
(set `$env:ISCC` if Inno Setup is not in a standard location).

---

## Roadmap

- Real-host hardening pass (OpenSSH interop matrix, key formats, agent on all platforms)
- Rotating logs and a `log` configuration key
- More macro actions (delay, literal key chords, macro variables) and action chaining
- Per-host environment / startup command and jump-host (`ProxyJump`) support
- Split panes, and optional mouse-wheel scrolling in the CLI terminal
- Desktop app: drag-and-drop host reordering, split panes and a command palette
- Import hosts from `~/.ssh/config`; optional `known_hosts` update on first connect
- SFTP side panel, port-forward manager and a plugin API for custom actions

---

## Known limitations

- Terminal rendering draws one glyph per cell; east-asian wide characters and combining
  marks are not laid out specially inside the terminal pane (UI chrome truncates with
  `unicode-width`).
- No mouse support in the CLI, no split panes, port forwarding or SFTP in v0.1.
- Scrollback is capped at 5000 lines in memory and is not persisted.
- The log file grows forever; rotate or delete it yourself.
- Ready mode's tray icon and **Start with Windows** are Windows-only. On macOS and Linux the
  dashboard and terminal windows work normally, but Ready mode stays off.
- The Windows installer is unsigned, so SmartScreen may show a "Windows protected your PC"
  prompt on first run — choose **More info → Run anyway**.

---

## License

Licensed under either of **MIT** or **Apache-2.0**, at your option.

Bundled third-party assets: the **Inter** font in `zack-app/assets/fonts/` is licensed under
the SIL Open Font License 1.1 (see `zack-app/assets/fonts/OFL.txt`).
