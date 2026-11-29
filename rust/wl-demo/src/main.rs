//! WolfLite interactive component demo.
//!
//! A small HTTP server that drives the REAL WolfLite components:
//! - wl-adblock: blocking decisions + cosmetic selectors (engine lives on
//!   its own thread, queried via message-passing — the same ownership model
//!   the in-tree XPCOM service will use, since adblock::Engine is !Send)
//! - wl-sponsorblock: live k-anonymity queries + TTL cache + skip decisions
//! - wl-search: unified local search over seeded history/bookmarks/tabs
//! - wl-session: 50-tab save/load benchmark on the compressed store
//!
//! Zero heavy dependencies: std TCP server, thread-per-connection I/O,
//! engine work funneled to its owning thread.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use wl_adblock::BlockingEngine;
use wl_search::{DocKind, SearchDoc, SearchIndex, SearchOptions};
use wl_sponsorblock::{
    active_mute_segment, active_skip_segment, hash_prefix, next_skip_target, now_unix,
    SegmentCache, SbClient, SkipConfig, DEFAULT_PREFIX_CHARS,
};

const INDEX_HTML: &str = include_str!("../assets/index.html");
const DEFAULT_PORT: u16 = 8080;

// ---------------------------------------------------------------------------
// Blocking engine thread (adblock::Engine is !Send — it lives here alone)
// ---------------------------------------------------------------------------

enum EngineQuery {
    Block {
        url: String,
        page: String,
        rtype: String,
        reply: Sender<bool>,
    },
    Hide {
        page: String,
        reply: Sender<Vec<String>>,
    },
}

const DEMO_RULES: &str = "\
||doubleclick.net^
||google-analytics.com^
||googletagmanager.com^
||connect.facebook.net^
||scorecardresearch.com^
||hotjar.com^
||criteo.com^
||criteo.net^
||outbrain.com^
||taboola.com^
||ads.example^$script
||tracker.example^
@@||cdn.example^$domain=news.example
example.org##.ad-slot
example.org##.banner-ad
##.sponsored-content
##.ad-banner
##.tracking-pixel
example.com#@#.promo-box
";

fn spawn_engine() -> Sender<EngineQuery> {
    let (tx, rx) = mpsc::channel::<EngineQuery>();
    std::thread::spawn(move || {
        let engine = BlockingEngine::from_lists(vec![DEMO_RULES.to_string()]);
        for q in rx {
            match q {
                EngineQuery::Block { url, page, rtype, reply } => {
                    let _ = reply.send(engine.block_request(&url, &page, &rtype));
                }
                EngineQuery::Hide { page, reply } => {
                    let _ = reply.send(engine.hide_selectors_for(&page));
                }
            }
        }
    });
    tx
}

// ---------------------------------------------------------------------------
// SponsorBlock state (client + TTL cache behind a mutex)
// ---------------------------------------------------------------------------

struct SbState {
    client: SbClient,
    cache: Mutex<SegmentCache>,
    config: SkipConfig,
}

impl SbState {
    fn new() -> Self {
        SbState {
            client: SbClient::new(),
            cache: Mutex::new(SegmentCache::load(&cache_path()).unwrap_or_default()),
            config: SkipConfig::default(),
        }
    }

    /// Fresh segments for a video: cache first, live k-anonymity query on miss.
    fn segments_for(&self, video_id: &str) -> Result<wl_sponsorblock::VideoSegments, String> {
        let now = now_unix();
        if let Some(hit) = self.cache.lock().unwrap().get_fresh(video_id, now, wl_sponsorblock::DEFAULT_TTL_SECS) {
            return Ok(hit.clone());
        }
        let (_prefix, videos) = self
            .client
            .fetch_segments(video_id)
            .map_err(|e| format!("sponsorblock fetch failed: {e:?}"))?;
        let hit = videos
            .iter()
            .find(|v| v.video_id == video_id)
            .cloned()
            .unwrap_or(wl_sponsorblock::VideoSegments {
                video_id: video_id.to_string(),
                segments: vec![],
            });
        self.cache
            .lock()
            .unwrap()
            .put(&hash_prefix(video_id, DEFAULT_PREFIX_CHARS), videos, now);
        let _ = self.cache.lock().unwrap().save(&cache_path());
        Ok(hit)
    }
}

