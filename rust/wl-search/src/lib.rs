//! WolfLite unified local search.
//!
//! The search-first UX core (Phase 5): one field answering from history,
//! bookmarks, open tabs, downloads, and configured engines. All matching is
//! local; nothing is sent anywhere until the user presses Enter.

pub mod bang;
pub mod index;

pub use bang::{resolve_bang, Bang, BANGS};
pub use index::{DocKind, ScoredDoc, SearchDoc, SearchIndex, SearchOptions};
