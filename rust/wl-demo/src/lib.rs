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

pub mod addons;
pub mod bookmarks;
pub mod suggest;
pub mod tabs;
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
    pub const PRIVATE: &str = include_str!("../assets/private.html");
    pub const BOOKMARKS: &str = include_str!("../assets/bookmarks.html");
    pub const IMPORT: &str = include_str!("../assets/import.html");
    pub const ADDONS: &str = include_str!("../assets/addons.html");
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
    /// Dim bright pages (light backgrounds only, unless `dim_media`).
    #[serde(default)]
    pub dim_on: bool,
    /// Dim strength in percent (applied to the whitest backgrounds).
    #[serde(default = "default_dim_strength")]
    pub dim_strength: u8,
    /// Also dim images, video and canvas (a brightness filter at the same strength).
    #[serde(default)]
    pub dim_media: bool,
    /// Check for updates automatically (one plain GET of a static signed file).
    #[serde(default = "default_true")]
    pub update_check: bool,
    /// YouTube layout and player options (Settings > YouTube).
    #[serde(default)]
    pub youtube: YouTubeSettings,
    /// Windows: keep a Start menu shortcut so WolfLite shows up in Start search.
    #[serde(default = "default_true")]
    pub start_menu: bool,
    /// Address bar: search predictions from DuckDuckGo as you type (not for addresses).
    #[serde(default = "default_true")]
    pub search_suggestions: bool,
    /// Keep the tabs that are open, and the ones closed lately, after WolfLite closes.
    #[serde(default = "default_true")]
    pub remember_tabs: bool,
    /// Start with the tabs from last time (off: the start page offers them).
    #[serde(default)]
    pub restore_tabs: bool,
    /// Light, dark, or whatever the computer is set to.
    #[serde(default)]
    pub theme: Theme,
    /// The bookmarks bar under the toolbar. Not set: it shows once there are bookmarks.
    #[serde(default)]
    pub bookmarks_bar: Option<bool>,
}

/// How WolfLite itself looks: its toolbar, pages and menus, and what it tells websites that
/// have a light and a dark look of their own. (Dimming is something else: see `dim_on`.)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(from = "String", into = "&'static str")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

impl Theme {
    pub fn name(self) -> &'static str {
        match self {
            Theme::System => "system",
            Theme::Light => "light",
            Theme::Dark => "dark",
        }
    }
    pub fn named(name: &str) -> Option<Theme> {
        [Theme::System, Theme::Light, Theme::Dark].into_iter().find(|t| t.name() == name)
    }
}

impl From<String> for Theme {
    /// Anything else in a hand-edited file means the default.
    fn from(name: String) -> Theme {
        Theme::named(&name).unwrap_or_default()
    }
}

impl From<Theme> for &'static str {
    fn from(t: Theme) -> &'static str {
        t.name()
    }
}

/// What the injected youtube.js does on YouTube and YouTube Music.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct YouTubeSettings {
    /// Fixed home layout: hide the chosen clutter, and fit as many videos per row
    /// as the window allows at `thumb_width` CSS px each (bigger = fewer per row).
    pub layout: bool,
    pub thumb_width: u16,
    pub hide_shorts: bool,
    pub hide_playables: bool,
    pub hide_topics: bool,
    pub hide_posts: bool,
    pub hide_mixes: bool,
    pub hide_watch_later: bool,
    /// What clicking a video does: "video" (open it) or "popout" (play it in the miniplayer).
    pub click: String,
    pub mini_controls: bool,
    pub watch_later_panel: bool,
    pub unmute_previews: bool,
    /// YouTube Music: squared volume curve, so the slider feels even.
    pub music_volume_curve: bool,
    /// Remove ads: video ads (from the player response), sponsored cards, banners and promos.
    pub block_ads: bool,
}

impl Default for YouTubeSettings {
    fn default() -> Self {
        YouTubeSettings {
            layout: true,
            thumb_width: 320,
            hide_shorts: true,
            hide_playables: true,
            hide_topics: true,
            hide_posts: true,
            hide_mixes: true,
            hide_watch_later: false,
            click: "video".into(),
            mini_controls: true,
            watch_later_panel: true,
            unmute_previews: true,
            music_volume_curve: true,
            block_ads: true,
        }
    }
}

impl YouTubeSettings {
    /// Clamp values a hand-edited file or a request could get wrong.
    pub fn sanitized(mut self) -> Self {
        self.thumb_width = self.thumb_width.clamp(120, 480);
        if self.click != "popout" {
            self.click = "video".into();
        }
        self
    }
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
            dim_media: false,
            update_check: true,
            youtube: YouTubeSettings::default(),
            start_menu: true,
            search_suggestions: true,
            remember_tabs: true,
            restore_tabs: false,
            theme: Theme::System,
            bookmarks_bar: None,
        }
    }
}

impl Settings {
    fn path() -> std::path::PathBuf {
        data_dir().join("settings.json")
    }

