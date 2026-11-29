//! Unified local search index.
//!
//! One box answers from history, bookmarks, open tabs, downloads, and
//! engines — zero network, computed locally (Search-Browser principle:
//! nothing leaves the machine until Enter).
//!
//! Scale note: linear scan with cheap scoring. At browser scale (100k+
//! history entries) we measure first, then optimize (trigram/ fst) — the
//! perf test here locks the <50 ms p95 budget at 10k docs.

use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DocKind {
    History,
    Bookmark,
    Tab,
    Download,
}

impl DocKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            DocKind::History => "history",
            DocKind::Bookmark => "bookmark",
            DocKind::Tab => "tab",
            DocKind::Download => "download",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SearchDoc {
    pub id: u64,
    pub kind: DocKind,
    pub title: String,
    pub url: String,
    /// Extra match terms (site-search keywords, tags). Bangs use "!" prefix.
    pub keywords: Vec<String>,
    /// Unix seconds (recency boost for history/tabs).
    pub timestamp: u64,
}

#[derive(Debug, Clone)]
pub struct SearchOptions {
    pub limit: usize,
    pub recency_boost: bool,
    /// None = all kinds.
    pub kinds: Option<HashSet<DocKind>>,
}

impl Default for SearchOptions {
    fn default() -> Self {
        SearchOptions {
            limit: 10,
            recency_boost: true,
            kinds: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScoredDoc {
    pub doc: SearchDoc,
    pub score: i64,
}

/// Pre-tokenized corpus. Tokens are lowercase alphanumeric runs.
#[derive(Debug, Default)]
pub struct SearchIndex {
    docs: Vec<SearchDoc>,
    tokens: Vec<Vec<String>>,
    url_lower: Vec<String>,
    title_lower: Vec<String>,
}

fn tokenize(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_string())
        .collect()
}

fn now_bucket(timestamp: u64, now: u64) -> i64 {
    let age = now.saturating_sub(timestamp);
    if age < 24 * 3600 {
        8
    } else if age < 7 * 24 * 3600 {
        4
    } else {
        0
    }
}

impl SearchIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, doc: SearchDoc) {
        self.tokens.push({
            let mut t = tokenize(&doc.title);
            t.extend(tokenize(&doc.url));
            t
        });
        self.title_lower.push(doc.title.to_lowercase());
        self.url_lower.push(doc.url.to_lowercase());
        self.docs.push(doc);
    }

    pub fn len(&self) -> usize {
        self.docs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.docs.is_empty()
    }

    /// Score one query against one doc. Higher = better.
    fn score(
        &self,
        i: usize,
        query_tokens: &[String],
        raw_query: &str,
        now: u64,
        opts: &SearchOptions,
    ) -> i64 {
        let doc = &self.docs[i];
        if let Some(kinds) = &opts.kinds {
            if !kinds.contains(&doc.kind) {
                return 0;
            }
        }

        let mut score = 0i64;
        // Exact keyword hit (site-search keywords, !bangs, tags) dominates.
        for kw in &doc.keywords {
            if kw.eq_ignore_ascii_case(raw_query) {
                score += 100;
            } else if kw.to_lowercase().starts_with(&raw_query.to_lowercase())
                && !raw_query.is_empty()
            {
                score += 40;
            }
        }

        let mut title_matched = 0usize;
        for q in query_tokens {
            // Title token: exact or prefix.
            if self.tokens[i].iter().any(|t| t == q) {
                score += 30;
                title_matched += 1;
            } else if self.tokens[i].iter().any(|t| t.starts_with(q.as_str())) {
                score += 18;
                title_matched += 1;
            }
            // URL substring is the weakest signal.
            if self.url_lower[i].contains(q.as_str()) {
                score += 10;
            }
        }
        // All query tokens matched in title → cohesion bonus.
        if !query_tokens.is_empty() && title_matched == query_tokens.len() {
            score += 15;
        }
        // Raw substring in title (single-token queries like "rust").
        if self.title_lower[i].contains(raw_query) {
            score += 20;
        }
        if opts.recency_boost {
            score += now_bucket(doc.timestamp, now);
        }
        score
    }

    /// Local-only ranked results. Never touches the network.
    pub fn search(&self, query: &str, opts: &SearchOptions) -> Vec<ScoredDoc> {
        let query = query.trim();
        if query.is_empty() {
            return Vec::new();
        }
        let query_tokens = tokenize(query);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let mut scored: Vec<ScoredDoc> = self
            .docs
            .iter()
            .enumerate()
            .map(|(i, d)| ScoredDoc {
                doc: d.clone(),
                score: self.score(i, &query_tokens, query, now, opts),
            })
            .filter(|s| s.score > 0)
            .collect();
        scored.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.doc.id.cmp(&b.doc.id)));
        scored.truncate(opts.limit);
        scored
    }
}
