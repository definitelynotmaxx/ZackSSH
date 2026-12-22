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

<img src="assets/screenshot-dashboard.png" alt="ZackSSH desktop app: the sidebar lists demo hosts, the Hosts dashboard shows host cards with Agent/Key file/Password badges, and the status bar reads 14 hosts" width="100%">

</div>

---

## Why ZackSSH

- **Two front-ends, one config.** The desktop app (`zack-app`) and the terminal client (`zack`)
  are built on the same library and read the same `hosts.toml`, `macros.toml` and themes.
  Add a host in one, connect to it from the other.
- **Persistent sidebar.** Saved hosts sit at the top of the left sidebar and every running
  session below them, each with a live status dot. Click a host to select it, double-click to
  open a session; click a session row to switch to it or its **×** to close it. Sessions keep
  running while the window is hidden in the system tray.
- **A start page worth looking at.** The **Hosts** dashboard draws an embedded mountain
  wallpaper behind its host cards, with the card grid and filter chips on top.
- **Host icons.** Every host gets an avatar: a built-in OS-style icon, the website favicon for
  domain addresses (downloaded once and cached), or a custom image you pick.
- **Custom window chrome.** The native title bar is replaced by a compact, theme-aware title
  bar with drag-to-move, double-click to maximize and custom minimize, maximize/restore and
  close buttons. Window edges stay resizable.
- **Hotkey macros that type for you.** Bind `F1`–`F12` or `Ctrl`/`Alt` chords to commands and
  send them to the remote shell without leaving the keyboard. Edit them in
  **Settings → Key commands**. Defaults: `F3` = `clear`, `F1` = `git status --short --branch`,
  `F2` = `history | tail -20`.
- **Saved passwords, encrypted.** Tick **Save password (encrypted)** when editing a password
  host and the password is stored as an opaque ChaCha20-Poly1305 ciphertext in `hosts.toml`.
  The random key lives in `secrets.key` next to the config (owner-only on Unix). Saved
  passwords are tried before prompting.
- **Real SSH-2 with a clean auth chain.** `ssh-agent` → key file (Ed25519, ECDSA, RSA;
  encrypted keys prompt for the passphrase in the UI) → password prompt.
