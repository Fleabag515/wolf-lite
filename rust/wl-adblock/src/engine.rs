//! Engine wrapper around the `adblock` crate (Brave adblock-rust, MPL-2.0).
//!
//! Threading note: the underlying `adblock::Engine` is `!Send + !Sync` —
//! it must live on one thread. The future in-browser XPCOM service owns it
//! on the classification thread and talks to it via the service's queue;
//! this wrapper mirrors that ownership model (single owner, immutable ops).

use adblock::cosmetic_filter_cache::UrlSpecificResources;
use adblock::lists::ParseOptions;
use adblock::{Engine as InnerEngine, FilterSet};

/// Compiled blocking engine: network decisions + cosmetic filtering.
pub struct BlockingEngine {
    inner: InnerEngine,
}

impl BlockingEngine {
    /// Compile an engine from one or more filter lists (uBO/EasyList syntax).
    ///
    /// Unparseable rules are ignored by the parser (mirrors uBO behavior of
    /// discarding unsupported rules) — the compat harness in Phase 3 will
    /// quantify what's lost per list.
    pub fn from_lists(lists: impl IntoIterator<Item = String>) -> Self {
        let mut set = FilterSet::new(false);
        for list in lists {
            set.add_filter_list(list, ParseOptions::default());
        }
        BlockingEngine {
            inner: InnerEngine::new_with_filter_set(set),
        }
    }

    /// Should this network request be blocked?
    ///
    /// `page_url` is the top-level document making the request (used for
    /// `$domain=` exceptions and third-party checks). Returns `false` on
    /// unparseable requests — evaluation failure must never break browsing.
    pub fn block_request(&self, url: &str, page_url: &str, resource_type: &str) -> bool {
        match adblock::request::Request::new(url, page_url, resource_type, "GET") {
            Ok(req) => self.inner.check_network_request(&req).should_block(),
            Err(_) => false,
        }
    }

    /// Evaluate an already-constructed request (for callers that parse URLs
    /// themselves — e.g. the in-tree service holding preparsed necko data).
    pub fn check_prebuilt(&self, request: &adblock::request::Request) -> bool {
        self.inner.check_network_request(request).should_block()
    }

    /// Full network decision (blocking + exception + redirect/CSP hints).
    pub fn check_request(
        &self,
        url: &str,
        page_url: &str,
        resource_type: &str,
    ) -> adblock::blocker::BlockerResult {
        match adblock::request::Request::new(url, page_url, resource_type, "GET") {
            Ok(req) => self.inner.check_network_request(&req),
            Err(_) => adblock::blocker::BlockerResult::default(),
        }
    }

    /// Cosmetic hiding selectors that apply to `url` (sorted for determinism).
    pub fn hide_selectors_for(&self, url: &str) -> Vec<String> {
        let UrlSpecificResources { hide_selectors, .. } = self.inner.url_cosmetic_resources(url);
        let mut v: Vec<String> = hide_selectors.into_iter().collect();
        v.sort();
        v
    }

    /// Binary serialization for fast engine reloads (list update path).
    pub fn serialize(&self) -> Vec<u8> {
        self.inner.serialize()
    }

    /// Restore an engine from `serialize()` output.
    pub fn deserialize(serialized: &[u8]) -> Result<Self, adblock::engine::DeserializationError> {
        let mut inner = InnerEngine::default();
        inner.deserialize(serialized)?;
        Ok(BlockingEngine { inner })
    }
}
