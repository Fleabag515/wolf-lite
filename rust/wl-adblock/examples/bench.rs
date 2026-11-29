//! Engine throughput benchmark — synthetic rule set, no network.
//!
//! Gives the p50/p95/p99 per-request match latency backing the plan metric
//! "URL filter match p95 < 50 µs". Run: cargo run --release --example bench

use std::time::{Duration, Instant};
use wl_adblock::BlockingEngine;

fn main() {
    let t0 = Instant::now();

    let mut text = String::with_capacity(1 << 16);
    for i in 0..600 {
        text.push_str(&format!("||ads{i}.example^$script\n"));
        text.push_str(&format!("||tracker{i}.example/img/*$image\n"));
    }
    for i in 0..300 {
        text.push_str(&format!("site{i}.example##.ad-slot-{i}\n"));
        text.push_str(&format!("site{i}.example##.banner-{i} > .inner\n"));
    }
    let engine = BlockingEngine::from_lists(vec![text]);
    println!("built engine (1800 rules) in {:?}", t0.elapsed());

    // Half the requests hit blocked domains, half hit clean ones.
    let mut requests = Vec::with_capacity(10_000);
    for i in 0..5_000 {
        let ad = format!("https://ads{}.example/imgs/ad{i}.js", i % 600);
        let clean = format!("https://clean{}.example/assets/style{i}.css", i % 600);
        for url in [ad, clean] {
            match adblock::request::Request::new(
                &url,
                "https://reader.example/feed",
                "script",
                "GET",
            ) {
                Ok(r) => requests.push(r),
                Err(e) => panic!("bench request {url} failed to parse: {e:?}"),
            }
        }
    }

    let mut durations = Vec::with_capacity(requests.len());
    let mut blocked = 0usize;
    for req in &requests {
        let start = Instant::now();
        let res = engine.check_prebuilt(req);
        durations.push(start.elapsed());
        if res {
            blocked += 1;
        }
    }
    durations.sort();

    let pct = |p: f64| -> Duration {
        let idx = (((durations.len() as f64) * p).ceil() as usize).saturating_sub(1);
        durations[idx.min(durations.len() - 1)]
    };
    let total: Duration = durations.iter().sum();
    let mean = total / durations.len() as u32;

    println!(
        "{} requests, {} blocked in {:.2?} total",
        requests.len(),
        blocked,
        total
    );
    println!(
        "mean {:>8.2?} | p50 {:>8.2?} | p95 {:>8.2?} | p99 {:>8.2?} | max {:>8.2?}",
        mean,
        pct(0.50),
        pct(0.95),
        pct(0.99),
        durations[durations.len() - 1]
    );
    println!(
        "throughput: {:.0} req/s",
        durations.len() as f64 / total.as_secs_f64()
    );
}