- **Portable keychain.** Export hosts, keys and passwords to a single `.zackkey` file protected
  by Argon2id + XChaCha20-Poly1305, and merge it into another install additively (nothing is
  overwritten). See [Keychain export/import](#keychain-exportimport-zackkey).
- **A full terminal, not a text box.** 16/256/truecolor, bold, underline, reverse, cursor
  movement, alt screen, scroll regions, 5000-line scrollback, PTY resize on window resize.
- **Mouse selection, copy/paste and a quick toolbar.** Click-drag to select (across the
  scrollback), double-click for a word, triple-click for a line; `Ctrl+C` copies the selection
  and never sends `SIGINT` (use **Send Break**), `Ctrl+Shift+C` always copies, `Ctrl+V` /
  `Ctrl+Shift+V` paste with bracketed-paste support. A toolbar above the grid offers paste,
  copy-all, clear scrollback, break, search, font size and disconnect/reconnect.
- **Themes as plain TOML.** Three built-ins (`zack-dark`, `dracula`, `solarized-dark`), your
  own themes in `themes/*.toml`, optional per-host override.
- **Self-update, signature-checked.** On every start (when enabled) ZackSSH asks GitHub for
  the latest release; if one is newer, a popup shows the release notes. **Update now** downloads
  the platform binary, verifies its Ed25519 signature against the key embedded in the app and
  only then offers to restart into it — never a silent background install. See
  [Updates](#updates).
- **No cloud, no account, no telemetry.** Hosts and settings are readable TOML files on your
  machine. Plaintext secrets are never logged and saved passwords are encrypted at rest.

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

### Linux packages (deb, AppImage, Flatpak)

Linux artefacts are built by the release workflow and attached to every
[release](https://github.com/definitelynotmaxx/ZackSSH/releases/latest):

| Artefact | What it is |
|---|---|
| `zackssh_<version>-1_<arch>.deb` | Debian/Ubuntu package: installs `zackssh`, the hicolor icon set and the AppStream metadata. |
| `ZackSSH-<version>-x86_64.AppImage` | Self-contained bundle: `chmod +x` and run. |

```sh
sudo apt install ./zackssh_0.17.0-1_amd64.deb   # .deb
./ZackSSH-0.17.0-x86_64.AppImage                # AppImage
```

Both resolve their icon through the FreeDesktop hicolor theme (`Icon=zackssh`),
so the app shows up correctly in the GNOME dock, the KDE task bar and Alt-Tab.
A Flatpak manifest is provided in `packaging/flatpak/` for a Flathub build.

Build the Linux packages locally:

```sh
cargo build --workspace --release
scripts/generate-icons.sh             # master SVG -> hicolor PNGs
packaging/deb/build-deb.sh            # -> target/deb/zackssh_*.deb
packaging/appimage/build-appimage.sh  # -> target/appimage/*.AppImage
```

---

## Quickstart

**Desktop app:** launch `zack-app` (or **ZackSSH** from the Start Menu). Click **New host**,
fill in name, address, port, user and auth method, save. **Double-click a host card** (or a row
in the sidebar, or use its **...** menu) to open a session — the connection starts immediately.
The left sidebar keeps saved hosts at the top and your running sessions below them: click a
session row to switch to it, or its **×** to close it, and use the **Hosts** row to return to
the dashboard. Type in the terminal; `F3` runs
`clear`. When a session drops, **Reconnect** retries with the same host and PTY size. For
password hosts, tick **Save password (encrypted)** in the host editor to skip the prompt next
time. The **Settings** button in the sidebar footer opens a tabbed dialog: **General**
(theme, terminal text size, keep running in the tray, Start with Windows, update checks, storage
paths) and
**Key commands** (add, edit, reorder-by-key and remove macros and what they send). With
**Keep running in tray** on, closing the window keeps ZackSSH and its sessions in the system tray;
click the tray icon for a menu of all hosts that opens them in the main window, plus
**Open ZackSSH**, **Settings** and **Quit**. **Start with Windows** launches the app hidden in
the tray when you sign in.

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
- Active macros are shown in the status bar hints and in the `?` help dialog (CLI). In the
  desktop app, macros are resolved for keys pressed in a focused terminal session; **Settings →
  Key commands** edits `macros.toml` with a row per binding (key, optional label, **Send
  Enter**, command), validates keys before saving and applies changes immediately. Extra
  actions of a hand-edited multi-action binding are preserved when saving from the desktop app.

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
| `keys.toml` | Managed SSH keys imported into `keys/` |
| `keys/` | Private key files imported by the desktop app |
| `macros.toml` | Hotkey macro definitions |
| `config.toml` | Global settings |
| `themes/*.toml` | Custom themes, one file per theme |
| `secrets.key` | Random encryption key for saved passwords (owner-only on Unix) |
| `icons/` | Cached website favicons for host avatars |
| `logs/zackssh.log` | Diagnostic log (append-only, file only) |

All TOML files are parsed strictly (`deny_unknown_fields`): a typo fails loudly with the file
path in the message. A broken `hosts.toml`, `keys.toml`, `macros.toml` or `config.toml` stops
startup; a broken custom theme is skipped with a warning and never blocks startup. Writes are
atomic (temp file + rename).

Every host and key carries a stable `id` (UUIDv4). On the first start after an update, entries
that predate ids get one automatically and the file is rewritten once; afterwards identities are
matched by `id`, never by name or path. This is what makes the additive keychain merge below
possible.

### `hosts.toml`

```toml
# ZackSSH hosts - managed by `zack` and safe to edit by hand.
[[host]]
id = "6f1c…"                 # stable UUIDv4, assigned automatically
name = "prod-web-1"
address = "203.0.113.10"
port = 22                  # optional, defaults to 22
user = "deploy"
auth = { type = "agent" }  # or { type = "key", path = "~/.ssh/id_ed25519" } / { type = "password" }
theme = "dracula"          # optional per-host theme override
favorite = true            # optional, sorted first and shown with a star
icon = "linux"             # optional avatar: auto (default), a built-in kind, or an image path
password_enc = "v1:..."    # optional, written by the desktop app (encrypted with secrets.key)
password_id = "9a2b…"      # optional stable id of the saved password
key_id = "1c2d…"           # optional reference to a managed key in keys.toml
```

- `name` must be unique (case-insensitively) and non-empty.
- `address` and `user` must be non-empty and contain no spaces.
- `port` must be 1–65535.
- `icon` is optional and only used by the desktop app for the host avatar. It is one of the
  built-in kinds `server`, `linux`, `windows`, `apple`, `router`, `database`, `cloud` or
  `globe`, or a path to an image file (PNG, JPEG, ICO, GIF, BMP or WebP). When it is omitted the
  app guesses: an address that looks like a domain gets its website favicon (downloaded once and
  cached under `icons/` in the config folder), anything else gets a server icon. The CLI
  preserves an existing `icon` when editing a host.
- `auth` is one of:
  - `{ type = "agent" }` — full auth chain: agent → default key files
    (`~/.ssh/id_ed25519`, `~/.ssh/id_ecdsa`, `~/.ssh/id_rsa`) → password prompt.
  - `{ type = "key", path = "~/.ssh/id_ed25519" }` — full auth chain: agent → that key file
    → password prompt. `~` expands to your home directory.
  - `{ type = "password" }` — password prompt only.
- `theme` empty or omitted means "use the global theme".
- `password_enc` is optional and only created by the desktop app when **Save password
  (encrypted)** is ticked in the host editor. It stores `v1:<nonce>:<ciphertext>` in hex from
  ChaCha20-Poly1305 with a fresh random nonce; the random 256-bit key is in `secrets.key`.
  The plaintext password never appears in `hosts.toml`. The CLI preserves an existing
  `password_enc` when editing a host but cannot create or read it; any tool that can read
  `secrets.key` can decrypt saved passwords, so protect your config folder and use full-disk
  encryption for strong protection at rest.

### `keys.toml`

SSH keys that the desktop app has imported are recorded here and their private key files are
copied into `keys/` next to the configuration.

```toml
# ZackSSH keys - managed by the desktop app and safe to edit by hand.
[[key]]
id = "1c2d…"                # stable UUIDv4
name = "work-ed25519"
key_type = "ed25519"        # informational; defaults to "ssh"
comment = "work laptop"     # optional
file = "work-ed25519"       # plain file name inside keys/
created_at = "2026-01-01T00:00:00Z"
```

A host with `{ type = "key", path = "…" }` may additionally set `key_id` to point at a managed
key; when it does, the keychain export bundles that key's raw bytes so the host can be restored
elsewhere.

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
auto_update = true            # check GitHub for a newer release on every start
# skipped_version = "0.17.0"  # a release the user chose to skip (written by the app)
```

Older files that only contain `theme` still load; omitted fields use the defaults shown above.
Unknown keys are rejected, and `terminal_font_size` must be finite and within `8.0..=32.0`.
The `ready_mode` key is kept for compatibility and controls **Keep running in tray** in the
desktop app. `auto_update` and `skipped_version` drive the self-updater (see
[Updates](#updates)). The **Settings** dialog edits these fields plus `macros.toml` and writes
both atomically. A missing file means defaults.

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

## Keychain export/import (`.zackkey`)

ZackSSH can move saved data between machines as a single encrypted file with the extension
`.zackkey`. Everything the file contains is protected by one password you choose; that password
is never stored and never logged. Keys, hosts and passwords are matched by their stable `id`, so
an import **adds** new entries and never overwrites what is already there.

### File format

```
offset  size  field
0       4     magic bytes "ZACK"
4       1     format_version
5       4     Argon2id memory_cost (KiB, little endian)
9       4     Argon2id time_cost   (little endian)
13      4     Argon2id parallelism (little endian)
17      16    Argon2id salt
33      24    XChaCha20-Poly1305 nonce
57      ..    AEAD ciphertext = CBOR payload + 16-byte Poly1305 tag
```

- **KDF:** Argon2id (version 0x13) with 64 MiB memory, 3 iterations and parallelism 4 by default.
  The exact parameters are stored in the header, so they can be raised later without breaking
  older files.
- **Encryption:** XChaCha20-Poly1305 with a fresh random 24-byte nonce and 16-byte salt on every
  export. The payload is CBOR (no compression) and is only parsed after the authentication tag
  has been verified.
- The magic bytes are checked *before* a password is ever requested, so opening the wrong file
  gives a clear "not a ZackSSH keychain file" error.
- A `canary` string (`ZACKKEY-OK`) inside the payload is verified after decryption, so a wrong
  password is reported cleanly instead of surfacing as a parse error. A tampered file fails the
  Poly1305 check and is rejected without any partial import.
- A file written by a newer `format_version` is refused with "please update ZackSSH".

### Exporting

Desktop app: **Settings → Keychain**. Pick the categories (keys, hosts, saved passwords), tick
**Application settings** if you want them included (off by default), type a vault password (a
strength hint is shown; at least 8 characters are required) and choose **Export to file…**.

CLI:

```sh
zack --export-keychain backup.zackkey --keychain-keys --keychain-hosts --keychain-passwords
```

Passwords are decrypted with the local `secrets.key` and embedded as plaintext inside the
encrypted envelope; key files are read from `keys/` and embedded byte-for-byte.

### Importing

Desktop app: **Settings → Keychain**, type the file's password, optionally tick **Apply the
file's application settings**, then **Import from file…**.

CLI:

```sh
zack --import-keychain backup.zackkey
```

The merge is strictly additive:

- Entries whose `id` already exists locally are skipped and left untouched.
- New key files are written into `keys/` under collision-free names.
- A host whose alias collides with a *different* local host is renamed `alias-imp`, then
  `alias-imp2`, `alias-imp3`, … instead of clobbering anything.
- Imported passwords are re-encrypted with the local `secrets.key`.
- Application settings are applied only if they are present *and* the user confirms.

Afterwards a summary like `12 host(s) imported, 3 skipped (already present); …` is shown.

---

## Updates

The desktop app can update itself in place, without touching your data. It checks GitHub's
*latest release* endpoint for the `definitelynotmaxx/ZackSSH` repository and compares the tag
against the running build's version.

### How it behaves

- **On start:** if **Automatic updates** is on (the default), a check runs in the background
  once per launch. It is silent unless a newer release is found; a failed check (offline,
  rate-limited, GitHub down) never interrupts you.
- **Update popup:** shows the release title, your current version and the release notes
  (rendered as Markdown), with three choices:
  - **Update now** — download and install.
  - **Skip this version** — remember the version in `config.toml` so it is not offered again
    (a *newer* release still is).
  - **Later** — dismiss for this session.
- **Download & verify:** the platform binary is streamed into the OS temp directory with a
  progress bar. Its Ed25519 signature (`<binary>.sig` on the release) is checked against the
  public key compiled into the app. A mismatch, a truncated download or an unsigned release
  aborts the update, deletes the download and leaves the running version untouched.
- **Restart:** after verification you get **Restart now**. The current executable is copied to
  `zack-app.exe.bak` (never deleted), the new binary replaces the running one, and a fresh
  process is started in the same working directory with the same arguments. The `.bak` is
  removed once the new build starts cleanly; if it does not, the next launch keeps the backup
  and tells you where it is so you can restore it by hand.
- **Settings → General → Updates:** the **Automatic updates** toggle and a **Check now** button.

### Security model

- Updates are **signature-verified with Ed25519**. The public key lives in
  `src/updater/verify.rs` (`UPDATE_PUBKEY`); the matching secret key is only ever held as the
  `UPDATE_SIGNING_KEY` CI secret. A release without a valid `.sig` for the chosen binary is
  refused, so a compromised or spoofed download URL cannot install arbitrary code.
- **The update never writes to your data directory.** All writes go through a `WriteScope`
  that only permits the install directory and the temp directory; a write that would land in
  the config folder (hosts, keys, `secrets.key`, settings) is rejected. An integration test
  simulates an update and asserts the data directory stays byte-identical.
- Saved hosts, keys, passwords and settings are read and written by the app exactly as before —
  updating only replaces the executable.

### Publishing a signed release

Releases are built by [`.github/workflows/release.yml`](.github/workflows/release.yml). Pushing
a tag (`v0.17.0`, or the legacy two-component `V0.17`) runs the job, which:

1. derives the version from the tag and stamps it into `zack-app/Cargo.toml`,
2. builds the workspace in release mode,
3. stages the binary as `zackssh-x86_64-pc-windows-msvc.exe` and signs it with
   `cargo run -p zackssh --example update_sign`, producing `….exe.sig`,
4. also publishes the legacy `zack-app.exe` / `zack-app.exe.sig` names, and
5. creates the GitHub release with auto-generated notes.

A second `linux` job then builds the `.deb` and the AppImage, validates the
desktop entry and AppStream metadata, and attaches those artefacts to the same
release. Its icons come from the master SVG — see
[Linux icon and desktop integration](#linux-icon-and-desktop-integration).

**Signing key setup (one-time):**

```sh
cargo run -p zackssh --example update_keygen
# public key  -> paste into UPDATE_PUBKEY in src/updater/verify.rs, commit
# secret key  -> add as the repository secret UPDATE_SIGNING_KEY (hex), never commit it
```

Rotate both keys together if the secret ever leaks: publish a release signed with the *old*
key that contains the *new* public key, then update `UPDATE_PUBKEY` — clients verify each
release against the key they shipped with.

Authenticode (Windows SmartScreen) and Apple notarization are not enabled yet; the workflow
contains commented steps showing where they would go.

---

## Keybindings

### Desktop app

| Input | Action |
|---|---|
| Title bar drag / double-click | Move the window / maximize or restore |
| Title bar minimize, maximize/restore, close | Window controls (close hides to tray when **Keep running in tray** is on) |
| Window borders and corners | Resize the frameless window (disabled while maximized) |
| Sidebar **Hosts** row | Back to the dashboard; sessions keep running |
| Sidebar host row | Single click selects it, double-click opens a session |
| Sidebar session row / session **×** | Switch to that session / close it (disconnects that session) |
| **New host** (sidebar) | Open the host editor for a new host |
| Card star button | Toggle favorite (favorites sort first and appear in the tray menu first) |
| Card **...** menu | Open session / Edit host / favorite toggle / Delete host |
| Filter pills **All / Favorites / Other** | Filter the host grid |
| **New host** / **Edit host** | Host editor (name, address, port, user, auth, key path, password + **Save password (encrypted)** for password auth, favorite, theme override, icon) |
| Host editor **Icon** | Pick a built-in kind, **Choose image...** for a custom image, or **Auto** (website favicon for domains, else a server icon) |
| **Delete host** | Delete confirmation |
| Sidebar footer **Settings** | Settings dialog: **General** (theme, terminal text size, keep running in tray, Start with Windows, automatic update checks + **Check now**, config folder and `secrets.key` path) and **Key commands** (macro rows) |
| Update popup **Update now** / **Skip this version** / **Later** | Download and install a newer release / never offer that version again / dismiss for this session |
| Session **Reconnect** / **Close session** | On a dropped session: reconnect with the same config and PTY size, or close the session |
| Session **Cancel** while connecting | Abort the connection attempt |
| Terminal click-drag / double-click / triple-click | Select text (spans the scrollback) / select a word / select a line; a plain click clears the selection |
| `Ctrl+C` with a selection | Copy the selection to the clipboard and send nothing to the remote |
| `Ctrl+C` without a selection | No-op (no `SIGINT`/`ETX`; use **Send Break** instead) |
| `Ctrl+Shift+C` | Always copy the current selection |
| `Ctrl+V` / `Ctrl+Shift+V` | Paste the clipboard (bracketed when the remote enabled it) |
| Terminal toolbar | Paste, copy entire terminal, clear scrollback, send break, search, font size +/−, disconnect/reconnect |
| `Enter` in terminal auth prompt | Submit passphrase / password (masked field; `Esc` cancels) |
| Mouse wheel in terminal | Scroll back / forward through the 5000-line scrollback |
| Close the window with **Keep running in tray** on | Hide to the system tray; pick a host or **Quit** from the tray menu |

The desktop app is a single process and single window. A single-instance guard
(`<config>/zackssh.lock`) means launching `zack-app.exe` again just asks the running copy to show
itself and exits, so you never end up with a second window or a duplicate tray icon. The
dashboard lists saved hosts; every
session lives in the same window with its own Tokio task and PTY on one shared
runtime. Opening a host starts connecting immediately; sessions keep running and
processing output while you look at another session or hide the window to the tray. Tray host
clicks show the window and open a new session. The window is created without native decorations
(`with_decorations(false)`): the title bar and sidebar are painted by egui using the active
theme, and resize edges send egui `BeginResize` commands. Closing the window sends
`ViewportCommand::Close`, so the existing close-to-tray interception still runs. Resizing a
terminal session resizes the emulator and sends a PTY `window-change` to the server using the
visible viewport. Key commands and the built-in controls are resolved before keys are
forwarded to the shell.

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
| `--export-keychain <FILE>` | Write an encrypted `.zackkey` file and exit (see below) |
| `--import-keychain <FILE>` | Merge an encrypted `.zackkey` file additively and exit |
| `--keychain-keys` / `--keychain-hosts` / `--keychain-passwords` | Limit an export to the given categories (default: keys + hosts + passwords) |
| `--keychain-settings` | Include application settings in an export (off by default) |
| `--keychain-apply-settings` | On import, also apply the file's application settings |

The keychain commands read the vault password from `ZACKSSH_VAULT_PASSWORD` when it is set, and
otherwise prompt on stderr and read one line from stdin. The password is never written to disk or
logged.

`zack-app` also accepts `--config-dir <DIR>` and `--config-dir=<DIR>`, plus `--minimized` to
start hidden in the tray when **Keep running in tray** is enabled (the autostart entry uses
this). It opens saved hosts as sessions inside the same window; there is no separate terminal
process mode.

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
  `zackssh::term::TerminalEmulator`, so the CLI and the GUI never drift. Every button, icon,
  card, sidebar row and dialog is painted with vector shapes and the bundled **Inter** font
  (SIL OFL), so the UI looks the same on every machine and never depends on symbol fonts or
  emoji. The start page draws a bundled mountain wallpaper (`assets/wallpaper.png`, decoded
  once with the `image` crate) behind a theme-colored scrim.
- **One window, one sidebar:** the app owns a single `Bridge` (one Tokio runtime) and a list of
  sessions; the left sidebar shows saved hosts above the running sessions, and the active view
  is either the Hosts dashboard or a session. A custom frameless
  title bar sits above the content, and tray commands open sessions in
  the same window. A tray menu and the autostart entry use `tray-icon` 0.24 (with `muda`
  menus) and `winreg` 0.56 directly, so no extra shell process is needed. Both are
  Windows-only dependencies; elsewhere tray mode is disabled and the helpers are no-ops, so
  the crate still builds on macOS and Linux.
- **Encrypted saved passwords:** `src/secrets.rs` uses pure-Rust `chacha20poly1305` 0.11
  (AEAD, no platform crypto) with a random 32-byte key in `secrets.key` (Unix mode `0600`,
  created atomically only when missing) and a fresh 96-bit nonce per encryption. Ciphertexts
  are stored in `Host.password_enc`; the desktop app decrypts before spawning a session and
  passes the plaintext through `SessionConfig.password` so `try_password` can authenticate
  with it before falling back to the interactive prompt. The TUI carries `password_enc`
  through edits so it never drops a saved secret, but it never creates or decrypts one.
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
  sidebar, status bar, onboarding, inline editor validation, help
  overlay and resize handling.
- **Desktop app** — unit tests for key encoding in the embedded terminal and the shared app
  icon generator; the GUI, frameless window, sidebar, tray, wallpaper and installer are
  verified by compilation, clippy, a headless release build and manual testing in a real
  window.
- **Updater** — `zackssh::updater` has unit tests for semver edge cases (pre-releases, equal,
  older, padded tags), release JSON parsing, skip-version and pre-release policy, signature
  accept/reject and tamper detection, and the write-scope invariant. Integration tests in
  `tests/update_integration.rs` cover a simulated update that leaves the data directory
  byte-identical, a failed start that keeps the backup and recommends a rollback, and offline
  downloads that fail without panicking.
- **Security** — auth prompts mask input and never render the secret; a rejected password
  never appears in a prompt or failure message; saved passwords are stored only as
  ChaCha20-Poly1305 ciphertext written by the desktop app (`saved_passwords_are_stored_only_as_ciphertext`),
  the key file is created with owner-only permissions on Unix, encryption round-trips and
  wrong-key/tamper rejection have unit tests; the crate is `#![forbid(unsafe_code)]` and
  plaintext secrets are never written to the log.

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

### Linux icon and desktop integration

Every Linux icon is generated from one master SVG, `assets/icon/zackssh.svg`
(with `assets/icon/zackssh-symbolic.svg` for tray/panel contexts):

```sh
scripts/generate-icons.sh [--prefix DIR] [--app-id ID]
```

It rasterises the master into the FreeDesktop hicolor sizes (16, 24, 32, 48,
64, 128, 256, 512) using **resvg**, falling back to **inkscape** or
**rsvg-convert**, and writes:

```
share/icons/hicolor/<size>x<size>/apps/zackssh.png
share/icons/hicolor/scalable/apps/zackssh.svg
share/icons/hicolor/symbolic/apps/zackssh-symbolic.svg
```

The packaging files install these paths unchanged:

| Format | Icons | Desktop entry | Extra |
|---|---|---|---|
| `.deb` | `/usr/share/icons/hicolor/...` | `/usr/share/applications/zackssh.desktop` | `postinst` runs `gtk-update-icon-cache -f -t /usr/share/icons/hicolor` |
| AppImage | AppDir `usr/share/icons/hicolor/...` + root `zackssh.png` | AppDir root `zackssh.desktop` | `packaging/appimage/AppRun` |
| Flatpak | `/app/share/icons/hicolor/.../com.zackssh.ZackSSH.*` | `/app/share/applications/com.zackssh.ZackSSH.desktop` | `packaging/flatpak/com.zackssh.ZackSSH.metainfo.xml` |

The `.desktop` entry uses `Icon=zackssh` (no path, no extension) so the desktop
resolves it through the hicolor theme, and `StartupWMClass=zackssh` to match the
window class set by `with_app_id("zackssh")` in `zack-app/src/main.rs`.

**Flatpak** uses the reverse-DNS id `com.zackssh.ZackSSH`, which must match the
`.desktop` file name, the AppStream `<id>` and the installed icon name. The
manifest in `packaging/flatpak/com.zackssh.ZackSSH.yml` builds offline from the
committed `packaging/flatpak/cargo-sources.json`, which vendors every crates.io
dependency:

```sh
packaging/flatpak/update-cargo-sources.sh   # regenerate after Cargo.lock changes
flatpak-builder --user --install --force-clean build-dir \
  packaging/flatpak/com.zackssh.ZackSSH.yml
```

CI (`.github/workflows/linux.yml`) runs `packaging/flatpak/check-cargo-sources.py`,
which fails when `cargo-sources.json` and `Cargo.lock` drift apart.

**Validation** runs in CI on every push/PR (`.github/workflows/linux.yml`) and
before a release:

```sh
scripts/validate-linux.sh
```

It runs `desktop-file-validate` on the `.desktop` files and
`appstreamcli validate --no-net` on the AppStream metadata.

### Linux release checklist

The automated `linux` job covers icon generation, the `.desktop`/AppStream
validation, the `.deb` and the AppImage. One step cannot be automated — eyeball
the icon after installing a build:

- [ ] Icon shows in the GNOME dock / overview
- [ ] Icon shows in the KDE task bar (Plasma) and the Alt-Tab switcher
- [ ] The window groups with the launcher icon (no second, generic icon)

---

## Roadmap

- Real-host hardening pass (OpenSSH interop matrix, key formats, agent on all platforms)
- Rotating logs and a `log` configuration key
- More macro actions (delay, literal key chords, macro variables) and action chaining
- Per-host environment / startup command and jump-host (`ProxyJump`) support
- Split panes, and optional mouse-wheel scrolling in the CLI terminal
- Desktop app: drag-and-drop host reordering, split panes and a command palette
- Import hosts from `~/.ssh/config`; optional `known_hosts` update on first connect
- Automatic rollback when an update fails to start, plus Authenticode-signed and
  notarized release artifacts
- SFTP side panel, port-forward manager and a plugin API for custom actions

---

## Known limitations

- Terminal rendering draws one glyph per cell; east-asian wide characters and combining
  marks are not laid out specially inside the terminal pane (UI chrome truncates with
  `unicode-width`).
- No mouse support in the CLI, no split panes, port forwarding or SFTP in v0.1.
- Scrollback is capped at 5000 lines in memory and is not persisted.
- The log file grows forever; rotate or delete it yourself.
- Tray mode's tray icon and **Start with Windows** are Windows-only. On macOS and Linux the
  dashboard and terminal sessions work normally, but tray mode stays off.
- Saved-password encryption protects against casual inspection of `hosts.toml`, backups and
  synced copies; it is not a hardware-backed vault. Anyone who can read `secrets.key` can
  decrypt saved passwords, and deleting or replacing `secrets.key` makes existing saved
  passwords unreadable (ZackSSH then asks for the password again).
- The Windows installer is unsigned, so SmartScreen may show a "Windows protected your PC"
  prompt on first run — choose **More info → Run anyway**.

---

## License

Licensed under either of **MIT** or **Apache-2.0**, at your option.

Bundled third-party assets: the **Inter** font in `zack-app/assets/fonts/` is licensed under
the SIL Open Font License 1.1 (see `zack-app/assets/fonts/OFL.txt`).
