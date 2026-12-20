//! Desktop (egui) integration for the updater.
//!
//! The reusable update *logic* lives in `zackssh::updater::{check, download,
//! verify, apply}` — pure Rust with no GUI dependency, covered by unit and
//! integration tests. This crate adds [`ui`], the egui popup and settings
//! controls that drive that logic. Keeping the two apart means the update
//! pipeline is testable without a window, and the egui rendering lives in the
//! only crate that depends on egui.
//!
//! The sub-modules are re-exported here so the whole feature reads as
//! `updater::{check, ui, download, verify, apply}` from the app's point of view.

pub mod ui;

// The whole feature is reachable as `updater::{check, ui, download, verify,
// apply}`. Some re-exports exist for API symmetry with the library and are not
// all consumed by this binary crate, so silence the unused-import lint here.
#[allow(unused_imports)]
pub use zackssh::updater::{
    Asset, DownloadProgress, ReleaseInfo, UpdateConfig, UpdateError, Version, WriteScope,
};
#[allow(unused_imports)]
pub use zackssh::updater::{apply, check, download, verify};
