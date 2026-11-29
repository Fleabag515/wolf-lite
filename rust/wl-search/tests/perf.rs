//! Latency budget test: unified search must stay under the plan's 50 ms p95
//! at 10k docs. Expect microseconds; the assert guards regressions.

use std::time::Instant;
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