    pub fn load() -> Self {
        let mut s: Self = load_json(&Self::path());
        s.youtube = s.youtube.sanitized();
        s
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

/// A YouTube video played in a tab (watch page or pop-out player), for the start
/// page's "Continue watching". Kept with the tabs from last time, if those are kept.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Watched {
    pub id: String,
    pub title: String,
    pub channel: String,
    /// Seconds watched and the video's length (0 when unknown).
    pub t: f64,
    pub dur: f64,
    pub ts: u64,
}

/// Videos remembered for "Continue watching".
const WATCHED_MAX: usize = 24;

fn is_video_id(s: &str) -> bool {
    (6..=20).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn watch_address(video: &str) -> String {
    format!("https://www.youtube.com/watch?v={video}")
}

/// Text from a page: control characters removed, at most `max` characters.
fn clean_text(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(max).collect::<String>().trim().to_string()
}

impl Components {
    /// Note that `id` is playing at `t` seconds. A video already in the list moves to the front.
    pub fn record_watch(&self, id: &str, title: &str, channel: &str, t: f64, dur: f64) {
        if is_private() {
            return;
        }
        let t = if t.is_finite() { t.max(0.0) } else { 0.0 };
        let dur = if dur.is_finite() { dur.max(0.0) } else { 0.0 };
        let mut list = self.watched.lock().unwrap();
        // A video reopened but not started yet reports 0 s: keep where you got to.
        if t < 1.0 && list.iter().any(|w| w.id == id) {
            return;
        }
        let mut w = match list.iter().position(|w| w.id == id) {
            Some(i) => list.remove(i),
            None => Watched { id: id.to_string(), title: String::new(), channel: String::new(), t: 0.0, dur: 0.0, ts: 0 },
        };
        w.title = title.to_string();
        if !channel.is_empty() {
            w.channel = channel.to_string();
        }
        w.t = t;
        if dur > 0.0 {
            w.dur = dur;
        }
        w.ts = now_secs();
        list.insert(0, w);
        list.truncate(WATCHED_MAX);
    }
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
    NewTab { tab_id: u64, url: String, token: String },
    /// Show `tab_id`'s webview, hide the previously active one.
    ActivateTab { tab_id: u64 },
    /// Destroy `tab_id`'s webview.
    CloseTab { tab_id: u64 },
    /// Navigate `tab_id`'s webview to `url`.
    NavigateTab { tab_id: u64, url: String },
    /// Split view: show `left` and `right` side-by-side; `right: None`
    /// returns to a single visible tab (SearchBrowser-parity feature).
    SplitLayout { left: u64, right: Option<u64> },
    /// Open a private window, at `url` if there is one.
    PrivateWindow { url: String },
    WindowMinimize,
    WindowMaximizeToggle,
    WindowClose,
    /// Begin an OS drag of the (undecorated) window.
    WindowDrag,
    /// Resize the chrome webview to `height` logical px (tab strip + toolbar
    /// + optional extensions shelf); content panes shift below it.
    ChromeHeight { height: u32 },
    /// Page dimming level in percent for every tab (0 = off), and whether images
    /// and video are dimmed too.
    Dim { level: u8, media: bool },
    /// Back / forward / reload the given tab (sent natively, never through the page).
    TabAction { tab_id: u64, action: String },
    /// Run JavaScript in one tab's webview (used by the page-to-app bridge).
    EvalScript { tab_id: u64, js: String },
    /// New YouTube settings (JSON) for every open tab's youtube.js.
    YouTube { json: String },
    /// Add (true) or remove (false) the Windows Start menu shortcut.
    StartMenu { on: bool },
    /// Look light, dark or like the system from now on.
    Theme { theme: Theme },
    /// The address bar's suggestions panel, in logical px of the chrome page
    /// (x, y, width, height), drawn over the page; None when it closes.
    ChromeOverlay { rect: Option<[u32; 4]> },
    /// A toolbar shortcut ("t", "w", "l" or "reopen") pressed while a page had focus. Sent by
    /// the shell itself, never by the server.
    Shortcut { key: String },
    /// A page in `tab_id` entered (`on`) or left fullscreen. Sent by the shell itself.
    Fullscreen { tab_id: u64, on: bool },
    /// Load, remove or switch an add-on in the engine; the outcome goes to `reply`.
    Engine { op: addons::EngineOp, reply: Sender<Result<String, String>> },
    /// Show an add-on's little window under the toolbar (its right edge at `right` logical
    /// px, 0 for the window's edge), or close it.
    AddonWindow { url: Option<String>, right: u32 },
    /// The page in the add-on's window wants to be this big (logical px). Sent by the shell itself.
    AddonWindowSize { width: u32, height: u32 },
    /// Time to see whether the toolbar is still there. Sent by the shell itself.
    ToolbarCheck,
}

/// The height of the window in logical px, kept up to date by the shell.
pub static WINDOW_HEIGHT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

#[derive(Debug, Clone, serde::Serialize)]
pub struct TabInfo {
    pub id: u64,
    pub url: String,
    pub title: String,
    pub active: bool,
    /// True while this tab occupies the right split pane.
    #[serde(default)]
    pub split: bool,
    /// Brought back from last time and not looked at yet: it has no page loaded, and the
    /// shell has no webview for it, until you switch to it.
    pub asleep: bool,
    /// The address `title` was reported for (a new page's title can arrive before it finishes loading).
    #[serde(skip)]
    pub title_url: String,
    /// The video in YouTube's small player. The page around it is the home page or a search,
    /// so its address says nothing about what you are watching.
    #[serde(skip)]
    pub playing: Option<String>,
}

impl TabInfo {
    /// The address to show, copy, bookmark and come back to: the video in YouTube's small
    /// player, or else the page.
    pub fn address(&self) -> String {
        let around = self.url.strip_prefix("https://www.youtube.com/").is_some_and(|path| !path.starts_with("watch"));
        match &self.playing {
            Some(video) if around => watch_address(video),
            _ => self.url.clone(),
        }
    }
    /// This tab, with that address.
    fn shown(&self) -> TabInfo {
        TabInfo { url: self.address(), ..self.clone() }
    }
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
    /// When each video was last looked up, so a cache miss is fetched once
    /// rather than on every playback poll.
    pub asked: Mutex<std::collections::HashMap<String, u64>>,
}

/// A video SponsorBlock had nothing for is asked about again after this long.
const SB_RETRY_SECS: u64 = 600;

impl SbState {
    pub fn new() -> Self {
        SbState {
            // Unit tests never reach the real service: nothing listens on port 9.
            client: if cfg!(test) { SbClient::with_endpoint("http://127.0.0.1:9") } else { SbClient::new() },
            cache: Mutex::new(SegmentCache::load(&cache_path()).unwrap_or_default()),
            config: Mutex::new(SkipConfig::default()),
            asked: Mutex::new(Default::default()),
        }
    }

    /// A video is playing whose segments aren't cached: look them up on a
    /// background thread (the same hash-prefix query), at most once per
    /// `SB_RETRY_SECS`. Returns whether a lookup started. Nothing is sent
    /// when every skip category is turned off.
    pub fn lookup_soon(self: &Arc<Self>, video_id: &str) -> bool {
        if !is_video_id(video_id) || self.config.lock().unwrap().enabled.is_empty() {
            return false;
        }
        let now = now_unix();
        {
            let mut asked = self.asked.lock().unwrap();
            if asked.get(video_id).is_some_and(|&at| now.saturating_sub(at) < SB_RETRY_SECS) {
                return false;
            }
            if asked.len() >= 1000 {
                asked.retain(|_, at| now.saturating_sub(*at) < SB_RETRY_SECS);
            }
            asked.insert(video_id.to_string(), now);
        }
        let me = Arc::clone(self);
        let id = video_id.to_string();
        std::thread::spawn(move || {
            if me.segments_for(&id).is_err() {
                // Offline or the service failed: try again in about 30 seconds, not 10 minutes.
                me.asked.lock().unwrap().insert(id, now_unix().saturating_sub(SB_RETRY_SECS - 30));
            }
        });
        true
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
        if !is_private() {
            let _ = self.cache.lock().unwrap().save(&cache_path());
        }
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
        if line.is_empty() || line.starts_with('!') || line.starts_with("@@") {
            continue; // comments and allow rules never filter network here
        }
        // cosmetic rules and their exceptions (##, #@#, #?#, #$#) hide elements, not requests
        if line.contains("##") || line.contains("#@#") || line.contains("#?#") || line.contains("#$#") {
            continue;
        }
        let (base, opts) = match line.split_once('$') {
            Some((b, o)) => (b, o),
            None => (line, ""),
        };
        // options that narrow a rule to certain pages or negate it: skip rather than over-block
        if opts.split(',').any(|o| o.starts_with("domain=") || o.starts_with('~') || o == "badfilter") {
            continue;
        }
        if let Some(rest) = base.strip_prefix("||") {
            let end = rest.find(|c| matches!(c, '/' | '^' | '*' | ':' | '?')).unwrap_or(rest.len());
            let host = rest[..end].to_ascii_lowercase();
            let tail = rest[end..].trim_matches(|c| matches!(c, '^' | '*'));
            if host.is_empty() {
                continue;
            }
            if tail.is_empty() || tail == "/" {
                out.push(DefensePattern { t: "h", v: host });
            } else {
                // host plus a path: match it as a substring of the full address
                out.push(DefensePattern { t: "c", v: format!("{host}{}", tail.trim_end_matches('^')) });
            }
        } else {
            let v = base.trim_end_matches('^').trim_start_matches('|').to_string();
            if !v.is_empty() && !v.contains('*') {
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
    /// YouTube videos played this session, most recent first.
    pub watched: Mutex<Vec<Watched>>,
    pub current: Mutex<(u64, String)>,
    pub settings: Mutex<Settings>,
    pub defense_patterns: Vec<DefensePattern>,
    /// Open tabs (chrome UI state); the native shell owns the webviews.
    pub tabs: Mutex<Vec<TabInfo>>,
    pub next_tab_id: Mutex<u64>,
    /// Per-tab secrets handed only to that tab's own page scripts. A web page
    /// cannot guess another tab's token, so it cannot act on another tab.
    pub tab_tokens: Mutex<std::collections::HashMap<u64, String>>,
    /// The tab shown in the right split pane, if split view is on.
    pub split_with: Mutex<Option<u64>>,
    /// Closed tabs and the tabs from last time.
    pub memory: Mutex<tabs::TabMemory>,
    /// An update is about to restart WolfLite: what is open is written down for the new version.
    restarting: std::sync::atomic::AtomicBool,
    /// This run was started by an update.
    updated: bool,
    pub addons: addons::Addons,
    /// Persisted bookmarks; mirrored into the search index as Bookmark docs.
    pub bookmarks: Mutex<bookmarks::Bookmarks>,
    /// Counts what happened, for those who wait for it (/api/state).
    news: (Mutex<u64>, std::sync::Condvar),
    pub update: Mutex<UpdateState>,
    /// Channel to the native shell — None in the standalone demo server.
    pub shell_tx: Option<Sender<ShellCommand>>,
}

impl Components {
    /// The secret for `tab_id`, created on first use.
    pub fn token_for(&self, tab_id: u64) -> String {
        self.tab_tokens
            .lock()
            .unwrap()
            .entry(tab_id)
            .or_insert_with(|| {
                let mut b = [0u8; 16];
                getrandom::getrandom(&mut b).expect("OS random source unavailable");
                b.iter().map(|x| format!("{x:02x}")).collect()
            })
            .clone()
    }

    pub fn token_ok(&self, tab_id: u64, tok: &str) -> bool {
        self.tab_tokens.lock().unwrap().get(&tab_id).is_some_and(|t| ct_eq(t.as_bytes(), tok.as_bytes()))
    }

    pub fn new() -> Arc<Self> {
        Self::with_shell(None, "http://127.0.0.1:8080/start", false)
    }

    pub fn with_shell(shell_tx: Option<Sender<ShellCommand>>, start_url: &str, after_update: bool) -> Arc<Self> {
        let mut settings = Settings::load();
        if is_private() {
            // Nothing is kept, and what you type stays here until you press Enter.
            settings = Settings { remember_tabs: false, restore_tabs: false, update_check: false, search_suggestions: false, ..settings };
        }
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
        let bookmarks = bookmarks::Bookmarks::load();
        let mut memory = if settings.remember_tabs || after_update { tabs::TabMemory::load() } else { Default::default() };
        if after_update && !settings.remember_tabs {
            memory.forget_file(); // it was only for the restart
        }
        // The tabs from last time, only the front one loaded; without them, or if one of
        // WolfLite's own pages was in front, the start page. After an update you go on where
        // you were, whatever the settings say.
        let again = if settings.restore_tabs || after_update && memory.last_is_fresh { memory.take_last() } else { Default::default() };
        let mut open: Vec<TabInfo> = again
            .tabs
            .into_iter()
            .enumerate()
            .map(|(i, t)| TabInfo {
                id: i as u64 + 1,
                title_url: t.url.clone(),
                url: t.url,
                title: t.title,
                active: again.active == Some(i),
                split: false,
                asleep: again.active != Some(i),
                playing: None,
            })
            .collect();
        if !open.iter().any(|t| t.active) {
            open.push(TabInfo {
                id: open.len() as u64 + 1,
                url: start_url.to_string(),
                title: "New Tab".to_string(),
                active: true,
                split: false,
                asleep: false,
                title_url: String::new(),
                playing: None,
            });
        }
        let watched = std::mem::take(&mut memory.watched);
        let comps = Arc::new(Components {
            engine_tx: spawn_engine(),
            sb,
            index: Mutex::new(seeded_index()),
            next_doc_id: Mutex::new(10_000),
            history: Mutex::new(if is_private() { Vec::new() } else { ImportedHistoryStore::load() }),
            watched: Mutex::new(watched),
            current: Mutex::new((0, String::new())),
            settings: Mutex::new(settings),
            defense_patterns: rule_patterns(DEMO_RULES),
            next_tab_id: Mutex::new(open.len() as u64),
            tabs: Mutex::new(open),
            tab_tokens: Mutex::new(Default::default()),
            split_with: Mutex::new(None),
            memory: Mutex::new(memory),
            restarting: Default::default(),
            updated: after_update && wl_update::pending_version(&data_dir()).as_deref() == Some(APP_VERSION),
            addons: if is_private() { Default::default() } else { addons::Addons::load() },
            bookmarks: Mutex::new(bookmarks),
            news: Default::default(),
            update: Mutex::new(UpdateState::default()),
            shell_tx,
        });
        comps.rebuild_index();
        // (Not in tests, where these would save and fetch in the middle of another one.)
        if comps.shell_tx.is_some() && !cfg!(test) {
            // What is open, written down shortly after it changes.
            let c = Arc::downgrade(&comps);
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_millis(1500));
                let Some(c) = c.upgrade() else { break };
                c.save_tabs(false);
            });
            // Background update check: shortly after start, then at most daily.
            let c = Arc::clone(&comps);
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(20));
                loop {
                    let due = now_secs().saturating_sub(c.update.lock().unwrap().checked_at) >= 86_400;
                    if due && c.settings.lock().unwrap().update_check {
                        run_update_check(&c);
                        if let Err(e) = c.addons.update() {
                            eprintln!("WolfLite: could not look for newer add-ons: {e}");
                        }
                    }
                    std::thread::sleep(Duration::from_secs(3_600));
                }
            });
        }
        comps
    }

    /// Asks the window to do something with an add-on, and waits for the outcome.
    fn engine(&self, op: addons::EngineOp) -> Result<String, String> {
        let tx = self.shell_tx.as_ref().filter(|_| cfg!(windows) || cfg!(test)).ok_or("add-ons only work in WolfLite for Windows so far")?;
        let (reply, answer) = mpsc::channel();
        tx.send(ShellCommand::Engine { op, reply }).map_err(|_| "WolfLite is closing")?;
        answer.recv_timeout(Duration::from_secs(30)).unwrap_or_else(|_| Err("the engine didn't answer".into()))
    }

    /// A page of an add-on you have, such as its settings.
    fn is_addon_page(&self, url: &str) -> bool {
        let id = url.strip_prefix("chrome-extension://").and_then(|r| r.split('/').next()).unwrap_or("");
        !id.is_empty() && self.addons.list.lock().unwrap().iter().any(|a| a.engine_id == id)
    }

    /// Opens a new tab in front.
    fn open_tab(&self, url: String) -> u64 {
        let id = self.new_tab_id();
        {
            let mut tabs = self.tabs.lock().unwrap();
            tabs.iter_mut().for_each(|t| t.active = false);
            tabs.push(TabInfo { id, url, title: "New Tab".to_string(), active: true, split: false, asleep: true, title_url: String::new(), playing: None });
        }
        self.show_tab(id);
        id
    }

    fn new_tab_id(&self) -> u64 {
        let mut id = self.next_tab_id.lock().unwrap();
        *id += 1;
        *id
    }

    /// Shows a tab in the window, loading it first if it is still asleep.
    fn show_tab(&self, id: u64) {
        let asleep = {
            let mut tabs = self.tabs.lock().unwrap();
            let Some(t) = tabs.iter_mut().find(|t| t.id == id) else { return };
            std::mem::take(&mut t.asleep).then(|| t.url.clone())
        };
        let Some(tx) = &self.shell_tx else { return };
        let Some(url) = asleep else {
            let _ = tx.send(ShellCommand::ActivateTab { tab_id: id });
            return;
        };
        let _ = tx.send(ShellCommand::NewTab { tab_id: id, url, token: self.token_for(id) });
        // In split view a tab that is made now takes the left pane; re-assert the layout
        // so the right pane stays visible (FIFO after NewTab).
        let right = *self.split_with.lock().unwrap();
        if let Some(right) = right.filter(|r| *r != id) {
            let _ = tx.send(ShellCommand::SplitLayout { left: id, right: Some(right) });
        }
    }

    /// Opens saved tabs again, one of them in front. The others wait, not loaded, until
    /// you switch to them, so bringing back thirty tabs doesn't load thirty pages at once.
    fn reopen(&self, r: tabs::Reopen) -> usize {
        let (n, front) = (r.tabs.len(), r.active.unwrap_or(0));
        let mut show = None;
        {
            let mut tabs = self.tabs.lock().unwrap();
            for (i, t) in r.tabs.into_iter().enumerate() {
                let id = self.new_tab_id();
                if i == front {
                    tabs.iter_mut().for_each(|t| t.active = false);
                    show = Some(id);
                }
                // A single tab goes back to its old place, a whole set to the end.
                let at = if n == 1 { t.at.min(tabs.len()) } else { tabs.len() };
                tabs.insert(at, TabInfo { id, title_url: t.url.clone(), url: t.url, title: t.title, active: i == front, split: false, asleep: true, playing: None });
            }
        }
        if let Some(id) = show {
            self.show_tab(id);
        }
        n
    }

    /// Something changed: whoever waits for news looks again.
    fn touch(&self) {
        *self.news.0.lock().unwrap() += 1;
        self.news.1.notify_all();
    }

    fn toolbar_state(&self) -> serde_json::Value {
        let (bar, marks) = (self.marks_bar(), self.bookmarks.lock().unwrap().rev);
        serde_json::json!({ "tabs": self.shown_tabs(), "dim": self.dim_state(), "update": self.update_state(), "marks": marks, "bar": bar, "private": is_private() })
    }

    fn dim_state(&self) -> serde_json::Value {
        let st = self.settings.lock().unwrap();
        let level = if st.dim_on { st.dim_strength } else { 0 };
        serde_json::json!({ "on": st.dim_on, "strength": st.dim_strength, "media": st.dim_media, "level": level })
    }

    fn update_state(&self) -> serde_json::Value {
        let enabled = self.settings.lock().unwrap().update_check;
        let st = self.update.lock().unwrap();
        serde_json::json!({
            "current": APP_VERSION, "enabled": enabled, "checked_at": st.checked_at,
            "available": st.available, "error": st.error, "busy": st.busy,
            "progress": st.progress, "updated": self.updated, "password": update_kind() == wl_update::DEB,
        })
    }

    /// Does the bookmarks bar show?
    fn marks_bar(&self) -> bool {
        let chosen = self.settings.lock().unwrap().bookmarks_bar;
        chosen.unwrap_or_else(|| !self.bookmarks.lock().unwrap().tree().is_empty())
    }

    /// The open tabs, each with the address to show for it.
    fn shown_tabs(&self) -> Vec<TabInfo> {
        self.tabs.lock().unwrap().iter().map(TabInfo::shown).collect()
    }

    /// Writes down what is open, if the setting says so (`now`: WolfLite is closing).
    fn save_tabs(&self, now: bool) {
        if !self.settings.lock().unwrap().remember_tabs && !self.restarting.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let (open, watched) = (self.shown_tabs(), self.watched.lock().unwrap().clone());
        if let Err(e) = self.memory.lock().unwrap().save(&open, &watched, now) {
            eprintln!("WolfLite: could not save the open tabs: {e}");
        }
    }

    /// Rebuild the search index from seeds + bookmarks + session history.
    fn rebuild_index(&self) {
        let mut idx = seeded_index();
        let mut id = 5_000;
        for b in self.bookmarks.lock().unwrap().all() {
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

    /// Record a visit. `title` is the page's title when it is already known, else the address.
    fn record_visit(&self, url: &str, title: &str) {
        if is_private() {
            return;
        }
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
            title: title.to_string(),
            url: url.to_string(),
            keywords: vec![],
            timestamp: now,
        });
        let mut history = self.history.lock().unwrap();
        history.insert(
            0,
            HistoryEntry {
                title: title.to_string(),
                url: url.to_string(),
                ts: now,
            },
        );
        history.truncate(20_000);
    }

    /// Is blocking disabled for this site (settings exceptions, suffix match)?
    fn blocking_disabled_for(&self, url: &str) -> bool {
        let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
        let auth = rest.split(|c| matches!(c, '/' | '?' | '#')).next().unwrap_or(rest);
        let auth = auth.rsplit('@').next().unwrap_or(auth); // drop user:pass@
        let host = auth.split(':').next().unwrap_or(auth).trim_end_matches('.').to_ascii_lowercase();
        let host = host.trim_start_matches("www.").to_string();
        let settings = self.settings.lock().unwrap();
        settings.exceptions.iter().any(|e| {
            let e = e.trim().to_ascii_lowercase();
            let e = e.trim_start_matches("www.");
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
    /// Whether the connection stays open for another request.
    static KEEP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Endpoints the scripts injected into *web pages* call. Everything else under
/// /api/ is for WolfLite's own pages and the shell, and is never reachable from
/// a web page.
const PAGE_API: &[&str] = &["/api/page-defense", "/api/sb/decision", "/api/report-title", "/api/youtube"];

/// SponsorBlock answers only for requests that really come from a YouTube page,
/// so other sites cannot probe which videos are in the cache.
fn sb_origin_ok(origin: &str) -> bool {
    let Some(host) = origin.strip_prefix("https://") else { return false };
    let host = host.split('/').next().unwrap_or("").split(':').next().unwrap_or("");
    matches!(host, "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" | "youtu.be" | "www.youtu.be")
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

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
/// - So is one that comes from no page at all (Sec-Fetch-Site: none), as an add-on's
///   does. The engine already keeps add-ons away from this address (see the shell's
///   ENGINE_ARGS); this is for when it doesn't.
/// Requests with none of these headers (the shell, curl) are allowed.
pub fn gate(route: &str, host: Option<&str>, origin: Option<&str>, site: Option<&str>) -> Result<bool, &'static str> {
    if host.is_some_and(|h| !is_local_host(h)) {
        return Err("bad host");
    }
    if is_page_api(route) {
        return Ok(true);
    }
    if route.starts_with("/api/") {
        let cross_site = matches!(site, Some("cross-site") | Some("same-site") | Some("none"));
        let foreign_origin = origin.is_some_and(|o| o != "null" && !is_local_origin(o)) || origin == Some("null");
        if cross_site || foreign_origin {
            return Err("cross-site request blocked");
        }
    }
    Ok(false)
}

/// The answer in one piece: in two, the second waits for the first to be acknowledged.
fn send(stream: &mut TcpStream, head: String, body: &[u8]) {
    let keep = KEEP.with(|k| k.get());
    let mut out = format!("{head}Content-Length: {}\r\nConnection: {}\r\n\r\n", body.len(), if keep { "keep-alive" } else { "close" }).into_bytes();
    out.extend_from_slice(body);
    if stream.write_all(&out).is_err() {
        KEEP.with(|k| k.set(false));
    }
}

fn respond(stream: &mut TcpStream, status: &str, content_type: &str, body: &str) {
    let cors = if CORS.with(|c| c.get()) { "Access-Control-Allow-Origin: *\r\n" } else { "" };
    // No framing (clickjacking), no MIME sniffing, no referrer leakage.
    let hardening = "X-Frame-Options: DENY\r\nContent-Security-Policy: frame-ancestors 'none'\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n";
    send(stream, format!("HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\n{hardening}{cors}"), body.as_bytes());
}

/// A picture that came with an add-on. An .svg can hold scripts: they never run, not even
/// if the picture is opened by itself.
fn respond_picture(stream: &mut TcpStream, picture: Option<(Vec<u8>, &'static str)>) {
    let Some((bytes, kind)) = picture else { return respond(stream, "404 Not Found", "text/plain", "no picture") };
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; sandbox; frame-ancestors 'none'\r\nX-Frame-Options: DENY\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n"
    );
    send(stream, head, &bytes);
}

fn json_ok(stream: &mut TcpStream, value: serde_json::Value) {
    respond(stream, "200 OK", "application/json", &value.to_string());
}

fn json_err(stream: &mut TcpStream, msg: &str) {
    json_ok(stream, serde_json::json!({ "error": msg }));
}

/// An address a new tab can open: http(s) or about:, with no spaces or control characters.
fn is_openable_url(u: &str) -> bool {
    let l = u.to_ascii_lowercase();
    (l.starts_with("http://") && l.len() > 7 || l.starts_with("https://") && l.len() > 8 || l.starts_with("about:"))
        && !u.chars().any(|c| c.is_whitespace() || c.is_control())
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
                // Move (copy, then delete the original) so a legacy copy can never
                // be re-imported later, for example after "Clear history".
                if from.is_file() && !to.exists() && std::fs::copy(&from, &to).is_ok() {
                    let _ = std::fs::remove_file(&from);
                }
            }
        }
        dir
    })
    .clone()
}

