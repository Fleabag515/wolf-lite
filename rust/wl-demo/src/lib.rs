//! WolfLite component server.
//!
//! Serves the real components over a small std-only HTTP API:
//! - wl-adblock: blocking decisions + cosmetic selectors (engine owns a
//!   dedicated thread; queries go through message-passing — the ownership
//!   model the in-tree XPCOM service will use, since adblock::Engine is !Send)
//! - wl-sponsorblock: live k-anonymity queries + TTL cache + skip decisions
//! - wl-search: unified local search, fed live by browsing history
//! - wl-session: save/restore bench on the compressed store
//! - navigation plumbing for the wolf-shell windowed browser:
//!   goto/next-nav (long poll)/current-url/page-defense
//!
//! `spawn(port)` starts everything on background threads and returns a handle.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use wl_adblock::BlockingEngine;
use wl_search::{DocKind, SearchDoc, SearchIndex, SearchOptions};
use wl_sponsorblock::{
    active_mute_segment, active_skip_segment, hash_prefix, next_skip_target, now_unix, SbClient,
    SegmentCache, SkipConfig, DEFAULT_PREFIX_CHARS,
};

pub mod pages {
    pub const DEMO: &str = include_str!("../assets/index.html");
    pub const CHROME: &str = include_str!("../assets/chrome.html");
    pub const START: &str = include_str!("../assets/start.html");
    pub const HISTORY: &str = include_str!("../assets/history.html");
    pub const SETTINGS: &str = include_str!("../assets/settings.html");
    pub const ABOUT: &str = include_str!("../assets/about.html");
    pub const BOOKMARKS: &str = include_str!("../assets/bookmarks.html");
    pub const IMPORT: &str = include_str!("../assets/import.html");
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

// ---------------------------------------------------------------------------
// Settings (persisted) + browsing history
// ---------------------------------------------------------------------------

/// User settings, persisted to disk. The UI edits this; the defense layer
/// and SponsorBlock config read it live.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Settings {
    /// Sites where blocking is disabled (hostname or suffix).
    #[serde(default)]
    pub exceptions: Vec<String>,
    /// SponsorBlock categories that auto-skip (wire names).
    #[serde(default = "default_sb_categories")]
    pub sb_skip_categories: Vec<String>,
    /// Dim bright pages (background-only; media untouched).
    #[serde(default)]
    pub dim_on: bool,
    /// Dim strength in percent (applied to the whitest backgrounds).
    #[serde(default = "default_dim_strength")]
    pub dim_strength: u8,
    /// Check for updates automatically (one plain GET of a static signed file).
    #[serde(default = "default_true")]
    pub update_check: bool,
}

fn default_true() -> bool {
    true
}

fn default_dim_strength() -> u8 {
    16
}

fn default_sb_categories() -> Vec<String> {
    wl_sponsorblock::SkipConfig::default()
        .enabled
        .iter()
        .map(|c| c.as_str().to_string())
        .collect()
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            exceptions: Vec::new(),
            sb_skip_categories: default_sb_categories(),
            dim_on: false,
            dim_strength: default_dim_strength(),
            update_check: true,
        }
    }
}

impl Settings {
    fn path() -> std::path::PathBuf {
        data_dir().join("settings.json")
    }

