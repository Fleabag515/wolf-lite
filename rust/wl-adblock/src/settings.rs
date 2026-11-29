//! Filter list + blocking settings model.
//!
//! This is the configuration surface the browser UI will read/write; the
//! engine consumes compiled lists derived from it.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilterList {
    /// Stable identifier (e.g. "easylist", "ublock-filters").
    pub id: String,
    /// Human-readable name shown in settings.
    pub title: String,
    /// Where the list is fetched from.
    pub url: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

/// Default list set: uBO's core recommendations, minus region-specific lists
/// (added on demand).
pub fn default_lists() -> Vec<FilterList> {
    vec![
        FilterList {
            id: "easylist".into(),
            title: "EasyList".into(),
            url: "https://easylist.to/easylist/easylist.txt".into(),
            enabled: true,
        },
        FilterList {
            id: "easyprivacy".into(),
            title: "EasyPrivacy".into(),
            url: "https://easylist.to/easylist/easyprivacy.txt".into(),
            enabled: true,
        },
        FilterList {
            id: "ublock-filters".into(),
            title: "uBlock filters – Quick fixes".into(),
            url: "https://filters.adtidy.org/extension/ublock/filters/14.txt".into(),
            enabled: true,
        },
    ]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockingSettings {
    #[serde(default = "default_lists")]
    pub lists: Vec<FilterList>,
    /// Sites where blocking is disabled entirely ("trusted sites").
    #[serde(default)]
    pub exceptions: Vec<String>,
}

impl Default for BlockingSettings {
    fn default() -> Self {
        BlockingSettings {
            lists: default_lists(),
            exceptions: Vec::new(),
        }
    }
}

impl BlockingSettings {
    /// Whether blocking applies to `site` (exact match for now; suffix rules later).
    pub fn blocks(&self, site: &str) -> bool {
        !self.exceptions.iter().any(|e| e == site)
    }
}
