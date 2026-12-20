//! Generate an Ed25519 key pair for signing ZackSSH releases.
//!
//! ```text
//! cargo run -p zackssh --example update_keygen
//! ```
//!
//! * The **public** key goes into `UPDATE_PUBKEY` in `src/updater/verify.rs`.
//! * The **secret** key goes into the `UPDATE_SIGNING_KEY` CI secret (hex) and
//!   must never be committed. Rotate both together if it ever leaks.

use ed25519_dalek::SigningKey;

fn main() {
    let mut seed = [0u8; 32];
    if let Err(err) = getrandom::fill(&mut seed) {
        eprintln!("could not read OS randomness: {err}");
        std::process::exit(1);
    }
    let signing = SigningKey::from_bytes(&seed);
    let public = signing.verifying_key().to_bytes();
    println!("public key (embed in UPDATE_PUBKEY): {}", hex::encode(public));
    println!("secret key (store as UPDATE_SIGNING_KEY): {}", hex::encode(signing.to_bytes()));
}