fn cache_path() -> std::path::PathBuf {
    std::env::temp_dir().join("wl-demo").join("sb-cache.json")
}

// ---------------------------------------------------------------------------
// Unified search seed data
// ---------------------------------------------------------------------------

fn seeded_index() -> SearchIndex {
    let now = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut idx = SearchIndex::new();
    let entries: &[(&str, &str, DocKind)] = &[
        ("Rust programming language", "https://www.rust-lang.org/", DocKind::Bookmark),
        ("The Rust book — ownership and borrowing", "https://doc.rust-lang.org/book/ch04-00-understanding-ownership.html", DocKind::Bookmark),
        ("Mozilla Bug 2013888 — content classifier", "https://bugzilla.mozilla.org/show_bug.cgi?id=2013888", DocKind::History),
        ("Brave adblock-rust repository", "https://github.com/brave/adblock-rust", DocKind::History),
        ("uBlock Origin on GitHub", "https://github.com/gorhill/uBlock", DocKind::Bookmark),
        ("SponsorBlock — skip sponsor segments", "https://sponsor.ajay.app/", DocKind::Bookmark),
        ("LibreWolf — privacy browser", "https://librewolf.net/", DocKind::Tab),
        ("Search — a small, fast, quiet browser", "https://searchbrowser.app/", DocKind::Tab),
        ("Codeberg — librewolf source", "https://codeberg.org/librewolf/source", DocKind::Tab),
        ("Firefox build documentation", "https://firefox-source-docs.mozilla.org/setup/configuring_build_options.html", DocKind::History),
        ("PGO — profile-guided optimization docs", "https://firefox-source-docs.mozilla.org/build/buildsystem/pgo.html", DocKind::History),
        ("EasyList filter subscription", "https://easylist.to/easylist/easylist.txt", DocKind::Download),
        ("wolf-lite session bench results", "https://bench.internal/wolf-session-50tabs", DocKind::History),
        ("CSS user sheets and content blocking", "https://developer.mozilla.org/en-US/docs/Web/CSS", DocKind::History),
        ("Cargo book — crates and workspaces", "https://doc.rust-lang.org/cargo/", DocKind::Bookmark),
        ("MZLZ4 — Firefox session format notes", "https://developer.mozilla.org/docs/Archive/Mozilla/MozLZ4", DocKind::History),
        ("Serde JSON — Rust serialization", "https://serde.rs/", DocKind::History),
        ("lz4_flex — pure rust lz4", "https://github.com/Pleczer/lz4-flex", DocKind::History),
        ("UniFFI — generating Rust bindings", "https://mozilla.github.io/uniffi-rs/", DocKind::History),
        ("NSIS installer for WolfLite builds", "https://nsis.sourceforge.io/", DocKind::Download),
    ];
    for (i, (title, url, kind)) in entries.iter().enumerate() {
        idx.add(SearchDoc {
            id: i as u64 + 1,
            kind: *kind,
            title: (*title).to_string(),
            url: (*url).to_string(),
            keywords: vec![],
            timestamp: now - (i as u64 + 1) * 3600,
        });
    }
    idx
}

// ---------------------------------------------------------------------------
// HTTP plumbing (small, honest, std-only)
// ---------------------------------------------------------------------------

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                if let (Some(h), Some(l)) = (
                    bytes.get(i + 1).and_then(|b| (*b as char).to_digit(16)),
                    bytes.get(i + 2).and_then(|b| (*b as char).to_digit(16)),
                ) {
                    out.push((h * 16 + l) as u8);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_query(raw: &str) -> Vec<(String, String)> {
    raw.split('&')
        .filter(|p| !p.is_empty())
        .map(|pair| match pair.split_once('=') {
            Some((k, v)) => (percent_decode(k), percent_decode(v)),
            None => (percent_decode(pair), String::new()),
        })
        .collect()
}

fn query_get<'a>(params: &'a [(String, String)], key: &str) -> Option<&'a str> {
    params.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