/// Files that existed but could not be read or set aside. We never overwrite
/// these: replacing a file we could not read would destroy the user's data.
fn blocked_files() -> &'static std::sync::Mutex<std::collections::HashSet<std::path::PathBuf>> {
    static B: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<std::path::PathBuf>>> = std::sync::OnceLock::new();
    B.get_or_init(Default::default)
}

/// Write a file so a crash or power loss can never leave it half-written:
/// write a uniquely named sibling temp file, flush it to disk, then rename it
/// over the target. All writes in the process are serialized.
pub fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    if is_private() {
        return Ok(()); // it lasts as long as the window
    }
    write_file(path, bytes)
}

/// The same from a private window too: for what you ask to be kept, a bookmark.
fn write_file(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    static SAVE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if blocked_files().lock().unwrap_or_else(|e| e.into_inner()).contains(path) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("{} could not be read, so it is left untouched", path.display()),
        ));
    }
    let _g = SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(format!(".{}.{}.tmp", std::process::id(), SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let tmp = std::path::PathBuf::from(tmp);
    let result = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        std::io::Write::write_all(&mut f, bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    } else {
        #[cfg(unix)]
        if let Some(dir) = path.parent().and_then(|d| std::fs::File::open(d).ok()) {
            let _ = dir.sync_all(); // make the rename itself durable
        }
    }
    result
}

/// Load a JSON data file without ever losing what is in it.
///  - missing or empty file: the default value (nothing to lose);
///  - unparseable (truncated, garbage): the file is set aside as
///    `<name>.corrupt-<time>` (the newest 5 are kept) and the default is used,
///    so the next save cannot overwrite the user's data;
///  - unreadable (locked, permissions): retried briefly, then the default is used
///    and saving to that file is refused for this run.
/// A UTF-8 byte-order mark is accepted.
pub fn load_json<T: serde::de::DeserializeOwned + Default>(path: &std::path::Path) -> T {
    let mut bytes = None;
    for attempt in 0..3 {
        match std::fs::read(path) {
            Ok(b) => {
                bytes = Some(b);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return T::default(),
            Err(_) if attempt < 2 => std::thread::sleep(Duration::from_millis(60)),
            Err(e) => {
                eprintln!("WolfLite: cannot read {}: {e}; leaving it untouched", path.display());
                blocked_files().lock().unwrap_or_else(|e| e.into_inner()).insert(path.to_path_buf());
                return T::default();
            }
        }
    }
    let bytes = bytes.unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    if text.trim().is_empty() {
        return T::default();
    }
    match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => {
            quarantine(path, &e.to_string());
            T::default()
        }
    }
}

fn quarantine(path: &std::path::Path, why: &str) {
    if is_private() {
        return;
    }
    let ts = now_secs();
    let mut dest = path.as_os_str().to_os_string();
    dest.push(format!(".corrupt-{ts}"));
    let dest = std::path::PathBuf::from(dest);
    match std::fs::rename(path, &dest) {
        Ok(()) => eprintln!("WolfLite: {} was unreadable ({why}); kept as {}", path.display(), dest.display()),
        Err(e) => {
            eprintln!("WolfLite: {} is unreadable ({why}) and could not be set aside ({e}); not overwriting it", path.display());
            blocked_files().lock().unwrap_or_else(|e| e.into_inner()).insert(path.to_path_buf());
            return;
        }
    }
    // keep only the 5 newest quarantined copies of this file
    if let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) {
        let prefix = format!("{name}.corrupt-");
        let mut old: Vec<_> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
            .map(|e| e.path())
            .collect();
        old.sort();
        for p in old.iter().rev().skip(5) {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// The port of the WolfLite that a private window was opened from; 0 in any other window.
/// A private window is a process of its own. It has your settings and bookmarks, starts
/// without your history, tabs and add-ons, and writes nothing down.
static PRIVATE_OF: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn go_private(opened_from: u16) {
    PRIVATE_OF.store(opened_from.max(1).into(), std::sync::atomic::Ordering::Relaxed);
}
pub fn is_private() -> bool {
    PRIVATE_OF.load(std::sync::atomic::Ordering::Relaxed) != 0
}
/// Asks the window it was opened from, if that is still open.
fn ask_opener(path: &str) -> Option<serde_json::Value> {
    let port = PRIVATE_OF.load(std::sync::atomic::Ordering::Relaxed);
    let answer = ureq::get(&format!("http://127.0.0.1:{port}{path}")).timeout(Duration::from_secs(3)).call().ok()?;
    serde_json::from_str(&answer.into_string().ok()?).ok()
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
    /// How much of it has been downloaded, in percent.
    pub progress: u8,
}

fn manifest_url() -> String {
    std::env::var("WOLF_UPDATE_URL").unwrap_or_else(|_| wl_update::DEFAULT_MANIFEST_URL.to_string())
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// How this WolfLite is updated (see [`wl_update::kind`]).
fn update_kind() -> &'static str {
    static K: std::sync::OnceLock<&str> = std::sync::OnceLock::new();
    K.get_or_init(|| wl_update::running_binary().map_or(wl_update::current_os(), |b| wl_update::kind(&b)))
}

/// Run one update check and record the outcome.
fn run_update_check(comps: &Components) {
    let r = wl_update::check(&manifest_url(), "wolf-shell", APP_VERSION, update_kind(), wl_update::PUBLIC_KEY_HEX);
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
fn apply_update(u: &wl_update::Update, progress: impl Fn(u8)) -> Result<(), String> {
    let cur = wl_update::running_binary().map_err(|e| e.to_string())?;
    let deb = u.asset.os == wl_update::DEB;
    // Fail before downloading anything if this install can't be replaced in place.
    if !deb {
        wl_update::can_self_update(&cur)?;
    }
    // Download into a private folder (not the shared temp dir) under an
    // unpredictable name, created exclusively.
    let dir = data_dir().join("updates");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    if let Ok(rd) = std::fs::read_dir(&dir) {
        rd.flatten().for_each(|e| {
            let _ = std::fs::remove_file(e.path()); // leftovers from an earlier attempt
        });
    }
    let mut tmp = wl_update::unique_path(&dir, "update");
    if deb {
        tmp.set_extension("deb"); // apt goes by the name
    }
    wl_update::download_verified(u, &tmp, |bytes| progress((bytes * 100 / u.asset.size.max(1)) as u8))?;
    let r = if deb { wl_update::install_deb(&tmp) } else { wl_update::swap_exe(&tmp, &cur) };
    let _ = std::fs::remove_file(&tmp);
    r?;
    // Keep the previous build until the new one has proven it starts and stays up.
    let _ = wl_update::mark_pending(&data_dir(), APP_VERSION, &u.version);
    wl_update::spawn_detached(&cur, &["--after-update"]).map_err(|e| format!("installed, but could not relaunch: {e}"))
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
        load_json::<Vec<E>>(&Self::path())
            .into_iter()
            .map(|e| HistoryEntry { title: e.title, url: e.url, ts: e.ts })
            .collect()
    }
    pub fn save(v: &[HistoryEntry]) -> std::io::Result<()> {
        write_atomic(&Self::path(), &serde_json::to_vec(v)?)
    }
    pub fn clear() {
        let _ = std::fs::remove_file(Self::path());
    }
}

/// One connection: requests one after another, until the other side is done or has been
/// quiet for a minute. (A connection for each request cost more than most answers.)
fn handle_client(mut stream: TcpStream, comps: &Arc<Components>) {
    stream.set_read_timeout(Some(Duration::from_secs(60))).ok();
    stream.set_nodelay(true).ok();
    let Ok(incoming) = stream.try_clone() else { return };
    let mut reader = BufReader::new(incoming);
    loop {
        KEEP.with(|k| k.set(false));
        handle_request(&mut stream, &mut reader, comps);
        if !KEEP.with(|k| k.get()) {
            return;
        }
    }
}

/// Requests that change nothing the toolbar shows. After any other, it looks again.
const QUIET: &[&str] = &["/api/state", "/api/tabs", "/api/page-defense", "/api/sb/decision", "/api/suggest", "/api/suggest/web", "/api/watching", "/api/addons/icon"];

struct News<'a>(&'a Components);
impl Drop for News<'_> {
    fn drop(&mut self) {
        self.0.touch();
    }
}

fn handle_request(mut stream: &mut TcpStream, mut reader: &mut BufReader<TcpStream>, comps: &Arc<Components>) {
    // Read at most this much of the request line / each header, and 64 KiB of
    // headers in total, so a client cannot make us buffer without limit.
    const LINE_CAP: u64 = 16 * 1024;
    const HEADERS_CAP: usize = 64 * 1024;
    const BODY_CAP: usize = 1024 * 1024;
    fn read_line_capped<R: BufRead>(r: &mut R, out: &mut String) -> Option<bool> {
        let n = r.by_ref().take(LINE_CAP).read_line(out).ok()?;
        Some(n == 0 || out.ends_with('\n'))
    }
    let mut request_line = String::new();
    match read_line_capped(&mut reader, &mut request_line) {
        Some(true) if !request_line.is_empty() => {}
        Some(false) => return respond(&mut stream, "414 URI Too Long", "text/plain; charset=utf-8", "request too long"),
        _ => return,
    }
    // Capture Content-Length (POST bodies) and the headers the gate needs.
    let mut content_length = 0usize;
    let (mut host, mut origin, mut site) = (None::<String>, None::<String>, None::<String>);
    let mut keep = request_line.trim_end().ends_with("HTTP/1.1") && !request_line.starts_with("HEAD ");
    let mut line = String::new();
    let mut header_bytes = 0usize;
    loop {
        line.clear();
        match read_line_capped(&mut reader, &mut line) {
            Some(true) => {}
            Some(false) => return respond(&mut stream, "431 Request Header Fields Too Large", "text/plain; charset=utf-8", "header too long"),
            None => return,
        }
        header_bytes += line.len();
        if line == "\r\n" || line == "\n" || line.is_empty() {
            break;
        }
        if header_bytes > HEADERS_CAP {
            return respond(&mut stream, "431 Request Header Fields Too Large", "text/plain; charset=utf-8", "headers too large");
        }
        if let Some((k, v)) = line.split_once(':') {
            let v = v.trim().to_string();
            match k.trim().to_ascii_lowercase().as_str() {
                "content-length" => content_length = v.parse().unwrap_or(0),
                "connection" => keep &= !v.eq_ignore_ascii_case("close"),
                "host" => host = Some(v),
                "origin" => origin = Some(v),
                "sec-fetch-site" => site = Some(v),
                _ => {}
            }
        }
    }

    let mut parts = request_line.split_whitespace();
    let _method = parts.next().unwrap_or("GET");
    let path = parts.next().unwrap_or("/");
    let (route, query_raw) = path.split_once('?').unwrap_or((path, ""));
    let params = parse_query(query_raw);

    // Decide BEFORE reading any body: a rejected request never gets to make us
    // buffer its payload.
    match gate(route, host.as_deref(), origin.as_deref(), site.as_deref()) {
        Ok(cors) => CORS.with(|c| c.set(cors)),
        Err(why) => {
            CORS.with(|c| c.set(false));
            return respond(&mut stream, "403 Forbidden", "text/plain; charset=utf-8", why);
        }
    }
    if content_length > BODY_CAP {
        return respond(&mut stream, "413 Payload Too Large", "text/plain; charset=utf-8", "body too large");
    }
    let mut body = String::new();
    if content_length > 0 {
        reader
            .by_ref()
            .take(content_length as u64)
            .read_to_string(&mut body)
            .ok();
    }
    KEEP.with(|k| k.set(keep && body.len() == content_length));
    let _news = (route.starts_with("/api/") && !QUIET.contains(&route)).then(|| News(comps));

    if is_private() && route.starts_with("/api/addons/") {
        return json_err(&mut stream, "add-ons don't run in a private window");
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
            if is_private() { pages::PRIVATE } else { pages::START },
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
        "/addons" => respond(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            pages::ADDONS,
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
        "/suggest.js" => respond(
            &mut stream,
            "200 OK",
            "text/javascript; charset=utf-8",
            include_str!("../assets/suggest.js"),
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

        // Back / forward / reload for the ACTIVE tab, sent natively by the shell.
        "/api/tabs/action" => {
            let action = query_get(&params, "action").unwrap_or("");
            if !matches!(action, "back" | "fwd" | "reload") {
                return json_err(&mut stream, "action must be back, fwd or reload");
            }
            let active = comps.tabs.lock().unwrap().iter().find(|t| t.active).map(|t| t.id);
            if let (Some(tx), Some(tab_id)) = (&comps.shell_tx, active) {
                let _ = tx.send(ShellCommand::TabAction { tab_id, action: action.to_string() });
            }
            json_ok(&mut stream, serde_json::json!({ "ok": true }));
        }

        // The shell fetches a tab's secret to inject into that tab's page scripts.
        // Not a page endpoint: the cross-site gate refuses it for web pages.
        "/api/tab-token" => {
            let id: u64 = query_get(&params, "id").and_then(|v| v.parse().ok()).unwrap_or(0);
            if !comps.tabs.lock().unwrap().iter().any(|t| t.id == id) {
                return json_err(&mut stream, "unknown tab");
            }
            json_ok(&mut stream, serde_json::json!({ "token": comps.token_for(id) }));
        }

        "/api/report-load" => {
            let url = query_get(&params, "url").unwrap_or("").to_string();
            let tab_id: Option<u64> = query_get(&params, "tab_id").and_then(|v| v.parse().ok());
            // phase=start: the tab began loading `url`. Noting the address now lets the
            // page's title, which often arrives before loading finishes, be matched to it.
            let started = query_get(&params, "phase") == Some("start");
            let mut title = None;
            if let Some(id) = tab_id {
                if let Some(tab) = comps.tabs.lock().unwrap().iter_mut().find(|t| t.id == id) {
                    if tab.title_url == url && !tab.title.is_empty() {
                        title = Some(tab.title.clone());
                    }
                    tab.url = url.clone();
                }
            }
            if !url.is_empty() && !started && !url.starts_with("chrome-extension:") {
                comps.record_visit(&url, title.as_deref().unwrap_or(&url));
                let mut cur = comps.current.lock().unwrap();
                cur.0 += 1;
                cur.1 = url.clone();
            }
            json_ok(&mut stream, serde_json::json!({ "ok": true }));
        }

        "/api/report-title" => {
            let tab_id: u64 = query_get(&params, "tab_id").and_then(|v| v.parse().ok()).unwrap_or(0);
            if !comps.token_ok(tab_id, query_get(&params, "tok").unwrap_or("")) {
                return respond(&mut stream, "403 Forbidden", "application/json", r#"{"error":"bad tab token"}"#);
            }
            let title: String = query_get(&params, "title").unwrap_or("").chars().filter(|c| !c.is_control()).take(200).collect();
            // A YouTube page also says which video is in its small player (none: empty). Only
            // the video's id is taken from the page, never an address.
            let playing = query_get(&params, "playing").map(|v| is_video_id(v).then(|| v.to_string()));
            let mut started = None;
            if let (Some(playing), Some(tab)) = (playing, comps.tabs.lock().unwrap().iter_mut().find(|t| t.id == tab_id)) {
                if tab.playing != playing {
                    tab.playing = playing;
                    started = Some(tab.address()).filter(|a| *a != tab.url);
                }
            }
            if let Some(video) = started {
                comps.record_visit(&video, if title.is_empty() { &video } else { &title });
            }
            if !title.is_empty() {
                let mut url = None;
                if let Some(tab) = comps.tabs.lock().unwrap().iter_mut().find(|t| t.id == tab_id) {
                    tab.title = title.clone();
                    tab.title_url = tab.address();
                    url = Some(tab.address());
                }
                // History records a visit by its address; give its latest entry the page's title.
                if let Some(url) = url.filter(|u| !u.is_empty()) {
                    if let Some(h) = comps.history.lock().unwrap().iter_mut().take(50).find(|h| h.url == url) {
                        h.title = title;
                    }
                }
            }
            json_ok(&mut stream, serde_json::json!({ "ok": true }));
        }

        // What the toolbar shows. ?seen=MARK, the mark of what you have: the answer comes when
        // there is something else, or after a while.
        "/api/state" => {
            let seen = query_get(&params, "seen").unwrap_or("");
            let until = std::time::Instant::now() + Duration::from_secs(25);
            let (mark, mut state) = loop {
                let news = *comps.news.0.lock().unwrap();
                let state = comps.toolbar_state();
                let mark = {
                    use std::hash::{Hash, Hasher};
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    state.to_string().hash(&mut h);
                    format!("{:x}", h.finish())
                };
                if mark != seen || std::time::Instant::now() >= until {
                    break (mark, state);
                }
                // (The time limit is for what changes without a request, such as a download.)
                let n = comps.news.0.lock().unwrap();
                if *n == news {
                    let _ = comps.news.1.wait_timeout(n, Duration::from_millis(500));
                }
            };
            state["mark"] = mark.into();
            json_ok(&mut stream, state);
        }

        "/api/tabs" => {
            json_ok(&mut stream, serde_json::json!({ "tabs": comps.shown_tabs() }));
        }

        "/api/tabs/new" => {
            let url = query_get(&params, "url").unwrap_or("").to_string();
            // The engine refuses anything else (e.g. "https //x"), so don't make a tab for it.
            if !is_openable_url(&url) && !comps.is_addon_page(&url) {
                return json_err(&mut stream, "not a web address");
            }
            let tab_id = comps.open_tab(url);
            json_ok(&mut stream, serde_json::json!({ "ok": true, "tab_id": tab_id }));
        }

        "/api/tabs/activate" => {
            let id: u64 = query_get(&params, "id").and_then(|v| v.parse().ok()).unwrap_or(0);
            // Activating the split tab swaps panes: the previous active tab
            // takes the right pane so one tab never fills both.
            let mut swap: Option<ShellCommand> = None;
            {
                let mut tabs = comps.tabs.lock().unwrap();
                // An unknown id (a tab that just closed, say) would leave no tab active and the window blank.
                if !tabs.iter().any(|t| t.id == id) {
                    drop(tabs);
                    return json_err(&mut stream, "no such tab");
                }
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
            comps.show_tab(id);
            if let (Some(tx), Some(cmd)) = (&comps.shell_tx, swap) {
                let _ = tx.send(cmd);
            }
            json_ok(&mut stream, serde_json::json!({ "ok": true }));
        }

        "/api/tabs/close" => {
            let id: u64 = query_get(&params, "id").and_then(|v| v.parse().ok()).unwrap_or(0);
            comps.tab_tokens.lock().unwrap().remove(&id);
            let mut activate: Option<u64> = None;
            let mut split_ended = false;
            {
                let mut tabs = comps.tabs.lock().unwrap();
                if let Some(at) = tabs.iter().position(|t| t.id == id) {
                    let closed = tabs.remove(at);
                    comps.memory.lock().unwrap().note_closed(&closed.shown(), at);
                    // The tab that moves into its place is shown next, or the one before
                    // it if it was the last one.
                    if closed.active && !tabs.is_empty() {
                        let next = at.min(tabs.len() - 1);
                        tabs[next].active = true;
                        activate = Some(tabs[next].id);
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
                    comps.show_tab(a);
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

        // Add-ons you have.
        "/api/addons" => {
            let list = comps.addons.list.lock().unwrap().clone();
            json_ok(&mut stream, serde_json::json!({ "supported": cfg!(windows) && !is_private(), "addons": list }));
        }

        // Mozilla's catalogue: ?q=words, or without them some well-known ones.
        "/api/addons/search" => {
            let q = clean_text(query_get(&params, "q").unwrap_or(""), 100);
            match if q.is_empty() { addons::store::picks() } else { addons::store::search(&q) } {
                Ok(found) => json_ok(&mut stream, serde_json::json!({ "q": q, "found": found })),
                Err(e) => json_err(&mut stream, &e),
            }
        }

        // Adding one takes two steps. ?id=firefox:name or chrome:letters gets it and says
        // what it is; /add?token= puts it to work once you agreed, /cancel?token= throws it away.
        "/api/addons/prepare" => match comps.addons.prepare(query_get(&params, "id").unwrap_or("")) {
            Ok((token, addon)) => json_ok(&mut stream, serde_json::json!({ "token": token, "addon": addon })),
            Err(e) => json_err(&mut stream, &e),
        },
        "/api/addons/add" => match comps.addons.add(query_get(&params, "token").unwrap_or(""), |op| comps.engine(op)) {
            Ok(addon) => json_ok(&mut stream, serde_json::json!({ "ok": true, "addon": addon })),
            Err(e) => json_err(&mut stream, &e),
        },
        "/api/addons/cancel" => {
            comps.addons.cancel(query_get(&params, "token").unwrap_or(""));
            json_ok(&mut stream, serde_json::json!({ "ok": true }));
        }

        "/api/addons/set" | "/api/addons/remove" => {
            let key = query_get(&params, "key").unwrap_or("");
            let done = if route == "/api/addons/set" {
                comps.addons.set(key, query_get(&params, "on") == Some("1"), |op| comps.engine(op))
            } else {
                comps.addons.remove(key, |op| comps.engine(op))
            };
            match done {
                Ok(()) => json_ok(&mut stream, serde_json::json!({ "ok": true })),
                Err(e) => json_err(&mut stream, &e),
            }
        }

        // ?key= opens its little window (&right= where), &page=options its settings in a tab.
        "/api/addons/open" => {
            let Some(a) = comps.addons.get(query_get(&params, "key").unwrap_or("")) else { return json_err(&mut stream, "no such add-on") };
            let options = query_get(&params, "page") == Some("options") || a.about.popup.is_empty();
            let page = if options { &a.about.options } else { &a.about.popup };
            if page.is_empty() || !a.on {
                return json_err(&mut stream, "it has nothing to open");
            }
            let url = format!("chrome-extension://{}/{page}", a.engine_id);
            if options {
                comps.open_tab(url);
            } else if let Some(tx) = &comps.shell_tx {
                let right = query_get(&params, "right").and_then(|v| v.parse().ok()).unwrap_or(0);
                let _ = tx.send(ShellCommand::AddonWindow { url: Some(url), right });
            }
            json_ok(&mut stream, serde_json::json!({ "ok": true }));
        }

        "/api/addons/icon" => {
            let get = |k| query_get(&params, k).unwrap_or("");
            let picture = comps.addons.icon(get("key")).or_else(|| comps.addons.waiting_icon(get("token")));
            respond_picture(&mut stream, picture);
        }

        // Tabs you can get back: closed ones, and the ones from last time.
        "/api/tabs/closed" => {
            let m = comps.memory.lock().unwrap();
            json_ok(&mut stream, serde_json::json!({ "last": m.last, "last_ts": m.last_ts, "closed": m.closed }));
        }

        // ?id=N opens that one again (with &here=1 the page that asked goes there itself),
        // ?all=1 every tab from last time; without either, whatever was closed last
        // (Ctrl+Shift+T). &instead=TAB closes that tab afterwards, if it is one of
        // WolfLite's own pages: the start page the tabs were brought back from.
        "/api/tabs/reopen" => {
            let id: Option<u64> = query_get(&params, "id").map(|v| v.parse().unwrap_or(0));
            let picked = {
                let mut m = comps.memory.lock().unwrap();
                match id {
                    Some(id) => match m.take(id) {
                        Some(t) if query_get(&params, "here") == Some("1") => {
                            drop(m);
                            return json_ok(&mut stream, serde_json::json!({ "ok": true, "url": t.url }));
                        }
                        t => tabs::Reopen { tabs: t.into_iter().collect(), active: Some(0) },
                    },
                    None if query_get(&params, "all") == Some("1") => m.take_last(),
                    None => m.take_newest(),
                }
            };
            let opened = comps.reopen(picked);
            let instead: Option<u64> = query_get(&params, "instead").and_then(|v| v.parse().ok());
            if let Some(old) = instead.filter(|_| opened > 0) {
                let mut open = comps.tabs.lock().unwrap();
                if let Some(at) = open.iter().position(|t| t.id == old && !t.active && !tabs::is_web_page(&t.url)) {
                    open.remove(at);
                    drop(open);
                    comps.tab_tokens.lock().unwrap().remove(&old);
                    if let Some(tx) = &comps.shell_tx {
                        let _ = tx.send(ShellCommand::CloseTab { tab_id: old });
                    }
                }
            }
            json_ok(&mut stream, serde_json::json!({ "ok": opened > 0, "opened": opened }));
        }

        // What happens to tabs when WolfLite closes: GET state, /set?remember=0|1 and/or
        // ?restore=0|1 to change.
        "/api/tabs/setting" | "/api/tabs/setting/set" => {
            let mut save_error: Option<String> = None;
            let (remember, restore) = {
                let mut st = comps.settings.lock().unwrap();
                if route == "/api/tabs/setting/set" {
                    let previous = (st.remember_tabs, st.restore_tabs);
                    if let Some(v) = query_get(&params, "remember") {
                        st.remember_tabs = v == "1";
                    }
                    if let Some(v) = query_get(&params, "restore") {
                        st.restore_tabs = v == "1";
                    }
                    if let Err(e) = st.save() {
                        (st.remember_tabs, st.restore_tabs) = previous;
                        save_error = Some(format!("could not save settings: {e}"));
                    }
                }
                (st.remember_tabs, st.restore_tabs)
            };
            if !remember {
                comps.memory.lock().unwrap().forget_file();
            }
            json_ok(&mut stream, serde_json::json!({ "remember": remember, "restore": restore, "error": save_error }));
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
                // A tab that is still asleep has to be loaded before it can be shown.
                let asleep = comps.tabs.lock().unwrap().iter().any(|t| t.id == id && t.asleep && t.split);
                if asleep {
                    comps.show_tab(id);
                }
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
        // The address bar's suggestions panel opened, changed size (x, y, w, h in CSS px
        // of the chrome page) or closed (h=0).
        "/api/window/overlay" => {
            let n = |k: &str| query_get(&params, k).and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
            let (x, y, w, h) = (n("x").min(8000), n("y").clamp(40, 400), n("w").min(8000), n("h").min(1200));
            let rect = (w > 0 && h > 0).then_some([x, y, w, h]);
            if let Some(tx) = &comps.shell_tx {
                let _ = tx.send(ShellCommand::ChromeOverlay { rect });
            }
            // (how tall the window is, for a panel that may not be taller)
            json_ok(&mut stream, serde_json::json!({ "ok": true, "height": WINDOW_HEIGHT.load(std::sync::atomic::Ordering::Relaxed) }));
        }

        // Another window that keeps nothing (?url= opens there).
        "/api/window/private" => {
            let url = query_get(&params, "url").filter(|u| is_openable_url(u)).unwrap_or("").to_string();
            let sent = comps.shell_tx.as_ref().is_some_and(|tx| tx.send(ShellCommand::PrivateWindow { url }).is_ok());
            json_ok(&mut stream, serde_json::json!({ "ok": sent }));
        }

        "/api/window/chrome" => {
            let h: u32 = query_get(&params, "h").and_then(|v| v.parse().ok()).unwrap_or(84).clamp(40, 400);
            if let Some(tx) = &comps.shell_tx {
                let _ = tx.send(ShellCommand::ChromeHeight { height: h });
            }
            json_ok(&mut stream, serde_json::json!({ "ok": true, "h": h }));
        }

        "/api/bookmarks" => {
            let on = comps.marks_bar();
            let bs = comps.bookmarks.lock().unwrap();
            json_ok(&mut stream, serde_json::json!({ "bookmarks": bs.tree(), "bar": on }));
        }

        // add ?url=&title=&in=FOLDER, folder ?title=&in=, edit ?id=&title=&url=,
        // move ?id=&in=&before=ID (0: last), remove ?id=
        "/api/bookmarks/add" | "/api/bookmarks/folder" | "/api/bookmarks/edit" | "/api/bookmarks/move" | "/api/bookmarks/remove" => {
            // A bookmark is something to keep, from a private window too: the window it was
            // opened from makes the change. If that one is closed, it is made here.
            if is_private() {
                if let Some(answer) = ask_opener(path) {
                    comps.bookmarks.lock().unwrap().reload();
                    return json_ok(&mut stream, answer);
                }
            }
            let text = |k| query_get(&params, k);
            let num = |k| text(k).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            let done = {
                let mut bs = comps.bookmarks.lock().unwrap();
                match route.rsplit('/').next() {
                    Some("add") => bs.add(text("title").unwrap_or(""), text("url").unwrap_or(""), num("in")),
                    Some("folder") => bs.add_folder(text("title").unwrap_or(""), num("in")),
                    Some("edit") => bs.edit(num("id"), text("title"), text("url")),
                    Some("move") => bs.put(num("id"), num("in"), num("before")),
                    _ => bs.remove(num("id")),
                }
            };
            match done {
                Ok(id) => {
                    comps.rebuild_index();
                    json_ok(&mut stream, serde_json::json!({ "ok": true, "id": id }));
                }
                Err(e) => json_err(&mut stream, &e),
            }
        }

        // The bookmarks bar under the toolbar: ?on=0|1
        "/api/bookmarks/bar" => {
            let saved = {
                let mut st = comps.settings.lock().unwrap();
                st.bookmarks_bar = Some(query_get(&params, "on") == Some("1"));
                st.save()
            };
            match saved {
                Ok(()) => json_ok(&mut stream, serde_json::json!({ "ok": true })),
                Err(e) => json_err(&mut stream, &format!("could not save settings: {e}")),
            }
        }

        "/api/bookmarks/check" => {
            let bs = comps.bookmarks.lock().unwrap();
            let it = bs.of(query_get(&params, "url").unwrap_or(""));
            json_ok(&mut stream, serde_json::json!({ "bookmarked": it.is_some(), "id": it.map(|b| b.0.id), "title": it.map(|b| &b.0.title), "in": it.map(|b| b.1) }));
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
            let tab_id: u64 = query_get(&params, "tab_id").and_then(|v| v.parse().ok()).unwrap_or(0);
            if !comps.token_ok(tab_id, query_get(&params, "tok").unwrap_or("")) || !origin.as_deref().is_some_and(sb_origin_ok) {
                return respond(&mut stream, "403 Forbidden", "application/json", r#"{"error":"not allowed"}"#);
            }
            let video = query_get(&params, "video").unwrap_or("");
            let t: f64 = query_get(&params, "t")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0.0);
            // What's playing, for the start page's "Continue watching".
            let title = clean_text(query_get(&params, "title").unwrap_or(""), 200);
            if is_video_id(video) && !title.is_empty() {
                let dur: f64 = query_get(&params, "d").and_then(|v| v.parse().ok()).unwrap_or(0.0);
                comps.record_watch(video, &title, &clean_text(query_get(&params, "ch").unwrap_or(""), 100), t, dur);
            }
            let segments = comps
                .sb
                .cache
                .lock()
                .unwrap()
                .get_fresh(video, now_unix(), wl_sponsorblock::DEFAULT_TTL_SECS)
                .cloned();
            match segments {
                None => {
                    // Look it up now; the next poll (a fraction of a second later) uses it.
                    let fetching = comps.sb.lookup_soon(video);
                    json_ok(
                        &mut stream,
                        serde_json::json!({ "action": "none", "reason": if fetching { "fetching" } else { "not cached" } }),
                    )
                }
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

        // Address bar suggestions from your history, bookmarks and tabs (worked out here),
        // and whether web predictions are on.
        "/api/suggest" => {
            let q = query_get(&params, "q").unwrap_or("");
            let local = {
                let history = comps.history.lock().unwrap();
                let bookmarks = comps.bookmarks.lock().unwrap();
                let tabs = comps.shown_tabs();
                suggest::local(q, &history, &bookmarks.all(), &tabs, now_secs())
            };
            let web = comps.settings.lock().unwrap().search_suggestions && suggest::web::should_ask(q);
            json_ok(&mut stream, serde_json::json!({ "q": q, "autofill": local.autofill, "tabs": local.tabs, "pages": local.pages, "web": web }));
        }

        // Search predictions from DuckDuckGo, only while that setting is on.
        "/api/suggest/web" => {
            let q = query_get(&params, "q").unwrap_or("").to_string();
            let on = comps.settings.lock().unwrap().search_suggestions;
            let items = if on { suggest::web::suggestions(&q) } else { Vec::new() };
            json_ok(&mut stream, serde_json::json!({ "q": q, "items": items }));
        }

        // The search predictions setting: GET state, /set?on=0|1 to change.
        "/api/suggest/setting" | "/api/suggest/setting/set" => {
            let mut save_error: Option<String> = None;
            let on = {
                let mut st = comps.settings.lock().unwrap();
                if route == "/api/suggest/setting/set" {
                    if let Some(v) = query_get(&params, "on") {
                        let previous = st.search_suggestions;
                        st.search_suggestions = v == "1";
                        if let Err(e) = st.save() {
                            st.search_suggestions = previous;
                            save_error = Some(format!("could not save settings: {e}"));
                        }
                    }
                }
                st.search_suggestions
            };
            json_ok(&mut stream, serde_json::json!({ "on": on, "error": save_error }));
        }

        "/api/search" => {
            let q = query_get(&params, "q").unwrap_or("");
            let results = comps
                .index
                .lock()
                .unwrap()
                .search(q, &SearchOptions::default());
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
                incoming.dim_media = cur.dim_media;
                incoming.update_check = cur.update_check;
                incoming.youtube = cur.youtube.clone();
                incoming.start_menu = cur.start_menu;
                incoming.search_suggestions = cur.search_suggestions;
                incoming.remember_tabs = cur.remember_tabs;
                incoming.restore_tabs = cur.restore_tabs;
                incoming.theme = cur.theme;
            }
            let mut cur = comps.settings.lock().unwrap();
            return match incoming.save() {
                Ok(()) => {
                    *cur = incoming;
                    json_ok(&mut stream, serde_json::json!({ "ok": true }));
                }
                Err(e) => json_err(&mut stream, &format!("could not save settings: {e}")),
            };
        }

        // YouTube options. Read by youtube.js on YouTube pages (only YouTube's own
        // origin, WolfLite's pages and the shell may read them) and by Settings.
        "/api/youtube" => {
            let allowed = match origin.as_deref() {
                None => true,
                Some(o) => is_local_origin(o) || sb_origin_ok(o),
            };
            if !allowed {
                return respond(&mut stream, "403 Forbidden", "application/json", r#"{"error":"not allowed"}"#);
            }
            let yt = comps.settings.lock().unwrap().youtube.clone();
            json_ok(&mut stream, serde_json::to_value(&yt).unwrap());
        }
        // Change YouTube options (Settings page only: not a page-facing endpoint).
        // POST a JSON object with any subset of the fields; the rest are kept.
        "/api/youtube/set" => {
            let patch: serde_json::Value = match serde_json::from_str(&body) {
                Ok(v @ serde_json::Value::Object(_)) => v,
                _ => return json_err(&mut stream, "expected a JSON object"),
            };
            let (snapshot, save_error) = {
                let mut st = comps.settings.lock().unwrap();
                let mut merged = serde_json::to_value(&st.youtube).unwrap();
                if let (Some(m), Some(p)) = (merged.as_object_mut(), patch.as_object()) {
                    for (k, v) in p {
                        if m.contains_key(k) {
                            m.insert(k.clone(), v.clone());
                        }
                    }
                }
                let next: YouTubeSettings = match serde_json::from_value(merged) {
                    Ok(y) => y,
                    Err(e) => return json_err(&mut stream, &format!("bad value: {e}")),
                };
                let previous = std::mem::replace(&mut st.youtube, next.sanitized());
                let err = st.save().err().map(|e| format!("could not save settings: {e}"));
                if err.is_some() {
                    st.youtube = previous; // keep memory and disk in step
                }
                (st.youtube.clone(), err)
            };
            if save_error.is_none() {
                if let Some(tx) = &comps.shell_tx {
                    let _ = tx.send(ShellCommand::YouTube { json: serde_json::to_string(&snapshot).unwrap() });
                }
            }
            let mut v = serde_json::to_value(&snapshot).unwrap();
            v["error"] = serde_json::json!(save_error);
            json_ok(&mut stream, v);
        }

        // Start menu shortcut (Windows): GET state, /set?on=0|1 to change.
        "/api/start-menu" | "/api/start-menu/set" => {
            let mut save_error: Option<String> = None;
            let on = {
                let mut st = comps.settings.lock().unwrap();
                if route == "/api/start-menu/set" {
                    if let Some(v) = query_get(&params, "on") {
                        let previous = st.start_menu;
                        st.start_menu = v == "1";
                        if let Err(e) = st.save() {
                            st.start_menu = previous;
                            save_error = Some(format!("could not save settings: {e}"));
                        }
                    }
                }
                st.start_menu
            };
            if route == "/api/start-menu/set" && save_error.is_none() {
                if let Some(tx) = &comps.shell_tx {
                    let _ = tx.send(ShellCommand::StartMenu { on });
                }
            }
            json_ok(&mut stream, serde_json::json!({ "on": on, "supported": cfg!(windows), "error": save_error }));
        }

        // Page dimming: GET state, or ?on=0|1, ?strength=5..40 and/or ?media=0|1 to change.
        // Light, dark or like the system: /set?to=system|light|dark
        "/api/theme" | "/api/theme/set" => {
            let mut save_error: Option<String> = None;
            let mut st = comps.settings.lock().unwrap();
            if route == "/api/theme/set" {
                let Some(theme) = query_get(&params, "to").and_then(Theme::named) else {
                    drop(st);
                    return json_err(&mut stream, "to must be system, light or dark");
                };
                let previous = std::mem::replace(&mut st.theme, theme);
                match st.save() {
                    Ok(()) => {
                        if let Some(tx) = &comps.shell_tx {
                            let _ = tx.send(ShellCommand::Theme { theme });
                        }
                    }
                    Err(e) => {
                        st.theme = previous;
                        save_error = Some(format!("could not save settings: {e}"));
                    }
                }
            }
            let theme = st.theme;
            drop(st);
            json_ok(&mut stream, serde_json::json!({ "theme": theme, "error": save_error }));
        }

        "/api/dim" | "/api/dim/set" => {
            let mut save_error: Option<String> = None;
            let snapshot = {
                let mut st = comps.settings.lock().unwrap();
                if route == "/api/dim/set" {
                    if let Some(v) = query_get(&params, "on") {
                        st.dim_on = v == "1";
                    }
                    if let Some(n) = query_get(&params, "strength").and_then(|v| v.parse::<u8>().ok()) {
                        st.dim_strength = n.clamp(5, 40);
                    }
                    if let Some(v) = query_get(&params, "media") {
                        st.dim_media = v == "1";
                    }
                    if let Err(e) = st.save() {
                        save_error = Some(format!("could not save settings: {e}"));
                    }
                }
                st.clone()
            };
            if route == "/api/dim/set" {
                let level = if snapshot.dim_on { snapshot.dim_strength } else { 0 };
                if let Some(tx) = &comps.shell_tx {
                    let _ = tx.send(ShellCommand::Dim { level, media: snapshot.dim_media });
                }
            }
            let mut state = comps.dim_state();
            state["error"] = save_error.into();
            json_ok(&mut stream, state);
        }

        // Updates: GET state (no network), /check runs a check now,
        // /set?enabled=0|1 toggles auto-check, /apply installs the verified update.
        "/api/update" | "/api/update/check" | "/api/update/set" | "/api/update/apply" => {
            let mut update_save_error: Option<String> = None;
            if route == "/api/update/set" {
                if let Some(v) = query_get(&params, "enabled") {
                    let mut st = comps.settings.lock().unwrap();
                    st.update_check = v == "1";
                    if let Err(e) = st.save() {
                        update_save_error = Some(format!("could not save settings: {e}"));
                    }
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
                    st.progress = 0;
                    u
                };
                let Some(u) = upd else { return json_err(&mut stream, "no update available") };
                return match apply_update(&u, |p| comps.update.lock().unwrap().progress = p) {
                    Ok(()) => {
                        comps.restarting.store(true, std::sync::atomic::Ordering::Relaxed);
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
            let mut state = comps.update_state();
            if let (true, Some(e)) = (state["error"].is_null(), update_save_error) {
                state["error"] = e.into();
            }
            json_ok(&mut stream, state);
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
            let (b_seen, mut b_added, mut h_added) = (data.bookmarks.len(), 0usize, 0usize);
            let mut save_errors: Vec<String> = Vec::new();
            if !data.bookmarks.is_empty() {
                match comps.bookmarks.lock().unwrap().import(data.bookmarks) {
                    Ok(n) => b_added = n,
                    Err(e) => save_errors.push(e),
                }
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
                if let Err(e) = ImportedHistoryStore::save(&snapshot) {
                    save_errors.push(format!("could not save history: {e}"));
                }
            }
            comps.rebuild_index();
            if !save_errors.is_empty() {
                return json_err(&mut stream, &save_errors.join("; "));
            }
            json_ok(&mut stream, serde_json::json!({
                "ok": true,
                "bookmarks_seen": b_seen, "bookmarks_added": b_added,
                "history_seen": data.history.len(), "history_added": h_added,
            }));
        }

        "/api/history/clear" => {
            comps.history.lock().unwrap().clear();
            comps.watched.lock().unwrap().clear();
            ImportedHistoryStore::clear();
            comps.memory.lock().unwrap().clear();
            comps.save_tabs(true);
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
            // Recent web pages, newest first: each address once, WolfLite's own pages left out.
            let limit: usize = query_get(&params, "limit").and_then(|v| v.parse().ok()).unwrap_or(8).min(50);
            let history = comps.history.lock().unwrap();
            let mut seen = std::collections::HashSet::new();
            let items: Vec<_> = history
                .iter()
                .filter(|h| {
                    let Some(rest) = h.url.strip_prefix("https://").or_else(|| h.url.strip_prefix("http://")) else { return false };
                    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
                    !is_local_host(authority.rsplit('@').next().unwrap_or(""))
                })
                .filter(|h| seen.insert(h.url.clone()))
                .take(limit)
                .map(|h| serde_json::json!({ "title": h.title, "url": h.url, "ts": h.ts }))
                .collect();
            json_ok(&mut stream, serde_json::json!({ "recents": items }));
        }

        // Videos you watched, newest first (start page, app pages only).
        "/api/watching" => {
            let list = comps.watched.lock().unwrap().clone();
            json_ok(&mut stream, serde_json::json!({ "videos": list }));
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

/// Server handle: the port everything is served on, and what the shell asks it directly.
pub struct ServerHandle {
    pub port: u16,
    /// Id and address of the tab in front at the start.
    first: (u64, String),
    comps: Arc<Components>,
}

impl ServerHandle {
    /// The tab to show first: its id, address and secret. A tab that was opened since the
    /// server started (requests are answered before the window is there) is not it: the
    /// window is told about that one separately, and would load it twice.
    pub fn first_tab(&self) -> (u64, String, String) {
        (self.first.0, self.first.1.clone(), self.comps.token_for(self.first.0))
    }

    /// The add-ons the engine should have: its id for each, its folder, and whether it is on.
    pub fn addons(&self) -> Vec<(String, std::path::PathBuf, bool, bool)> {
        let a = &self.comps.addons;
        a.list.lock().unwrap().iter().map(|x| (x.engine_id.clone(), a.dir(&x.key), x.on, x.stale())).collect()
    }

    /// For when the engine gives an add-on another id than it had.
    pub fn addon_renamer(&self) -> impl Fn(&str, &str) + Clone + 'static {
        let c = Arc::clone(&self.comps);
        move |old, new| c.addons.renamed(old, new)
    }

    /// The first tab shows this page instead (before there is a window).
    pub fn open_first(&mut self, url: &str) {
        if is_openable_url(url) {
            self.first.1 = url.to_string();
            self.comps.tabs.lock().unwrap().iter_mut().filter(|t| t.id == self.first.0).for_each(|t| t.url = url.to_string());
        }
    }

    /// Does the toolbar start with the bookmarks bar under it?
    pub fn marks_bar(&self) -> bool {
        self.comps.marks_bar()
    }

    /// WolfLite is closing: write down what is open.
    pub fn closing(&self) {
        self.comps.save_tabs(true);
    }
}

/// Start the component server (no native shell — standalone demo mode).
pub fn spawn(port: u16) -> std::io::Result<ServerHandle> {
    spawn_with_commands(port, None, false)
}

/// Start the component server with a channel to the native shell. The shell
/// receives tab/window commands through `shell_tx` and applies them to its
/// tao window + webviews. `after_update`: an update just restarted WolfLite.
pub fn spawn_with_commands(
    port: u16,
    shell_tx: Option<Sender<ShellCommand>>,
    after_update: bool,
) -> std::io::Result<ServerHandle> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let comps = Components::with_shell(shell_tx, &format!("http://127.0.0.1:{port}/start"), after_update);
    let first = {
        let tabs = comps.tabs.lock().unwrap();
        let t = tabs.iter().find(|t| t.active).unwrap_or(&tabs[0]);
        (t.id, t.url.clone())
    };
    let handle = ServerHandle { port, first, comps: Arc::clone(&comps) };
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let comps = Arc::clone(&comps);
            std::thread::spawn(move || handle_client(stream, &comps));
        }
    });
    Ok(handle)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn filter_lines_parse_without_over_blocking() {
        let p = rule_patterns(
            "||ads.test^\n||cdn.test/track/pixel.gif\n||only.test^$domain=news.test\n@@||ok.test^\n\
             site.test#@#.promo\nsite.test##.ad\n! comment\n||x.test^$~third-party\n/banner/*/img\n/ads/\n",
        );
        let got: Vec<(&str, &str)> = p.iter().map(|d| (d.t, d.v.as_str())).collect();
        assert_eq!(got, vec![("h", "ads.test"), ("c", "cdn.test/track/pixel.gif"), ("c", "/ads/")]);
    }

    /// Keep tests away from the real user data folder.
    pub(crate) fn isolate() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let d = std::env::temp_dir().join(format!("wolflite-test-data-{}", std::process::id()));
            std::env::set_var("WOLFLITE_DATA_DIR", d);
        });
    }

    #[test]
    fn data_dir_is_per_user_and_writes_are_atomic() {
        let _turn = tabs::tests::turn();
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
        bookmarks::Bookmarks::load().add("t", "https://a.test", 0).unwrap();
        assert_eq!(bookmarks::Bookmarks::load().tree().len(), 1);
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
        assert!(gate("/api/history", h, None, Some("none")).is_err(), "an add-on's background");
        assert!(gate("/api/history", h, Some("chrome-extension://abcdefghijklmnopabcdefghijklmnop"), None).is_err());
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
        let _turn = tabs::tests::turn();
        isolate();
        let port = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        spawn_with_commands(port, None, false).unwrap();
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

    fn scratch(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("wl-w1-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn unreadable_json_is_set_aside_not_overwritten() {
        let d = scratch("corrupt");
        let f = d.join("bookmarks.json");
        let original = br#"[{"title":"Important","url":"https://keep.me","ts":1},{"title":"Also"#; // truncated mid-entry
        std::fs::write(&f, original).unwrap();
        let loaded: Vec<bookmarks::Bookmark> = load_json(&f);
        assert!(loaded.is_empty());
        // the user's bytes still exist, next to where the new file will go
        let kept: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(".corrupt-")).collect();
        assert_eq!(kept.len(), 1, "exactly one quarantined copy");
        assert_eq!(std::fs::read(kept[0].path()).unwrap(), original, "byte-for-byte");
        // and saving afterwards creates a fresh file without touching the kept one
        write_atomic(&f, b"[]").unwrap();
        assert_eq!(std::fs::read(kept[0].path()).unwrap(), original);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn json_with_a_byte_order_mark_or_empty_loads_fine() {
        let d = scratch("bom");
        let f = d.join("b.json");
        std::fs::write(&f, b"\xEF\xBB\xBF[{\"title\":\"A\",\"url\":\"https://a.test\",\"ts\":1}]").unwrap();
        assert_eq!(load_json::<Vec<bookmarks::Bookmark>>(&f).len(), 1, "BOM accepted");
        std::fs::write(&f, b"   \n").unwrap();
        assert!(load_json::<Vec<bookmarks::Bookmark>>(&f).is_empty());
        assert!(std::fs::read_dir(&d).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().contains("corrupt")), "an empty file is not 'corrupt'");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_file_we_cannot_read_is_never_overwritten() {
        let d = scratch("blocked");
        let f = d.join("settings.json");
        std::fs::create_dir(&f).unwrap(); // a directory where a file should be: reads fail
        let _: Settings = load_json(&f);
        let err = write_atomic(&f, b"{}").unwrap_err();
        assert!(err.to_string().contains("left untouched"), "{err}");
        assert!(f.is_dir(), "left exactly as it was");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn concurrent_saves_never_fail_or_corrupt() {
        let d = scratch("race");
        let f = d.join("bookmarks.json");
        let handles: Vec<_> = (0..16)
            .map(|i| {
                let f = f.clone();
                std::thread::spawn(move || {
                    for j in 0..25 {
                        let v = vec![bookmarks::Bookmark { title: format!("t{i}-{j}"), url: format!("https://{i}.test/{j}"), ..Default::default() }];
                        write_atomic(&f, &serde_json::to_vec(&v).unwrap()).expect("save must not fail");
                    }
                })
            })
            .collect();
        handles.into_iter().for_each(|h| h.join().unwrap());
        let last: Vec<bookmarks::Bookmark> = serde_json::from_slice(&std::fs::read(&f).unwrap()).expect("file is always valid JSON");
        assert_eq!(last.len(), 1);
        assert!(std::fs::read_dir(&d).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().ends_with(".tmp")), "no temp files left");
        let _ = std::fs::remove_dir_all(&d);
    }

    fn request(port: u16, raw: &str) -> String {
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        // (HTTP/1.0: one request, so that the end of the answer is the end of the connection)
        s.write_all(raw.replacen(" HTTP/1.1", " HTTP/1.0", 1).as_bytes()).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    }

    /// The next answer on a connection that stays open.
    fn next_answer(r: &mut BufReader<std::net::TcpStream>) -> (String, serde_json::Value) {
        let (mut head, mut len) = (String::new(), 0);
        loop {
            let mut line = String::new();
            assert!(r.read_line(&mut line).unwrap() > 0, "closed after {head}");
            if let Some(n) = line.strip_prefix("Content-Length: ") {
                len = n.trim().parse().unwrap();
            }
            if line == "\r\n" {
                break;
            }
            head += &line;
        }
        let mut body = vec![0; len];
        r.read_exact(&mut body).unwrap();
        (head, serde_json::from_slice(&body).unwrap_or_default())
    }

    #[test]
    fn a_connection_takes_one_request_after_another() {
        let _turn = tabs::tests::turn();
        let port = start_server();
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut r = BufReader::new(s.try_clone().unwrap());
        let body = r#"{"click":"popout"}"#;
        write!(s, "GET /api/tabs HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\nPOST /api/youtube/set HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        let (head, v) = next_answer(&mut r);
        assert!(head.contains("Connection: keep-alive") && v["tabs"].is_array(), "{head}");
        assert_eq!(next_answer(&mut r).1["click"], "popout");
        // What is refused before its body was read ends the connection: the rest isn't a request.
        let two = format!("GET /api/history/clear HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\nContent-Length: 60\r\n\r\nGET /api/tabs HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n");
        s.write_all(two.as_bytes()).unwrap();
        let mut rest = String::new();
        r.read_to_string(&mut rest).unwrap();
        assert!(rest.starts_with("HTTP/1.1 403") && rest.contains("Connection: close") && rest.matches("HTTP/1.1").count() == 1, "{rest}");
    }

    #[test]
    fn the_toolbar_hears_of_a_change_at_once_and_of_nothing_else() {
        let _turn = tabs::tests::turn();
        let port = start_server();
        let get = |p: &str| request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"));
        let state = |seen: &str| serde_json::from_str::<serde_json::Value>(body_of(&get(&format!("/api/state?seen={seen}")))).unwrap();
        let first = state("");
        assert!(first["tabs"].is_array() && first["dim"]["strength"].is_u64() && first["update"]["current"] == APP_VERSION);
        let mark = first["mark"].as_str().unwrap().to_string();
        let (tx, rx) = mpsc::channel();
        let m = mark.clone();
        std::thread::spawn(move || {
            let r = request(port, &format!("GET /api/state?seen={m} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"));
            tx.send((std::time::Instant::now(), r)).unwrap();
        });
        assert!(rx.recv_timeout(Duration::from_millis(700)).is_err(), "nothing new: no answer yet");
        let changed = std::time::Instant::now();
        get("/api/dim/set?on=1&strength=33");
        let (at, r) = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let v: serde_json::Value = serde_json::from_str(body_of(&r)).unwrap();
        assert_eq!(v["dim"]["strength"], 33);
        assert_ne!(v["mark"], mark.as_str());
        assert!(at - changed < Duration::from_millis(400), "{:?}", at - changed);
        get("/api/dim/set?on=0");
        // It is for WolfLite's own toolbar only.
        assert!(request(port, &format!("GET /api/state HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\n\r\n")).starts_with("HTTP/1.1 403"));
    }

    #[test]
    fn bookmarks_are_kept_in_folders_by_requests_from_wolflite_only() {
        let _turn = tabs::tests::turn();
        let _ = std::fs::remove_file(data_dir().join("bookmarks.json"));
        let port = start_server();
        let raw = |p: &str, hdr: &str| request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{hdr}\r\n"));
        let get = |p: &str| serde_json::from_str::<serde_json::Value>(body_of(&raw(p, ""))).unwrap();
        assert_eq!(get("/api/bookmarks")["bar"], false, "no bar while there is nothing on it");
        let folder = get("/api/bookmarks/folder?title=Work%20stuff")["id"].as_u64().unwrap();
        let page = get(&format!("/api/bookmarks/add?url=https%3A%2F%2Fa.test%2F&title=A&in={folder}"))["id"].as_u64().unwrap();
        let v = get("/api/bookmarks");
        assert_eq!((&v["bar"], &v["bookmarks"][0]["title"], &v["bookmarks"][0]["items"][0]["title"]), (&true.into(), &"Work stuff".into(), &"A".into()));
        let c = get("/api/bookmarks/check?url=https%3A%2F%2Fa.test%2F");
        assert_eq!((&c["bookmarked"], &c["id"], &c["in"], &c["title"]), (&true.into(), &page.into(), &folder.into(), &"A".into()));
        assert_eq!(get(&format!("/api/bookmarks/move?id={page}&in=0"))["ok"], true);
        assert_eq!(get(&format!("/api/bookmarks/edit?id={page}&title=Better"))["ok"], true);
        assert_eq!(get("/api/bookmarks/check?url=https%3A%2F%2Fa.test%2F")["title"], "Better");
        assert_eq!(get("/api/suggest?q=better")["pages"][0]["url"], "https://a.test/", "found from the address bar");
        assert!(get("/api/bookmarks/add?url=javascript%3Aalert(1)")["error"].is_string());
        get("/api/bookmarks/bar?on=0");
        assert_eq!(get("/api/state")["bar"], false);
        for p in ["", "/add?url=https%3A%2F%2Fb.test%2F", "/remove?id=1", "/bar?on=1"] {
            assert!(raw(&format!("/api/bookmarks{p}"), "Origin: https://evil.example\r\nSec-Fetch-Site: cross-site\r\n").starts_with("HTTP/1.1 403"), "{p}");
        }
        assert_eq!(get(&format!("/api/bookmarks/remove?id={folder}"))["ok"], true);
        assert_eq!(get(&format!("/api/bookmarks/remove?id={page}"))["ok"], true);
        assert_eq!(get("/api/bookmarks")["bookmarks"], serde_json::json!([]));
    }

    fn start_server() -> u16 {
        isolate();
        let port = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        spawn_with_commands(port, None, false).unwrap();
        port
    }

    fn body_of(resp: &str) -> &str {
        resp.split_once("\r\n\r\n").map(|x| x.1).unwrap_or("")
    }

    #[test]
    fn youtube_settings_readable_by_youtube_only_and_changed_by_the_app_only() {
        let _turn = tabs::tests::turn();
        let port = start_server();
        let get = |p: &str, hdr: &str| request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{hdr}\r\n"));
        // YouTube's own pages (where youtube.js runs) can read them...
        let r = get("/api/youtube", "Origin: https://www.youtube.com\r\nSec-Fetch-Site: cross-site\r\n");
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        let v: serde_json::Value = serde_json::from_str(body_of(&r)).unwrap();
        assert_eq!(v["click"], "video");
        assert_eq!(v["thumb_width"], 320);
        assert_eq!(v["block_ads"], true, "ads are removed unless the user turns it off");
        // ...other sites cannot, and no page can change them
        assert!(get("/api/youtube", "Origin: https://evil.example\r\nSec-Fetch-Site: cross-site\r\n").starts_with("HTTP/1.1 403"));
        let post = |hdr: &str, body: &str| request(port, &format!(
            "POST /api/youtube/set HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{hdr}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()));
        let r = post("Origin: https://www.youtube.com\r\nSec-Fetch-Site: cross-site\r\n", r#"{"click":"popout"}"#);
        assert!(r.starts_with("HTTP/1.1 403"), "{r}");
        // the Settings page can; unknown keys are ignored and values are clamped
        let local = format!("Origin: http://127.0.0.1:{port}\r\nSec-Fetch-Site: same-origin\r\n");
        let r = post(&local, r#"{"click":"popout","thumb_width":9999,"bogus":1}"#);
        let v: serde_json::Value = serde_json::from_str(body_of(&r)).unwrap();
        assert_eq!(v["click"], "popout", "{r}");
        assert_eq!(v["thumb_width"], 480);
        assert!(v.get("bogus").is_none());
        let r = post(&local, r#"{"thumb_width":1}"#);
        assert_eq!(serde_json::from_str::<serde_json::Value>(body_of(&r)).unwrap()["thumb_width"], 120, "smallest size is 120");
        let r = post(&local, r#"{"click":"<script>"}"#);
        assert_eq!(serde_json::from_str::<serde_json::Value>(body_of(&r)).unwrap()["click"], "video");
        let r = post(&local, r#"{"thumb_width":"big"}"#);
        assert!(body_of(&r).contains("bad value"), "{r}");
        // saving the main settings form keeps the YouTube options
        let r = post(&local, r#"{"hide_shorts":false}"#);
        assert!(body_of(&r).contains(r#""hide_shorts":false"#), "{r}");
        let form = r#"{"exceptions":[],"sb_skip_categories":["sponsor"]}"#;
        request(port, &format!("POST /api/settings HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{local}Content-Length: {}\r\n\r\n{form}", form.len()));
        let v: serde_json::Value = serde_json::from_str(body_of(&get("/api/youtube", ""))).unwrap();
        assert_eq!(v["hide_shorts"], false);
    }

    #[test]
    fn new_tabs_only_open_web_addresses() {
        let _turn = tabs::tests::turn();
        let port = start_server();
        let get = |p: &str| request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"));
        for bad in ["", "https%20%2F%2Fexample.com", "https%3A%2F%2F", "javascript%3Aalert(1)", "file%3A%2F%2F%2FC%3A%2F"] {
            assert!(body_of(&get(&format!("/api/tabs/new?url={bad}"))).contains("not a web address"), "{bad}");
        }
        assert!(body_of(&get("/api/tabs/new?url=https%3A%2F%2Fexample.com%2F")).contains("\"ok\":true"));
        let tabs = body_of(&get("/api/tabs")).to_string();
        assert!(!tabs.contains("https //"), "rejected addresses never become tabs");
    }

    #[test]
    fn activating_an_unknown_tab_keeps_the_current_one() {
        let _turn = tabs::tests::turn();
        let port = start_server();
        let get = |p: &str| request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"));
        assert!(body_of(&get("/api/tabs/new?url=https%3A%2F%2Fexample.com%2F")).contains("\"ok\":true"));
        let active = || -> Vec<u64> {
            let v: serde_json::Value = serde_json::from_str(body_of(&get("/api/tabs"))).unwrap();
            v["tabs"].as_array().unwrap().iter().filter(|t| t["active"] == true).map(|t| t["id"].as_u64().unwrap()).collect()
        };
        let before = active();
        assert_eq!(before.len(), 1, "one active tab to start with");
        for bad in ["", "999", "abc"] {
            assert!(body_of(&get(&format!("/api/tabs/activate?id={bad}"))).contains("no such tab"), "{bad}");
            assert_eq!(active(), before, "an unknown id ({bad:?}) leaves the active tab alone");
        }
    }

    /// A server with a stand-in for the window: the commands it is sent, as text.
    fn start_with_window() -> (u16, impl Fn() -> Vec<String>, ServerHandle) {
        start_window(false)
    }
    fn start_window(after_update: bool) -> (u16, impl Fn() -> Vec<String>, ServerHandle) {
        isolate();
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let (tx, rx) = mpsc::channel();
        let server = spawn_with_commands(port, Some(tx), after_update).unwrap();
        let sent = move || {
            rx.try_iter()
                .map(|c| match c {
                    ShellCommand::NewTab { tab_id, url, .. } => format!("load {tab_id} {url}"),
                    ShellCommand::ActivateTab { tab_id } => format!("show {tab_id}"),
                    ShellCommand::CloseTab { tab_id } => format!("close {tab_id}"),
                    ShellCommand::SplitLayout { left, right } => format!("split {left} {right:?}"),
                    c => format!("{c:?}"),
                })
                .collect()
        };
        (port, sent, server)
    }

    #[test]
    fn after_an_update_you_go_on_where_you_were_even_if_tabs_are_not_remembered() {
        let _turn = tabs::tests::turn();
        let get = |port: u16, p: &str| {
            let r = request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"));
            serde_json::from_str::<serde_json::Value>(body_of(&r)).unwrap_or_else(|e| panic!("{p}: {e}: {r}"))
        };
        let open = |port: u16| -> Vec<String> {
            get(port, "/api/tabs")["tabs"].as_array().unwrap().iter()
                .map(|t| format!("{}{}", t["url"].as_str().unwrap().rsplit("//").next().unwrap().split(':').next().unwrap(), if t["active"] == true { " (front)" } else { "" }))
                .collect()
        };
        Settings { remember_tabs: false, restore_tabs: false, ..Settings::default() }.save().unwrap();
        let file = data_dir().join("tabs.json");
        let (port, _sent, server) = start_window(false);
        for u in ["a", "b"] {
            get(port, &format!("/api/tabs/new?url=https%3A%2F%2F{u}.test%2F"));
        }
        get(port, "/api/tabs/activate?id=2");
        server.closing();
        assert!(!file.exists(), "closing it yourself leaves nothing");
        assert_eq!(get(port, "/api/update")["updated"], false);

        // An update closes it and starts the new version.
        server.comps.restarting.store(true, std::sync::atomic::Ordering::Relaxed);
        server.closing();
        wl_update::mark_pending(&data_dir(), "0.0.1", APP_VERSION).unwrap();
        let saved = std::fs::read(&file).unwrap();
        let (port, _sent, server) = start_window(true);
        assert_eq!(open(port), ["a.test/ (front)", "b.test/"]);
        assert_eq!(server.first_tab().1, "https://a.test/", "the front one is loaded");
        assert_eq!(get(port, "/api/update")["updated"], true, "and the toolbar can say so");
        assert!(!file.exists(), "the file was only for the restart");
        let _ = std::fs::remove_file(data_dir().join("update-pending"));

        // Tabs from longer ago that were only being offered are not opened by an update.
        let offered = String::from_utf8(saved).unwrap().replacen("\"open\"", "\"was\"", 1).replacen("\"last\":[]", "\"last\":[{\"title\":\"Old\",\"url\":\"https://old.test/\"}]", 1);
        std::fs::write(&file, offered).unwrap();
        let (port, _sent, server) = start_window(true);
        assert_eq!(open(port), ["127.0.0.1 (front)"], "just the start page");
        assert_eq!(server.comps.memory.lock().unwrap().last.len(), 1, "still offered");
        assert_eq!(get(port, "/api/update")["updated"], false, "started that way, but no new version came of it");
    }

    #[test]
    fn a_tab_opened_while_wolflite_is_starting_is_loaded_once() {
        let _turn = tabs::tests::turn();
        // Requests are answered before the window is there and asks for its first tab.
        let (port, sent, server) = start_with_window();
        request(port, &format!("GET /api/tabs/new?url=https%3A%2F%2Fearly.test%2F HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"));
        let (id, url, _) = server.first_tab();
        assert_eq!((id, url), (1, format!("http://127.0.0.1:{port}/start")));
        assert_eq!(sent(), ["load 2 https://early.test/"]);
    }

    #[test]
    fn tabs_from_last_time_come_back_and_only_the_one_in_front_is_loaded() {
        let _turn = tabs::tests::turn();
        let get = |port: u16, p: &str| {
            let r = request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"));
            serde_json::from_str::<serde_json::Value>(body_of(&r)).unwrap_or_else(|e| panic!("{p}: {e}: {r}"))
        };
        let strip = |port: u16| -> Vec<String> {
            get(port, "/api/tabs")["tabs"].as_array().unwrap().iter()
                .map(|t| format!("{}{}{}", t["url"].as_str().unwrap().rsplit("//").next().unwrap(), if t["active"] == true { " (front)" } else { "" }, if t["asleep"] == true { " (asleep)" } else { "" }))
                .collect()
        };

        // Three sites open, the middle one in front; then WolfLite closes.
        let (port, sent, server) = start_with_window();
        for u in ["a", "b", "c"] {
            get(port, &format!("/api/tabs/new?url=https%3A%2F%2F{u}.test%2F"));
        }
        get(port, "/api/tabs/activate?id=3");
        assert_eq!(sent().last().unwrap(), "show 3", "a loaded tab is only shown");
        server.closing();

        // Next time: the start page, and an offer.
        let (port, sent, server) = start_with_window();
        assert_eq!(server.first_tab().1, format!("http://127.0.0.1:{port}/start"));
        let offer = get(port, "/api/tabs/closed");
        assert_eq!(offer["last"].as_array().unwrap().len(), 3);
        let v = get(port, "/api/tabs/reopen?all=1&instead=1");
        assert_eq!(v["opened"], 3);
        assert_eq!(strip(port), ["a.test/ (asleep)", "b.test/ (front)", "c.test/ (asleep)"], "in place of the start page");
        assert_eq!(sent(), ["load 3 https://b.test/", "close 1"]);
        assert_eq!(get(port, "/api/tabs/closed")["last"].as_array().unwrap().len(), 0);

        // Switching to a sleeping tab loads it, once.
        get(port, "/api/tabs/activate?id=4");
        get(port, "/api/tabs/activate?id=3");
        get(port, "/api/tabs/activate?id=4");
        assert_eq!(sent(), ["load 4 https://c.test/", "show 3", "show 4"]);
        // So does putting one in the right half of split view.
        get(port, "/api/tabs/split?id=2");
        assert_eq!(sent(), ["load 2 https://a.test/", "split 4 Some(2)"]);
        get(port, "/api/tabs/split?id=2");
        sent();

        // Closing the front tab shows the one that takes its place; Ctrl+Shift+T undoes it.
        get(port, "/api/tabs/activate?id=3");
        get(port, "/api/tabs/close?id=3");
        assert_eq!(strip(port), ["a.test/", "c.test/ (front)"]);
        assert_eq!(get(port, "/api/tabs/reopen")["ok"], true);
        assert_eq!(strip(port), ["a.test/", "b.test/ (front)", "c.test/"], "back in its old place");
        assert_eq!(get(port, "/api/tabs/reopen")["ok"], false, "nothing else to bring back");

        // The setting: start with them right away.
        assert_eq!(get(port, "/api/tabs/setting/set?restore=1")["restore"], true);
        server.closing();
        let (port, _sent, server) = start_with_window();
        assert_eq!(server.first_tab().1, "https://b.test/");
        assert_eq!(strip(port), ["a.test/ (asleep)", "b.test/ (front)", "c.test/ (asleep)"]);
        // Saving the main settings form keeps it, and it can keep nothing at all.
        let form = r#"{"exceptions":[],"sb_skip_categories":["sponsor"]}"#;
        request(port, &format!("POST /api/settings HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: {}\r\n\r\n{form}", form.len()));
        assert_eq!(get(port, "/api/tabs/setting")["restore"], true);
        get(port, "/api/tabs/close?id=1");
        assert_eq!(get(port, "/api/tabs/setting/set?remember=0&restore=0")["remember"], false);
        server.closing();
        assert!(!data_dir().join("tabs.json").exists(), "nothing on disk");
        assert_eq!(get(port, "/api/tabs/reopen")["ok"], true, "but a tab closed by mistake still comes back");

        // Clearing the history clears closed tabs too, here and on disk.
        get(port, "/api/tabs/setting/set?remember=1");
        get(port, "/api/tabs/close?id=1");
        get(port, "/api/tabs/close?id=4");
        get(port, "/api/history/clear");
        assert_eq!(get(port, "/api/tabs/closed")["closed"].as_array().unwrap().len(), 0);
        assert!(!std::fs::read_to_string(data_dir().join("tabs.json")).unwrap().contains("a.test"));

        // Websites can neither see nor use any of it.
        for p in ["/api/tabs/closed", "/api/tabs/reopen?all=1", "/api/tabs/setting/set?remember=0"] {
            let r = request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\nSec-Fetch-Site: cross-site\r\n\r\n"));
            assert!(r.starts_with("HTTP/1.1 403"), "{p}");
        }
    }

    #[test]
    fn address_bar_suggestions_are_app_only_and_predictions_follow_the_setting() {
        let _turn = tabs::tests::turn();
        let port = start_server();
        let get = |p: &str, hdr: &str| request(port, &format!("GET {p} HTTP/1.1
Host: 127.0.0.1:{port}
{hdr}
"));
        let json = |p: &str| serde_json::from_str::<serde_json::Value>(body_of(&get(p, ""))).unwrap();
        // A web page can't read your history through them, or change the setting.
        let page = "Origin: https://evil.example
Sec-Fetch-Site: cross-site
";
        for p in ["/api/suggest?q=git", "/api/suggest/web?q=wolf", "/api/suggest/setting/set?on=0"] {
            assert!(get(p, page).starts_with("HTTP/1.1 403"), "{p}");
        }
        get("/api/report-load?tab_id=1&url=https%3A%2F%2Fgithub.com%2Fsuggest-test%2Fpage", "");
        let v = json("/api/suggest?q=github.com%2Fsugg");
        assert_eq!(v["autofill"]["url"], "https://github.com/suggest-test/");
        assert_eq!(v["web"], false, "an address is never sent for predictions");
        assert_eq!(json("/api/suggest?q=wolf+facts")["web"], true, "on by default");
        assert_eq!(json("/api/suggest/setting/set?on=0")["on"], false);
        assert_eq!(json("/api/suggest?q=wolf+facts")["web"], false);
        assert_eq!(json("/api/suggest/web?q=wolf+facts")["items"], serde_json::json!([]), "off: nothing is asked");
        assert_eq!(json("/api/suggest/setting/set?on=1")["on"], true);
        assert!(get("/suggest.js", "").contains("WLSuggest"));
    }

    #[test]
    fn the_theme_is_chosen_by_the_app_only_and_saved() {
        let _turn = tabs::tests::turn();
        let (port, sent, _server) = start_with_window();
        let get = |p: &str, hdr: &str| request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{hdr}\r\n"));
        let json = |p: &str| serde_json::from_str::<serde_json::Value>(body_of(&get(p, ""))).unwrap();
        assert_eq!(json("/api/theme")["theme"], "system", "follows the computer until you choose");
        let page = "Origin: https://evil.example\r\nSec-Fetch-Site: cross-site\r\n";
        for p in ["/api/theme", "/api/theme/set?to=dark"] {
            assert!(get(p, page).starts_with("HTTP/1.1 403"), "a website can neither read nor change it");
        }
        assert_eq!(json("/api/theme/set?to=dark")["theme"], "dark");
        assert_eq!(sent(), ["Theme { theme: Dark }"], "the window is told");
        assert_eq!(Settings::load().theme, Theme::Dark);
        assert!(json("/api/theme/set?to=blue")["error"].is_string());
        assert!(json("/api/theme/set")["error"].is_string());
        assert_eq!((Settings::load().theme, sent().len()), (Theme::Dark, 0), "nonsense changes nothing");
        // Saving the main settings form keeps it.
        let form = r#"{"exceptions":[],"sb_skip_categories":["sponsor"]}"#;
        request(port, &format!("POST /api/settings HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: {}\r\n\r\n{form}", form.len()));
        assert_eq!(json("/api/theme")["theme"], "dark");
        assert_eq!(json("/api/theme/set?to=light")["theme"], "light");
        assert_eq!(json("/api/theme/set?to=system")["theme"], "system");
        // A file from before this setting, or with something odd in it, keeps everything else.
        for (theme, want) in [("", Theme::System), (r#","theme":"blue""#, Theme::System), (r#","theme":"light""#, Theme::Light)] {
            std::fs::write(data_dir().join("settings.json"), format!(r#"{{"dim_on":true{theme}}}"#)).unwrap();
            let s = Settings::load();
            assert_eq!((s.dim_on, s.theme), (true, want), "{theme}");
        }
    }

    #[test]
    fn start_menu_switch_is_app_only_and_saved() {
        let _turn = tabs::tests::turn();
        let port = start_server();
        let get = |p: &str, hdr: &str| request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{hdr}\r\n"));
        let page = "Origin: https://evil.example\r\nSec-Fetch-Site: cross-site\r\n";
        assert!(get("/api/start-menu/set?on=0", page).starts_with("HTTP/1.1 403"));
        let local = format!("Origin: http://127.0.0.1:{port}\r\nSec-Fetch-Site: same-origin\r\n");
        let v: serde_json::Value = serde_json::from_str(body_of(&get("/api/start-menu", &local))).unwrap();
        assert_eq!(v["on"], true, "on by default");
        assert_eq!(v["supported"], cfg!(windows));
        let v: serde_json::Value = serde_json::from_str(body_of(&get("/api/start-menu/set?on=0", &local))).unwrap();
        assert_eq!(v["on"], false);
        let v: serde_json::Value = serde_json::from_str(body_of(&get("/api/start-menu", ""))).unwrap();
        assert_eq!(v["on"], false);
    }

    #[test]
    fn dimming_options_are_app_only_and_saved() {
        let _turn = tabs::tests::turn();
        let port = start_server();
        let get = |p: &str, hdr: &str| request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{hdr}\r\n"));
        let page = "Origin: https://evil.example\r\nSec-Fetch-Site: cross-site\r\n";
        assert!(get("/api/dim/set?media=1", page).starts_with("HTTP/1.1 403"), "a website cannot change dimming");
        let local = format!("Origin: http://127.0.0.1:{port}\r\nSec-Fetch-Site: same-origin\r\n");
        let v: serde_json::Value = serde_json::from_str(body_of(&get("/api/dim/set?on=1&strength=99&media=1", &local))).unwrap();
        assert_eq!(v["strength"], 40, "strength is capped");
        assert_eq!(v["media"], true);
        assert_eq!(v["level"], 40);
        let v: serde_json::Value = serde_json::from_str(body_of(&get("/api/dim/set?media=0", &local))).unwrap();
        assert_eq!(v["media"], false);
        assert_eq!(v["on"], true, "other options are kept");
        let v: serde_json::Value = serde_json::from_str(body_of(&get("/api/dim", ""))).unwrap();
        assert_eq!((v["media"].clone(), v["strength"].clone()), (serde_json::json!(false), serde_json::json!(40)), "saved");
    }

    #[test]
    fn every_response_forbids_framing_and_sniffing() {
        let _turn = tabs::tests::turn();
        let port = start_server();
        for path in ["/settings", "/start", "/api/tabs", "/chrome"] {
            let r = request(port, &format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n")).to_lowercase();
            assert!(r.contains("x-frame-options: deny"), "{path}\n{r}");
            assert!(r.contains("frame-ancestors 'none'"), "{path}");
            assert!(r.contains("x-content-type-options: nosniff"), "{path}");
        }
    }

    #[test]
    fn web_pages_cannot_use_the_old_navigation_queue_or_rename_tabs_without_the_secret() {
        let _turn = tabs::tests::turn();
        let port = start_server();
        let page = "Origin: https://evil.example\r\nSec-Fetch-Site: cross-site\r\n";
        let get = |p: &str, hdr: &str| request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{hdr}\r\n"));
        // the global navigation queue is gone for pages
        assert!(get("/api/next-nav", page).starts_with("HTTP/1.1 403"));
        assert!(get("/api/goto?url=https://x.test", page).starts_with("HTTP/1.1 403"));
        // a page cannot fetch a tab's secret...
        assert!(get("/api/tab-token?id=1", page).starts_with("HTTP/1.1 403"));
        // ...the shell (no browser headers) can
        let tok_json = get("/api/tab-token?id=1", "");
        assert!(tok_json.starts_with("HTTP/1.1 200"), "{tok_json}");
        let v: serde_json::Value = serde_json::from_str(body_of(&tok_json)).unwrap();
        let tok = v["token"].as_str().unwrap().to_string();
        assert_eq!(tok.len(), 32);
        // rename without / with a wrong secret is refused and changes nothing
        let r = get("/api/report-title?tab_id=1&title=PAYPAL", page);
        assert!(r.starts_with("HTTP/1.1 403"), "{r}");
        let r = get("/api/report-title?tab_id=1&tok=deadbeefdeadbeefdeadbeefdeadbeef&title=PAYPAL", page);
        assert!(r.starts_with("HTTP/1.1 403"), "{r}");
        assert!(!body_of(&get("/api/tabs", "")).contains("PAYPAL"));
        // a tab's own secret works; titles are capped and stripped of control characters
        let long = "x".repeat(500);
        let r = get(&format!("/api/report-title?tab_id=1&tok={tok}&title=Hello%0A{long}"), page);
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        let tabs: serde_json::Value = serde_json::from_str(body_of(&get("/api/tabs", ""))).unwrap();
        let title = tabs["tabs"][0]["title"].as_str().unwrap();
        assert_eq!(title.chars().count(), 200);
        assert!(title.starts_with("Hellox"), "newline removed: {title}");
        // and the secret for tab 1 does not unlock another tab id
        let r = get(&format!("/api/report-title?tab_id=2&tok={tok}&title=Nope"), page);
        assert!(r.starts_with("HTTP/1.1 403"), "{r}");
    }

    #[test]
    fn sponsorblock_answers_only_a_youtube_page_with_its_own_secret() {
        let _turn = tabs::tests::turn();
        let port = start_server();
        let tok = {
            let r = request(port, &format!("GET /api/tab-token?id=1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"));
            serde_json::from_str::<serde_json::Value>(body_of(&r)).unwrap()["token"].as_str().unwrap().to_string()
        };
        let ask = |origin: &str, tok: &str| {
            request(port, &format!("GET /api/sb/decision?video=abcdefghijk&t=1&tab_id=1&tok={tok} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\nSec-Fetch-Site: cross-site\r\n\r\n"))
        };
        // another site probing the cache is refused, even holding a valid secret
        assert!(ask("https://evil.example", &tok).starts_with("HTTP/1.1 403"));
        assert!(ask("https://youtube.com.evil.example", &tok).starts_with("HTTP/1.1 403"));
        assert!(ask("http://www.youtube.com", &tok).starts_with("HTTP/1.1 403"), "https only");
        // YouTube without the secret is refused too
        assert!(ask("https://www.youtube.com", "wrong").starts_with("HTTP/1.1 403"));
        // the real thing works
        let ok = ask("https://www.youtube.com", &tok);
        assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
        assert!(body_of(&ok).contains("\"action\""));
    }

    fn tab1_token(port: u16) -> String {
        let r = request(port, &format!("GET /api/tab-token?id=1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"));
        serde_json::from_str::<serde_json::Value>(body_of(&r)).unwrap()["token"].as_str().unwrap().to_string()
    }

    #[test]
    fn sponsorblock_looks_up_a_new_video_once_instead_of_waiting_for_a_cache_nobody_fills() {
        let _turn = tabs::tests::turn();
        let port = start_server();
        let tok = tab1_token(port);
        let ask = |video: &str| {
            let r = request(port, &format!("GET /api/sb/decision?video={video}&t=5&tab_id=1&tok={tok} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://www.youtube.com\r\nSec-Fetch-Site: cross-site\r\n\r\n"));
            serde_json::from_str::<serde_json::Value>(body_of(&r)).unwrap()
        };
        assert_eq!(ask("lookupVid01")["reason"], "fetching", "a playing video that isn't cached is looked up");
        assert_eq!(ask("lookupVid01")["reason"], "not cached", "and only once, not on every poll");
        assert_eq!(ask("bad%21id%2Fx")["reason"], "not cached", "nothing is fetched for a malformed id");
    }

    #[test]
    fn videos_you_play_are_remembered_for_the_start_page_and_only_it_can_read_them() {
        let _turn = tabs::tests::turn();
        let port = start_server();
        let tok = tab1_token(port);
        let play = |q: &str| {
            let r = request(port, &format!("GET /api/sb/decision?tab_id=1&tok={tok}&{q} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://www.youtube.com\r\nSec-Fetch-Site: cross-site\r\n\r\n"));
            assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        };
        play("video=firstVideo1&t=30&d=600&title=First%20one&ch=Chan%20A");
        play("video=secondVid02&t=10&d=300&title=Second%0Aone&ch=Chan%20B");
        play("video=firstVideo1&t=95.5&d=600&title=First%20one&ch=Chan%20A");
        play("video=secondVid02&t=0&d=300&title=Second%0Aone&ch=Chan%20B"); // reopened, not started yet
        play("video=firstVideo1&t=96&d=600&title=First%20one&ch=Chan%20A");
        play("video=noTitleVid1&t=50&d=100"); // no title (a short, an ad): not remembered
        let get = |hdr: &str| request(port, &format!("GET /api/watching HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{hdr}\r\n"));
        let v: serde_json::Value = serde_json::from_str(body_of(&get(""))).unwrap();
        let list = v["videos"].as_array().unwrap();
        assert_eq!(list.len(), 2, "{v}");
        assert_eq!(list[0]["id"], "firstVideo1", "most recent first, no duplicates");
        assert_eq!(list[0]["t"], 96.0);
        assert_eq!(list[0]["dur"], 600.0);
        assert_eq!(list[1]["t"], 10.0, "reopening a video without playing it keeps your place");
        assert_eq!(list[1]["title"], "Secondone", "control characters removed");
        assert_eq!(list[1]["channel"], "Chan B");
        // a web page cannot read what you watched
        assert!(get("Origin: https://www.youtube.com\r\nSec-Fetch-Site: cross-site\r\n").starts_with("HTTP/1.1 403"));
        assert!(get("Origin: https://evil.example\r\n").starts_with("HTTP/1.1 403"));
        // clearing history clears it too
        assert!(request(port, &format!("GET /api/history/clear HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n")).starts_with("HTTP/1.1 200"));
        assert_eq!(body_of(&get("")), r#"{"videos":[]}"#);
    }

    #[test]
    fn recent_pages_have_real_titles_appear_once_and_leave_out_wolflites_own_pages() {
        let _turn = tabs::tests::turn();
        let port = start_server();
        let tok = tab1_token(port);
        let get = |p: &str, hdr: &str| request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{hdr}\r\n"));
        for u in ["https://example.com/a", "http://127.0.0.1:8090/start", "https://example.com/a", "https://example.org/b"] {
            assert!(get(&format!("/api/report-load?tab_id=1&url={}", u.replace(':', "%3A").replace('/', "%2F")), "").starts_with("HTTP/1.1 200"));
        }
        let page = "Origin: https://example.org\r\nSec-Fetch-Site: cross-site\r\n";
        assert!(get(&format!("/api/report-title?tab_id=1&tok={tok}&title=Example%20B"), page).starts_with("HTTP/1.1 200"));
        let v: serde_json::Value = serde_json::from_str(body_of(&get("/api/recents", ""))).unwrap();
        let urls: Vec<&str> = v["recents"].as_array().unwrap().iter().map(|r| r["url"].as_str().unwrap()).collect();
        assert_eq!(urls, ["https://example.org/b", "https://example.com/a"]);
        assert_eq!(v["recents"][0]["title"], "Example B");

        // The usual order: loading starts, the title arrives, loading finishes.
        assert!(get("/api/report-load?tab_id=1&phase=start&url=https%3A%2F%2Fexample.net%2Fc", "").starts_with("HTTP/1.1 200"));
        let v: serde_json::Value = serde_json::from_str(body_of(&get("/api/recents", ""))).unwrap();
        assert_eq!(v["recents"][0]["url"], "https://example.org/b", "starting to load is not a visit yet");
        assert!(get(&format!("/api/report-title?tab_id=1&tok={tok}&title=Example%20C"), page).starts_with("HTTP/1.1 200"));
        assert_eq!(v["recents"][1]["title"], "https://example.com/a", "an earlier page keeps its own entry");
        assert!(get("/api/report-load?tab_id=1&url=https%3A%2F%2Fexample.net%2Fc", "").starts_with("HTTP/1.1 200"));
        let v: serde_json::Value = serde_json::from_str(body_of(&get("/api/recents", ""))).unwrap();
        assert_eq!(v["recents"][0]["url"], "https://example.net/c");
        assert_eq!(v["recents"][0]["title"], "Example C");
        assert_eq!(v["recents"][1]["title"], "Example B", "the previous page's title is untouched");
    }

    #[test]
    fn a_video_in_the_small_player_is_its_tabs_address_everywhere() {
        let _turn = tabs::tests::turn();
        let port = start_server();
        let tok = tab1_token(port);
        let get = |p: &str, hdr: &str| request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{hdr}\r\n"));
        let json = |p: &str| serde_json::from_str::<serde_json::Value>(body_of(&get(p, ""))).unwrap();
        let load = |u: &str| get(&format!("/api/report-load?tab_id=1&url={}", u.replace(':', "%3A").replace('/', "%2F")), "");
        let page = "Origin: https://www.youtube.com\r\nSec-Fetch-Site: cross-site\r\n";
        let say = |tok: &str, title: &str, playing: &str| get(&format!("/api/report-title?tab_id=1&tok={tok}&title={title}&playing={playing}"), page);
        let address = || json("/api/tabs")["tabs"][0]["url"].as_str().unwrap().to_string();
        let video = "https://www.youtube.com/watch?v=abc_DEF-123";
        load("https://www.youtube.com/");
        say(&tok, "YouTube", "");
        assert_eq!(address(), "https://www.youtube.com/");
        say(&tok, "YouTube", "abc_DEF-123");
        assert_eq!(address(), video);
        say(&tok, "The%20video", "abc_DEF-123");
        let recent = json("/api/recents");
        assert_eq!((&recent["recents"][0]["url"], &recent["recents"][0]["title"]), (&video.into(), &"The video".into()), "a visit of its own");
        assert_eq!(recent["recents"][1]["title"], "YouTube", "and the page around it keeps its name");
        // Only a video's id counts, only on YouTube, and only from the tab itself.
        for bad in ["https%3A%2F%2Fevil.example", "a%22b%3Cc%3Edef", ""] {
            say(&tok, "T", bad);
            assert_eq!(address(), "https://www.youtube.com/", "{bad}");
        }
        assert!(say("deadbeefdeadbeefdeadbeefdeadbeef", "T", "abc_DEF-123").starts_with("HTTP/1.1 403"));
        assert_eq!(address(), "https://www.youtube.com/");
        say(&tok, "T", "abc_DEF-123");
        load("https://example.com/");
        assert_eq!(address(), "https://example.com/");
        // Closed while it plays, the tab comes back with the video.
        load("https://www.youtube.com/");
        get("/api/tabs/close?id=1", "");
        assert_eq!(json("/api/tabs/closed")["closed"][0]["url"], video);
    }

    #[test]
    fn rejected_and_oversized_requests_never_have_their_body_read() {
        let _turn = tabs::tests::turn();
        let port = start_server();
        // cross-site with a huge declared body: refused straight away (no waiting for 50 MB)
        let t = std::time::Instant::now();
        let r = request(port, &format!("POST /api/settings HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\nSec-Fetch-Site: cross-site\r\nContent-Length: 52428800\r\n\r\n"));
        assert!(r.starts_with("HTTP/1.1 403"), "{r}");
        assert!(t.elapsed() < Duration::from_secs(2));
        // same-origin but over the cap: 413
        let r = request(port, &format!("POST /api/settings HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: 52428800\r\n\r\n"));
        assert!(r.starts_with("HTTP/1.1 413"), "{r}");
        // an endless header line is cut off
        let r = request(port, &format!("GET /api/tabs HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Junk: {}\r\n\r\n", "a".repeat(40_000)));
        assert!(r.starts_with("HTTP/1.1 431"), "{}", &r[..r.len().min(60)]);
        // the server is still healthy afterwards
        assert!(request(port, &format!("GET /api/tabs HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n")).starts_with("HTTP/1.1 200"));
    }

    #[test]
    fn tab_actions_accept_only_known_actions() {
        let _turn = tabs::tests::turn();
        let port = start_server();
        let get = |p: &str| request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"));
        assert!(body_of(&get("/api/tabs/action?action=back")).contains("\"ok\":true"));
        assert!(body_of(&get("/api/tabs/action?action=eval")).contains("error"));
        assert!(get("/api/tabs/action?action=back").to_lowercase().contains("x-frame-options"));
        // cross-site pages cannot trigger it
        let r = request(port, &format!("GET /api/tabs/action?action=reload HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nSec-Fetch-Site: cross-site\r\n\r\n"));
        assert!(r.starts_with("HTTP/1.1 403"));
    }
}
