//! Sign a release binary with the Ed25519 key from `UPDATE_SIGNING_KEY`.
//!
//! ```text
//! UPDATE_SIGNING_KEY=<hex secret> cargo run -p zackssh --example update_sign -- target/release/zack-app.exe
//! ```
//!
//! Writes `<file>.sig` containing the lowercase-hex signature, which the client
//! checks against the embedded public key before applying an update.

use std::env;
use std::fs;
use std::process::ExitCode;

use ed25519_dalek::{Signer, SigningKey};

fn main() -> ExitCode {
    let Some(path) = env::args().nth(1) else {
        eprintln!("usage: update_sign <file>");
        return ExitCode::from(2);
    };
    let Ok(key_hex) = env::var("UPDATE_SIGNING_KEY") else {
        eprintln!("set UPDATE_SIGNING_KEY to the 32-byte hex secret key");
        return ExitCode::from(2);
    };
    let Ok(seed) = hex::decode(key_hex.trim()).and_then(|bytes| {
        <[u8; 32]>::try_from(bytes).map_err(|_| hex::FromHexError::InvalidStringLength)
    }) else {
        eprintln!("UPDATE_SIGNING_KEY must be exactly 32 hex-encoded bytes");
        return ExitCode::from(2);
    };
    let Ok(data) = fs::read(&path) else {
        eprintln!("could not read {path}");
        return ExitCode::from(1);
    };
    let signing = SigningKey::from_bytes(&seed);
    let signature = signing.sign(&data).to_bytes();
    let sig_path = format!("{path}.sig");
    if let Err(err) = fs::write(&sig_path, format!("{}\n", hex::encode(signature))) {
        eprintln!("could not write {sig_path}: {err}");
        return ExitCode::from(1);
    }
    println!("wrote {sig_path}");
    ExitCode::SUCCESS
}