fn respond(stream: &mut TcpStream, status: &str, content_type: &str, body: &str) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
}

fn json_ok(stream: &mut TcpStream, value: serde_json::Value) {
    respond(stream, "200 OK", "application/json", &value.to_string());
}

fn json_err(stream: &mut TcpStream, msg: &str) {
    json_ok(stream, serde_json::json!({ "error": msg }));
}

fn handle_client(
    mut stream: TcpStream,
    engine_tx: &Sender<EngineQuery>,
    sb: &Arc<SbState>,
    index: &Arc<SearchIndex>,
) {
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() {
        return;
    }
    // Drain headers (we only care about the request line for this demo).
    let mut line = String::new();
    while reader.read_line(&mut line).is_ok() && line != "\r\n" && !line.is_empty() {
        line.clear();
    }

    let mut parts = request_line.split_whitespace();
    let _method = parts.next().unwrap_or("GET");
    let path = parts.next().unwrap_or("/");
    let (route, query_raw) = path.split_once('?').unwrap_or((path, ""));
    let params = parse_query(query_raw);

    match route {
        "/" => respond(&mut stream, "200 OK", "text/html; charset=utf-8", INDEX_HTML),
        "/api/block" => {
            let url = query_get(&params, "url").unwrap_or("").to_string();
            let page = query_get(&params, "page").unwrap_or("").to_string();
            let rtype = query_get(&params, "type").unwrap_or("script").to_string();
            let (tx, rx) = mpsc::channel();
            let sent = engine_tx
                .send(EngineQuery::Block { url: url.clone(), page: page.clone(), rtype: rtype.clone(), reply: tx })
                .is_ok();
            let blocked = if sent { rx.recv().unwrap_or(false) } else { false };
            let (tx2, rx2) = mpsc::channel();
            let _ = engine_tx.send(EngineQuery::Hide { page: page.clone(), reply: tx2 });
            let selectors = rx2.recv().unwrap_or_default();
            json_ok(
                &mut stream,
                serde_json::json!({ "url": url, "page": page, "type": rtype, "blocked": blocked, "hide_selectors": selectors }),
            );
        }
        "/api/sb" => {
            let Some(video) = query_get(&params, "video").filter(|v| !v.is_empty()) else {
                return json_err(&mut stream, "missing ?video=");
            };
            match sb.segments_for(video) {
                Ok(segments) => {
                    let duration = segments
                        .segments
                        .iter()
                        .map(|s| s.end.max(s.start))
                        .fold(0.0f64, f64::max)
                        .max(60.0);
                    json_ok(
                        &mut stream,
                        serde_json::json!({
                            "video": segments.video_id,
                            "duration": duration,
                            "segments": segments.segments.iter().map(|s| serde_json::json!({
                                "category": s.category.as_str(),
                                "action": s.action.as_str(),
                                "start": s.start,
                                "end": s.end,
                                "skippable": sb.config.enabled.contains(&s.category) && s.action == wl_sponsorblock::ActionType::Skip,
                            })).collect::<Vec<_>>(),
                        }),
                    );
                }
                Err(e) => json_err(&mut stream, &e),
            }
        }
        "/api/sb/decision" => {
            let video = query_get(&params, "video").unwrap_or("");
            let t: f64 = query_get(&params, "t").and_then(|v| v.parse().ok()).unwrap_or(0.0);
            let segments = sb.cache.lock().unwrap().get_fresh(video, now_unix(), wl_sponsorblock::DEFAULT_TTL_SECS).cloned();
            match segments {
                None => json_ok(&mut stream, serde_json::json!({ "action": "none", "reason": "not cached" })),
                Some(v) => {
                    let skip = active_skip_segment(&v.segments, t, &sb.config);
                    let mute = active_mute_segment(&v.segments, t, &sb.config);
                    let upcoming = wl_sponsorblock::next_upcoming_skip_start(&v.segments, t, &sb.config);
                    let action = if let Some(s) = skip {
                        serde_json::json!({ "action": "skip", "jump_to": next_skip_target(&v.segments, t, &sb.config), "category": s.category.as_str() })
                    } else if mute.is_some() {
                        serde_json::json!({ "action": "mute" })
                    } else {
                        serde_json::json!({ "action": "none", "next_skip_in": upcoming.map(|s| s - t) })
                    };
                    json_ok(&mut stream, action);
                }
            }
        }
        "/api/search" => {
            let q = query_get(&params, "q").unwrap_or("");
            let results = index.search(q, &SearchOptions::default());
            let bang = wl_search::resolve_bang(q);
            json_ok(
                &mut stream,
                serde_json::json!({
                    "query": q,
                    "results": results.iter().map(|s| serde_json::json!({
                        "kind": s.doc.kind.as_str(),
                        "title": s.doc.title,
                        "url": s.doc.url,
                        "score": s.score,
                    })).collect::<Vec<_>>(),
                    "bang": bang.map(|(b, url)| serde_json::json!({ "engine": b.name, "url": url })),
                }),
            );
        }
        "/api/session/bench" => {
            let tabs: usize = query_get(&params, "tabs").and_then(|v| v.parse().ok()).unwrap_or(50);
            let tabs = tabs.clamp(1, 2000);
            let dir = std::env::temp_dir().join("wl-demo").join("session-bench");
            let path = dir.join("demo.session.json");
            let session = gen_session(tabs);
            let iters = 7;
            // Warmup (untimed): primes OS file + antivirus scan caches.
            if wl_session::save(&session, &path).is_err() {
                return json_err(&mut stream, "save failed");
            }
            if wl_session::load(&path).is_err() {
                return json_err(&mut stream, "load failed");
            }
            // Time all saves first, then all loads — interleaving them would
            // time antivirus re-scans of freshly rewritten files instead of
            // the store (same protocol as examples/session_bench.rs).
            let mut saves = Vec::new();
            for _ in 0..iters {
                let t = Instant::now();
                if wl_session::save(&session, &path).is_err() {
                    return json_err(&mut stream, "save failed");
                }
                saves.push(t.elapsed());
            }
            let mut loads = Vec::new();
            for _ in 0..iters {
                let t = Instant::now();
                match wl_session::load(&path) {
                    Ok(s) if s.tab_count() == tabs => loads.push(t.elapsed()),
                    _ => return json_err(&mut stream, "load failed"),
                }
            }
            saves.sort();
            loads.sort();
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            json_ok(
                &mut stream,
                serde_json::json!({
                    "tabs": tabs,
                    "iterations": iters,
                    "save_median_ms": saves[iters / 2].as_secs_f64() * 1000.0,
                    "load_median_us": loads[iters / 2].as_secs_f64() * 1e6,
                    "file_bytes": size,
                }),
            );
        }
        _ => respond(&mut stream, "404 Not Found", "text/plain", "not found"),
    }
}

