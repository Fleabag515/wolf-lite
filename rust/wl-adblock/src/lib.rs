//! WolfLite native content blocking.
//!
//! Goal: uBlock-Origin-class filtering built directly into the browser —
//! network-layer blocking and cosmetic filtering without a WebExtension.
//! Engine plan (pending research confirmation): wrap Brave's `adblock` crate
//! (MPL-2.0, uBO-syntax engine) instead of porting GPLv3 uBO code.
//!
//! Staged architecture:
//! - 0 (this stub): settings/lists model shared with the future UI
//! - 1: engine crate wrapping `adblock`, benchmarked against uBO behavior
//! - 2: in-tree integration (Rust XPCOM/UniFFI) hooked at the necko layer
//! - 3: parity gate (list test suites + UX features) → remove bundled uBO
//!
//! See docs/research/ublock-native-blocking.md once finalized.

pub mod settings;

pub use settings::{BlockingSettings, FilterList};
