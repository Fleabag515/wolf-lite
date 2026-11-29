//! WolfLite native content blocking.
//!
//! Goal: uBlock-Origin-class filtering built directly into the browser —
//! network-layer blocking and cosmetic filtering without a WebExtension.
//! Engine: Brave's `adblock` crate (MPL-2.0, uBO-syntax engine), integrated
//! at the necko layer following Mozilla's own Bug 2013888 pattern
//! (`ContentClassifierService`).
//!
//! Staged architecture (see docs/research/ublock-native-blocking.md):
//! - 0 (this crate): settings model + engine wrapper + list policy
//! - 1: in-tree integration (Rust XPCOM/UniFFI) at channel classification
//! - 2: cosmetic CSS injection via user sheets; settings/picker/logger UI
//! - 3: parity gate (adblock-rust-compat) → remove bundled uBO

pub mod engine;
pub mod lists;
pub mod settings;

pub use engine::BlockingEngine;
pub use lists::{is_stale, DEFAULT_LIST_TTL_SECS};
pub use settings::{BlockingSettings, FilterList};