fn gen_session(n_tabs: usize) -> wl_session::Session {
    let tabs: Vec<wl_session::Tab> = (0..n_tabs)
        .map(|i| wl_session::Tab {
            id: i as u64,
            url: format!("https://site{}.example/article/{i}", i % 97),
            title: format!("Article {i} — session restore in tabbed browsers"),
            pinned: i % 7 == 0,
            discarded: i % 3 == 0,
        })
        .collect();
    wl_session::Session::new(vec![wl_session::Window { tabs, active: 0 }])
}

fn main() {
    let port: u16 = std::env::args()
        .nth(1)
        .and_then(|p| p.parse().ok())
        .unwrap_or(DEFAULT_PORT);
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot bind 127.0.0.1:{port}: {e}");
            std::process::exit(1);
        }
    };

    let engine_tx = spawn_engine();
    let sb = Arc::new(SbState::new());
    let index = Arc::new(seeded_index());

    println!("WolfLite component demo — http://127.0.0.1:{port}");
    println!("Components live: wl-adblock (engine thread), wl-sponsorblock (live k-anonymity client), wl-search (local index), wl-session (compressed store)");
    println!("Ctrl+C to stop.");

    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let engine_tx = engine_tx.clone();
        let sb = Arc::clone(&sb);
        let index = Arc::clone(&index);
        std::thread::spawn(move || handle_client(stream, &engine_tx, &sb, &index));
    }
}
