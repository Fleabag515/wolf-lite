//! Session data model.

use serde::{Deserialize, Serialize};

/// Bump when the on-disk format changes incompatibly.
pub const FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tab {
    pub id: u64,
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub pinned: bool,
    /// Discarded tabs have no live content process (lazy restore candidates).
    #[serde(default)]
    pub discarded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    pub tabs: Vec<Tab>,
    /// Index into `tabs` of the selected tab.
    pub active: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub version: u32,
    pub windows: Vec<Window>,
    /// Unix epoch millis; set by the store on save.
    pub saved_at: u64,
}

impl Session {
    pub fn new(windows: Vec<Window>) -> Self {
        Session {
            version: FORMAT_VERSION,
            windows,
            saved_at: 0,
        }
    }

    /// Total tab count across windows — bench metric unit.
    pub fn tab_count(&self) -> usize {
        self.windows.iter().map(|w| w.tabs.len()).sum()
    }
}
