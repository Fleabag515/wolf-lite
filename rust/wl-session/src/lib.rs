//! WolfLite session store.
//!
//! Goal: replace the hot path of Firefox's sessionstore with a small, fast,
//! crash-safe component. Design constraints:
//! - compact on-disk format (JSON now, binary later — format is versioned)
//! - atomic writes (tmp + rename) so a crash never truncates the session
//! - no implicit network, no external services
//!
//! Integration note: this crate is intentionally standalone; wiring into the
//! browser happens via a thin IPC layer decided in Phase 3.

pub mod model;
pub mod mozlz4;
pub mod store;

pub use model::{Session, Tab, Window, FORMAT_VERSION};
pub use mozlz4::{decompress, import_sessionstore, parse_sessionstore};
pub use store::{load, save};
