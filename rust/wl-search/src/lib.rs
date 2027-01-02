//! LiteWolf unified local search.
//!
//! The search-first UX core (Phase 5): one field answering from history,
//! bookmarks, open tabs and downloads. All matching is local; nothing is sent
//! anywhere until the user presses Enter.

pub mod index;
pub mod suggest;

pub use index::{DocKind, ScoredDoc, SearchDoc, SearchIndex, SearchOptions};
