use wl_search::{resolve_bang, DocKind, SearchDoc, SearchIndex, SearchOptions};

fn doc(id: u64, kind: DocKind, title: &str, url: &str, ts: u64) -> SearchDoc {
    SearchDoc {
        id,
        kind,
        title: title.into(),
        url: url.into(),
        keywords: vec![],
        timestamp: ts,
    }
}

fn seed() -> SearchIndex {
    let mut idx = SearchIndex::new();
    idx.add(doc(
        1,
        DocKind::History,
        "Rust programming language",
        "https://rust-lang.org/",
        1_000_000,
    ));
    idx.add(doc(
        2,
        DocKind::Bookmark,
        "Rust book",
        "https://doc.rust-lang.org/book/",
        1_000_000,
    ));
    idx.add(doc(
        3,
        DocKind::Tab,
        "Cargo - Rust Wiki",
        "https://en.wikipedia.org/wiki/Cargo",
        2_000_000,
    ));
    idx.add(doc(
        4,
        DocKind::Download,
        "rustc-nightly.tar.xz",
        "https://static.rust-lang.org/dist/rustc-nightly.tar.xz",
        1_500_000,
    ));
    let mut kw = doc(
        5,
        DocKind::Bookmark,
        "My search engine",
        "https://searx.example/",
        1_000_000,
    );
    kw.keywords = vec!["searx".into(), "!se".into()];
    idx.add(kw);
    idx
}

#[test]
fn keyword_exact_match_dominates() {
    let idx = seed();
    let res = idx.search("searx", &SearchOptions::default());
    assert_eq!(res.first().unwrap().doc.id, 5);
}

#[test]
fn title_token_beats_url_substring() {
    let idx = seed();
    let res = idx.search("rust", &SearchOptions::default());
    let ids: Vec<u64> = res.iter().map(|s| s.doc.id).collect();
    // both rust docs first (titles), download page (url-only) later
    assert!(ids.contains(&1) && ids.contains(&2));
    assert!(ids.iter().position(|&i| i == 4).unwrap() > ids.iter().position(|&i| i == 1).unwrap());
}

#[test]
fn recency_boost_lifts_recent_tabs() {
    let idx = seed();
    let mut opts = SearchOptions::default();
    opts.limit = 1;
    let res = idx.search("cargo wiki", &opts);
    assert_eq!(res.first().unwrap().doc.id, 3); // newest timestamp
}

#[test]
fn kind_filter_applies() {
    let idx = seed();
    let opts = SearchOptions {
        kinds: Some([DocKind::Download].into_iter().collect()),
        ..Default::default()
    };
    let res = idx.search("rustc", &opts);
    assert!(res.iter().all(|s| s.doc.kind == DocKind::Download));
}

#[test]
fn empty_and_garbage_queries_yield_nothing() {
    let idx = seed();
    assert!(idx.search("", &SearchOptions::default()).is_empty());
    assert!(idx
        .search("zzzznotfound", &SearchOptions::default())
        .is_empty());
}

#[test]
fn results_are_sorted_and_limited() {
    let idx = seed();
    let opts = SearchOptions {
        limit: 2,
        ..Default::default()
    };
    let res = idx.search("rust", &opts);
    assert!(res.len() <= 2);
    let scores: Vec<i64> = res.iter().map(|s| s.score).collect();
    let mut sorted = scores.clone();
    sorted.sort_by(|a, b| b.cmp(a));
    assert_eq!(scores, sorted);
}

#[test]
fn bangs_resolve_to_engine_urls() {
    let (bang, url) = resolve_bang("!yt rust conf").unwrap();
    assert_eq!(bang.keyword, "yt");
    assert_eq!(
        url,
        "https://www.youtube.com/results?search_query=rust%20conf"
    );

    let (bang, url) = resolve_bang("!d").unwrap();
    assert_eq!(bang.keyword, "d");
    assert!(url.ends_with("?q="));

    assert!(resolve_bang("not a bang").is_none());
    assert!(resolve_bang("!unknown x").is_none());
}

#[test]
fn bang_encoding_is_url_safe() {
    let (_, url) = resolve_bang("!d c++ & rust?").unwrap();
    assert!(url.contains("c%2B%2B%20%26%20rust%3F"));
    // The encoded tail must contain no raw unsafe characters.
    let tail = url.rsplit("?q=").next().unwrap();
    assert!(!tail.contains(' ') && !tail.contains('&') && !tail.contains('?'));
}