    pub fn load() -> Self {
        std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        write_atomic(&Self::path(), &serde_json::to_vec_pretty(self)?)
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct HistoryEntry {
    pub title: String,
    pub url: String,
    pub ts: u64,
}

/// Demo rule-set counts for the stats page (honest: this is the shell's
/// demo rule set, not EasyList — see /api/stats consumers).
fn rule_counts(rules: &str) -> (usize, usize) {
    let mut network = 0;
    let mut cosmetic = 0;
    for line in rules.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('!') || l.starts_with("@@") && l.contains("##") {
            continue;
        }
        if l.contains("##") || l.contains("#@#") {
            cosmetic += 1;
        } else if !l.starts_with("@@") {
            network += 1;
        }
    }
    (network, cosmetic)
}

// ---------------------------------------------------------------------------
// Shell integration: tabs, bookmarks, window commands
// ---------------------------------------------------------------------------

/// Commands the web-server sends to the native shell (tao/wry window owner).
#[derive(Debug, Clone)]
pub enum ShellCommand {
    /// Create a webview for a new tab and load `url`.
    NewTab { tab_id: u64, url: String },
    /// Show `tab_id`'s webview, hide the previously active one.
    ActivateTab { tab_id: u64 },
    /// Destroy `tab_id`'s webview.
    CloseTab { tab_id: u64 },
    /// Navigate `tab_id`'s webview to `url`.
    NavigateTab { tab_id: u64, url: String },
    /// Split view: show `left` and `right` side-by-side; `right: None`
    /// returns to a single visible tab (SearchBrowser-parity feature).
    SplitLayout { left: u64, right: Option<u64> },
    WindowMinimize,
    WindowMaximizeToggle,
    WindowClose,
    /// Begin an OS drag of the (undecorated) window.
    WindowDrag,
    /// Resize the chrome webview to `height` logical px (tab strip + toolbar
    /// + optional extensions shelf); content panes shift below it.
    ChromeHeight { height: u32 },
    /// Page dimming level in percent for every tab (0 = off).
    Dim { level: u8 },
    /// Run JavaScript in one tab's webview (used by the page-to-app bridge).
    EvalScript { tab_id: u64, js: String },
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct TabInfo {
    pub id: u64,
    pub url: String,
    pub title: String,
    pub active: bool,
    /// True while this tab occupies the right split pane.
    #[serde(default)]
    pub split: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Bookmark {
    pub title: String,
    pub url: String,
    pub ts: u64,
}

/// Commands the web-server sends to the native shell (tao/wry window owner).
// ---------------------------------------------------------------------------
// Blocking engine thread (adblock::Engine is !Send — it lives here alone)
// ---------------------------------------------------------------------------

pub enum EngineQuery {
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

fn spawn_engine() -> Sender<EngineQuery> {
    let (tx, rx) = mpsc::channel::<EngineQuery>();
    std::thread::spawn(move || {
        let engine = BlockingEngine::from_lists(vec![DEMO_RULES.to_string()]);
        for q in rx {
            match q {
                EngineQuery::Block {
                    url,
                    page,
                    rtype,
                    reply,
                } => {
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

pub struct SbState {
    pub client: SbClient,
    pub cache: Mutex<SegmentCache>,
    /// Live skip configuration; edited by the settings UI.
    pub config: Mutex<SkipConfig>,
}

impl SbState {
    pub fn new() -> Self {
        SbState {
            client: SbClient::new(),
            cache: Mutex::new(SegmentCache::load(&cache_path()).unwrap_or_default()),
            config: Mutex::new(SkipConfig::default()),
        }
    }

    /// Fresh segments for a video: cache first, live k-anonymity query on miss.
    pub fn segments_for(&self, video_id: &str) -> Result<wl_sponsorblock::VideoSegments, String> {
        let now = now_unix();
        if let Some(hit) =
            self.cache
                .lock()
                .unwrap()
                .get_fresh(video_id, now, wl_sponsorblock::DEFAULT_TTL_SECS)
        {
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

impl Default for SbState {
    fn default() -> Self {
        Self::new()
    }
}

fn cache_path() -> std::path::PathBuf {
    data_dir().join("sb-cache.json")
}

// ---------------------------------------------------------------------------
// Navigation state (shell plumbing)
// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct Nav {
    version: u64,
    target: Option<String>,
    action: Option<String>,
    consumed: bool,
}

/// Network-filter patterns for the shell's in-page defense script.
/// Honest scope: the shell filters at the app layer (fetch/XHR/element src);
/// network-layer blocking is etp_engine's job in the real product.
#[derive(Debug, Clone, serde::Serialize)]
pub struct DefensePattern {
    /// 'h' = hostname suffix, 'c' = URL contains
    pub t: &'static str,
    pub v: String,
}

pub fn rule_patterns(rules: &str) -> Vec<DefensePattern> {
    let mut out = Vec::new();
    for line in rules.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("@@") || line.contains("##") {
            continue; // allow rules and cosmetic rules don't filter network here
        }
        let base = line.split('$').next().unwrap_or(line);
        if let Some(rest) = base.strip_prefix("||") {
            let host = rest.trim_end_matches('^');
            out.push(DefensePattern {
                t: "h",
                v: host.to_string(),
            });
        } else if !base.starts_with('!') {
            let v = base
                .trim_end_matches('^')
                .trim_start_matches('|')
                .to_string();
            if !v.is_empty() {
                out.push(DefensePattern { t: "c", v });
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Shared components
// ---------------------------------------------------------------------------

pub struct Components {
    pub engine_tx: Sender<EngineQuery>,
    pub sb: Arc<SbState>,
    pub index: Mutex<SearchIndex>,
    pub next_doc_id: Mutex<u64>,
    pub history: Mutex<Vec<HistoryEntry>>,
    pub nav: Mutex<Nav>,
    pub current: Mutex<(u64, String)>,
    pub settings: Mutex<Settings>,
    pub defense_patterns: Vec<DefensePattern>,
    /// Open tabs (chrome UI state); the native shell owns the webviews.
    pub tabs: Mutex<Vec<TabInfo>>,
    pub next_tab_id: Mutex<u64>,
    /// The tab shown in the right split pane, if split view is on.
    pub split_with: Mutex<Option<u64>>,
    /// Persisted bookmarks; mirrored into the search index as Bookmark docs.
    pub bookmarks: Mutex<Vec<Bookmark>>,
    pub update: Mutex<UpdateState>,
    /// Channel to the native shell — None in the standalone demo server.
    pub shell_tx: Option<Sender<ShellCommand>>,
}

impl Components {
    pub fn new() -> Arc<Self> {
        Self::with_shell(None, "http://127.0.0.1:8080/start")
    }

    pub fn with_shell(shell_tx: Option<Sender<ShellCommand>>, start_url: &str) -> Arc<Self> {
        let settings = Settings::load();
        let sb = Arc::new(SbState::new());
        // Apply persisted SB categories to the live config.
        {
            let enabled: std::collections::HashSet<wl_sponsorblock::Category> = settings
                .sb_skip_categories
                .iter()
                .map(|s| wl_sponsorblock::Category::parse(s))
                .collect();
            *sb.config.lock().unwrap() = SkipConfig { enabled };
        }
        let bookmarks = BookmarksStore::load();
        let comps = Arc::new(Components {
            engine_tx: spawn_engine(),
            sb,
            index: Mutex::new(seeded_index()),
            next_doc_id: Mutex::new(10_000),
            history: Mutex::new(ImportedHistoryStore::load()),
            nav: Mutex::new(Nav::default()),
            current: Mutex::new((0, String::new())),
            settings: Mutex::new(settings),
            defense_patterns: rule_patterns(DEMO_RULES),
            tabs: Mutex::new(vec![TabInfo {
                id: 1,
                url: start_url.to_string(),
                title: "New Tab".to_string(),
                active: true,
                split: false,
            }]),
            next_tab_id: Mutex::new(1),
            split_with: Mutex::new(None),
            bookmarks: Mutex::new(bookmarks),
            update: Mutex::new(UpdateState::default()),
            shell_tx,
        });
        comps.rebuild_index();
        if comps.shell_tx.is_some() {
            // Background update check: shortly after start, then at most daily.
            let c = Arc::clone(&comps);
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(20));
                loop {
                    let due = now_secs().saturating_sub(c.update.lock().unwrap().checked_at) >= 86_400;
                    if due && c.settings.lock().unwrap().update_check {
                        run_update_check(&c);
                    }
                    std::thread::sleep(Duration::from_secs(3_600));
                }
            });
        }
        comps
    }

    /// Rebuild the search index from seeds + bookmarks + session history.
    fn rebuild_index(&self) {
        let mut idx = seeded_index();
        let mut id = 5_000;
        for b in self.bookmarks.lock().unwrap().iter() {
            id += 1;
            idx.add(SearchDoc {
                id,
                kind: DocKind::Bookmark,
                title: b.title.clone(),
                url: b.url.clone(),
                keywords: vec![],
                timestamp: b.ts,
            });
        }
        for h in self.history.lock().unwrap().iter() {
            id += 1;
            idx.add(SearchDoc {
                id,
                kind: DocKind::History,
                title: h.title.clone(),
                url: h.url.clone(),
                keywords: vec![],
                timestamp: h.ts,
            });
        }
        *self.index.lock().unwrap() = idx;
    }

    fn record_visit(&self, url: &str) {
        let mut id = self.next_doc_id.lock().unwrap();
        *id += 1;
        let doc_id = *id;
        drop(id);
        let now = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        self.index.lock().unwrap().add(SearchDoc {
            id: doc_id,
            kind: DocKind::History,
            title: url.to_string(),
            url: url.to_string(),
            keywords: vec![],
            timestamp: now,
        });
        let mut history = self.history.lock().unwrap();
        history.insert(
            0,
            HistoryEntry {
                title: url.to_string(),
                url: url.to_string(),
                ts: now,
            },
        );
        history.truncate(20_000);
    }

    /// Is blocking disabled for this site (settings exceptions, suffix match)?
    fn blocking_disabled_for(&self, url: &str) -> bool {
        let host = url
            .split_once("://")
            .map(|(_, rest)| rest.split('/').next().unwrap_or(rest))
            .unwrap_or(url)
            .trim_start_matches("www.");
        let settings = self.settings.lock().unwrap();
        settings.exceptions.iter().any(|e| {
            let e = e.trim().trim_start_matches("www.");
            !e.is_empty() && (host == e || host.ends_with(&format!(".{e}")))
        })
    }
}

fn seeded_index() -> SearchIndex {
    let now = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut idx = SearchIndex::new();
    let entries: &[(&str, &str, DocKind)] = &[
        (
            "Rust programming language",
            "https://www.rust-lang.org/",
            DocKind::Bookmark,
        ),
        (
            "The Rust book — ownership and borrowing",
            "https://doc.rust-lang.org/book/ch04-00-understanding-ownership.html",
            DocKind::Bookmark,
        ),
        (
            "Mozilla Bug 2013888 — content classifier",
            "https://bugzilla.mozilla.org/show_bug.cgi?id=2013888",
            DocKind::History,
        ),
        (
            "Brave adblock-rust repository",
            "https://github.com/brave/adblock-rust",
            DocKind::History,
        ),
        (
            "uBlock Origin on GitHub",
            "https://github.com/gorhill/uBlock",
            DocKind::Bookmark,
        ),
        (
            "SponsorBlock — skip sponsor segments",
            "https://sponsor.ajay.app/",
            DocKind::Bookmark,
        ),
        (
            "LibreWolf — privacy browser",
            "https://librewolf.net/",
            DocKind::Bookmark,
        ),
        (
            "Search — a small, fast, quiet browser",
            "https://searchbrowser.app/",
            DocKind::Bookmark,
        ),
        ("DuckDuckGo", "https://duckduckgo.com/", DocKind::Bookmark),
        ("Wikipedia", "https://en.wikipedia.org/", DocKind::Bookmark),
        ("GitHub", "https://github.com/", DocKind::Bookmark),
        (
            "Hacker News",
            "https://news.ycombinator.com/",
            DocKind::Bookmark,
        ),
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
    params
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

thread_local! {
    /// Whether the response being written may be read cross-origin (only the few
    /// endpoints that scripts injected into web pages use). Set per request.
    static CORS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Endpoints the scripts injected into *web pages* call. Everything else under
/// /api/ is for WolfLite's own pages and the shell, and is never reachable from
/// a web page.
const PAGE_API: &[&str] = &["/api/page-defense", "/api/sb/decision", "/api/next-nav", "/api/report-title"];

pub fn is_page_api(route: &str) -> bool {
    PAGE_API.contains(&route)
}

fn host_only(h: &str) -> &str {
    let h = h.trim();
    if let Some(rest) = h.strip_prefix('[') {
        return rest.split(']').next().unwrap_or(rest); // [::1]:8090
    }
    h.rsplit_once(':').filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit())).map(|(a, _)| a).unwrap_or(h)
}

fn is_local_host(h: &str) -> bool {
    matches!(host_only(h), "127.0.0.1" | "localhost" | "::1")
}

fn is_local_origin(o: &str) -> bool {
    o.split_once("://").map(|(_, rest)| is_local_host(rest.split('/').next().unwrap_or(rest))).unwrap_or(false)
}

/// Decide whether a request may be served. `Ok(cors)` = serve it (and, if
/// `cors`, let any origin read the reply); `Err` = reject with 403.
///
/// - A non-local Host header is refused (DNS-rebinding defence).
/// - Page-facing endpoints are open cross-origin, nothing else is.
/// - Any other /api/ request that a browser marks cross-site (Sec-Fetch-Site),
///   or that carries a non-local Origin, is refused: this stops a web page from
///   reading your history or triggering actions via <img>, fetch or redirects.
/// Requests with none of these headers (the shell, curl) are allowed.
pub fn gate(route: &str, host: Option<&str>, origin: Option<&str>, site: Option<&str>) -> Result<bool, &'static str> {
    if host.is_some_and(|h| !is_local_host(h)) {
        return Err("bad host");
    }
    if is_page_api(route) {
        return Ok(true);
    }
    if route.starts_with("/api/") {
        let cross_site = matches!(site, Some("cross-site") | Some("same-site"));
        let foreign_origin = origin.is_some_and(|o| o != "null" && !is_local_origin(o)) || origin == Some("null");
        if cross_site || foreign_origin {
            return Err("cross-site request blocked");
        }
    }
    Ok(false)
}

fn respond(stream: &mut TcpStream, status: &str, content_type: &str, body: &str) {
    let cors = if CORS.with(|c| c.get()) { "Access-Control-Allow-Origin: *\r\n" } else { "" };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n{cors}\r\n",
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

/// Persisted bookmarks (temp/wl-demo/bookmarks.json).
pub struct BookmarksStore;

impl BookmarksStore {
    fn path() -> std::path::PathBuf {
        data_dir().join("bookmarks.json")
    }

    pub fn load() -> Vec<Bookmark> {
        std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(v: &[Bookmark]) -> std::io::Result<()> {
        write_atomic(&Self::path(), &serde_json::to_vec_pretty(v)?)
    }
}

/// The per-user folder that holds WolfLite's data: settings, bookmarks, imported
/// history, caches and the web engine's profile (cookies, site storage).
///   Windows  %APPDATA%\WolfLite
///   macOS    ~/Library/Application Support/WolfLite
///   Linux    $XDG_DATA_HOME/wolflite  (default ~/.local/share/wolflite)
/// `WOLFLITE_DATA_DIR` overrides it (tests, portable installs). The first call
/// creates the folder (owner-only on Unix) and copies over data that earlier
/// builds kept in the temp folder.
pub fn data_dir() -> std::path::PathBuf {
    static DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
        let overridden = env("WOLFLITE_DATA_DIR");
        let dir = overridden.clone().unwrap_or_else(|| {
            if cfg!(windows) {
                env("APPDATA").map(|p| p.join("WolfLite"))
            } else if cfg!(target_os = "macos") {
                env("HOME").map(|p| p.join("Library/Application Support/WolfLite"))
            } else {
                env("XDG_DATA_HOME")
                    .or_else(|| env("HOME").map(|h| h.join(".local/share")))
                    .map(|p| p.join("wolflite"))
            }
            .unwrap_or_else(|| std::env::temp_dir().join("wolflite"))
        });
        let _ = std::fs::create_dir_all(&dir);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        if overridden.is_none() {
            let legacy = std::env::temp_dir().join("wl-demo");
            for name in ["settings.json", "bookmarks.json", "imported-history.json", "sb-cache.json"] {
                let (from, to) = (legacy.join(name), dir.join(name));
                if from.is_file() && !to.exists() {
                    let _ = std::fs::copy(&from, &to);
                }
            }
        }
        dir
    })
    .clone()
}

/// Write a file so a crash or power loss can never leave it half-written:
/// write a sibling temp file, then rename it over the target.
pub fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

/// This build's version (workspace version).
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Update-check state shown in the UI (no network on read).
#[derive(Default, Clone, serde::Serialize)]
pub struct UpdateState {
    pub checked_at: u64,
    pub available: Option<wl_update::Update>,
    pub error: Option<String>,
    pub busy: bool,
}

fn manifest_url() -> String {
    std::env::var("WOLF_UPDATE_URL").unwrap_or_else(|_| wl_update::DEFAULT_MANIFEST_URL.to_string())
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Run one update check and record the outcome.
fn run_update_check(comps: &Components) {
    let r = wl_update::check(&manifest_url(), "wolf-shell", APP_VERSION, wl_update::PUBLIC_KEY_HEX);
    let mut st = comps.update.lock().unwrap();
    st.checked_at = now_secs();
    match r {
        Ok(u) => {
            st.available = u;
            st.error = None;
        }
        Err(e) => st.error = Some(e),
    }
}

/// Download, verify and install `u` over the running exe, then relaunch.
fn apply_update(u: &wl_update::Update) -> Result<(), String> {
    let cur = wl_update::running_binary().map_err(|e| e.to_string())?;
    // Fail before downloading anything if this install can't be replaced in place.
    wl_update::can_self_update(&cur)?;
    let tmp = std::env::temp_dir().join(format!("wolflite-update-{}.bin", u.version));
    wl_update::download_verified(u, &tmp)?;
    let r = wl_update::swap_exe(&tmp, &cur);
    let _ = std::fs::remove_file(&tmp);
    r?;
    let mut cmd = std::process::Command::new(&cur);
    cmd.arg("--after-update");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0000_0008 | 0x0000_0200); // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0); // survive the old instance (and its terminal) exiting
    }
    cmd.spawn().map_err(|e| format!("installed, but could not relaunch: {e}"))?;
    Ok(())
}

/// History brought in from other browsers (temp/wl-demo/imported-history.json).
/// Session history is in-memory by design; imports persist so switching
/// browsers is a one-time action.
pub struct ImportedHistoryStore;

impl ImportedHistoryStore {
    fn path() -> std::path::PathBuf {
        data_dir().join("imported-history.json")
    }
    pub fn load() -> Vec<HistoryEntry> {
        #[derive(serde::Deserialize)]
        struct E { title: String, url: String, ts: u64 }
        std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str::<Vec<E>>(&s).ok())
            .unwrap_or_default()
            .into_iter()
            .map(|e| HistoryEntry { title: e.title, url: e.url, ts: e.ts })
            .collect()
    }
    pub fn save(v: &[HistoryEntry]) {
        if let Ok(b) = serde_json::to_vec(v) {
            let _ = write_atomic(&Self::path(), &b);
        }
    }
    pub fn clear() {
        let _ = std::fs::remove_file(Self::path());
    }
}

fn handle_client(stream: TcpStream, comps: &Arc<Components>) {
    let mut stream = stream;
    stream.set_read_timeout(Some(Duration::from_secs(15))).ok();
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() {
        return;
    }
    // Capture Content-Length (POST bodies) and drain the rest of the headers.
    let mut content_length = 0usize;
    let (mut host, mut origin, mut site) = (None::<String>, None::<String>, None::<String>);
    let mut line = String::new();
    while reader.read_line(&mut line).is_ok() && line != "\r\n" && !line.is_empty() {
        if let Some((k, v)) = line.split_once(':') {
            let v = v.trim().to_string();
            match k.trim().to_ascii_lowercase().as_str() {
                "content-length" => content_length = v.parse().unwrap_or(0),
                "host" => host = Some(v),
                "origin" => origin = Some(v),
                "sec-fetch-site" => site = Some(v),
                _ => {}
            }
        }
        line.clear();
    }
    let mut body = String::new();
    if content_length > 0 {
        reader
            .by_ref()
            .take(content_length as u64)
            .read_to_string(&mut body)
            .ok();
    }

    let mut parts = request_line.split_whitespace();
    let _method = parts.next().unwrap_or("GET");
    let path = parts.next().unwrap_or("/");
    let (route, query_raw) = path.split_once('?').unwrap_or((path, ""));
    let params = parse_query(query_raw);

    match gate(route, host.as_deref(), origin.as_deref(), site.as_deref()) {
        Ok(cors) => CORS.with(|c| c.set(cors)),
        Err(why) => {
            CORS.with(|c| c.set(false));
            return respond(&mut stream, "403 Forbidden", "text/plain; charset=utf-8", why);
        }
    }

    match route {
        "/" => respond(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            pages::DEMO,
        ),
        "/chrome" => respond(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            pages::CHROME,
        ),
        "/start" => respond(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            pages::START,
        ),
        "/history" => respond(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            pages::HISTORY,
        ),
        "/settings" => respond(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            pages::SETTINGS,
        ),
        "/about" => respond(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            pages::ABOUT,
        ),
        "/import" => respond(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            pages::IMPORT,
        ),
        "/bookmarks" => respond(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            pages::BOOKMARKS,
        ),
        "/wolf-mark.svg" => respond(
            &mut stream,
            "200 OK",
            "image/svg+xml",
            include_str!("../../../docs/brand/wolf-mark.svg"),
        ),
        "/icons.svg" => respond(
            &mut stream,
            "200 OK",
            "image/svg+xml",
            include_str!("../assets/icons.svg"),
        ),
        "/ui.css" => respond(
            &mut stream,
            "200 OK",
            "text/css; charset=utf-8",
            include_str!("../assets/ui.css"),
        ),

        "/api/block" => {
            let url = query_get(&params, "url").unwrap_or("").to_string();
            let page = query_get(&params, "page").unwrap_or("").to_string();
            let rtype = query_get(&params, "type").unwrap_or("script").to_string();
            let (tx, rx) = mpsc::channel();
            let sent = comps
                .engine_tx
                .send(EngineQuery::Block {
                    url: url.clone(),
                    page: page.clone(),
                    rtype: rtype.clone(),
                    reply: tx,
                })
                .is_ok();
            let blocked = if sent {
                rx.recv().unwrap_or(false)
            } else {
                false
            };
            let (tx2, rx2) = mpsc::channel();
            let _ = comps.engine_tx.send(EngineQuery::Hide {
                page: page.clone(),
                reply: tx2,
            });
            let selectors = rx2.recv().unwrap_or_default();
            json_ok(
                &mut stream,
                serde_json::json!({ "url": url, "page": page, "type": rtype, "blocked": blocked, "hide_selectors": selectors }),
            );
        }

        "/api/page-defense" => {
            let page = query_get(&params, "url").unwrap_or("").to_string();
            if comps.blocking_disabled_for(&page) {
                return json_ok(
                    &mut stream,
                    serde_json::json!({ "patterns": [], "selectors": [], "disabled": true }),
                );
            }
            let (tx2, rx2) = mpsc::channel();
            let _ = comps.engine_tx.send(EngineQuery::Hide {
                page: page.clone(),
                reply: tx2,
            });
            let selectors = rx2.recv_timeout(Duration::from_secs(1)).unwrap_or_default();
            json_ok(
                &mut stream,
                serde_json::json!({ "patterns": comps.defense_patterns, "selectors": selectors, "disabled": false }),
            );
        }

        "/api/goto" => {
            let mut nav = comps.nav.lock().unwrap();
            nav.version += 1;
            nav.consumed = false;
            if let Some(action) = query_get(&params, "action") {
                nav.action = Some(action.to_string());
                nav.target = None;
            } else {
                nav.target = query_get(&params, "url").map(|s| s.to_string());
                nav.action = None;
            }
            json_ok(
                &mut stream,
                serde_json::json!({ "ok": true, "version": nav.version }),
            );
        }

        "/api/next-nav" => {
            // Returns the newest unconsumed navigation (URL or action), marks
            // it consumed, and otherwise long-polls (10 s cap). Client keeps
            // no state — version tracking lives here, so it survives
            // cross-origin navigations.
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                {
                    let mut nav = comps.nav.lock().unwrap();
                    if !nav.consumed {
                        nav.consumed = true;
                        let payload = if let Some(url) = &nav.target {
                            serde_json::json!({ "version": nav.version, "url": url })
                        } else {
                            serde_json::json!({ "version": nav.version, "action": nav.action.clone().unwrap_or_default() })
                        };
                        return json_ok(&mut stream, payload);
                    }
                }
                if Instant::now() >= deadline {
                    return json_ok(&mut stream, serde_json::json!({ "idle": true }));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }

        "/api/report-load" => {
            let url = query_get(&params, "url").unwrap_or("").to_string();
            let tab_id: Option<u64> = query_get(&params, "tab_id").and_then(|v| v.parse().ok());
            if !url.is_empty() {
                comps.record_visit(&url);
                let mut cur = comps.current.lock().unwrap();
                cur.0 += 1;
                cur.1 = url.clone();
            }
            if let Some(id) = tab_id {
                if let Some(tab) = comps.tabs.lock().unwrap().iter_mut().find(|t| t.id == id) {
                    tab.url = url.clone();
                }
            }
            json_ok(&mut stream, serde_json::json!({ "ok": true }));
        }

        "/api/report-title" => {
            let tab_id: u64 = query_get(&params, "tab_id").and_then(|v| v.parse().ok()).unwrap_or(0);
            let title = query_get(&params, "title").unwrap_or("").to_string();
            if tab_id != 0 && !title.is_empty() {
                if let Some(tab) = comps.tabs.lock().unwrap().iter_mut().find(|t| t.id == tab_id) {
                    tab.title = title;
                }
            }
            json_ok(&mut stream, serde_json::json!({ "ok": true }));
        }

        "/api/tabs" => {
            let tabs = comps.tabs.lock().unwrap().clone();
            json_ok(&mut stream, serde_json::json!({ "tabs": tabs }));
        }

        "/api/tabs/new" => {
            let url = query_get(&params, "url").unwrap_or("").to_string();
            let background = query_get(&params, "background").map(|v| v == "1").unwrap_or(false);
            let mut id_guard = comps.next_tab_id.lock().unwrap();
            *id_guard += 1;
            let tab_id = *id_guard;
            drop(id_guard);
            {
                let mut tabs = comps.tabs.lock().unwrap();
                for t in tabs.iter_mut() {
                    t.active = false;
                }
                tabs.push(TabInfo {
                    id: tab_id,
                    url: url.clone(),
                    title: "New Tab".to_string(),
                    active: !background,
                    split: false,
                });
            }
            if let Some(tx) = &comps.shell_tx {
                let _ = tx.send(ShellCommand::NewTab { tab_id, url: url.clone() });
                // In split view the new tab takes the left pane; re-assert the
                // layout so the right pane stays visible (FIFO after NewTab).
                let split = *comps.split_with.lock().unwrap();
                if !background {
                    if let Some(right) = split {
                        let _ = tx.send(ShellCommand::SplitLayout { left: tab_id, right: Some(right) });
                    }
                }
            }
            json_ok(&mut stream, serde_json::json!({ "ok": true, "tab_id": tab_id }));
        }

        "/api/tabs/activate" => {
            let id: u64 = query_get(&params, "id").and_then(|v| v.parse().ok()).unwrap_or(0);
            // Activating the split tab swaps panes: the previous active tab
            // takes the right pane so one tab never fills both.
            let mut swap: Option<ShellCommand> = None;
            {
                let mut tabs = comps.tabs.lock().unwrap();
                let prev = tabs.iter().find(|t| t.active).map(|t| t.id);
                let mut sp = comps.split_with.lock().unwrap();
                if *sp == Some(id) {
                    if let Some(p) = prev.filter(|p| *p != id) {
                        *sp = Some(p);
                        swap = Some(ShellCommand::SplitLayout { left: id, right: Some(p) });
                    } else {
                        *sp = None;
                        swap = Some(ShellCommand::SplitLayout { left: id, right: None });
                    }
                }
                for t in tabs.iter_mut() {
                    t.active = t.id == id;
                    t.split = *sp == Some(t.id);
                }
            }
            if let Some(tx) = &comps.shell_tx {
                let _ = tx.send(ShellCommand::ActivateTab { tab_id: id });
                if let Some(cmd) = swap {
                    let _ = tx.send(cmd);
                }
            }
            json_ok(&mut stream, serde_json::json!({ "ok": true }));
        }

        "/api/tabs/close" => {
            let id: u64 = query_get(&params, "id").and_then(|v| v.parse().ok()).unwrap_or(0);
            let mut activate: Option<u64> = None;
            let mut split_ended = false;
            {
                let mut tabs = comps.tabs.lock().unwrap();
                let was_active = tabs.iter().find(|t| t.id == id).map(|t| t.active).unwrap_or(false);
                let len_before = tabs.len();
                tabs.retain(|t| t.id != id);
                if was_active && !tabs.is_empty() && tabs.len() < len_before {
                    // activate the last tab as the natural neighbor
                    if let Some(last) = tabs.last_mut() {
                        last.active = true;
                        activate = Some(last.id);
                    }
                }
            }
            {
                let mut sp = comps.split_with.lock().unwrap();
                // also end split if the auto-activated neighbor is the split tab
                if *sp == Some(id) || (activate.is_some() && *sp == activate) {
                    *sp = None;
                    split_ended = true;
                }
            }
            // clear .split flags for any stale references
            {
                let sp = *comps.split_with.lock().unwrap();
                let mut tabs = comps.tabs.lock().unwrap();
                for t in tabs.iter_mut() {
                    t.split = sp == Some(t.id);
                }
            }
            if let Some(tx) = &comps.shell_tx {
                let _ = tx.send(ShellCommand::CloseTab { tab_id: id });
                if let Some(a) = activate {
                    let _ = tx.send(ShellCommand::ActivateTab { tab_id: a });
                }
                if split_ended {
                    let left = activate.or_else(|| {
                        comps.tabs.lock().unwrap().iter().find(|t| t.active).map(|t| t.id)
                    });
                    if let Some(left) = left {
                        let _ = tx.send(ShellCommand::SplitLayout { left, right: None });
                    }
                }
            }
            json_ok(&mut stream, serde_json::json!({ "ok": true, "activate": activate }));
        }

        // Split view toggle (SearchBrowser parity): ?tab_id=N splits the
        // window with N in the right pane; calling again with the split tab
        // (or any tab already split) returns to single view.
        "/api/tabs/split" => {
            let id: u64 = query_get(&params, "id").and_then(|v| v.parse().ok()).unwrap_or(0);
            let mut result = serde_json::json!({ "ok": false });
            let mut layout: Option<ShellCommand> = None;
            {
                let tabs = comps.tabs.lock().unwrap();
                let active = tabs.iter().find(|t| t.active).map(|t| t.id);
                let mut sp = comps.split_with.lock().unwrap();
                if tabs.len() >= 2 && tabs.iter().any(|t| t.id == id) {
                    if *sp == Some(id) {
                        // turning split off
                        *sp = None;
                    } else if Some(id) != active {
                        *sp = Some(id);
                    }
                    if let Some(left) = active {
                        layout = Some(ShellCommand::SplitLayout { left, right: *sp });
                    }
                    result = serde_json::json!({ "ok": true, "split_with": *sp });
                }
            }
            {
                let sp = *comps.split_with.lock().unwrap();
                let mut tabs = comps.tabs.lock().unwrap();
                for t in tabs.iter_mut() {
                    t.split = sp == Some(t.id);
                }
            }
            if let (Some(tx), Some(cmd)) = (&comps.shell_tx, layout) {
                let _ = tx.send(cmd);
            }
            json_ok(&mut stream, result);
        }

        "/api/tabs/navigate" => {
            let id: u64 = query_get(&params, "id").and_then(|v| v.parse().ok()).unwrap_or(0);
            let url = query_get(&params, "url").unwrap_or("").to_string();
            if let Some(tab) = comps.tabs.lock().unwrap().iter_mut().find(|t| t.id == id) {
                tab.url = url.clone();
            }
            if let Some(tx) = &comps.shell_tx {
                let _ = tx.send(ShellCommand::NavigateTab { tab_id: id, url: url.clone() });
            }
            json_ok(&mut stream, serde_json::json!({ "ok": true }));
        }

        "/api/window/minimize" => {
            if let Some(tx) = &comps.shell_tx {
                let _ = tx.send(ShellCommand::WindowMinimize);
            }
            json_ok(&mut stream, serde_json::json!({ "ok": true }));
        }

        "/api/window/maximize" => {
            if let Some(tx) = &comps.shell_tx {
                let _ = tx.send(ShellCommand::WindowMaximizeToggle);
            }
            json_ok(&mut stream, serde_json::json!({ "ok": true }));
        }

        "/api/window/close" => {
            if let Some(tx) = &comps.shell_tx {
                let _ = tx.send(ShellCommand::WindowClose);
            }
            json_ok(&mut stream, serde_json::json!({ "ok": true }));
        }

        "/api/window/drag" => {
            if let Some(tx) = &comps.shell_tx {
                let _ = tx.send(ShellCommand::WindowDrag);
            }
            json_ok(&mut stream, serde_json::json!({ "ok": true }));
        }

        // Chrome webview height in logical px (the extensions shelf grows it).
        "/api/window/chrome" => {
            let h: u32 = query_get(&params, "h").and_then(|v| v.parse().ok()).unwrap_or(84).clamp(40, 400);
            if let Some(tx) = &comps.shell_tx {
                let _ = tx.send(ShellCommand::ChromeHeight { height: h });
            }
            json_ok(&mut stream, serde_json::json!({ "ok": true, "h": h }));
        }

        "/api/bookmarks" => {
            let bookmarks = comps.bookmarks.lock().unwrap().clone();
            json_ok(&mut stream, serde_json::json!({ "bookmarks": bookmarks }));
        }

        "/api/bookmarks/toggle" => {
            let url = query_get(&params, "url").unwrap_or("").to_string();
            let title = query_get(&params, "title").unwrap_or("").to_string();
            if url.is_empty() {
                return json_err(&mut stream, "missing ?url=");
            }
            let now = std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let (added, bookmarks) = {
                let mut bs = comps.bookmarks.lock().unwrap();
                let existing = bs.iter().position(|b| b.url == url);
                match existing {
                    Some(i) => {
                        bs.remove(i);
                        (false, bs.clone())
                    }
                    None => {
                        bs.insert(0, Bookmark { title: if title.is_empty() { url.clone() } else { title }, url: url.clone(), ts: now });
                        (true, bs.clone())
                    }
                }
            };
            let _ = BookmarksStore::save(&bookmarks);
            comps.rebuild_index();
            json_ok(&mut stream, serde_json::json!({ "ok": true, "bookmarked": added }));
        }

        "/api/bookmarks/check" => {
            let url = query_get(&params, "url").unwrap_or("");
            let marked = comps.bookmarks.lock().unwrap().iter().any(|b| b.url == url);
            json_ok(&mut stream, serde_json::json!({ "bookmarked": marked }));
        }

        "/api/current-url" => {
            let cur = comps.current.lock().unwrap();
            json_ok(&mut stream, serde_json::json!({ "url": cur.1 }));
        }

        "/api/sb" => {
            let Some(video) = query_get(&params, "video").filter(|v| !v.is_empty()) else {
                return json_err(&mut stream, "missing ?video=");
            };
            match comps.sb.segments_for(video) {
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
                                "skippable": comps.sb.config.lock().unwrap().enabled.contains(&s.category) && s.action == wl_sponsorblock::ActionType::Skip,
                            })).collect::<Vec<_>>(),
                        }),
                    );
                }
                Err(e) => json_err(&mut stream, &e),
            }
        }

        "/api/sb/decision" => {
            let video = query_get(&params, "video").unwrap_or("");
            let t: f64 = query_get(&params, "t")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0.0);
            let segments = comps
                .sb
                .cache
                .lock()
                .unwrap()
                .get_fresh(video, now_unix(), wl_sponsorblock::DEFAULT_TTL_SECS)
                .cloned();
            match segments {
                None => json_ok(
                    &mut stream,
                    serde_json::json!({ "action": "none", "reason": "not cached" }),
                ),
                Some(v) => {
                    let cfg = comps.sb.config.lock().unwrap().clone();
                    let skip = active_skip_segment(&v.segments, t, &cfg);
                    let mute = active_mute_segment(&v.segments, t, &cfg);
                    let upcoming = wl_sponsorblock::next_upcoming_skip_start(&v.segments, t, &cfg);
                    let action = if let Some(s) = skip {
                        serde_json::json!({ "action": "skip", "jump_to": next_skip_target(&v.segments, t, &cfg), "category": s.category.as_str() })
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
            let results = comps
                .index
                .lock()
                .unwrap()
                .search(q, &SearchOptions::default());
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

        "/api/settings" => {
            // GET → current settings; POST → merge JSON body, persist, apply live.
            if body.trim().is_empty() {
                let s = comps.settings.lock().unwrap().clone();
                return json_ok(&mut stream, serde_json::to_value(&s).unwrap());
            }
            let incoming: Settings = match serde_json::from_str(&body) {
                Ok(s) => s,
                Err(e) => return json_err(&mut stream, &format!("bad settings json: {e}")),
            };
            // Apply SB categories live.
            let enabled: std::collections::HashSet<wl_sponsorblock::Category> = incoming
                .sb_skip_categories
                .iter()
                .map(|s| wl_sponsorblock::Category::parse(s))
                .collect();
            *comps.sb.config.lock().unwrap() = SkipConfig { enabled };
            let mut incoming = incoming;
            {
                // The settings form doesn't own display options: keep them.
                let cur = comps.settings.lock().unwrap();
                incoming.dim_on = cur.dim_on;
                incoming.dim_strength = cur.dim_strength;
                incoming.update_check = cur.update_check;
            }
            let persisted = incoming.clone();
            *comps.settings.lock().unwrap() = incoming;
            let _ = persisted.save();
            json_ok(&mut stream, serde_json::json!({ "ok": true }));
        }

        // Page dimming: GET state, or ?on=0|1 and/or ?strength=5..40 to change.
        "/api/dim" | "/api/dim/set" => {
            let snapshot = {
                let mut st = comps.settings.lock().unwrap();
                if route == "/api/dim/set" {
                    if let Some(v) = query_get(&params, "on") {
                        st.dim_on = v == "1";
                    }
                    if let Some(n) = query_get(&params, "strength").and_then(|v| v.parse::<u8>().ok()) {
                        st.dim_strength = n.clamp(5, 40);
                    }
                    let _ = st.save();
                }
                st.clone()
            };
            let level = if snapshot.dim_on { snapshot.dim_strength } else { 0 };
            if route == "/api/dim/set" {
                if let Some(tx) = &comps.shell_tx {
                    let _ = tx.send(ShellCommand::Dim { level });
                }
            }
            json_ok(&mut stream, serde_json::json!({
                "on": snapshot.dim_on, "strength": snapshot.dim_strength, "level": level
            }));
        }

        // Updates: GET state (no network), /check runs a check now,
        // /set?enabled=0|1 toggles auto-check, /apply installs the verified update.
        "/api/update" | "/api/update/check" | "/api/update/set" | "/api/update/apply" => {
            if route == "/api/update/set" {
                if let Some(v) = query_get(&params, "enabled") {
                    let mut st = comps.settings.lock().unwrap();
                    st.update_check = v == "1";
                    let _ = st.save();
                }
            }
            if route == "/api/update/check" {
                run_update_check(comps);
            }
            if route == "/api/update/apply" {
                let Some(tx) = comps.shell_tx.clone() else {
                    return json_err(&mut stream, "updates are applied by the desktop app");
                };
                let upd = {
                    let mut st = comps.update.lock().unwrap();
                    if st.busy {
                        return json_err(&mut stream, "an update is already in progress");
                    }
                    let u = st.available.clone();
                    st.busy = u.is_some();
                    u
                };
                let Some(u) = upd else { return json_err(&mut stream, "no update available") };
                return match apply_update(&u) {
                    Ok(()) => {
                        json_ok(&mut stream, serde_json::json!({ "ok": true, "restarting": true }));
                        let _ = tx.send(ShellCommand::WindowClose);
                    }
                    Err(e) => {
                        comps.update.lock().unwrap().busy = false;
                        comps.update.lock().unwrap().error = Some(e.clone());
                        json_err(&mut stream, &e);
                    }
                };
            }
            let enabled = comps.settings.lock().unwrap().update_check;
            let st = comps.update.lock().unwrap().clone();
            json_ok(&mut stream, serde_json::json!({
                "current": APP_VERSION, "enabled": enabled, "checked_at": st.checked_at,
                "available": st.available, "error": st.error, "busy": st.busy,
            }));
        }

        "/api/history" => {
            let limit: usize = query_get(&params, "limit")
                .and_then(|v| v.parse().ok())
                .unwrap_or(100);
            let history = comps.history.lock().unwrap();
            let items: Vec<_> = history.iter().take(limit.min(2_000)).cloned().collect();
            json_ok(
                &mut stream,
                serde_json::json!({ "items": items, "total": history.len() }),
            );
        }

        // Find other browsers on this machine (read-only, local).
        "/api/import/scan" => {
            let sources = wl_import::scan();
            json_ok(&mut stream, serde_json::json!({ "sources": sources }));
        }

        // ?id=chrome&profile=Default&bookmarks=1&history=1
        "/api/import/run" => {
            let id = query_get(&params, "id").unwrap_or("").to_string();
            let profile = query_get(&params, "profile").unwrap_or("").to_string();
            let want_b = query_get(&params, "bookmarks").map(|v| v == "1").unwrap_or(false);
            let want_h = query_get(&params, "history").map(|v| v == "1").unwrap_or(false);
            let data = match wl_import::load(&id, &profile, want_b, want_h, 5_000) {
                Ok(d) => d,
                Err(e) => return json_err(&mut stream, &e),
            };
            let (mut b_added, mut h_added) = (0usize, 0usize);
            if !data.bookmarks.is_empty() {
                let snapshot = {
                    let mut bs = comps.bookmarks.lock().unwrap();
                    let known: std::collections::HashSet<String> = bs.iter().map(|b| b.url.clone()).collect();
                    let mut seen = known;
                    for it in &data.bookmarks {
                        if seen.insert(it.url.clone()) {
                            bs.push(Bookmark { title: it.title.clone(), url: it.url.clone(), ts: it.ts });
                            b_added += 1;
                        }
                    }
                    bs.clone()
                };
                let _ = BookmarksStore::save(&snapshot);
            }
            if !data.history.is_empty() {
                let snapshot = {
                    let mut hs = comps.history.lock().unwrap();
                    let mut seen: std::collections::HashSet<String> = hs.iter().map(|h| h.url.clone()).collect();
                    for it in &data.history {
                        if seen.insert(it.url.clone()) {
                            hs.push(HistoryEntry { title: it.title.clone(), url: it.url.clone(), ts: it.ts });
                            h_added += 1;
                        }
                    }
                    hs.sort_by(|a, b| b.ts.cmp(&a.ts));
                    hs.truncate(20_000);
                    hs.clone()
                };
                ImportedHistoryStore::save(&snapshot);
            }
            comps.rebuild_index();
            json_ok(&mut stream, serde_json::json!({
                "ok": true,
                "bookmarks_seen": data.bookmarks.len(), "bookmarks_added": b_added,
                "history_seen": data.history.len(), "history_added": h_added,
            }));
        }

        "/api/history/clear" => {
            comps.history.lock().unwrap().clear();
            ImportedHistoryStore::clear();
            comps.rebuild_index();
            comps.next_doc_id.lock().unwrap().clone_from(&10_000);
            json_ok(&mut stream, serde_json::json!({ "ok": true }));
        }

        "/api/stats" => {
            let (network, cosmetic) = rule_counts(DEMO_RULES);
            let sb_cache = comps.sb.cache.lock().unwrap().len();
            let history = comps.history.lock().unwrap().len();
            let exceptions = comps.settings.lock().unwrap().exceptions.len();
            json_ok(
                &mut stream,
                serde_json::json!({
                    "network_rules": network,
                    "cosmetic_rules": cosmetic,
                    "sb_cache_prefixes": sb_cache,
                    "history_entries": history,
                    "exceptions": exceptions,
                }),
            );
        }

        "/api/recents" => {
            let history = comps.history.lock().unwrap();
            let items: Vec<_> = history
                .iter()
                .take(8)
                .map(|h| serde_json::json!({ "title": h.title, "url": h.url }))
                .collect();
            json_ok(&mut stream, serde_json::json!({ "recents": items }));
        }

        "/api/session/bench" => {
            let tabs: usize = query_get(&params, "tabs")
                .and_then(|v| v.parse().ok())
                .unwrap_or(50);
            let tabs = tabs.clamp(1, 2000);
            let dir = std::env::temp_dir().join("wl-demo").join("session-bench");
            let path = dir.join("demo.session.json");
            let session = gen_session(tabs);
            let iters = 7;
            if wl_session::save(&session, &path).is_err() {
                return json_err(&mut stream, "save failed");
            }
            if wl_session::load(&path).is_err() {
                return json_err(&mut stream, "load failed");
            }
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

pub fn gen_session(n_tabs: usize) -> wl_session::Session {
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

/// Server handle: the port everything is served on.
pub struct ServerHandle {
    pub port: u16,
}

/// Start the component server (no native shell — standalone demo mode).
pub fn spawn(port: u16) -> std::io::Result<ServerHandle> {
    spawn_with_commands(port, None)
}

/// Start the component server with a channel to the native shell. The shell
/// receives tab/window commands through `shell_tx` and applies them to its
/// tao window + webviews.
pub fn spawn_with_commands(
    port: u16,
    shell_tx: Option<Sender<ShellCommand>>,
) -> std::io::Result<ServerHandle> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let comps = Components::with_shell(shell_tx, &format!("http://127.0.0.1:{port}/start"));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let comps = Arc::clone(&comps);
            std::thread::spawn(move || handle_client(stream, &comps));
        }
    });
    Ok(ServerHandle { port })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// Keep tests away from the real user data folder.
    fn isolate() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let d = std::env::temp_dir().join(format!("wolflite-test-data-{}", std::process::id()));
            std::env::set_var("WOLFLITE_DATA_DIR", d);
        });
    }

    #[test]
    fn data_dir_is_per_user_and_writes_are_atomic() {
        isolate();
        let d = data_dir();
        assert!(d.is_dir());
        assert!(d.starts_with(std::env::temp_dir()), "test override in effect");
        let f = d.join("atomic.json");
        write_atomic(&f, b"one").unwrap();
        write_atomic(&f, b"two").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"two");
        assert!(!d.join("atomic.json.tmp").exists(), "no temp file left behind");
        // settings and bookmarks round-trip through the new location
        let b = vec![Bookmark { title: "t".into(), url: "https://a.test".into(), ts: 1 }];
        BookmarksStore::save(&b).unwrap();
        assert_eq!(BookmarksStore::load().len(), 1);
        assert!(d.join("bookmarks.json").is_file());
        let _ = std::fs::remove_file(&f);
    }

    #[test]
    fn gate_rules() {
        let (h, local, site) = (Some("127.0.0.1:8090"), Some("http://127.0.0.1:8090"), Some("cross-site"));
        // page-facing endpoints: open cross-origin
        assert_eq!(gate("/api/page-defense", h, Some("https://evil.example"), site), Ok(true));
        assert_eq!(gate("/api/report-title", h, None, site), Ok(true));
        // everything else under /api/: closed to web pages
        for r in ["/api/history", "/api/history/clear", "/api/bookmarks", "/api/import/run", "/api/tabs/close", "/api/update/apply", "/api/settings"] {
            assert!(gate(r, h, Some("https://evil.example"), site).is_err(), "{r}");
            assert!(gate(r, h, None, Some("cross-site")).is_err(), "{r} cross-site no origin");
            assert!(gate(r, h, None, Some("same-site")).is_err(), "{r} same-site");
            assert!(gate(r, h, Some("null"), None).is_err(), "{r} opaque origin");
        }
        // our own pages and the shell still work
        assert_eq!(gate("/api/history", h, local, Some("same-origin")), Ok(false));
        assert_eq!(gate("/api/history", h, None, None), Ok(false)); // shell / curl
        assert_eq!(gate("/api/history", h, None, Some("none")), Ok(false));
        assert_eq!(gate("/settings", h, None, Some("cross-site")), Ok(false)); // page navigations
        // DNS rebinding: attacker hostname pointing at 127.0.0.1
        assert!(gate("/api/history", Some("evil.example:8090"), None, None).is_err());
        assert!(gate("/start", Some("evil.example"), None, None).is_err());
        assert!(gate("/api/history", Some("localhost:8090"), None, None).is_ok());
        assert!(gate("/api/history", Some("[::1]:8090"), None, None).is_ok());
    }

    fn get(port: u16, path: &str, headers: &str) -> String {
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{headers}Connection: close\r\n\r\n").unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    }

    #[test]
    fn server_blocks_cross_site_api_but_serves_pages_and_page_endpoints() {
        isolate();
        let port = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        spawn_with_commands(port, None).unwrap();
        // a web page cannot read history, with or without Origin
        let r = get(port, "/api/history", "Origin: https://evil.example\r\nSec-Fetch-Site: cross-site\r\n");
        assert!(r.starts_with("HTTP/1.1 403"), "{r}");
        assert!(!r.to_lowercase().contains("access-control-allow-origin"));
        let r = get(port, "/api/history/clear", "Sec-Fetch-Site: cross-site\r\nSec-Fetch-Mode: navigate\r\n");
        assert!(r.starts_with("HTTP/1.1 403"), "{r}");
        // our own page reads it fine, and gets no wildcard CORS
        let r = get(port, "/api/history", &format!("Origin: http://127.0.0.1:{port}\r\nSec-Fetch-Site: same-origin\r\n"));
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        assert!(!r.to_lowercase().contains("access-control-allow-origin"), "{r}");
        // injected page scripts still work cross-origin on the page-facing endpoint
        let r = get(port, "/api/page-defense?url=https%3A%2F%2Fexample.com", "Origin: https://example.com\r\nSec-Fetch-Site: cross-site\r\n");
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        assert!(r.to_lowercase().contains("access-control-allow-origin: *"), "{r}");
        // DNS rebinding
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(s, "GET /start HTTP/1.1\r\nHost: evil.example\r\nConnection: close\r\n\r\n").unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        assert!(out.starts_with("HTTP/1.1 403"), "{out}");
    }
}
