//! Session pipeline comparison: Firefox's mozlz4 pipeline vs wl-session's
//! compressed store, on the same generated session.
//! Run: cargo run -p wl-session --example session_bench [n_tabs]
//!
//! Each op runs ITERATIONS times; we report median and min — single-shot
//! timings on Windows include antivirus file-scan noise that would skew a
//! one-and-done measurement.

use std::time::{Duration, Instant};
use wl_session::{Session, Tab, Window};

const ITERATIONS: usize = 15;

fn gen_session(n_tabs: usize) -> Session {
    let tabs: Vec<Tab> = (0..n_tabs)
        .map(|i| Tab {
            id: i as u64,
            url: format!("https://site{}.example/article/{i}?utm=bench", i % 97),
            title: format!(
                "Article {i} — On the performance of session restore in tabbed browsers"
            ),
            pinned: i % 7 == 0,
            discarded: i % 3 == 0,
        })
        .collect();
    Session::new(vec![Window { tabs, active: 0 }])
}

/// Firefox-shaped JSON (sessionstore-like) + lz4 block, like .jsonlz4.
fn firefox_pipeline_bytes(session: &Session) -> Vec<u8> {
    let windows: Vec<serde_json::Value> = session
        .windows
        .iter()
        .map(|w| {
            serde_json::json!({ "tabs": w.tabs.iter().map(|t| serde_json::json!({
                "entries": [{"url": t.url, "title": t.title}],
                "index": 1, "pinned": t.pinned, "hidden": t.discarded,
            })).collect::<Vec<_>>() })
        })
        .collect();
    let json = serde_json::to_string(&serde_json::json!({ "windows": windows })).unwrap();
    let mut raw = Vec::new();
    raw.extend_from_slice(b"mozLz40\0");
    raw.extend_from_slice(&(json.len() as u32).to_le_bytes());
    raw.extend_from_slice(&lz4_flex::block::compress(json.as_bytes()));
    raw
}

fn timed<F: FnMut()>(mut f: F) -> Vec<Duration> {
    (0..ITERATIONS)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed()
        })
        .collect()
}

fn report(label: &str, samples: &[Duration]) -> Duration {
    let mut sorted = samples.to_vec();
    sorted.sort();
    let median = sorted[sorted.len() / 2];
    let min = sorted[0];
    println!("{label:<38} median {median:>10.2?}   min {min:>10.2?}");
    median
}

fn main() {
    let n_tabs: usize = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(50);
    let session = gen_session(n_tabs);

    // --- wl-session store ---
    let dir = std::env::temp_dir().join("wl-session-bench");
    let path = dir.join("bench.session.json");
    let samples_save = timed(|| wl_session::save(&session, &path).expect("save"));
    let our_size = std::fs::metadata(&path).unwrap().len();
    let samples_load = timed(|| {
        let s = wl_session::load(&path).expect("load");
        assert_eq!(s.tab_count(), n_tabs);
    });

    // --- Firefox pipeline ---
    let fx_raw = firefox_pipeline_bytes(&session);
    let samples_fx = timed(|| {
        let json = wl_session::decompress(&fx_raw).expect("decompress");
        let s =
            wl_session::parse_sessionstore(&std::str::from_utf8(&json).unwrap()).expect("parse");
        assert_eq!(s.tab_count(), n_tabs);
    });

    println!("== {n_tabs} tabs, {ITERATIONS} iterations, release profile ==");
    report("wl-session save (atomic+compress)", &samples_save);
    report("wl-session load (decompress+parse)", &samples_load);
    report("firefox decompress+parse", &samples_fx);
    println!(
        "sizes: wl-session {:?} | firefox {:?} (compressed)",
        ByteSize(our_size),
        ByteSize(fx_raw.len() as u64)
    );
}

struct ByteSize(u64);

impl std::fmt::Debug for ByteSize {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.0 > 1 << 20 {
            write!(f, "{:.1} MiB", self.0 as f64 / (1 << 20) as f64)
        } else {
            write!(f, "{:.1} KiB", self.0 as f64 / 1024.0)
        }
    }
}
