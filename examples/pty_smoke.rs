//! PTY smoke test: runs the real `zack` binary against a saved host and
//! verifies that the SSH handshake reaches the password prompt inside the TUI.
//!
//! Usage (from the workspace root, after `cargo build --bin zack`):
//!
//! ```text
//! cargo run --example pty_smoke -- --host Maxi@192.168.178.37
//! ```
//!
//! The command never authenticates: it only proves that the redesigned UI
//! renders and that the connection stage reaches the server's password prompt.
//! The rendered screen is printed at the end so the layout can be inspected.
//!
//! Windows notes: ConPTY emits a cursor-position query (`ESC[6n`) on startup and
//! withholds further output until it is answered, so the harness replies like a
//! terminal. `--probe` replaces the target with `cmd /c echo hello-from-probe`
//! to check the PTY plumbing without touching the network, and `--raw <path>`
//! dumps the captured bytes for debugging.

use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use portable_pty::{CommandBuilder, PtySize, native_pty_system};

const DEFAULT_BIN: &str = "target/debug/zack.exe";
/// Default target: the real host used for the documented verification run.
const DEFAULT_HOST: &str = "Maxi@192.168.178.37";

struct Options {
    bin: String,
    host: String,
    cols: u16,
    rows: u16,
    seconds: u64,
    keep: bool,
    raw: Option<String>,
    probe: bool,
}

fn parse_options() -> Options {
    let mut options = Options {
        bin: DEFAULT_BIN.to_owned(),
        host: DEFAULT_HOST.to_owned(),
        cols: 120,
        rows: 32,
        seconds: 12,
        keep: false,
        raw: None,
        probe: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--bin" => options.bin = args.next().unwrap_or(options.bin),
            "--host" => options.host = args.next().unwrap_or(options.host),
            "--cols" => {
                options.cols = args.next().and_then(|v| v.parse().ok()).unwrap_or(options.cols)
            }
            "--rows" => {
                options.rows = args.next().and_then(|v| v.parse().ok()).unwrap_or(options.rows)
            }
            "--seconds" => {
                options.seconds =
                    args.next().and_then(|v| v.parse().ok()).unwrap_or(options.seconds)
            }
            "--keep" => options.keep = true,
            "--raw" => options.raw = args.next(),
            "--probe" => options.probe = true,
            other => eprintln!("ignoring unknown argument: {other}"),
        }
    }
    options
}

fn main() {
    let options = parse_options();
    let dir = tempfile::tempdir().expect("temp config dir");
    let config_dir = dir.path().join("cfg");
    std::fs::create_dir_all(&config_dir).expect("create config dir");
    // Build a throwaway `hosts.toml` for the requested target. The smoke test
    // always connects to a real address, and the config lives in a temporary
    // directory so the user's own hosts.toml is never touched.
    let (user, address) = match options.host.split_once('@') {
        Some((user, address)) => (user.to_owned(), address.to_owned()),
        None => (
            std::env::var("USERNAME")
                .or_else(|_| std::env::var("USER"))
                .unwrap_or_else(|_| "root".to_owned()),
            options.host.clone(),
        ),
    };
    let host = format!(
        "[[host]]\nname = \"smoke\"\naddress = \"{address}\"\nport = 22\nuser = \"{user}\"\n\n[host.auth]\ntype = \"password\"\n"
    );
    std::fs::write(config_dir.join("hosts.toml"), host).expect("write hosts.toml");

    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(PtySize {
            rows: options.rows,
            cols: options.cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .expect("open pty");

    let command = if options.probe {
        let mut command = CommandBuilder::new("cmd.exe");
        command.arg("/c");
        command.arg("echo hello-from-probe");
        command
    } else {
        let mut command = CommandBuilder::new(options.bin.clone());
        command.env("TERM", "xterm-256color");
        command.arg("smoke");
        command.arg("--config-dir");
        command.arg(config_dir.to_string_lossy().to_string());
        command
    };
    let mut child = pair.slave.spawn_command(command).expect("spawn zack");
    drop(pair.slave);

    let mut reader = pair.master.try_clone_reader().expect("pty reader");
    let mut writer = pair.master.take_writer().expect("pty writer");
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    let total = Arc::new(AtomicUsize::new(0));
    let total_thread = Arc::clone(&total);
    std::thread::spawn(move || {
        let mut buffer = [0u8; 4096];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => {
                    total_thread.fetch_add(read, Ordering::SeqCst);
                    // ConPTY emits a cursor-position query (ESC[6n) on startup and
                    // withholds further output until it is answered. Behave like a
                    // terminal and reply with a fixed position.
                    if buffer[..read].windows(4).any(|window| window == b"\x1b[6n") {
                        let _ = writer.write_all(b"\x1b[1;1R");
                        let _ = writer.flush();
                    }
                    if tx.send(buffer[..read].to_vec()).is_err() {
                        break;
                    }
                }
                Err(err) => {
                    eprintln!("pty read error: {err}");
                    break;
                }
            }
        }
    });

    let parser_rows = NonZeroU16::new(options.rows).unwrap_or(NonZeroU16::MIN);
    let parser_cols = NonZeroU16::new(options.cols).unwrap_or(NonZeroU16::MIN);
    let mut parser = vt100::Parser::new(parser_rows, parser_cols, 2000);
    let deadline = Instant::now() + Duration::from_secs(options.seconds);
    let mut saw_prompt = false;
    let mut raw = Vec::new();
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(bytes) => {
                raw.extend_from_slice(&bytes);
                parser.process(&bytes);
                if parser.screen().contents().to_lowercase().contains("password") {
                    saw_prompt = true;
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    // Give the renderer a moment to flush the last frame, then stop the child.
    std::thread::sleep(Duration::from_millis(300));
    while let Ok(bytes) = rx.try_recv() {
        raw.extend_from_slice(&bytes);
        parser.process(&bytes);
    }
    if let Some(path) = &options.raw {
        std::fs::write(path, &raw).expect("write raw pty dump");
        eprintln!("raw pty dump written to {path}");
    }

    let screen = parser.screen().contents();
    println!(
        "=== zack --bin {} --host {} ({}x{}) ===",
        options.bin, options.host, options.cols, options.rows
    );
    for (index, line) in screen.lines().enumerate() {
        println!("{index:02}|{line}");
    }
    println!("=== password prompt seen: {saw_prompt} ({}x{}) ===", options.cols, options.rows);
    eprintln!("pty bytes read: {}", total.load(Ordering::SeqCst));

    let _ = child.kill();
    match child.wait() {
        Ok(status) => eprintln!("child exited: {status:?}"),
        Err(err) => eprintln!("child wait failed: {err}"),
    }
    if options.keep {
        let kept = dir.keep();
        println!("config dir kept at {}", kept.display());
    }
    if !saw_prompt {
        std::process::exit(2);
    }
}
