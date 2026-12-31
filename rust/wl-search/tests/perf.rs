//! Latency budget test: unified search must stay under the plan's 50 ms p95
//! at 10k docs. Expect microseconds; the assert guards regressions.

use std::time::Instant;
use wl_search::suggest::{self, Visit};
use wl_search::{DocKind, SearchDoc, SearchIndex, SearchOptions};

#[test]
fn p95_under_50ms_at_10k_docs() {
    let mut idx = SearchIndex::new();
    for i in 0..10_000 {
        idx.add(SearchDoc {
            id: i,
            kind: if i % 3 == 0 {
                DocKind::History
            } else {
                DocKind::Bookmark
            },
            title: format!("Page {i} — example article about topic{}", i % 50),
            url: format!("https://site{i}.example/article/{i}"),
            keywords: vec![],
            timestamp: 1_700_000_000 + i,
        });
    }

    let mut durations = Vec::with_capacity(1_000);
    for q in 0..1_000 {
        let query = format!("topic{} article", q % 50);
        let start = Instant::now();
        let res = idx.search(&query, &SearchOptions::default());
        durations.push((start.elapsed(), !res.is_empty()));
    }
    durations.sort_by_key(|(d, _)| *d);
    let p95 = durations[(durations.len() as f64 * 0.95) as usize - 1].0;
    let hits = durations.iter().filter(|(_, h)| *h).count();

    println!("p95 over 10k docs: {p95:?} ({hits}/1000 queries hit)");
    assert!(
        p95.as_millis() < 50,
        "search p95 regressed past budget: {p95:?}"
    );
    assert!(hits > 990, "expected hits, got {hits}/1000");
}

/// At every key, with as long a history as WolfLite keeps.
#[test]
fn suggestions_from_a_full_history_are_quick() {
    let pages: Vec<_> = (0..20_000)
        .map(|i| (format!("Some page title number {i}"), format!("https://www.site{}.example/path/to/article-{i}", i % 400)))
        .collect();
    let mut took = Vec::new();
    // (A build for debugging is many times slower: there it only has to find the right pages.)
    let rounds = if cfg!(debug_assertions) { 1 } else { 10 };
    for q in ["s", "site12", "page title 77", "zzqq"].repeat(rounds) {
        let mut visits = pages.iter().map(|(title, url)| Visit { title, url, ts: 1_700_000_000 });
        let start = Instant::now();
        let found = suggest::local(q, &mut visits, &[], &[], 1_700_000_000);
        took.push(start.elapsed());
        assert_eq!(found.pages.is_empty(), q == "zzqq", "{q}");
    }
    took.sort();
    let median = took[took.len() / 2];
    println!("suggestions from 20,000 pages: median {median:?}");
    assert!(cfg!(debug_assertions) || median.as_millis() < 50, "too slow to run at every key: {median:?}");
}

/// Built like the rest ("z"), suggestions are slower than the budget above can tell on a
/// busy machine; see the comment there.
#[test]
fn what_runs_at_every_key_is_not_built_for_size_only() {
    let workspace = include_str!("../../Cargo.toml").replace("\r\n", "\n");
    for name in ["wl-search", "serde_json", "serde_core", "miniz_oxide", "wl-adblock", "adblock"] {
        let level = workspace.lines().find_map(|l| l.strip_prefix(&format!("{name}.opt-level = ")));
        assert!(level.is_some_and(|l| l != "\"z\""), "{name}: {level:?}");
    }
}
