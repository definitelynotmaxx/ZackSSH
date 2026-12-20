# ZackSSH

**A fast, minimal SSH client — a modern desktop app and a full-screen terminal UI sharing
one configuration.**

ZackSSH ships two front-ends over the same library and the same `hosts.toml`:

- **ZackSSH desktop** (`zack-app`) — a native GUI built on `egui`/`eframe`: a searchable
  host sidebar, a host dashboard, session tabs and a real terminal, all in one window.
- **ZackSSH-CLI** (`zack`) — the original full-screen terminal client, for when you live
  in a terminal or are already working over SSH.

Both put your saved hosts one keystroke away, give you a real full-screen terminal over
SSH-2, and let you bind function keys and chords to the commands you type all day. Themes
are plain TOML files, hosts live in a readable `hosts.toml`, and nothing is hidden behind a
cloud account. **The CLI is installed alongside the app, so you always have both.**

Here is the CLI shell on a wide terminal (≥ 88 columns) — a host sidebar on the left, a
tab bar, the host dashboard or the live session in the middle, and a status bar at the
bottom. See [Desktop app](#desktop-app) for the GUI.

```
  ◆ ZackSSH             v0.1  │  Home                                        Alt+T theme · ? help · Alt+Q quit
                              │
  / Search hosts…             Hosts                                                        3 of 3 hosts
                              Select a host and press Enter to connect.
  FAVORITES              1    ▌ H   homelab                   key  ★    ╭ Host ──────────────────────────╮
▌  H homelab            ★           root@192.168.1.50:22                │H   homelab                     │
     root@192.168.1.50:22        RP  raspberry-pi           password    │    root@192.168.1.50:22        │
  HOSTS                  2                                               │────────────────────────────────│
   N nas                      N   nas                        password    │Address  192.168.1.50           │
     admin@nas.local:2222         admin@nas.local:2222                  │User     root                   │
  PW prod-web-1              PW  prod-web-1                   agent     │Port     22                     │
     deploy@203.0.113.10:22       deploy@203.0.113.10:22               │Auth     key: ~/.ssh/id_ed25519 │
                                                                        │Theme    Global (Zack Dark)     │
                                                                        │Favorite ★ Yes                  │
                                                                        │                                │
                                                                        │  Enter  Connect                │
                                                                        │e edit · d delete · f favorite  │
                                                                        │n new · / search · ? help       │
 ────────────────────────────                                           ╰────────────────────────────────╯
  Theme Zack Dark       Alt+T
   n  New host         ? Help
```

Narrower terminals (fewer than 88 columns) fall back to the compact full-width host list
and terminal, so the same keys work everywhere.

```
ZackSSH                                                             theme: Zack Dark
/ Search hosts… (press /)                                                3/3 hosts
────────────────────────────────────────────────────────────────────────────────────
★ homelab          root@192.168.1.50:22   [key: ~/.ssh/id_ed25519]
  nas              admin@nas.local:2222   [password]
  prod-web-1       deploy@203.0.113.10:22 [agent]   ·  theme: dracula
────────────────────────────────────────────────────────────────────────────────────
Enter connect · n new · e edit · d delete · f favorite · / search · Alt+T · ? help · Alt+Q quit
```

---

## Features

- **A native desktop app.** `zack-app` is a real GPU-rendered window, not a terminal
  wrapper: a searchable host sidebar, a host-card dashboard with per-host details, session
  tabs, toasts and modals, all drawn in a clean minimal chrome derived from the active
  theme. Icons are painted as vector shapes and typography uses the bundled Inter font, so
  nothing depends on symbol coverage in system fonts. It reuses the same SSH engine,
  terminal emulator and config as the CLI, so a host added in either front-end appears in
  the other. Release builds use the Windows GUI subsystem, so the app never flashes a
  console window and never starts the CLI.
- **A real host dashboard (CLI).** On terminals ≥ 88 columns the start screen is a
  modern shell: a searchable host sidebar, host cards with the selected host's
  details beside them, a tab bar and a status bar. Narrower terminals get the compact
  full-width list. Favorites sort first, and add / edit / delete / favorite happen right
  in the UI. Changes are saved atomically to `hosts.toml`.
- **Connect directly** with `zack prod-web-1` (saved host) or `zack deploy@203.0.113.10`
  (ad-hoc, never saved unless you add it).
- **Full SSH-2 PTY session** built on `russh` + `vt100` + `ratatui`, with a 5000-line
  scrollback ring, alternate screen, scroll regions, C0 control codes and SGR colors
  (16 / 256 / truecolor, bold, dim, italic, underline, reverse).
- **Auth chain:** `ssh-agent` → key file (Ed25519, ECDSA, RSA; encrypted keys prompt for
  a passphrase) → interactive password prompt. Secrets are never logged.
- **Programmable hotkey macros.** Keys are matched against `macros.toml` *before* they are
  forwarded to the shell. Defaults: `F1` git status, `F2` history, `F3` clear.
- **Themes:** three built-ins (`zack-dark`, `dracula`, `solarized-dark`) plus your own
  TOML files, switchable at runtime with `Alt+T`.
- **Clear, non-destructive errors.** Problems are shown in the status bar or in a dialog,
  never by crashing the terminal; a panic hook restores the terminal before printing.

Out of scope for v0.1: port forwarding, SFTP, Mosh, mouse support, split panes, plugins,
cloud sync.

---

## Install

Requirements: Rust **1.89 or newer** (edition 2024; developed with 1.100.1), a POSIX or
Windows terminal with ANSI support for the CLI, and an OpenSSH-compatible `ssh-agent` for
agent auth. The desktop app needs a GPU with OpenGL 3.2+ (it falls back to software GL
where the driver allows it).

```sh
# from this repository — builds both front-ends
cargo build --release
./target/release/zack-app      # the desktop app (zack-app.exe on Windows)
./target/release/zack          # ZackSSH-CLI (zack.exe on Windows)

# or install the CLI into ~/.cargo/bin
cargo install --path .
```

### Windows installer

For a normal desktop install, run [`dist/ZackSSH-Setup.exe`](dist/ZackSSH-Setup.exe) - the
same artifact is attached to GitHub releases. It sets ZackSSH up like any other Windows
application:

- **Per-user, no admin prompt.** Installs to `%LOCALAPPDATA%\Programs\ZackSSH`.
- **Start Menu** entry **ZackSSH** (optional desktop shortcut on the tasks page), an
  **Apps & Features** uninstall entry, and an uninstaller in the install folder.
- Ships **both** `zack-app.exe` (GUI) and `zack.exe` (CLI) in the install folder and adds
  that folder to the user `PATH`, so a new terminal can run `zack` right away. Uninstalling
  removes the `PATH` entry again.
- Launches only the GUI when the wizard finishes (the `zack` CLI is never opened), and the
  GUI is a Windows-subsystem binary, so no console window appears.
- English and German wizard languages; custom icon and wizard artwork.
- Unattended: `ZackSSH-Setup.exe /VERYSILENT /NORESTART` (add `/MERGETASKS=desktopicon` for
  a desktop shortcut).

The installer is compiled with **Inno Setup 6** from [`installer/zackssh.iss`](installer/zackssh.iss).
To rebuild it (binaries, icon artwork and setup exe) on Windows:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File installer\build-installer.ps1
```

That script runs `cargo build --workspace --release`, copies both binaries into `dist\`,
regenerates the artwork with `installer\make-icon.ps1` and invokes `ISCC.exe` (set
`$env:ISCC` if Inno Setup is not in a standard location). The committed `dist\` files:

| File | What it is |
|---|---|
| [`dist/ZackSSH-Setup.exe`](dist/ZackSSH-Setup.exe) | Windows installer (GUI + CLI, shortcuts, uninstaller) |
| [`dist/zack-app.exe`](dist/zack-app.exe) | Desktop app, portable single exe |
| [`dist/zack.exe`](dist/zack.exe) | ZackSSH-CLI, portable single exe |

The portable executables can still be copied anywhere on your `PATH` and run as
`zack-app` or `zack`.

Development checks (the workspace covers both crates):

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The library crate is `zackssh`; the binaries are **`zack-app`** (desktop) and **`zack`**
(CLI).

---

## Quickstart

```sh
zack                                  # open the host list
zack prod-web-1                       # connect to a saved host
zack deploy@203.0.113.10              # ad-hoc connection (auth: agent → keys → password)
zack deploy@203.0.113.10:2222         # ad-hoc with a custom port
zack deploy@[2001:db8::10]:2222       # bracketed IPv6
zack --list                           # print saved hosts and exit
```

First run creates the configuration directory and writes starter `hosts.toml`,
`macros.toml` and `config.toml` (existing files are never overwritten). Then:

1. Press `n` (in the host list or its sidebar), fill in Name, Address, Port, User and
   Auth, press `Enter`.
2. Select the host with `↑`/`↓` (or `/` to search) and press `Enter` to connect.
3. Inside the session, press `F1` to run `git status --short --branch`, `Alt+T` to cycle
   themes, `Shift+PageUp` to scroll back, `Alt+C` to return to the host list, `Alt+Q` to
   quit.

### Command line

| Argument / flag | Meaning |
|---|---|
| `HOST` | Saved host name (exact, then case-insensitive) **or** ad-hoc `[user@]host[:port]`. IPv6 needs brackets: `[::1]` or `[::1]:2222`. For ad-hoc targets the user defaults to `$USER` / `%USERNAME%`. |
| `--port <PORT>` | Overrides `:port` in `HOST` and the saved host's port. |
| `--user <USER>` | Overrides `user@` in `HOST` and the saved host's user. |
| `--config-dir <DIR>` | Configuration directory. Overrides `ZACKSSH_CONFIG_DIR` when non-empty. |
| `--list` | Print saved hosts (`*` marks favorites, tab-separated: marker, name, `user@address:port`, auth label, `theme=<id or ->`) and exit. |

`ZACKSSH_CONFIG_DIR` is honoured when `--config-dir` is not given. Errors in the argument
or configuration are printed before the terminal is touched.

### Desktop app

`zack-app` (or `zack-app.exe` on Windows) opens the GUI. It reads and writes the same
configuration directory as the CLI, so hosts, themes and settings are shared between the
two.

```sh
zack-app                       # open the desktop app
zack-app --config-dir <DIR>    # use a specific configuration directory
```

The window has three parts:

- a **host sidebar** on the left with the ZackSSH mark, a search field, a full-width
  **New host** button, and rows grouped into favorites and other hosts; each row shows a
  coloured initials tile, the endpoint and a star for favorites;
- the **main area** — a host-card dashboard when no session is open (with a details bar
  for the selected host), or a tab strip plus the live terminal when sessions are open;
- a slim **status bar** at the bottom with the active session's state, the theme switcher
  and terminal text-size controls.

**Using it:** click a card (or press **Connect** in the details bar) to open a session;
double-click a host in the sidebar to connect straight away. **Edit**, **Delete** and the
favorite star live in the details bar. The host editor is a clean modal with a segmented
authentication picker (SSH agent / Key file / Password), a favorite checkbox and a theme
override. Authentication prompts (passphrase or password) appear as a modal with a masked
field and **Enter** submits. When a session ends, **Reconnect** re-opens it with the same
host and size, or **Close tab** dismisses it. The theme button in the status bar cycles
built-in and custom themes and saves the choice globally.

The app never blocks on network I/O: every session runs on a Tokio runtime and streams
events back to the UI thread, so the window stays responsive while connecting. It uses the
Windows GUI subsystem in release builds, so no console window opens alongside it.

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
| `hosts.toml` | Saved hosts (managed by the UI and safe to edit by hand). |
| `macros.toml` | Hotkey macro definitions. |
| `config.toml` | Global settings; currently only `theme`. |
| `themes/*.toml` | Custom themes, one file per theme. |
| `logs/zackssh.log` | Diagnostic log (append-only). |

All TOML files are parsed strictly: unknown fields, unknown action types and invalid
values are errors with the file path in the message. Invalid `hosts.toml`, `macros.toml`
or `config.toml` aborts startup with a plain error; invalid custom themes are skipped
with a warning (shown in the status bar and on stderr) and never prevent startup.

### `hosts.toml`

```toml
# ZackSSH hosts — managed by `zack` and safe to edit by hand.
[[host]]
name = "prod-web-1"
address = "203.0.113.10"
port = 22                 # optional, defaults to 22
user = "deploy"
auth = { type = "agent" } # or { type = "key", path = "~/.ssh/id_ed25519" }
theme = "dracula"         # optional per-host theme override
favorite = true           # optional, shown with ★ and sorted first
```

- `name` must be unique (case-insensitively) and non-empty.
- `address` and `user` must be non-empty and contain no spaces.
- `port` must be 1–65535.
- `auth` is one of:
  - `{ type = "agent" }` — full auth chain (agent → default key files → password).
  - `{ type = "key", path = "~/.ssh/id_ed25519" }` — full auth chain (agent → that key
    file → password). `~` expands to your home directory.
  - `{ type = "password" }` — password prompt only.
- `theme` empty/omitted means "use the global theme".

Writes from the UI go through a temporary file + rename, so a crash never leaves a
half-written `hosts.toml`.

### `macros.toml`

```toml
[[macros]]
key = "F1"
label = "git status"
actions = [ { type = "send", text = "git status --short --branch", newline = true } ]

[[macros]]
key = "Ctrl+Shift+R"
label = "reload shell"
actions = [ { type = "send", text = "exec $SHELL -l", newline = true } ]

[[macros]]
key = "Alt+1"
label = "slow command"
actions = [ { type = "send", text = "systemctl status nginx", newline = true } ]

[[macros]]
key = "Alt+x"
label = "swallow"
actions = []                  # matched, does nothing, key is not forwarded
```

- `key` uses crossterm chord syntax: modifiers `Ctrl`, `Alt`, `Shift`, `Super` joined with
  `+`, followed by a key name (`F1`–`F12`, `Enter`, `Tab`, `Esc`, `Backspace`, arrows,
  `PageUp`, `PageDown`, `Home`, `End`, `Insert`, `Delete`, or a single character).
- `actions` is required; an explicit empty list is allowed and turns the binding into a
  key sink that swallows the key without forwarding it.
- The only action type in v0.1 is `send`: it types `text` byte-for-byte into the remote
  session. `newline = true` appends a carriage return (`\r`) so the shell runs it;
  **`newline` defaults to `false`**.
- Bindings are matched by exact chord in the terminal view only, and matching happens
  **before** built-in shortcuts and before key forwarding. A macro therefore wins over
  `Alt+Q`, `Alt+C`, `Alt+T` and scrollback keys if it binds the same chord.
- Active macros are listed in the status bar hints and in the `?` help dialog.
- The file shipped on first run (and rebuilt from the embedded default if the file is
  missing) binds `F1` = git status, `F2` = `history | tail -20`, `F3` = `clear`.

> **Shift normalization.** Chords are normalized so that an uppercase letter implies
> `Shift`: `"Alt+Q"` and `"Alt+Shift+q"` are the same chord (Alt + Shift + q), while
> `"Alt+q"` is Alt + lowercase q. Because the built-in quit shortcut is the plain
> Alt+q chord (`Alt+Q`), a macro intended to *override* quit must be written
> `key = "Alt+q"`.

### Themes

Built-in themes (embedded in the binary): `zack-dark` (default), `dracula`,
`solarized-dark`. Themes are identified by their **id**: the built-in name, or the file
stem for custom themes (`themes/nord.toml` → id `nord`). A custom theme whose stem matches
a built-in id replaces that built-in.

Theme file format (all colors are `#rrggbb` or `#rgb` hex):

```toml
name = "My Theme"          # optional display name (defaults to the id)
fg = "#d8dee9"             # default terminal foreground
bg = "#161821"             # default terminal background
cursor = "#7aa2f7"         # optional, defaults to accent
accent = "#7aa2f7"

palette = [                # exactly 16 ANSI colors; SGR 30–37 / 90–97 / 40–47 / 100–107
  "#1b1e2b", "#f07178", "#c3e88d", "#ffcb6b",
  "#82aaff", "#c792ea", "#89ddff", "#d8dee9",
  "#3b4055", "#ff8b92", "#d5f0a3", "#ffe0a3",
  "#9bb8ff", "#dbb3f5", "#a6e9ff", "#ffffff",
]

# Chrome (status bar, host list, dialogs)
ui_bg = "#1b1e2b"
ui_fg = "#c8d0e0"
ui_dim = "#6b7394"
ui_accent = "#7aa2f7"      # optional, defaults to accent
ui_border = "#343a55"
ui_selection_bg = "#2e3a5c"
ui_selection_fg = "#ffffff" # optional, defaults to #ffffff
ui_error = "#f07178"
ui_success = "#c3e88d"
ui_warning = "#ffcb6b"
```

**Theme resolution order:** active session override (`Alt+T` while connected) → host
`theme` override → global `config.toml` `theme` → default (`zack-dark`). Unknown ids
fall back down this chain. Files in `themes/` that fail to parse are skipped with a
warning naming the file.

In the host list, `Alt+T` cycles the global theme in display order (built-ins first, then
custom themes sorted by id) and persists it to `config.toml`. In a session, `Alt+T`
cycles the session override for the current view and *also* persists the chosen theme
globally, so the next session starts with it. If persisting fails, the theme still
changes in memory and the status bar reports `Theme: <name> (not saved: <error>)`.

### `config.toml`

```toml
theme = "zack-dark"
```

Only `theme` is recognised; anything else is rejected. A missing file means defaults.

### Logging

Logs go to file only, never to stdout/stderr (which would corrupt the TUI):
`<config>/logs/zackssh.log`, appended across runs, never rotated in v0.1.

- Default filter: `info,russh=warn,russh_util=warn`
- Override with `ZACKSSH_LOG`, then `RUST_LOG` (standard `tracing` env-filter syntax). An
  invalid value prints a warning and is ignored.
- Secrets typed at auth prompts are never logged; password/key material is not written.
- A panic hook restores the terminal (raw mode off, leave alternate screen, show cursor)
  before logging the panic and running the previous hook.
- If logging cannot be initialised, `zack` prints a warning and keeps running without it.

---

## Keybindings

Keys are only interpreted by the UI when they are not forwarded to the shell. In the
terminal view every key other than a macro match or an app shortcut below is encoded as
an xterm key sequence (including `Ctrl+C`, `Ctrl+S`, `Ctrl+Q`, so shell SIGINT and
XON/XOFF work normally) and sent to the remote PTY.

### Host list (`Alt+C` in a session, or when `zack` starts)

On wide terminals the same actions drive the modern shell: the sidebar lists
favorites and hosts, the dashboard shows cards for the filtered list and a details panel
for the selected host, and `Enter` in the details panel connects. The keys below are
identical in the compact layout.

| Key | Action |
|---|---|
| `↑` / `↓` | Move selection |
| `PageUp` / `PageDown` | Move one page |
| `Home` / `End` | First / last host |
| `Enter` | Connect to selected host |
| `/` | Focus the search box (multi-word, case-insensitive, AND across name, address, user, auth, theme; favorites first) |
| `n` | New host editor |
| `e` | Edit selected host |
| `d` | Delete selected host (confirmation dialog) |
| `f` | Toggle favorite (saved immediately) |
| `Esc` | In search: clear query and leave the box. Otherwise: clear active filter |
| `Alt+T` | Cycle global theme and persist it |
| `Alt+C` | Stay on / return to host list |
| `Alt+Q`, `Ctrl+C`, `q` | Quit |
| `?` | Help dialog |

While the search box has focus: `Enter` leaves the box keeping the query, `Esc` clears
the query, `Backspace` removes a character, `Ctrl+U` clears the query, `↑`/`↓`/`PgUp`/
`PgDn`/`Home`/`End` still move the selection, typed characters extend the query and
reset the selection to the top. Pasting text appends non-control characters.

### Host editor (`n` / `e`)

Fields in tab order: **Name, Address, Port, User, Auth, Key path** (only when Auth is
`key`), **Theme, Favorite**.

| Key | Action |
|---|---|
| `Tab` / `↓` | Next field |
| `Shift+Tab` / `↑` | Previous field |
| `←` / `→` | Cycle Auth (`agent` → `key` → `password`), cycle Theme (empty "(global default)" plus every known theme id), toggle Favorite |
| `Space` | Cycle/toggle on Auth, Theme, Favorite; types a space in text fields |
| printable characters | Type into the focused text field (Port accepts digits only, max 5) |
| `Backspace` | Delete last character |
| `Ctrl+U` | Clear the focused text field |
| `Enter` | Validate and save. Errors (empty name, bad port, duplicate name, …) are shown inline and the dialog stays open |
| `Esc` | Cancel without saving |
| `Alt+Q`, `Ctrl+C` | Quit |

Editing a host's Name renames it. If a search filter is active when you save, the filter
is cleared only when the saved host no longer matches it (so the host you just saved
stays visible).

### Delete confirmation (`d`)

`y` / `Y` / `Enter` deletes the host from `hosts.toml` immediately; `n` / `N` / `Esc`
cancels. Any other key is ignored.

### Help (`?` from the host list)

`Esc`, `Enter`, `?`, or `q` closes it. Any other key is ignored. `Alt+Q` / `Ctrl+C`
still quit.

### Terminal view (connected, or connecting / authenticating)

| Key | Action |
|---|---|
| *macro keys* | Run the matching macro from `macros.toml` (checked first; see above) |
| `F1` / `F2` / `F3` (default macros) | `git status --short --branch`⏎ / `history \| tail -20`⏎ / `clear`⏎ |
| `Alt+T` | Cycle theme for this session and persist it as the global theme |
| `Alt+C` | Disconnect and return to the host list |
| `Alt+Q` | Quit `zack` (disconnects) |
| `Shift+PageUp` / `Shift+PageDown` | Scroll back / forward one page |
| `Shift+Home` / `Shift+End` | Jump to oldest line / back to live output |
| everything else | Forwarded to the remote shell (arrows, function keys, `Tab`, `Esc`, `Ctrl+…`, UTF-8 typing, bracketed paste) |

Pasting in the terminal view jumps back to live output and sends the pasted bytes
unchanged. Typing any other key while scrolled back also returns to the live view before
the key is processed. The status bar shows `scrollback +N` while scrolled back, and the
macro hints (`F1 git status`, …) while macros are configured. In the compact layout the
terminal pane leaves one row at the bottom for the status bar; in the wide layout the
sidebar and tab bar sit to the left and above it, and the status bar spans the bottom of
the main area. Resizing the window resizes the emulator and sends a PTY window-change to
the server using the actual visible viewport.

The status bar shows: host name, `user@address:port`, connection state (connecting
stage, `connected`, or `disconnected`), a transient message when one is active, the
theme name, scrollback offset and macro hints.

While the session is still connecting, a centred notice shows the stage (`Connecting…`,
`Authenticating…`, `Opening shell…`). Keys typed before the shell is ready are dropped;
macros pressed before then show the warning `Not connected.`

### Authentication prompts

| Key | Action |
|---|---|
| printable characters | Append to the secret (rendered as `*`; pasted text is accepted too) |
| `Backspace` | Delete last character |
| `Ctrl+U` | Clear the entered secret |
| `Enter` | Submit |
| `Esc` | Cancel: for a key passphrase, skip that key and continue the chain; for a password prompt, abort authentication |

Passphrase prompts are retried up to 3 times before that key is skipped. Password prompts
allow up to 3 attempts. The prompt title distinguishes `SSH key passphrase` from `SSH
password`; the message explains which file or account is being unlocked. `Alt+Q` and
`Alt+C` close the whole session (`Alt+C` returns to the host list).

### Session ended

When the connection fails or closes, a dialog shows the title (`Session ended` or
`Connection failed`), the reason, and the endpoint:

| Key | Action |
|---|---|
| `R` / `r` | Reconnect with the same host configuration (including its theme) |
| `H` / `h` / `Esc` | Return to the host list |
| `Q` / `q` | Quit |

`Alt+Q` and `Alt+C` work here too.

---

## Testing status

All green with `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D
warnings` and `cargo fmt --all -- --check`. The suite is grouped by the property it
protects:

- **Functionality** — the SSH client task against an in-process `russh` mock server
  (`tests/ssh_integration.rs`): the agent-less key auth chain and password fallback,
  passphrase prompting, the PTY request (term and size), shell echo/data round-trips,
  window resize, clean disconnect and auth failure/cancel. The `App` state machine is
  driven headlessly against a ratatui `TestBackend` with real key and session events
  (connect, output rendering, scrollback, macros, paste routing, theme cycling, session
  lifecycle). Unit tests cover config bootstrap/round-trips/strict validation, macro
  parsing, xterm key encoding, the `vt100` emulator/renderer and logging.
- **Usability** — layout and interaction tests: the responsive wide/compact geometry
  including the exact `WIDE_MIN_WIDTH = 88` boundary and tiny-size clamping, the
  modern dashboard / sidebar / tab bar / status bar, first-run onboarding on an
  empty host list, live search filtering, inline host-editor validation, help-overlay
  contents, transient status messages and resize handling.
- **Desktop app** — unit tests for the GUI cover key encoding for the embedded terminal
  (`Ctrl` letters, arrows, function keys, `Alt` prefixing). The app is otherwise exercised
  by compilation, `clippy` and by code review; it has no headless rendering tests in v0.1,
  and colour/font/icon rendering is verified by hand in a real window.
- **Windows installer** — `installer/zackssh.iss` is compiled with Inno Setup 6 into
  `dist/ZackSSH-Setup.exe` and the generated icon and wizard bitmaps were inspected; the
  wizard itself (shortcuts, `PATH` update, uninstall) is not run automatically in CI.
- **Security** — auth prompts mask input and never render the secret
  (`auth_prompts_mask_input_and_report_secrets`); a rejected password is never echoed
  into a prompt or failure message (`failed_password_auth_never_echoes_the_secret`);
  saved hosts have no field that can hold a password (`saved_hosts_have_no_secret_field`);
  the crate is `#![forbid(unsafe_code)]` and secrets are never written to the log file.

### Verified against a real `sshd`

ZackSSH was exercised by hand against a real OpenSSH server (`Maxi@192.168.178.37`).
Two opt-in tools reproduce it:

- `cargo run --example pty_smoke -- --host user@host` runs the real `zack` binary inside
  a ConPTY, answers the console's cursor-position query (`ESC[6n`), renders the wide UI
  into a `vt100` screen and asserts the handshake reaches the server's password prompt.
  (Windows ConPTY withholds output until that query is answered; the harness emulates a
  terminal for it. `--probe` checks the PTY plumbing with `cmd /c echo`.)
- `ZACKSSH_REAL_HOST=user@host cargo test --test ssh_integration -- --ignored real_host`
  drives the client task directly against the real server and asserts it reaches the
  password prompt.

`cargo run --example ui_preview -- 120 32` prints the wide dashboard as plain text for
quick inspection. Both real-host tools stop before authenticating, because the test host
only offers password auth and its password is not stored anywhere. Real-world
interoperability beyond the handshake (hardware ssh-agent, encrypted OpenSSH key formats,
terminal-specific escape sequences) is still only exercised against the mock server.

Known limitations:

- Terminal rendering draws one glyph per cell; east-asian wide characters and combining
  marks are not laid out specially inside the terminal pane (the UI chrome does use
  `unicode-width` for truncation and wrapping).
- No mouse support, splits, port forwarding or SFTP.
- Scrollback is capped at 5000 lines in memory and is not persisted.
- The log file is appended forever; rotate or delete it yourself.

---

## Roadmap

- Real-host hardening pass (OpenSSH interop matrix, key formats, agent on all platforms).
- Rotating logs and a `log` configuration key.
- More macro actions (delay, literal key chords, macro variables) and action chaining.
- Per-host environment / startup command and jump-host (ProxyJump) support.
- Split panes, and optional mouse-wheel scrolling in the CLI terminal.
- Desktop app: drag-and-drop host reordering, per-session split panes and a command palette.
- Import hosts from `~/.ssh/config`; optional `known_hosts` update on first connect.
- SFTP side panel, port-forward manager, and a plugin API for custom actions.

---

## Decisions

Design choices made while building v0.1, and why:

- **Desktop app on `egui`/`eframe`.** The GUI is a separate workspace crate (`zack-app`)
  built on the same `zackssh` library, using `egui`/`eframe` with the `glow` backend rather
  than a web view or a TUI hosted in a window. It is a native, GPU-rendered window: no
  bundled browser, a small binary and instant startup, which matches the "fast, few
  animations" goal. The app reuses `zackssh::config`, `zackssh::ssh` and
  `zackssh::term::TerminalEmulator` unchanged, so the CLI and the GUI never drift, and the
  CLI is kept and installed next to the app. Sessions run on a Tokio runtime behind an
  event channel; the UI thread only drains events and never touches the network.
  `ratatui` is pulled into the app solely to name `ratatui::style::Color` when converting a
  theme to egui colors, so theme files stay single-sourced.
- **Custom-painted chrome and bundled Inter typography.** Every button, icon, pill, card
  and segmented picker in `zack-app` is painted directly with `egui::Painter` shapes from
  the tokens in `theme::Palette` and `theme::Metrics`; the UI uses no Unicode or emoji
  glyphs and no symbol fonts, so it looks identical on every Windows install. The three
  Inter cuts (Regular, Medium, SemiBold; SIL OFL, license in
  `zack-app/assets/fonts/OFL.txt`) are embedded with `include_bytes!` and registered under
  named families. Surfaces (background, sidebar, cards, inputs, hover, active tints) are
  still derived from the active theme, so built-in and custom themes switch the whole UI
  consistently.
- **Windows GUI subsystem.** Release builds of `zack-app` set
  `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`, so opening the app
  shows only the GUI window: no console flashes and the `zack` CLI is never started
  alongside it. The window icon is rasterized at startup, so no image decoder is pulled in.
- **Inno Setup installer.** `dist/ZackSSH-Setup.exe` is compiled from
  `installer/zackssh.iss` by `installer/build-installer.ps1`. It installs per-user
  (`PrivilegesRequired=lowest`, no UAC prompt) into `%LOCALAPPDATA%\Programs\ZackSSH`,
  creates Start Menu and optional desktop shortcuts using `zackssh.ico`, registers an
  Apps & Features uninstaller, ships both `zack-app.exe` and `zack.exe`, and adds/removes
  the install folder on the user `PATH` via `HKCU\Environment`. The wizard icon and
  bitmaps are generated reproducibly by `installer/make-icon.ps1`. Only the GUI is offered
  to launch at the end of setup.
- **Responsive wide shell.** The UI has two layouts rather than one, switched at
  `WIDE_MIN_WIDTH = 88` columns. Wide terminals get a 30-column host sidebar, a one-column
  divider, a one-row tab bar, the dashboard or terminal in the middle and a one-row status
  bar at the bottom of the main area; narrower terminals fall back to the original
  full-width host list and terminal. The app, not the renderer, owns the geometry
  (`src/ui/layout.rs::terminal_viewport`), so the SSH PTY and `vt100` emulator always match
  the visible viewport on resize and on reconnect. Chrome surfaces are derived from the
  theme by mixing toward black/white (`sidebar_bg`, `chrome_bg`, `panel_bg`, `dialog_bg`,
  `input_bg`) so every built-in and custom theme gets a consistent, readable hierarchy
  without adding theme keys; host avatars are deterministic colored tiles whose initials
  come from the host name. Dialogs use rounded borders and a raised surface so they read
  as overlays on top of a dimmed backdrop. The compact path is kept byte-identical for the
  existing 80×24 snapshots, which is why the status bar only draws its leading state dot
  in the wide layout.
- **Own terminal renderer instead of `tui-term`.** The first plan was to render the
  `vt100` screen through `tui-term`. Its current release pins `vt100` 0.16, which has no
  public resize or scrollback-length API, and its `Screen` trait is incompatible with
  `vt100` 0.18. ZackSSH therefore uses `vt100` 0.18.1 directly with a small renderer
  (`src/term/renderer.rs`) that maps default colors to the theme, palette indices 0–15 to
  the theme palette, and leaves 256-color indices ≥ 16 and RGB untouched. The cursor is
  drawn as an inverted cell or a `█` block using the theme cursor color.
- **`vt100` 0.18 details are walled off in `src/term/emulator.rs`.** `Parser::new` and
  `set_size` take `NonZeroU16` (dimensions are clamped to at least 1), the scrollback is
  configured for 5000 lines, `cursor_position()` is a drawing coordinate that must be
  offset by the scrollback amount, and a blank cell's contents are empty. Isolating these
  keeps the rest of the app independent of the crate's quirks.
- **Decoupled architecture.** Input, session I/O and UI communicate through unbounded
  `tokio::mpsc` channels; nothing blocks the UI thread. Every user-visible effect is
  funnelled through the central `Action` enum so macros and built-in shortcuts share one
  dispatch path, and future features can add actions without touching the event loop.
  Session events carry a session id; events from superseded sessions are ignored.
- **Config is split by concern.** `hosts.toml`, `macros.toml`, `config.toml` and
  `themes/*.toml` are separate files so hand-editing, sharing and version-controlling
  each is easy. All structs use `deny_unknown_fields`: a typo like `lable` fails loudly
  instead of silently disabling a macro.
- **Bootstrap never overwrites user files.** Missing default files are written on first
  run; existing ones are left alone. Writes are atomic (temp file + rename).
- **Fatal vs. non-fatal config errors.** Broken `hosts.toml`, `macros.toml` or
  `config.toml` stop startup before the terminal is switched to raw mode, with the file
  path in the message. A broken custom theme only disables that theme; a warning is
  logged, printed to stderr and shown briefly in the status bar.
- **Configuration directory discovery.** `--config-dir` (when non-empty) wins, then
  `ZACKSSH_CONFIG_DIR`, then the platform config directory returned by `dirs`
  (`~/.config/zackssh` on Linux, `Application Support` on macOS, `%APPDATA%` on Windows).
  The platform differences are inherent to `dirs`.
- **Auth chain semantics.** `agent` and `key` run: ssh-agent → key file → password
  prompt. With `agent`, default key files `~/.ssh/id_ed25519`, `~/.ssh/id_ecdsa`,
  `~/.ssh/id_rsa` are tried in that order. With `key`, the configured key is tried right
  after the agent. Missing agents, unreadable keys and unloaded keys are skipped. A
  wrong passphrase may be retried up to 3 times, after which the key is skipped; `Esc` at
  a passphrase prompt skips the key, `Esc` at the password prompt aborts authentication.
  A password prompt allows up to 3 attempts. `password` auth skips straight to the
  prompt. Disconnecting during authentication stops it cleanly.
- **Host keys are checked read-only.** The client consults `~/.ssh/known_hosts` via
  `russh`'s checker. A matching key is accepted; an unknown host is accepted with a
  trust-on-first-use warning in the log, but nothing is written back to `known_hosts`
  (v0.1 does not modify your SSH files). A *changed* host key refuses the connection, and
  so do unreadable/invalid `known_hosts` entries. With no home directory, the check is
  skipped with a warning.
- **`send.newline` defaults to `false`.** Typing command text without executing it is
  the least surprising literal reading of "type this text"; commands that should run set
  `newline = true`, as the default macros do.
- **Macros come first.** In the terminal view the order is: macro match → built-in
  shortcut → scroll-to-bottom if scrolled → key encoding/forwarding. A macro may
  therefore replace any key, including app shortcuts; an empty `actions` list swallows
  the key. Macro execution stops after `Quit`/`ShowHosts` or if the mode changes.
- **App shortcuts stay out of the shell's way.** Built-ins use only `Alt` and
  `Shift` (`Alt+Q`, `Alt+C`, `Alt+T`, `Shift+PageUp/PageDown/Home/End`), leaving `F1`–`F12`
  and every `Ctrl` combination free for macros and for the remote shell. In particular
  `Ctrl+S`/`Ctrl+Q` (XON/XOFF) and `Ctrl+C` are forwarded untouched in the terminal.
  Ctrl+C is only a quit shortcut in the host list and its dialogs.
- **Alt+T needs an explicit rule because of Shift normalization.** Crossterm reports an
  uppercase letter as `Shift + lowercase letter`, so chords are normalized the same way:
  `Alt+Q` means Alt+Shift+q but `Alt+q` means Alt+q. This is consistent everywhere but
  surprising if you expect `Alt+Q` and `Alt+q` to be the same; the README and the default
  `macros.toml` comment call it out. Override quit with `key = "Alt+q"`.
- **Session theme override + global persistence.** Pressing `Alt+T` in a session applies
  to that session immediately (a host's `theme` override would otherwise mask the global
  setting) and also saves the choice as the global theme, so the preference carries to
  the next session and the host list. Host-based overrides still take precedence over the
  global theme for hosts that define one. `Alt+T` is deliberately inactive while a dialog
  or prompt is open so a theme change can't hide the thing you are answering.
- **Returning to the host list clears transient state.** `Alt+C` (or `H`/`Esc` on the
  session-ended dialog) disconnects, invalidates the session id so late events are
  ignored, clears the search query and overlay, resets the session theme override, and
  places the selection on the host you just left.
- **Session-ended dialog keys do what they say.** `Esc` and `H` both call `show_hosts()`
  (matching the dialog text "Esc returns to the host list."); `R` reconnects with the
  saved config and host theme; `Q` quits.
- **Scrolling follows familiar terminal conventions.** `Shift+PageUp/PageDown` page
  through the ring, `Shift+Home` jumps to the oldest line, `Shift+End` returns to live.
  Any forwarded key snaps back to the live view first; the status bar shows
  `scrollback +N` when not at the bottom. Scrolling uses `Shift` because bare
  `PageUp`/`Home` are forwarded to full-screen programs (less, vim, tmux).
- **Search is simple and predictable.** Every whitespace-separated term must appear
  (case-insensitively) somewhere in the host's name, address, user, or labels; favorites
  sort first, then alphabetical. Changing the query resets the selection to the top.
- **`--list` is script-friendly.** One tab-separated line per host with a leading `*`
  for favorites, then name, `user@address:port`, auth label, and `theme=<id>` or
  `theme=-` when unset; an empty store prints one human-readable line. No TUI, no
  logging, no config writes beyond bootstrap.
- **File-only logging, no rotation in v0.1.** A TUI cannot share stdout/stderr with log
  lines without corrupting the display, so logs always go to `logs/zackssh.log`.
  `ZACKSSH_LOG` is checked before `RUST_LOG` and the default filter keeps `russh` noise
  at warning level. Rotation is a roadmap item.
- **Paste handling is context-aware.** Terminal paste sends raw bytes (after snapping to
  live output); prompt paste appends non-control characters; host editor paste types
  non-control characters into the focused text field; search paste appends to the query;
  other dialogs ignore paste.
- **`hide_cursor` + own cursor.** The real terminal cursor is hidden so it cannot fight
  the emulated cursor drawn inside the terminal pane by the renderer.

---

## License

MIT OR Apache-2.0.
