//! Real filter-list benchmark: build the engine from production lists
//! (EasyList + EasyPrivacy), report parse/compat stats and match latency.
//!
//! Run: cargo run --release -p wl-adblock --example list_bench -- <list.txt>...
//! (falls back to synthetic rules if no paths given)

use std::time::Instant;
use wl_adblock::BlockingEngine;

fn main() {
    let paths: Vec<String> = std::env::args().skip(1).collect();

    if paths.is_empty() {
        eprintln!("usage: list_bench <easylist.txt> [more lists...]");
        std::process::exit(1);
    }

    let mut lists = Vec::new();
    let mut total_lines = 0usize;
    for p in &paths {
        let text = std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{p}: {e}"));
        total_lines += text.lines().count();
        lists.push(text);
    }
    println!("loaded {} list(s): {total_lines} raw lines", paths.len());

    let t = Instant::now();
    let engine = BlockingEngine::from_lists(lists);
    let build = t.elapsed();
    println!("engine build: {:.2?}", build);

    // Realistic traffic: mix of ad/tracker hosts seen in EasyList-style rules
    // and benign hosts, scripts/images/xhr.
    let hosts_blocked = [
        "pagead2.googlesyndication.com",
        "google-analytics.com",
        "googletagmanager.com",
        "ad.doubleclick.net",
        "securepubads.g.doubleclick.net",
        "connect.facebook.net",
        "static.ads-twitter.com",
        "s.amazon-adsystem.com",
        "ads.rubiconproject.com",
        "pixel.quantserve.com",
        "cdn.taboola.com",
        "widgets.outbrain.com",
        "c.bing.com",
        "px.ads.linkedin.com",
        "events.redditmedia.com",
        "hotjar.com",
        "criteo.com",
        "scorecardresearch.com",
        "adservice.google.com",
        "z.moatads.com",
    ];
    let hosts_clean = [
        "www.wikipedia.org",
        "github.com",
        "www.rust-lang.org",
        "cdn.jsdelivr.net",
        "fonts.googleapis.com",
        "api.github.com",
        "news.ycombinator.com",
        "en.wikipedia.org",
        "static.crates.io",
        "www.mozilla.org",
    ];
    let types = [
        "script",
        "image",
        "xmlhttprequest",
        "subdocument",
        "stylesheet",
    ];

    let mut requests = Vec::new();
    for i in 0..2_000 {
        let h = if i % 2 == 0 {
            hosts_blocked[i / 2 % hosts_blocked.len()]
        } else {
            hosts_clean[i / 2 % hosts_clean.len()]
        };
        let ty = types[i % types.len()];
        requests.push((
            format!("https://{}/{}{}/asset-{}.js", h, ty, i % 7, i),
            format!("https://www.news-site{}.example/article/{i}", i % 13),
            ty.to_string(),
        ));
    }

    // Prebuild requests outside the timing loop (engine match only).
    let prebuilt: Vec<_> = requests
        .iter()
        .filter_map(|(url, page, ty)| adblock::request::Request::new(url, page, ty, "GET").ok())
        .collect();

    let mut blocked = 0usize;
    let t = Instant::now();
    for req in &prebuilt {
        if engine.check_prebuilt(req) {
            blocked += 1;
        }
    }
    let total = t.elapsed();
    let mut per: Vec<_> = prebuilt
        .iter()
        .map(|req| {
            let t = Instant::now();
            engine.check_prebuilt(req);
            t.elapsed()
        })
        .collect();
    per.sort();
    let pct = |p: f64| -> std::time::Duration {
        let idx = (((per.len() as f64) * p).ceil() as usize).saturating_sub(1);
        per[idx.min(per.len() - 1)]
    };

    println!(
        "{} requests: {} blocked in {:.2?} total ({:.0} req/s)",
        prebuilt.len(),
        blocked,
        total,
        prebuilt.len() as f64 / total.as_secs_f64()
    );
    println!(
        "match latency: p50 {:>8.2?} | p95 {:>8.2?} | p99 {:>8.2?} | max {:>8.2?}",
        pct(0.50),
        pct(0.95),
        pct(0.99),
        per[per.len() - 1]
    );

    // Cosmetic check on a real-ish page.
    let sel = engine.hide_selectors_for("https://www.news-site.example/article");
    println!(
        "cosmetic selectors for a random page: {} (domain-specific rules only)",
        sel.len()
    );
}
