//! What is behind WolfLite's own pages (toolbar, start page, settings and so on) and
//! everything it remembers: tabs, history, bookmarks, settings, add-ons.
//!
//! Every [`Request`] becomes a [`Response`] in one function that knows nothing of connections
//! (`answer`). On Linux the pages come from a scheme of WolfLite's (see [`own`]), which the
//! shell answers with [`ServerHandle::answer_later`]: there is no port ([`in_process`]).
//! Elsewhere they come from a port of 127.0.0.1 ([`serve`]), which answers only them.
//! WolfLite's scripts in websites can reach the few routes in PAGE_API with the secret of
//! their tab (on Linux by way of the shell). What is to be done with the window goes to the
//! shell as a [`ShellCommand`], and what WolfLite's own processes ask each other for comes
//! over a channel (`told`).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

pub mod addons;
pub mod blocking;
pub mod bookmarks;
pub mod https_first;
pub mod own;
pub mod popups;
pub mod reputation;
pub mod search;
pub mod site_data;
pub mod suggest;
pub mod tabs;
pub mod tor;
pub mod zoom;
use wl_sponsorblock::{
    active_mute_segment, active_skip_segment, hash_prefix, next_skip_target, now_unix, SbClient,
    SegmentCache, SkipConfig, DEFAULT_PREFIX_CHARS,
};

/// A page or script in the program, packed by build.rs.
#[derive(Clone, Copy)]
pub struct Packed(pub &'static [u8]);

impl Packed {
    pub fn text(self) -> String {
        let mut out = String::new();
        let _ = flate2::read::GzDecoder::new(self.0).read_to_string(&mut out);
        out
    }
}

/// `packed!("name.js")`: a file that the build script of this crate packs.
#[macro_export]
macro_rules! packed {
    ($name:literal) => {
        $crate::Packed(include_bytes!(concat!(env!("OUT_DIR"), "/", $name, ".gz")))
    };
}

/// WolfLite's own pages, and what they are made with.
fn page(route: &str) -> Option<(&'static str, Packed)> {
    const HTML: &str = "text/html; charset=utf-8";
    Some(match route {
        "/chrome" => (HTML, packed!("chrome.html")),
        "/" | "/start" if is_private() => (HTML, packed!("private.html")),
        "/" | "/start" => (HTML, packed!("start.html")),
        "/history" => (HTML, packed!("history.html")),
        "/settings" => (HTML, packed!("settings.html")),
        "/about" => (HTML, packed!("about.html")),
        "/import" => (HTML, packed!("import.html")),
        "/bookmarks" => (HTML, packed!("bookmarks.html")),
        "/addons" => (HTML, packed!("addons.html")),
        "/insecure" => (HTML, packed!("insecure.html")),
        "/ui.css" => ("text/css; charset=utf-8", packed!("ui.css")),
        "/api.js" => ("text/javascript; charset=utf-8", packed!("api.js")),
        "/suggest.js" => ("text/javascript; charset=utf-8", packed!("suggest.js")),
        "/icons.svg" => ("image/svg+xml", packed!("icons.svg")),
        "/wolf-mark.svg" | "/favicon.ico" => ("image/svg+xml", packed!("wolf-mark.svg")),
        _ => return None,
    })
}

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
    /// Address bar: search predictions from your search engine as you type (not for addresses).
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
    /// Block pop-up ads and forced redirects (popups.rs), but not on these sites.
    #[serde(default = "default_true")]
    pub block_popups: bool,
    #[serde(default)]
    pub popup_sites: Vec<String>,
    /// Windows: check sites and downloads with Microsoft Defender SmartScreen (reputation.rs).
    #[serde(default)]
    pub smartscreen: bool,
    /// Try an http address with https first, and say so if there is no such thing (https_first.rs).
    #[serde(default = "default_true")]
    pub https_first: bool,
    /// Clear what websites have stored when WolfLite closes (site_data.rs).
    #[serde(default)]
    pub clear_on_close: bool,
    /// The search engine (see [`search`]).
    #[serde(default)]
    pub search_engine: search::Engine,
    /// The address of a search engine of your own, with %s where the words go. Empty: none.
    #[serde(default)]
    pub search_custom: String,
    /// The update whose pop-up you put away, and until when.
    #[serde(default)]
    pub update_later: Option<UpdateLater>,
    /// The folder a bookmark was put in last (0: the bookmarks bar).
    #[serde(default)]
    pub marks_in: u64,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct UpdateLater {
    pub version: String,
    /// Unix seconds.
    pub until: u64,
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
            block_popups: true,
            popup_sites: Vec::new(),
            smartscreen: false,
            https_first: true,
            clear_on_close: false,
            update_later: None,
            marks_in: 0,
            search_engine: search::Engine::DuckDuckGo,
            search_custom: String::new(),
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
        s.search_custom = search::custom(&s.search_custom).unwrap_or_default();
        if s.search_engine == search::Engine::Custom && s.search_custom.is_empty() {
            s.search_engine = search::Engine::DuckDuckGo;
        }
        s
    }

    pub fn save(&self) -> std::io::Result<()> {
        write_atomic(&Self::path(), &serde_json::to_vec_pretty(self)?)
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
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
    /// The tab goes from one of WolfLite's pages to a website, or back. Sent by the shell itself.
    Backdrop { tab_id: u64, url: String },
    /// Again, after it has stopped.
    StartTor,
    /// The mouse is on the button for a new tab.
    NewTabSoon,
    /// The sites on which nothing is blocked are others now.
    Unblocked,
    /// Open a private window, at `url` if there is one.
    PrivateWindow {
        url: String,
        /// It goes through Tor.
        tor: bool,
        /// It takes the place of the one it is opened from.
        instead: bool,
    },
    /// What a command about a window, or about tabs in it, is wrapped in: which window.
    In { win: u64, cmd: Box<ShellCommand> },
    /// Open another window, with this tab in it. `at`: that far (logical px) from the corner
    /// of this window, where the tab was dropped.
    NewWindow { win: u64, tab_id: u64, url: String, token: String, at: Option<(u64, i32, i32)> },
    /// Was the drag that just ended cancelled with Escape? (Windows: a mouse button is still down.)
    MouseHeld { reply: Sender<bool> },
    /// Is WolfLite staying? It isn't if the last window was closed: then there is no reply.
    Staying { reply: Sender<()> },
    /// Bring the window to the front.
    WindowFront,
    WindowMinimize,
    WindowMaximizeToggle,
    WindowClose,
    /// Close all windows: an update is about to start the new version.
    Quit,
    /// Begin an OS drag of the (undecorated) window.
    WindowDrag,
    /// Resize the chrome webview to `height` logical px (tab strip + toolbar
    /// + optional extensions shelf); content panes shift below it.
    ChromeHeight { height: u32 },
    /// Page dimming level in percent for every tab (0 = off), and whether images
    /// and video are dimmed too.
    Dim { level: u8, media: bool },
    /// The pages of this site have another size now (all windows). See `ServerHandle::zoom_for`.
    Zoom { site: String },
    /// Back / forward / reload the given tab (sent natively, never through the page).
    TabAction { tab_id: u64, action: String },
    /// Mute the tab's page, or let it be heard again.
    MuteTab { tab_id: u64, on: bool },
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
    /// Close the small windows that websites opened. (Linux; on Windows they are the engine's own.)
    CloseSitePopups,
    /// Clear what websites have stored in the engine's profile; the outcome goes to `reply`.
    /// (`again`: for the second time, sent by the shell itself.)
    ClearSiteData { reply: Sender<Result<(), String>>, again: bool },
    /// WolfLite is closing and its pages are gone: clear it now. Sent by the shell itself.
    ClearAndEnd,
    /// That is done, or failed, or took too long. Sent by the shell itself.
    Cleared { result: Result<(), String> },
    /// Show an add-on's little window under the toolbar (its right edge at `right` logical
    /// px, 0 for the window's edge), or close it.
    AddonWindow { url: Option<String>, right: u32 },
    /// The page in the add-on's window wants to be this big (logical px). Sent by the shell itself.
    AddonWindowSize { width: u32, height: u32 },
    /// The space for the pages has another size. Sent by the shell itself.
    Resized,
    /// Time to say whether a new window that a page asked for a moment ago opens (see
    /// wolf-shell/src/popup_guard.rs). Sent by the shell itself.
    PopupWaited { tab_id: u64 },
    /// The page wanted to go to an http address: the tab goes to `url` instead, if try `n` is
    /// still what it is about (see [`https_first`]). `chosen`: you chose this way. `again`: see
    /// where it is done. Sent by the shell itself.
    SecureGo { tab_id: u64, url: String, n: u64, chosen: bool, again: bool },
    /// The time for try `n` is up. Sent by the shell itself.
    SecureLate { tab_id: u64, n: u64 },
    /// The tab was sent to `url` a while ago, when it had been on `ways` ways. Sent by the shell itself.
    HasItLeft { tab_id: u64, url: String, ways: u64 },
    /// There is no secure connection: show warning `id`. `again`: see where it is done. Sent by
    /// the shell itself.
    ShowWarning { tab_id: u64, id: String, n: u64, again: bool },
    /// Time to see whether the toolbar is still there. Sent by the shell itself.
    ToolbarCheck,
    /// Its process has ended. Sent by the shell itself.
    ToolbarGone,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct TabInfo {
    pub id: u64,
    /// The window it is in.
    pub win: u64,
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
    /// It plays sound that can be heard, or could be if the tab weren't muted.
    pub sound: bool,
    /// You muted it. Lasts until the tab closes, and isn't written down.
    pub muted: bool,
}

impl TabInfo {
    fn start_page(id: u64, win: u64, start_url: &str) -> TabInfo {
        TabInfo { id, win, url: start_url.to_string(), title: "New Tab".to_string(), active: true, split: false, asleep: false, title_url: String::new(), playing: None, sound: false, muted: false }
    }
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
// Shared components
// ---------------------------------------------------------------------------

pub struct Components {
    pub sb: Arc<SbState>,
    pub history: Mutex<Vec<HistoryEntry>>,
    /// Goes up with every visit; and where it was when they were last written down, and when.
    visits: std::sync::atomic::AtomicU64,
    visits_saved: Mutex<(u64, u64)>,
    /// YouTube videos played this session, most recent first.
    pub watched: Mutex<Vec<Watched>>,
    pub settings: Mutex<Settings>,
    /// How big the pages of each site are. (Never held together with another lock here.)
    zoom: Mutex<zoom::Levels>,
    /// Open tabs (chrome UI state); the native shell owns the webviews.
    pub tabs: Mutex<Vec<TabInfo>>,
    pub next_tab_id: Mutex<u64>,
    /// Per-tab secrets handed only to that tab's own page scripts. A web page
    /// cannot guess another tab's token, so it cannot act on another tab.
    pub tab_tokens: Mutex<std::collections::HashMap<u64, String>>,
    /// For each window in split view, the tab in its right pane.
    split_with: Mutex<std::collections::HashMap<u64, u64>>,
    /// Names this run on the tabs that are dragged, so that a window of another one (a
    /// private window) leaves them alone. Any page a tab is dragged over can see it.
    run: String,
    /// The windows that are open, in the order they were opened, and how tall the pages'
    /// space in each is (logical px, told by the shell).
    windows: Mutex<Vec<(u64, u32)>>,
    /// The number for the next one (none is used twice).
    next_window: std::sync::atomic::AtomicU64,
    /// The window you used last.
    front: std::sync::atomic::AtomicU64,
    /// Closed tabs and the tabs from last time.
    pub memory: Mutex<tabs::TabMemory>,
    /// An update is about to restart WolfLite: what is open is written down for the new version.
    restarting: std::sync::atomic::AtomicBool,
    /// This run was started by an update.
    updated: bool,
    pub addons: addons::Addons,
    /// Persisted bookmarks; mirrored into the search index as Bookmark docs.
    pub bookmarks: Mutex<bookmarks::Bookmarks>,
    /// The address of the start page.
    start_url: String,
    /// The ports of 127.0.0.1 that WolfLite's own pages came from before they had a scheme.
    /// (None where they still come from a port.)
    old_ports: Vec<u16>,
    /// The tab each window has made already for the next new one.
    ready_tab: Mutex<std::collections::HashMap<u64, u64>>,
    /// What was blocked on the page in each tab (popups.rs).
    blocked: Mutex<std::collections::HashMap<u64, popups::Blocked>>,
    /// (Never locked together with `settings` or `tabs`.)
    https: Mutex<https_first::HttpsFirst>,
    /// What websites have stored is being cleared.
    clearing: std::sync::atomic::AtomicBool,
    /// Why that failed when WolfLite started, if it did.
    clear_failed: Mutex<Option<String>>,
    /// The engine can't mute a tab.
    no_mute: std::sync::atomic::AtomicBool,
    /// Counts what happened, for those who wait for it (/api/state).
    news: (Mutex<u64>, std::sync::Condvar),
    pub update: Mutex<UpdateState>,
    /// Channel to the native shell — None in the standalone demo server.
    pub shell_tx: Option<Sender<ShellCommand>>,
}

/// Something nobody can guess.
pub fn random_name() -> String {
    let mut b = [0u8; 16];
    getrandom::getrandom(&mut b).expect("OS random source unavailable");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

impl Components {
    /// The secret for `tab_id`, created on first use.
    pub fn token_for(&self, tab_id: u64) -> String {
        self.tab_tokens
            .lock()
            .unwrap()
            .entry(tab_id)
            .or_insert_with(random_name)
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
        let old_ports = if start_url.starts_with(own::BASE) { own::old_ports() } else { Vec::new() };
        let bookmarks = bookmarks::Bookmarks::load(old_ports.clone());
        let mut memory = if settings.remember_tabs || after_update { tabs::TabMemory::load() } else { Default::default() };
        if after_update && !settings.remember_tabs {
            memory.forget_file(); // it was only for the restart
        }
        // The tabs from last time, only the front one loaded; without them, or if one of
        // WolfLite's own pages was in front, the start page. After an update you go on where
        // you were, whatever the settings say.
        let again = if settings.restore_tabs || after_update && memory.last_is_fresh { memory.take_last() } else { Default::default() };
        // Each goes back to the window it was in.
        let mut windows: Vec<u64> = Vec::new();
        let mut open: Vec<TabInfo> = Vec::new();
        for (i, t) in again.tabs.into_iter().enumerate() {
            let at = windows.iter().position(|w| *w == t.win).unwrap_or_else(|| {
                windows.push(t.win);
                windows.len() - 1
            });
            let win = at as u64 + 1;
            // (a file from before there were several windows only says which one was in front)
            let front = (t.front || again.active == Some(i)) && !open.iter().any(|o| o.win == win && o.active);
            open.push(TabInfo { id: i as u64 + 1, win, title_url: t.url.clone(), url: t.url, title: t.title, active: front, split: false, asleep: !front, playing: None, sound: false, muted: false });
        }
        for win in 1..=windows.len().max(1) as u64 {
            if !open.iter().any(|t| t.win == win && t.active) {
                open.push(TabInfo::start_page(open.len() as u64 + 1, win, start_url));
            }
        }
        let watched = std::mem::take(&mut memory.watched);
        let remember = settings.remember_tabs;
        let comps = Arc::new(Components {
            visits: Default::default(),
            visits_saved: Default::default(),
            sb,
            history: Mutex::new(if is_private() { Vec::new() } else { HistoryFiles::load(remember, start_url.trim_end_matches("start"), &old_ports) }),
            watched: Mutex::new(watched),
            settings: Mutex::new(settings),
            zoom: Mutex::new(if is_private() { Default::default() } else { zoom::Levels::load() }),
            next_tab_id: Mutex::new(open.len() as u64),
            tabs: Mutex::new(open),
            tab_tokens: Mutex::new(Default::default()),
            split_with: Default::default(),
            run: random_name(),
            windows: Mutex::new((1..=windows.len().max(1) as u64).map(|w| (w, 0)).collect()),
            next_window: std::sync::atomic::AtomicU64::new(windows.len().max(1) as u64 + 1),
            front: std::sync::atomic::AtomicU64::new(1),
            memory: Mutex::new(memory),
            restarting: Default::default(),
            updated: after_update && wl_update::pending_version(&data_dir()).as_deref() == Some(APP_VERSION),
            addons: if is_private() && cfg!(windows) && tor::port().is_none() { addons::Addons::load_private() } else if is_private() { Default::default() } else { addons::Addons::load() },
            bookmarks: Mutex::new(bookmarks),
            blocked: Default::default(),
            https: Default::default(),
            clearing: Default::default(),
            clear_failed: Default::default(),
            news: Default::default(),
            start_url: start_url.to_string(),
            old_ports,
            ready_tab: Default::default(),
            no_mute: Default::default(),
            update: Mutex::new(UpdateState::default()),
            shell_tx,
        });
        // (Not in tests, where these would save and fetch in the middle of another one.)
        if comps.shell_tx.is_some() && !cfg!(test) {
            // What is open, written down shortly after it changes.
            let c = Arc::downgrade(&comps);
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_millis(1500));
                let Some(c) = c.upgrade() else { break };
                c.save_tabs(false);
                c.save_visits(false);
                c.save_zoom(false);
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

    /// One of WolfLite's own pages, where they have a scheme.
    fn is_own_page(&self, url: &str) -> bool {
        self.start_url.starts_with(own::BASE) && own::path(url).is_some()
    }

    /// A page of an add-on you have, such as its settings.
    fn is_addon_page(&self, url: &str) -> bool {
        let id = url.strip_prefix("chrome-extension://").and_then(|r| r.split('/').next()).unwrap_or("");
        !id.is_empty() && self.addons.list.lock().unwrap().iter().any(|a| a.engine_id == id)
    }

    /// Tells the shell something about one window.
    fn tell(&self, win: u64, cmd: ShellCommand) -> bool {
        self.shell_tx.as_ref().is_some_and(|tx| tx.send(ShellCommand::In { win, cmd: Box::new(cmd) }).is_ok())
    }

    /// The window a request is about: the one it names, or else the one you used last.
    fn window_of(&self, params: &[(String, String)]) -> u64 {
        let named: Option<u64> = query_get(params, "win").and_then(|w| w.parse().ok());
        let windows = self.windows.lock().unwrap();
        let front = self.front.load(std::sync::atomic::Ordering::Relaxed);
        let there = |w: &u64| windows.iter().any(|(x, _)| x == w);
        named.filter(there).or(Some(front).filter(there)).or(windows.last().map(|(w, _)| *w)).unwrap_or(1)
    }

    /// WolfLite was started once more: with an address, that opens in a tab of the window
    /// you used last; without one it gets another window.
    fn started_again(&self, win: u64, url: Option<&str>, private: bool) -> serde_json::Value {
        let url = url.filter(|u| is_openable_url(u));
        match url {
            _ if private => {
                self.tell(win, ShellCommand::PrivateWindow { url: url.unwrap_or("").to_string(), tor: false, instead: false });
            }
            Some(url) => {
                self.open_tab(win, url.to_string());
                self.tell(win, ShellCommand::WindowFront);
            }
            None => {
                self.open_window(None, None);
            }
        }
        serde_json::json!({ "wolflite": APP_VERSION })
    }

    fn change_bookmark(&self, b: &wl_channel::Bookmark) -> serde_json::Value {
        use wl_channel::Change;
        let (title, url) = (b.title.as_deref(), b.url.as_deref());
        let (id, folder) = (b.id.unwrap_or(0), b.folder.unwrap_or(0));
        let mut bs = self.bookmarks.lock().unwrap();
        let done = match b.change {
            Change::Add => bs.add_at(title.unwrap_or(""), url.unwrap_or(""), folder, b.before),
            Change::Folder => bs.add_folder(title.unwrap_or(""), folder),
            Change::Edit => bs.edit(id, title, url),
            Change::Move => bs.put(id, folder, b.before.unwrap_or(0)),
            Change::Remove => bs.remove(id),
        };
        match done {
            Ok(id) => serde_json::json!({ "ok": true, "id": id }),
            Err(e) => serde_json::json!({ "error": e }),
        }
    }

    /// Are http addresses tried with https first?
    fn https_first(&self) -> bool {
        tor::port().is_none() && self.settings.lock().unwrap().https_first
    }

    /// WolfLite is about to send a tab to `url` (`shown`: the page that is there, if any).
    /// Returns where it goes instead, which is noted as the tab's address.
    fn aim(&self, tab_id: u64, url: &str, shown: &str) -> String {
        let on = self.https_first();
        let to = self.https.lock().unwrap().begin(on, tab_id, url, shown, std::time::Instant::now());
        if let Some(t) = self.tabs.lock().unwrap().iter_mut().find(|t| t.id == tab_id) {
            t.url = to.clone();
        }
        to
    }

    /// This tab as it is written down and opened again: with the address that was asked for, if
    /// there is no page from it yet, or never will be.
    fn kept(&self, t: &TabInfo) -> TabInfo {
        let t = t.shown();
        match self.https.lock().unwrap().asked_for(t.id, &t.url) {
            Some(url) => TabInfo { url, ..t },
            None => t,
        }
    }

    /// Opens a new tab in front of a window.
    fn open_tab(&self, win: u64, url: String) -> u64 {
        // A new tab the window has ready is only shown.
        let ready = Some(&url).filter(|u| **u == self.start_url).and_then(|_| self.ready_tab.lock().unwrap().remove(&win));
        let id = ready.unwrap_or_else(|| self.new_tab_id());
        {
            let mut tabs = self.tabs.lock().unwrap();
            tabs.iter_mut().filter(|t| t.win == win).for_each(|t| t.active = false);
            tabs.push(TabInfo { id, win, url, title: "New Tab".to_string(), active: true, split: false, asleep: ready.is_none(), title_url: String::new(), playing: None, sound: false, muted: false });
        }
        self.show_tab(id);
        id
    }

    /// Opens another window, on the start page or this one (`at`: see [`ShellCommand::NewWindow`]).
    fn open_window(&self, url: Option<String>, at: Option<(u64, i32, i32)>) -> u64 {
        let (id, url) = (self.new_tab_id(), url.unwrap_or_else(|| self.start_url.clone()));
        let win = {
            let mut windows = self.windows.lock().unwrap();
            let win = self.next_window.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            windows.push((win, 0));
            win
        };
        self.tabs.lock().unwrap().push(TabInfo::start_page(id, win, &url));
        let url = self.aim(id, &url, "");
        self.front.store(win, std::sync::atomic::Ordering::Relaxed);
        if let Some(tx) = &self.shell_tx {
            let _ = tx.send(ShellCommand::NewWindow { win, tab_id: id, url, token: self.token_for(id), at });
        }
        win
    }

    /// A window closed while others stay: its tabs can be reopened like any closed tab.
    fn window_closed(&self, win: u64) {
        let gone: Vec<TabInfo> = {
            let mut tabs = self.tabs.lock().unwrap();
            let (gone, stay) = std::mem::take(&mut *tabs).into_iter().partition(|t| t.win == win);
            *tabs = stay;
            gone
        };
        let kept: Vec<TabInfo> = gone.iter().map(|t| self.kept(t)).collect();
        let mut memory = self.memory.lock().unwrap();
        for (at, t) in kept.iter().enumerate().rev() {
            memory.note_closed(t, at);
        }
        drop(memory);
        gone.iter().for_each(|t| self.https.lock().unwrap().forget(t.id));
        let mut tokens = self.tab_tokens.lock().unwrap();
        for id in gone.iter().map(|t| t.id).chain(self.ready_tab.lock().unwrap().remove(&win)) {
            tokens.remove(&id);
            self.blocked.lock().unwrap().remove(&id);
        }
        drop(tokens);
        self.split_with.lock().unwrap().remove(&win);
        self.windows.lock().unwrap().retain(|(w, _)| *w != win);
        self.touch();
    }

    fn new_tab_id(&self) -> u64 {
        let mut id = self.next_tab_id.lock().unwrap();
        *id += 1;
        *id
    }

    /// Shows a tab in its window, loading it first if it is still asleep.
    fn show_tab(&self, id: u64) {
        let (win, muted, asleep) = {
            let mut tabs = self.tabs.lock().unwrap();
            let Some(t) = tabs.iter_mut().find(|t| t.id == id) else { return };
            (t.win, t.muted, std::mem::take(&mut t.asleep).then(|| t.url.clone()))
        };
        let Some(url) = asleep else {
            self.tell(win, ShellCommand::ActivateTab { tab_id: id });
            return;
        };
        let url = self.aim(id, &url, "");
        self.tell(win, ShellCommand::NewTab { tab_id: id, url, token: self.token_for(id) });
        if muted {
            self.tell(win, ShellCommand::MuteTab { tab_id: id, on: true });
        }
        // In split view a tab that is made now takes the left pane; re-assert the layout
        // so the right pane stays visible (FIFO after NewTab).
        let right = self.split_with.lock().unwrap().get(&win).copied();
        if let Some(right) = right.filter(|r| *r != id) {
            self.tell(win, ShellCommand::SplitLayout { left: id, right: Some(right) });
        }
    }

    /// Opens saved tabs again in a window, one of them in front. The others wait, not loaded,
    /// until you switch to them, so bringing back thirty tabs doesn't load thirty pages at once.
    fn reopen(&self, win: u64, r: tabs::Reopen) -> usize {
        let (n, front) = (r.tabs.len(), r.active.unwrap_or(0));
        let mut show = None;
        {
            let mut tabs = self.tabs.lock().unwrap();
            for (i, t) in r.tabs.into_iter().enumerate() {
                let id = self.new_tab_id();
                if i == front {
                    tabs.iter_mut().filter(|t| t.win == win).for_each(|t| t.active = false);
                    show = Some(id);
                }
                // A single tab goes back to its old place, a whole set to the end.
                let old_place = (n == 1).then(|| tabs.iter().enumerate().filter(|(_, x)| x.win == win).nth(t.at).map(|(i, _)| i)).flatten();
                let at = old_place.unwrap_or(tabs.len());
                tabs.insert(at, TabInfo { id, win, title_url: t.url.clone(), url: t.url, title: t.title, active: i == front, split: false, asleep: true, playing: None, sound: false, muted: false });
            }
        }
        if let Some(id) = show {
            self.show_tab(id);
        }
        n
    }

    /// Closes a tab. `note`: it can be reopened. Returns the tab that is shown instead.
    fn close(&self, id: u64, note: bool) -> Option<u64> {
        self.tab_tokens.lock().unwrap().remove(&id);
        self.blocked.lock().unwrap().remove(&id);
        let mut activate: Option<u64> = None;
        let (win, at, closed) = {
            let mut tabs = self.tabs.lock().unwrap();
            let i = tabs.iter().position(|t| t.id == id)?;
            let win = tabs[i].win;
            let at = tabs[..i].iter().filter(|t| t.win == win).count();
            let closed = tabs.remove(i);
            // The tab that moves into its place is shown next, or the one before it if it was
            // the last one.
            if closed.active {
                let mut others: Vec<&mut TabInfo> = tabs.iter_mut().filter(|t| t.win == win).collect();
                let last = others.len().wrapping_sub(1);
                if let Some(next) = others.get_mut(at.min(last)) {
                    next.active = true;
                    activate = Some(next.id);
                }
            }
            (win, at, closed)
        };
        if note {
            let closed = self.kept(&closed);
            self.memory.lock().unwrap().note_closed(&closed, at);
        }
        self.https.lock().unwrap().forget(id);
        // Split view ends with either of its tabs, also if the one shown next is the other.
        let split_ended = {
            let mut tabs = self.tabs.lock().unwrap(); // (always before split_with)
            let mut sp = self.split_with.lock().unwrap();
            let right = sp.get(&win).copied();
            let ended = right.is_some() && (right == Some(id) || right == activate);
            if ended {
                sp.remove(&win);
            }
            let right = sp.get(&win).copied();
            tabs.iter_mut().filter(|t| t.win == win).for_each(|t| t.split = right == Some(t.id));
            ended
        };
        self.tell(win, ShellCommand::CloseTab { tab_id: id });
        if let Some(a) = activate {
            self.show_tab(a);
        }
        if split_ended {
            if let Some(left) = activate.or_else(|| self.active_in(win)) {
                self.tell(win, ShellCommand::SplitLayout { left, right: None });
            }
        }
        activate
    }

    /// Puts a tab at place `index` (not counting itself; past the end: last) among the tabs of
    /// a window. In another window than its own it is loaded anew and shown, and its old
    /// window closes if it was the only one there. Returns its number, which is another one then.
    fn move_tab(&self, id: u64, win: u64, index: usize) -> Option<u64> {
        let tab = self.tabs.lock().unwrap().iter().find(|t| t.id == id).cloned()?;
        let url = self.kept(&tab).url;
        let place = |tabs: &[TabInfo]| tabs.iter().enumerate().filter(|(_, t)| t.win == win).nth(index).map_or(tabs.len(), |(i, _)| i);
        let (from, new) = {
            let mut tabs = self.tabs.lock().unwrap();
            let i = tabs.iter().position(|t| t.id == id)?;
            if tabs[i].win == win {
                let tab = tabs.remove(i);
                let at = place(&tabs);
                tabs.insert(at, tab);
                return Some(id);
            }
            let (from, title, muted, new) = (tabs[i].win, tabs[i].title.clone(), tabs[i].muted, self.new_tab_id());
            tabs.iter_mut().filter(|t| t.win == win).for_each(|t| t.active = false);
            let at = place(&tabs);
            tabs.insert(at, TabInfo { id: new, win, title_url: url.clone(), url, title, active: true, split: false, asleep: true, playing: None, sound: false, muted });
            (from, new)
        };
        self.show_tab(new);
        self.close(id, false);
        if self.tabs_in(from).is_empty() {
            self.tell(from, ShellCommand::WindowClose);
        }
        self.tell(win, ShellCommand::WindowFront);
        Some(new)
    }

    /// A tab begins to play sound that can be heard, or no longer does.
    fn sounds(&self, id: u64, on: bool) {
        let changed = self.tabs.lock().unwrap().iter_mut().find(|t| t.id == id).is_some_and(|t| {
            let on = on && !t.asleep; // (a page that was closed can still be heard of)
            std::mem::replace(&mut t.sound, on) != on
        });
        if changed {
            self.touch();
        }
    }

    /// Mutes a tab, or lets it be heard again. False if there is no such tab.
    fn mute(&self, id: u64, on: bool) -> bool {
        let (win, asleep) = {
            let mut tabs = self.tabs.lock().unwrap();
            let Some(t) = tabs.iter_mut().find(|t| t.id == id) else { return false };
            t.muted = on;
            (t.win, t.asleep)
        };
        if !asleep { // (else `show_tab` does it: there is nothing to mute yet)
            self.tell(win, ShellCommand::MuteTab { tab_id: id, on });
        }
        true
    }

    fn can_mute(&self) -> bool {
        !self.no_mute.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Is a mouse button still down? No, if the shell can't tell.
    fn mouse_held(&self) -> bool {
        let (reply, answer) = mpsc::channel();
        let asked = self.shell_tx.as_ref().is_some_and(|tx| tx.send(ShellCommand::MouseHeld { reply }).is_ok());
        asked && answer.recv_timeout(Duration::from_millis(500)).unwrap_or(false)
    }

    /// Something changed: whoever waits for news looks again.
    fn touch(&self) {
        *self.news.0.lock().unwrap() += 1;
        self.news.1.notify_all();
    }

    /// What the size of the page at `url` is kept under.
    fn zoom_site(&self, url: &str) -> String {
        zoom::site(url, self.start_url.trim_end_matches("start"))
    }
    /// How big it is shown, in percent.
    fn zoom_for(&self, url: &str) -> u16 {
        self.zoom.lock().unwrap().of(&self.zoom_site(url))
    }
    /// The shell is told which site, not how big: it asks when it is about to set it, for the
    /// page that is there by then. It is told even if nothing changed, which puts a page right
    /// that isn't as big as it should be.
    fn zoom_changed(&self, site: String) {
        if let Some(tx) = &self.shell_tx {
            let _ = tx.send(ShellCommand::Zoom { site });
        }
        self.touch();
    }
    fn zoom_set(&self, site: &str, percent: u16) {
        self.zoom.lock().unwrap().set(site, percent);
        self.zoom_changed(site.to_string());
    }
    /// One step bigger (by > 0) or smaller, or (0) back to 100%, for the site of the page at `url`.
    fn zoom_step(&self, url: &str, by: i8) -> u16 {
        let site = self.zoom_site(url);
        if site.is_empty() {
            return 100;
        }
        let to = {
            let mut levels = self.zoom.lock().unwrap();
            let to = zoom::next(levels.of(&site), by);
            levels.set(&site, to);
            to
        };
        self.zoom_changed(site);
        to
    }
    /// Writes the levels down if there is something new (`closing`: or if the last try failed).
    fn save_zoom(&self, closing: bool) {
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        if is_private() {
            return;
        }
        let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner()); // (the newest is written last)
        let Some(file) = self.zoom.lock().unwrap().to_write(closing) else { return };
        match write_atomic(&data_dir().join("zoom.json"), &file) {
            Ok(()) => self.zoom.lock().unwrap().written(),
            Err(e) => eprintln!("WolfLite: could not save the zoom levels: {e}"),
        }
    }
    /// The address of the page in front (as it is, not as it is shown).
    fn front_url(&self, win: u64) -> String {
        self.tabs.lock().unwrap().iter().find(|t| t.win == win && t.active).map(|t| t.url.clone()).unwrap_or_default()
    }

    fn toolbar_state(&self, win: u64) -> serde_json::Value {
        let (bar, marks) = (self.marks_bar(), self.bookmarks.lock().unwrap().rev);
        let front = self.tabs.lock().unwrap().iter().find(|t| t.win == win && t.active).map(|t| (t.id, t.url.clone()));
        // (is there a page from the address of the tab in front? see https_first.rs)
        let attempt = front.and_then(|(id, url)| self.https.lock().unwrap().bar(id, &url));
        serde_json::json!({ "run": self.run, "tabs": self.tabs_in(win), "windows": self.windows.lock().unwrap().len(), "dim": self.dim_state(), "update": self.update_state(), "marks": marks, "bar": bar, "private": is_private(), "popup": self.blocked_in(win), "attempt": attempt, "zoom": self.zoom_for(&self.front_url(win)), "can_mute": self.can_mute() })
    }

    /// What was blocked on the page in front.
    fn blocked_in(&self, win: u64) -> Option<serde_json::Value> {
        let front = self.active_in(win)?;
        self.blocked.lock().unwrap().get(&front).map(popups::Blocked::told)
    }

    fn change_settings(&self, change: impl FnOnce(&mut Settings)) -> Result<(), String> {
        let mut st = self.settings.lock().unwrap();
        let mut new = st.clone();
        change(&mut new);
        new.save().map_err(|e| format!("could not save settings: {e}"))?;
        *st = new;
        Ok(())
    }

    /// Remembers a small convenience. If it can't be saved, it holds until WolfLite closes.
    fn remember(&self, change: impl FnOnce(&mut Settings)) {
        let mut st = self.settings.lock().unwrap();
        change(&mut st);
        if let Err(e) = st.save() {
            eprintln!("WolfLite: could not save settings: {e}");
        }
    }

    /// Sends a tab to `url`. False: there is no such tab.
    fn navigate(&self, id: u64, url: &str) -> bool {
        let there = self.tabs.lock().unwrap().iter_mut().find(|t| t.id == id).map(|tab| (std::mem::replace(&mut tab.url, url.to_string()), tab.win, tab.asleep));
        // (one that is asleep goes there when it wakes up)
        if let Some((shown, there, false)) = &there {
            let url = self.aim(id, url, shown);
            self.tell(*there, ShellCommand::NavigateTab { tab_id: id, url });
        }
        there.is_some()
    }

    /// The search engine setting as the pages see it. `set`: change it first (`engine`, `custom`).
    /// `tor`: in a window that hides your address, which has no choice.
    fn search_setting(&self, tor: bool, set: Option<(Option<&str>, Option<&str>)>) -> serde_json::Value {
        use search::Engine;
        let mut st = self.settings.lock().unwrap();
        let change = |(engine, custom): (Option<&str>, Option<&str>)| -> Result<Settings, String> {
            if tor {
                return Err("a window that hides your address always searches with DuckDuckGo".into());
            }
            let mut new = st.clone();
            new.search_engine = engine.and_then(Engine::named).ok_or("unknown search engine")?;
            if new.search_engine == Engine::Custom {
                if let Some(address) = custom {
                    new.search_custom = search::custom(address)?;
                }
                if new.search_custom.is_empty() {
                    return Err("add the address of your search engine first".into());
                }
            }
            new.save().map_err(|e| format!("could not save settings: {e}"))?;
            Ok(new)
        };
        let error = match set.map(change) {
            Some(Ok(new)) => {
                *st = new;
                None
            }
            Some(Err(e)) => Some(e),
            None => None,
        };
        let engine = search::engine(&st, tor);
        serde_json::json!({
            "engine": engine, "custom": st.search_custom, "label": search::shown(&st, tor), "predicts": engine.predicts(), "tor": tor,
            "choices": Engine::ALL.map(|e| serde_json::json!({ "name": e, "label": e.label() })), "error": error,
        })
    }

    fn dim_state(&self) -> serde_json::Value {
        let st = self.settings.lock().unwrap();
        let level = if st.dim_on { st.dim_strength } else { 0 };
        serde_json::json!({ "on": st.dim_on, "strength": st.dim_strength, "media": st.dim_media, "level": level })
    }

    fn update_state(&self) -> serde_json::Value {
        let (enabled, later) = {
            let st = self.settings.lock().unwrap();
            (st.update_check, st.update_later.clone())
        };
        let st = self.update.lock().unwrap();
        serde_json::json!({
            "current": APP_VERSION, "enabled": enabled, "checked_at": st.checked_at,
            "available": st.available, "error": st.error, "busy": st.busy,
            "progress": st.progress, "updated": self.updated, "password": update_kind() == wl_update::DEB,
            "later": later,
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

    fn tabs_in(&self, win: u64) -> Vec<TabInfo> {
        self.tabs.lock().unwrap().iter().filter(|t| t.win == win).map(TabInfo::shown).collect()
    }
    fn active_in(&self, win: u64) -> Option<u64> {
        self.tabs.lock().unwrap().iter().find(|t| t.win == win && t.active).map(|t| t.id)
    }

    /// Writes down what is open, if the setting says so (`now`: WolfLite is closing).
    fn save_tabs(&self, now: bool) {
        if !self.settings.lock().unwrap().remember_tabs && !self.restarting.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let open: Vec<TabInfo> = self.tabs.lock().unwrap().clone();
        let (open, watched) = (open.iter().map(|t| self.kept(t)).collect::<Vec<_>>(), self.watched.lock().unwrap().clone());
        if let Err(e) = self.memory.lock().unwrap().save(&open, &watched, now) {
            eprintln!("WolfLite: could not save the open tabs: {e}");
        }
    }

    /// Writes down the pages visited, if the setting says so: at most once a minute, unless
    /// `now` (WolfLite is closing).
    fn save_visits(&self, now: bool) {
        let visits = self.visits.load(std::sync::atomic::Ordering::Relaxed);
        let mut saved = self.visits_saved.lock().unwrap();
        if visits == saved.0 || !now && now_secs() < saved.1 + 60 || !self.settings.lock().unwrap().remember_tabs {
            return;
        }
        let newest: Vec<HistoryEntry> = self.history.lock().unwrap().iter().take(HistoryFiles::VISITS_MAX).cloned().collect();
        match serde_json::to_vec(&newest).map_err(Into::into).and_then(|v| write_atomic(&HistoryFiles::visits(), &v)) {
            Ok(()) => *saved = (visits, now_secs()),
            Err(e) => eprintln!("WolfLite: could not save the history: {e}"),
        }
    }

    /// A tab began loading `url` (`started`), or has loaded it.
    fn page_loads(&self, tab_id: u64, url: &str, started: bool) {
        // The first page of a tab didn't load, and there is none to go back to (WebKit then
        // says that it has finished, without an address): the tab keeps the one it was
        // opened with, so that you see what failed and can try again.
        if url.is_empty() {
            return;
        }
        // Noting the address at the start lets the page's title, which often arrives before
        // loading finishes, be matched to it.
        let mut title = None;
        if let Some(tab) = self.tabs.lock().unwrap().iter_mut().find(|t| t.id == tab_id) {
            // (The page that was just closed while its tab stays: see site_data.rs.)
            if tab.asleep {
                return;
            }
            if tab.title_url == url && !tab.title.is_empty() {
                title = Some(tab.title.clone());
            }
            tab.url = url.to_string();
        }
        if !started && !url.starts_with("chrome-extension:") {
            self.record_visit(url, title.as_deref().unwrap_or(url));
        }
    }

    /// The title of the page in a tab and, on YouTube, which video is in its small player
    /// (none: empty). Only the video's id is taken from the page, never an address.
    fn page_says(&self, tab_id: u64, title: &str, playing: Option<&str>) {
        let title: String = title.chars().filter(|c| !c.is_control()).take(200).collect();
        let (mut started, mut address) = (None, None);
        if let Some(tab) = self.tabs.lock().unwrap().iter_mut().find(|t| t.id == tab_id) {
            if let Some(playing) = playing.map(|v| is_video_id(v).then(|| v.to_string())) {
                if tab.playing != playing {
                    tab.playing = playing;
                    started = Some(tab.address()).filter(|a| *a != tab.url);
                }
            }
            if !title.is_empty() {
                tab.title = title.clone();
                tab.title_url = tab.address();
                address = Some(tab.address()).filter(|a| !a.is_empty());
            }
        }
        if let Some(video) = started {
            self.record_visit(&video, if title.is_empty() { &video } else { &title });
        }
        // History records a visit by its address; give its latest entry the page's title.
        if let Some(address) = address {
            if let Some(h) = self.history.lock().unwrap().iter_mut().take(50).find(|h| h.url == address) {
                h.title = title;
                self.visits.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }

    /// Record a visit. `title` is the page's title when it is already known, else the address.
    fn record_visit(&self, url: &str, title: &str) {
        // WolfLite's own pages are not something you visited.
        if is_private() || url.starts_with(self.start_url.trim_end_matches("start")) || own::old_page(url, &self.old_ports).is_some() {
            return;
        }
        let now = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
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
        self.visits.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// Is blocking disabled for this site (settings exceptions, suffix match)?
    fn blocking_disabled_for(&self, url: &str) -> bool {
        popups::is_on(&self.settings.lock().unwrap().exceptions, url)
    }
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

/// Endpoints the scripts injected into *web pages* call. Everything else under
/// /api/ is for WolfLite's own pages and the shell, and is never reachable from
/// a web page.
const PAGE_API: &[&str] = &["/api/sb/decision", "/api/report-title", "/api/youtube"];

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

fn is_page_api(route: &str) -> bool {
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

/// Who a request comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    /// Whoever can reach the port: WolfLite's own pages, scripts, other programs and, in a
    /// browser, any website. The headers say which.
    Port,
    /// A script of WolfLite's in a web page, by way of the shell and not of the port. The
    /// shell says what page it is (`origin`), which the page can't forge.
    Page,
    /// WolfLite's scheme (see [`own`]). `own`: the shell says that it comes from a tab, or the
    /// toolbar, that shows one of WolfLite's own pages. `key`: it brought [`own::key`].
    Scheme { own: bool, key: bool },
}

/// A request, however it came: over a port, or from the shell in the same process.
#[derive(Clone, Debug)]
pub struct Request {
    pub via: Via,
    /// The path with what follows the '?'.
    pub path: String,
    pub host: Option<String>,
    pub origin: Option<String>,
    /// Sec-Fetch-Site.
    pub site: Option<String>,
    /// Can the answer be compressed?
    pub gzip: bool,
    pub body: String,
}

impl Request {
    /// One that says nothing about who asks, as WolfLite itself does.
    pub fn new(path: impl Into<String>) -> Self {
        Request { via: Via::Port, path: path.into(), host: None, origin: None, site: None, gzip: false, body: String::new() }
    }

    /// From a script of WolfLite's in the page at `origin` (see [`Via::Page`]).
    pub fn from_page(path: impl Into<String>, origin: impl Into<String>) -> Self {
        Request { via: Via::Page, origin: Some(origin.into()), ..Self::new(path) }
    }

    /// Over the scheme. `key`: what [`own::KEY_HEADER`] said.
    pub fn from_scheme(path: impl Into<String>, own: bool, key: Option<&str>, body: String) -> Self {
        let key = key.is_some_and(|k| ct_eq(k.as_bytes(), own::key().as_bytes()));
        Request { via: Via::Scheme { own, key }, body, ..Self::new(path) }
    }

    fn route(&self) -> &str {
        self.path.split('?').next().unwrap_or("")
    }

    /// May it be answered, with a body of this size? `Ok(cors)` as in [`gate`].
    fn check(&self, body: usize) -> Result<bool, Response> {
        const BODY_CAP: usize = 1024 * 1024;
        const TEXT: &str = "text/plain; charset=utf-8";
        let cors = gate(self.via, PAGES_USE_HTTP, self.route(), self.host.as_deref(), self.origin.as_deref(), self.site.as_deref()).map_err(|why| Response::text(403, TEXT, why))?;
        if body > BODY_CAP {
            return Err(Response::text(413, TEXT, "body too large").readable_by_all(cors));
        }
        Ok(cors)
    }
}

/// The answer to a [`Request`]. (Its length, and whether the connection stays open, are for
/// whoever passes it on to add.)
#[must_use]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(&'static str, &'static str)>,
    pub body: Vec<u8>,
    /// Happens when this is dropped: once the answer has been passed on.
    pub then: Then,
}

/// Something to do afterwards.
#[derive(Default)]
pub struct Then(Option<Box<dyn FnOnce() + Send>>);
impl Drop for Then {
    fn drop(&mut self) {
        if let Some(f) = self.0.take() {
            f();
        }
    }
}

impl Response {
    fn new(status: u16, headers: &[(&'static str, &'static str)], body: Vec<u8>) -> Self {
        Response { status, headers: headers.to_vec(), body, then: Then::default() }
    }

    fn text(status: u16, content_type: &'static str, body: &str) -> Self {
        let mut r = Self::new(status, &[("Content-Type", content_type)], body.into());
        r.headers.extend(HARDENING);
        r
    }

    fn packed(content_type: &'static str, page: Packed, as_it_is: bool) -> Self {
        if !as_it_is {
            return Self::text(200, content_type, &page.text());
        }
        let mut r = Self::new(200, &[("Content-Type", content_type), ("Content-Encoding", "gzip")], page.0.to_vec());
        r.headers.extend(HARDENING);
        r
    }

    /// Any website may read it (only what the scripts in web pages ask for).
    fn readable_by_all(mut self, yes: bool) -> Self {
        if yes {
            self.headers.push(("Access-Control-Allow-Origin", "*"));
        }
        self
    }

    fn then(mut self, f: impl FnOnce() + Send + 'static) -> Self {
        self.then = Then(Some(Box::new(f)));
        self
    }

    /// As it is sent over a connection.
    fn to_http(&self, keep: bool) -> Vec<u8> {
        let reason = match self.status {
            200 => "OK",
            403 => "Forbidden",
            404 => "Not Found",
            413 => "Payload Too Large",
            414 => "URI Too Long",
            431 => "Request Header Fields Too Large",
            _ => "",
        };
        let mut out = format!("HTTP/1.1 {} {reason}\r\n", self.status);
        for (name, value) in &self.headers {
            out += &format!("{name}: {value}\r\n");
        }
        out += &format!("Content-Length: {}\r\nConnection: {}\r\n\r\n", self.body.len(), if keep { "keep-alive" } else { "close" });
        let mut out = out.into_bytes();
        out.extend_from_slice(&self.body);
        out
    }
}

/// Do WolfLite's scripts in web pages ask over the port? On Linux they go through the shell
/// (`with_bridge` there), so nothing in a web page has any business with the port. Elsewhere
/// they use fetch(), and a website that isn't local has to be let in for that.
const PAGES_USE_HTTP: bool = !cfg!(target_os = "linux");

/// Decide whether a request may be served. `Ok(cors)` = serve it (and, if
/// `cors`, let any origin read the reply); `Err` = reject with 403.
///
/// - A script in a web page gets the page-facing endpoints from the shell, and nothing else.
/// - Over the scheme, whatever does or tells something needs both: a page of WolfLite's own
///   that it comes from, and the key that is in it. Nothing is let in for lack of a header.
///   The one exception is an add-on's picture, as an <img> can't send the key.
/// - A non-local Host header is refused (DNS-rebinding defence).
/// - Over the port, page-facing endpoints are open cross-origin if `pages_use_http`
///   (see [`PAGES_USE_HTTP`]); nothing else ever is.
/// - Any other /api/ request that a browser marks cross-site (Sec-Fetch-Site),
///   or that carries a non-local Origin, is refused: this stops a web page from
///   reading your history or triggering actions via <img>, fetch or redirects.
/// - So is one that comes from no page at all (Sec-Fetch-Site: none), as an add-on's
///   does. The engine already keeps add-ons away from this address (see the shell's
///   ENGINE_ARGS); this is for when it doesn't.
/// Requests with none of these headers (the shell, curl) are allowed.
fn gate(via: Via, pages_use_http: bool, route: &str, host: Option<&str>, origin: Option<&str>, site: Option<&str>) -> Result<bool, &'static str> {
    if via == Via::Page {
        return if is_page_api(route) { Ok(false) } else { Err("not for web pages") };
    }
    if let Via::Scheme { own, key } = via {
        let may = !route.starts_with("/api/") || own && (key || route == "/api/addons/icon");
        return if may { Ok(false) } else { Err("only for WolfLite's own pages") };
    }
    if host.is_some_and(|h| !is_local_host(h)) {
        return Err("bad host");
    }
    if pages_use_http && is_page_api(route) {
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

/// No framing (clickjacking), no MIME sniffing, no referrer leakage.
const HARDENING: [(&str, &str); 4] = [("X-Frame-Options", "DENY"), ("Content-Security-Policy", "frame-ancestors 'none'"), ("X-Content-Type-Options", "nosniff"), ("Referrer-Policy", "no-referrer")];

/// A picture that came with an add-on. An .svg can hold scripts: they never run, not even
/// if the picture is opened by itself.
fn respond_picture(picture: Option<(Vec<u8>, &'static str)>) -> Response {
    let Some((bytes, kind)) = picture else { return Response::text(404, "text/plain", "no picture") };
    let head = [
        ("Content-Type", kind),
        ("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; sandbox; frame-ancestors 'none'"),
        ("X-Frame-Options", "DENY"),
        ("X-Content-Type-Options", "nosniff"),
        ("Referrer-Policy", "no-referrer"),
    ];
    Response::new(200, &head, bytes)
}

fn json_ok(value: serde_json::Value) -> Response {
    Response::text(200, "application/json", &value.to_string())
}

fn json_err(msg: &str) -> Response {
    json_ok(serde_json::json!({ "error": msg }))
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
    #[cfg(test)]
    tests::isolate(); // whichever test comes first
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

/// The channel of that WolfLite, if it has one (an older version only has the port).
static OPENER: std::sync::OnceLock<wl_channel::Name> = std::sync::OnceLock::new();

pub fn go_private(opened_from: u16, channel: Option<wl_channel::Name>) {
    PRIVATE_OF.store(opened_from.max(1).into(), std::sync::atomic::Ordering::Relaxed);
    if let Some(c) = channel {
        let _ = OPENER.set(c);
    }
}
pub fn opener_channel() -> Option<&'static wl_channel::Name> {
    OPENER.get()
}
pub fn is_private() -> bool {
    opened_from().is_some()
}
pub fn opened_from() -> Option<u16> {
    u16::try_from(PRIVATE_OF.load(std::sync::atomic::Ordering::Relaxed)).ok().filter(|p| *p != 0)
}
/// Has the window it was opened from make this change, if that is still open. `path`: the same
/// as a request, for one without a channel.
fn ask_opener(change: &wl_channel::Bookmark, path: &str) -> Option<serde_json::Value> {
    let patience = Duration::from_secs(3);
    if let Some(channel) = OPENER.get() {
        return wl_channel::ask(channel, &wl_channel::Command::Bookmark(change.clone()), patience).ok();
    }
    let port = PRIVATE_OF.load(std::sync::atomic::Ordering::Relaxed);
    let answer = wl_net::get(&format!("http://127.0.0.1:{port}{path}")).timeout(patience).call().ok()?;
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

/// Ends WolfLite once a new one (`start`) is waiting to take over. As after an update, the
/// tabs open again there.
fn restart(comps: &Components, tx: Sender<ShellCommand>, start: impl FnOnce() -> Result<(), String>) -> Response {
    use std::sync::atomic::Ordering::Relaxed;
    let update = comps.update.lock().unwrap(); // (held, so that only one of them goes ahead)
    if update.busy {
        return json_err("an update is being installed, and restarts WolfLite by itself");
    }
    if comps.restarting.load(Relaxed) {
        return json_err("WolfLite is restarting already");
    }
    if let Err(e) = start() {
        return json_err(&e);
    }
    comps.restarting.store(true, Relaxed);
    json_ok(serde_json::json!({ "ok": true, "restarting": true })).then(move || drop(tx.send(ShellCommand::Quit)))
}

/// Your history on disk: what came from other browsers and, in a file that is written often
/// and so kept short, the pages visited last. The setting that keeps your tabs is for the
/// second one too.
struct HistoryFiles;

impl HistoryFiles {
    const VISITS_MAX: usize = 1_000;

    fn imported() -> std::path::PathBuf {
        data_dir().join("imported-history.json")
    }
    fn visits() -> std::path::PathBuf {
        data_dir().join("history.json")
    }
    /// Newest first. (A page can be in both.)
    fn load(visits: bool, own: &str, old_ports: &[u16]) -> Vec<HistoryEntry> {
        let mut all: Vec<HistoryEntry> = if visits { load_json(&Self::visits()) } else { Vec::new() };
        let here: std::collections::HashSet<(u64, String)> = all.iter().map(|h| (h.ts, h.url.clone())).collect();
        all.extend(load_json::<Vec<HistoryEntry>>(&Self::imported()).into_iter().filter(|h| !here.contains(&(h.ts, h.url.clone()))));
        all.retain(|h| !h.url.starts_with(own) && own::old_page(&h.url, old_ports).is_none()); // (they used to be in it)
        all.sort_by_key(|h| std::cmp::Reverse(h.ts));
        all
    }
    fn forget_visits() {
        let _ = std::fs::remove_file(Self::visits());
    }
    fn forget() {
        let _ = std::fs::remove_file(Self::imported());
        Self::forget_visits();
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
        let keep = match read_request(&mut reader) {
            Some((req, keep)) => {
                let response = req.map_or_else(|refused| refused, |req| answer(&req, comps));
                // (In one piece: in two, the second waits for the first to be acknowledged.)
                stream.write_all(&response.to_http(keep)).is_ok() && keep
            }
            None => false,
        };
        if !keep {
            // Closing with something unread would take the answer back from the other side.
            let _ = stream.shutdown(std::net::Shutdown::Write);
            stream.set_read_timeout(Some(Duration::from_millis(200))).ok();
            let _ = std::io::copy(&mut reader.take(256 * 1024), &mut std::io::sink());
            return;
        }
    }
}

/// Requests that change nothing the toolbar shows. After any other, it looks again.
const QUIET: &[&str] = &["/api/state", "/api/tabs", "/api/sb/decision", "/api/suggest", "/api/suggest/web", "/api/watching", "/api/addons/icon", "/api/tor"];

struct News<'a>(&'a Components);
impl Drop for News<'_> {
    fn drop(&mut self) {
        self.0.touch();
    }
}

/// Reads the next request of a connection, and whether that stays open afterwards. `Err`: the
/// answer to one that isn't accepted. `None`: there is no more.
fn read_request(reader: &mut BufReader<TcpStream>) -> Option<(Result<Request, Response>, bool)> {
    // Read at most this much of the request line / each header, and 64 KiB of
    // headers in total, so a client cannot make us buffer without limit.
    const LINE_CAP: u64 = 16 * 1024;
    const HEADERS_CAP: usize = 64 * 1024;
    fn read_line_capped<R: BufRead>(r: &mut R, out: &mut String) -> Option<bool> {
        let n = r.by_ref().take(LINE_CAP).read_line(out).ok()?;
        Some(n == 0 || out.ends_with('\n'))
    }
    let refuse = |status, why| Some((Err(Response::text(status, "text/plain; charset=utf-8", why)), false));
    let mut request_line = String::new();
    match read_line_capped(reader, &mut request_line) {
        Some(true) if !request_line.is_empty() => {}
        Some(false) => return refuse(414, "request too long"),
        _ => return None,
    }
    // (No route cares about the method: a request with a body changes something.)
    let mut req = Request::new(request_line.split_whitespace().nth(1).unwrap_or("/"));
    let mut content_length = 0usize;
    let mut keep = request_line.trim_end().ends_with("HTTP/1.1") && !request_line.starts_with("HEAD ");
    let mut line = String::new();
    let mut header_bytes = 0usize;
    loop {
        line.clear();
        match read_line_capped(reader, &mut line) {
            Some(true) => {}
            Some(false) => return refuse(431, "header too long"),
            None => return None,
        }
        header_bytes += line.len();
        if line == "\r\n" || line == "\n" || line.is_empty() {
            break;
        }
        if header_bytes > HEADERS_CAP {
            return refuse(431, "headers too large");
        }
        if let Some((k, v)) = line.split_once(':') {
            let v = v.trim().to_string();
            match k.trim().to_ascii_lowercase().as_str() {
                "content-length" => content_length = v.parse().unwrap_or(0),
                "connection" => keep &= !v.eq_ignore_ascii_case("close"),
                "accept-encoding" => req.gzip = v.contains("gzip"),
                "host" => req.host = Some(v),
                "origin" => req.origin = Some(v),
                "sec-fetch-site" => req.site = Some(v),
                _ => {}
            }
        }
    }
    // Decide BEFORE reading any body: a rejected request never gets to make us
    // buffer its payload.
    if let Err(refused) = req.check(content_length) {
        return Some((Err(refused), false));
    }
    if content_length > 0 {
        reader.by_ref().take(content_length as u64).read_to_string(&mut req.body).ok();
    }
    keep &= req.body.len() == content_length;
    Some((Ok(req), keep))
}

/// The answer to a request, wherever it came from: everything WolfLite serves goes through
/// here. It can take a while (/api/state waits up to 25 s for news, others ask the network),
/// so never call it where the window is run: see [`ServerHandle::answer_later`].
fn answer(req: &Request, comps: &Arc<Components>) -> Response {
    match req.check(req.body.len()) {
        Ok(cors) => route(req, comps).readable_by_all(cors),
        Err(refused) => refused,
    }
}

fn route(req: &Request, comps: &Arc<Components>) -> Response {
    let (route, query_raw) = req.path.split_once('?').unwrap_or((&req.path, ""));
    let params = parse_query(query_raw);
    let _news = (route.starts_with("/api/") && !QUIET.contains(&route)).then(|| News(comps));

    // (nobody else knows the number of a warning)
    if route == "/insecure" && query_get(&params, "n").is_none_or(|n| comps.https.lock().unwrap().warning(n).is_none()) {
        return Response::text(404, "text/plain; charset=utf-8", "There is nothing here.");
    }
    if let Some((kind, page)) = page(route) {
        if matches!(req.via, Via::Scheme { .. }) && kind.starts_with("text/html") {
            return Response::text(200, kind, &own::with_key(&page.text()));
        }
        return Response::packed(kind, page, req.gzip);
    }
    if is_private() && route.starts_with("/api/addons/") && !matches!(route, "/api/addons/open" | "/api/addons/icon") {
        return json_err("add-ons are chosen in a normal window");
    }

    let win = comps.window_of(&params);
    match route {
        // Back / forward / reload for the ACTIVE tab, sent natively by the shell.
        "/api/tabs/action" => {
            let action = query_get(&params, "action").unwrap_or("");
            if !matches!(action, "back" | "fwd" | "reload") {
                return json_err("action must be back, fwd or reload");
            }
            if let Some(tab_id) = comps.active_in(win) {
                comps.tell(win, ShellCommand::TabAction { tab_id, action: action.to_string() });
            }
            json_ok(serde_json::json!({ "ok": true }))
        }

        // The shell fetches a tab's secret to inject into that tab's page scripts.
        // Not a page endpoint: the cross-site gate refuses it for web pages.
        "/api/tab-token" => {
            let id: u64 = query_get(&params, "id").and_then(|v| v.parse().ok()).unwrap_or(0);
            if !comps.tabs.lock().unwrap().iter().any(|t| t.id == id) {
                return json_err("unknown tab");
            }
            json_ok(serde_json::json!({ "token": comps.token_for(id) }))
        }

        "/api/report-load" => {
            let tab_id = query_get(&params, "tab_id").and_then(|v| v.parse().ok()).unwrap_or(0);
            comps.page_loads(tab_id, query_get(&params, "url").unwrap_or(""), query_get(&params, "phase") == Some("start"));
            json_ok(serde_json::json!({ "ok": true }))
        }

        "/api/report-title" => {
            let tab_id: u64 = query_get(&params, "tab_id").and_then(|v| v.parse().ok()).unwrap_or(0);
            if !comps.token_ok(tab_id, query_get(&params, "tok").unwrap_or("")) {
                return Response::text(403, "application/json", r#"{"error":"bad tab token"}"#);
            }
            comps.page_says(tab_id, query_get(&params, "title").unwrap_or(""), query_get(&params, "playing"));
            json_ok(serde_json::json!({ "ok": true }))
        }

        // What the toolbar shows. ?seen=MARK, the mark of what you have: the answer comes when
        // there is something else, or after a while.
        "/api/state" => {
            let seen = query_get(&params, "seen").unwrap_or("");
            let until = std::time::Instant::now() + Duration::from_secs(25);
            let (mark, mut state) = loop {
                let news = *comps.news.0.lock().unwrap();
                let state = comps.toolbar_state(win);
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
            json_ok(state)
        }

        // The tabs of a window, or with ?id=TAB only that one, whatever window it is in.
        "/api/tabs" => {
            let tabs = match query_get(&params, "id") {
                Some(id) => comps.tabs.lock().unwrap().iter().filter(|t| id.parse() == Ok(t.id)).map(TabInfo::shown).collect(),
                None => comps.tabs_in(win),
            };
            json_ok(serde_json::json!({ "tabs": tabs, "win": win }))
        }

        "/api/tabs/new" => {
            let url = query_get(&params, "url").unwrap_or("").to_string();
            // The engine refuses anything else (e.g. "https //x"), so don't make a tab for it.
            if !is_openable_url(&url) && !comps.is_addon_page(&url) && !comps.is_own_page(&url) {
                return json_err("not a web address");
            }
            let tab_id = comps.open_tab(win, url);
            json_ok(serde_json::json!({ "ok": true, "tab_id": tab_id }))
        }

        // The mouse is on the button for a new tab: one is made already.
        "/api/tabs/soon" => {
            let sent = comps.tell(win, ShellCommand::NewTabSoon);
            json_ok(serde_json::json!({ "ok": sent }))
        }

        "/api/tabs/activate" => {
            let id: u64 = query_get(&params, "id").and_then(|v| v.parse().ok()).unwrap_or(0);
            // Activating the split tab swaps panes: the previous active tab
            // takes the right pane so one tab never fills both.
            let mut swap: Option<ShellCommand> = None;
            let there;
            {
                let mut tabs = comps.tabs.lock().unwrap();
                // An unknown id (a tab that just closed, say) would leave no tab active and the window blank.
                let Some(of) = tabs.iter().find(|t| t.id == id).map(|t| t.win) else {
                    drop(tabs);
                    return json_err("no such tab");
                };
                there = of;
                let prev = tabs.iter().find(|t| t.win == of && t.active).map(|t| t.id);
                let mut sp = comps.split_with.lock().unwrap();
                if sp.get(&of) == Some(&id) {
                    let right = prev.filter(|p| *p != id);
                    match right {
                        Some(p) => sp.insert(of, p),
                        None => sp.remove(&of),
                    };
                    swap = Some(ShellCommand::SplitLayout { left: id, right });
                }
                for t in tabs.iter_mut().filter(|t| t.win == of) {
                    t.active = t.id == id;
                    t.split = sp.get(&of) == Some(&t.id);
                }
            }
            comps.show_tab(id);
            if let Some(cmd) = swap {
                comps.tell(there, cmd);
            }
            // (a tab in another window, chosen among the suggestions)
            if there != win {
                comps.tell(there, ShellCommand::WindowFront);
            }
            json_ok(serde_json::json!({ "ok": true }))
        }

        "/api/tabs/close" => {
            let id: u64 = query_get(&params, "id").and_then(|v| v.parse().ok()).unwrap_or(0);
            let activate = comps.close(id, true);
            json_ok(serde_json::json!({ "ok": true, "activate": activate }))
        }

        // Mutes a tab (?on=1), or lets it be heard again (?on=0).
        "/api/tabs/mute" => {
            if !comps.can_mute() {
                return json_err("this version of the web engine can't mute tabs");
            }
            let on = match query_get(&params, "on") {
                Some("0") => false,
                Some("1") => true,
                _ => return json_err("on must be 0 or 1"),
            };
            if !comps.mute(query_get(&params, "id").and_then(|v| v.parse().ok()).unwrap_or(0), on) {
                return json_err("no such tab");
            }
            json_ok(serde_json::json!({ "ok": true, "muted": on }))
        }

        // ?id=TAB goes to window ?win=, to place ?index= there (see `move_tab`).
        "/api/tabs/move" => {
            let num = |k| query_get(&params, k).and_then(|v| v.parse::<u64>().ok());
            // (not to the window used last if the one that is named has just closed)
            if num("win") != Some(win) {
                return json_err("no such window");
            }
            match comps.move_tab(num("id").unwrap_or(0), win, num("index").map_or(usize::MAX, |i| i as usize)) {
                Some(id) => json_ok(serde_json::json!({ "ok": true, "tab_id": id })),
                None => json_err("no such tab"),
            }
        }

        // Add-ons you have.
        "/api/addons" => {
            let list = comps.addons.list.lock().unwrap().clone();
            json_ok(serde_json::json!({ "supported": cfg!(windows) && !is_private(), "addons": list }))
        }

        // Mozilla's catalogue: ?q=words, or without them some well-known ones.
        "/api/addons/search" => {
            let q = clean_text(query_get(&params, "q").unwrap_or(""), 100);
            match if q.is_empty() { addons::store::picks() } else { addons::store::search(&q) } {
                Ok(found) => json_ok(serde_json::json!({ "q": q, "found": found })),
                Err(e) => json_err(&e),
            }
        }

        // Adding one takes two steps. ?id=firefox:name or chrome:letters gets it and says
        // what it is; /add?token= puts it to work once you agreed, /cancel?token= throws it away.
        "/api/addons/prepare" => match comps.addons.prepare(query_get(&params, "id").unwrap_or("")) {
            Ok((token, addon)) => json_ok(serde_json::json!({ "token": token, "addon": addon })),
            Err(e) => json_err(&e),
        },
        "/api/addons/add" => match comps.addons.add(query_get(&params, "token").unwrap_or(""), |op| comps.engine(op)) {
            Ok(addon) => json_ok(serde_json::json!({ "ok": true, "addon": addon })),
            Err(e) => json_err(&e),
        },
        "/api/addons/cancel" => {
            comps.addons.cancel(query_get(&params, "token").unwrap_or(""));
            json_ok(serde_json::json!({ "ok": true }))
        }

        // May it run in private windows? (From the next one on.)
        "/api/addons/private" => match comps.addons.set_private(query_get(&params, "key").unwrap_or(""), query_get(&params, "on") == Some("1")) {
            Ok(()) => json_ok(serde_json::json!({ "ok": true })),
            Err(e) => json_err(&e),
        },

        "/api/addons/set" | "/api/addons/remove" => {
            let key = query_get(&params, "key").unwrap_or("");
            let done = if route == "/api/addons/set" {
                comps.addons.set(key, query_get(&params, "on") == Some("1"), |op| comps.engine(op))
            } else {
                comps.addons.remove(key, |op| comps.engine(op))
            };
            match done {
                Ok(()) => json_ok(serde_json::json!({ "ok": true })),
                Err(e) => json_err(&e),
            }
        }

        // ?key= opens its little window (&right= where), &page=options its settings in a tab.
        "/api/addons/open" => {
            let Some(a) = comps.addons.get(query_get(&params, "key").unwrap_or("")) else { return json_err("no such add-on") };
            let options = query_get(&params, "page") == Some("options") || a.about.popup.is_empty();
            let page = if options { &a.about.options } else { &a.about.popup };
            if page.is_empty() || !a.on {
                return json_err("it has nothing to open");
            }
            let url = format!("chrome-extension://{}/{page}", a.engine_id);
            if options {
                comps.open_tab(win, url);
            } else {
                let right = query_get(&params, "right").and_then(|v| v.parse().ok()).unwrap_or(0);
                comps.tell(win, ShellCommand::AddonWindow { url: Some(url), right });
            }
            json_ok(serde_json::json!({ "ok": true }))
        }

        "/api/addons/icon" => {
            let get = |k| query_get(&params, k).unwrap_or("");
            let picture = comps.addons.icon(get("key")).or_else(|| comps.addons.waiting_icon(get("token")));
            respond_picture(picture)
        }

        // Tabs you can get back: closed ones, and the ones from last time.
        "/api/tabs/closed" => {
            let m = comps.memory.lock().unwrap();
            json_ok(serde_json::json!({ "last": m.last, "last_ts": m.last_ts, "closed": m.closed }))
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
                            return json_ok(serde_json::json!({ "ok": true, "url": t.url }));
                        }
                        t => tabs::Reopen { tabs: t.into_iter().collect(), active: Some(0) },
                    },
                    None if query_get(&params, "all") == Some("1") => m.take_last(),
                    None => m.take_newest(),
                }
            };
            let opened = comps.reopen(win, picked);
            let instead: Option<u64> = query_get(&params, "instead").and_then(|v| v.parse().ok());
            if let Some(old) = instead.filter(|_| opened > 0) {
                let open = comps.tabs.lock().unwrap();
                if let Some(at) = open.iter().position(|t| t.id == old && !t.active && !tabs::is_web_page(&t.url)) {
                    let _ = at;
                    drop(open);
                    comps.close(old, false);
                }
            }
            json_ok(serde_json::json!({ "ok": opened > 0, "opened": opened }))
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
            if !remember && !is_private() { // (what is there is the normal windows')
                comps.memory.lock().unwrap().forget_file();
                HistoryFiles::forget_visits();
                *comps.visits_saved.lock().unwrap() = (u64::MAX, 0); // all of it, once it is on again
            }
            json_ok(serde_json::json!({ "remember": remember, "restore": restore, "error": save_error }))
        }

        // Split view toggle (SearchBrowser parity): ?tab_id=N splits the
        // window with N in the right pane; calling again with the split tab
        // (or any tab already split) returns to single view.
        "/api/tabs/split" => {
            let id: u64 = query_get(&params, "id").and_then(|v| v.parse().ok()).unwrap_or(0);
            let mut result = serde_json::json!({ "ok": false });
            let mut layout: Option<ShellCommand> = None;
            let there = comps.tabs.lock().unwrap().iter().find(|t| t.id == id).map_or(win, |t| t.win);
            {
                let mut tabs = comps.tabs.lock().unwrap();
                let active = tabs.iter().find(|t| t.win == there && t.active).map(|t| t.id);
                let mut sp = comps.split_with.lock().unwrap();
                if tabs.iter().filter(|t| t.win == there).count() >= 2 && tabs.iter().any(|t| t.id == id) {
                    if sp.get(&there) == Some(&id) {
                        sp.remove(&there); // turning split off
                    } else if Some(id) != active {
                        sp.insert(there, id);
                    }
                    let right = sp.get(&there).copied();
                    layout = active.map(|left| ShellCommand::SplitLayout { left, right });
                    result = serde_json::json!({ "ok": true, "split_with": right });
                }
                let right = sp.get(&there).copied();
                tabs.iter_mut().filter(|t| t.win == there).for_each(|t| t.split = right == Some(t.id));
            }
            if let Some(cmd) = layout {
                // A tab that is still asleep has to be loaded before it can be shown.
                let asleep = comps.tabs.lock().unwrap().iter().any(|t| t.id == id && t.asleep && t.split);
                if asleep {
                    comps.show_tab(id);
                }
                comps.tell(there, cmd);
            }
            json_ok(result)
        }

        "/api/tabs/navigate" => {
            let id: u64 = query_get(&params, "id").and_then(|v| v.parse().ok()).unwrap_or(0);
            comps.navigate(id, query_get(&params, "url").unwrap_or(""));
            json_ok(serde_json::json!({ "ok": true }))
        }

        "/api/window/minimize" => {
            comps.tell(win, ShellCommand::WindowMinimize);
            json_ok(serde_json::json!({ "ok": true }))
        }

        "/api/window/maximize" => {
            comps.tell(win, ShellCommand::WindowMaximizeToggle);
            json_ok(serde_json::json!({ "ok": true }))
        }

        "/api/window/close" => {
            comps.tell(win, ShellCommand::WindowClose);
            json_ok(serde_json::json!({ "ok": true }))
        }

        "/api/window/drag" => {
            comps.tell(win, ShellCommand::WindowDrag);
            json_ok(serde_json::json!({ "ok": true }))
        }

        // Chrome webview height in logical px (the extensions shelf grows it).
        // The address bar's suggestions panel opened, changed size (x, y, w, h in CSS px
        // of the chrome page) or closed (h=0).
        "/api/window/overlay" => {
            let n = |k: &str| query_get(&params, k).and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
            let (x, y, w, h) = (n("x").min(8000), n("y").clamp(40, 400), n("w").min(8000), n("h").min(1200));
            let rect = (w > 0 && h > 0).then_some([x, y, w, h]);
            comps.tell(win, ShellCommand::ChromeOverlay { rect });
            let height = comps.windows.lock().unwrap().iter().find(|(w, _)| *w == win).map_or(0, |(_, h)| *h);
            // (how tall the window is, for a panel that may not be taller)
            json_ok(serde_json::json!({ "ok": true, "height": height }))
        }

        // Another window, at ?url= if there is one. &move=TAB takes that tab along, and with
        // &x=&y= it was dropped there: that far (logical px) from the corner of its window is
        // where the new one goes.
        "/api/window/new" => {
            let moved: Option<u64> = query_get(&params, "move").map(|v| v.parse().unwrap_or(0));
            let mut at = None;
            if let Some(id) = moved {
                let from = comps.tabs.lock().unwrap().iter().find(|t| t.id == id).map(|t| t.win);
                let Some(from) = from else { return json_err("no such tab") };
                if comps.tabs_in(from).len() == 1 {
                    return json_err("it has a window of its own");
                }
                let n = |k| query_get(&params, k).and_then(|v| v.parse::<i32>().ok()).map(|n| n.clamp(-30_000, 30_000));
                at = n("x").zip(n("y")).map(|(x, y)| (from, x, y));
                if at.is_some() && comps.mouse_held() {
                    return json_err("the drag was cancelled");
                }
            }
            let mut muted = false;
            let url = match moved {
                Some(id) => {
                    let tab = comps.tabs.lock().unwrap().iter().find(|t| t.id == id).cloned();
                    muted = tab.as_ref().is_some_and(|t| t.muted);
                    tab.map(|t| comps.kept(&t).url)
                }
                None => query_get(&params, "url").filter(|u| is_openable_url(u)).map(str::to_string),
            };
            if is_private() {
                let sent = comps.tell(win, ShellCommand::PrivateWindow { url: url.unwrap_or_default(), tor: tor::port().is_some(), instead: false });
                return json_ok(serde_json::json!({ "ok": sent }));
            }
            let new = comps.open_window(url, at);
            if let Some(tab) = comps.active_in(new).filter(|_| muted) {
                comps.mute(tab, true);
            }
            if let Some(id) = moved {
                comps.close(id, false);
            }
            json_ok(serde_json::json!({ "ok": true, "win": new }))
        }

        // WolfLite was started once more. (That uses the channel, see `told`; an older version this.)
        "/api/window/start" => json_ok(comps.started_again(win, query_get(&params, "url"), query_get(&params, "private") == Some("1"))),

        // Another window that keeps nothing (?url= opens there).
        "/api/window/private" => {
            let url = query_get(&params, "url").filter(|u| is_openable_url(u)).unwrap_or("").to_string();
            // From a window that goes through Tor, the next one does so too.
            let tor = query_get(&params, "tor").map_or(tor::port().is_some(), |t| t == "1");
            // A window in which something else is open stays.
            let instead = is_private() && query_get(&params, "instead").is_some() && comps.tabs.lock().unwrap().len() == 1;
            let sent = comps.tell(win, ShellCommand::PrivateWindow { url, tor, instead });
            json_ok(serde_json::json!({ "ok": sent, "instead": instead }))
        }

        // Hiding your address: how it stands, and getting what it needs (see tor.rs).
        "/api/tor" => json_ok(tor::state()),
        "/api/tor/get" => {
            tor::fetch();
            json_ok(tor::state())
        }
        "/api/tor/start" => {
            if let Some(tx) = &comps.shell_tx {
                let _ = tx.send(ShellCommand::StartTor);
            }
            json_ok(serde_json::json!({ "ok": true }))
        }

        "/api/window/chrome" => {
            let h: u32 = query_get(&params, "h").and_then(|v| v.parse().ok()).unwrap_or(84).clamp(40, 400);
            comps.tell(win, ShellCommand::ChromeHeight { height: h });
            json_ok(serde_json::json!({ "ok": true, "h": h }))
        }

        "/api/bookmarks" => {
            let (on, last) = (comps.marks_bar(), comps.settings.lock().unwrap().marks_in);
            let bs = comps.bookmarks.lock().unwrap();
            json_ok(serde_json::json!({ "bookmarks": bs.tree(), "bar": on, "last_in": last }))
        }
        // The folder a bookmark was put in just now: ?in=FOLDER
        "/api/bookmarks/last" => {
            comps.remember(|st| st.marks_in = query_get(&params, "in").and_then(|v| v.parse().ok()).unwrap_or(0));
            json_ok(serde_json::json!({ "ok": true }))
        }

        // add ?url=&title=&in=FOLDER&before=ID (0: last; without it: first), folder ?title=&in=, edit ?id=&title=&url=,
        // move ?id=&in=&before=ID (0: last), remove ?id=
        "/api/bookmarks/add" | "/api/bookmarks/folder" | "/api/bookmarks/edit" | "/api/bookmarks/move" | "/api/bookmarks/remove" => {
            use wl_channel::Change;
            let text = |k| query_get(&params, k);
            let num = |k| text(k).map(|v| v.parse::<u64>().unwrap_or(0));
            let change = wl_channel::Bookmark {
                change: match route.rsplit('/').next() {
                    Some("add") => Change::Add,
                    Some("folder") => Change::Folder,
                    Some("edit") => Change::Edit,
                    Some("move") => Change::Move,
                    _ => Change::Remove,
                },
                id: num("id"),
                title: text("title").map(str::to_string),
                url: text("url").map(str::to_string),
                folder: num("in"),
                before: num("before"),
            };
            // A bookmark is something to keep, from a private window too: the window it was
            // opened from makes the change. If that one is closed, it is made here.
            if is_private() {
                if let Some(answer) = ask_opener(&change, &req.path) {
                    comps.bookmarks.lock().unwrap().reload();
                    return json_ok(answer);
                }
            }
            json_ok(comps.change_bookmark(&change))
        }

        // The bookmarks bar under the toolbar: ?on=0|1
        "/api/bookmarks/bar" => {
            let saved = {
                let mut st = comps.settings.lock().unwrap();
                st.bookmarks_bar = Some(query_get(&params, "on") == Some("1"));
                st.save()
            };
            match saved {
                Ok(()) => json_ok(serde_json::json!({ "ok": true })),
                Err(e) => json_err(&format!("could not save settings: {e}")),
            }
        }

        "/api/bookmarks/check" => {
            let bs = comps.bookmarks.lock().unwrap();
            let it = bs.of(query_get(&params, "url").unwrap_or(""));
            json_ok(serde_json::json!({ "bookmarked": it.is_some(), "id": it.map(|b| b.0.id), "title": it.map(|b| &b.0.title), "in": it.map(|b| b.1) }))
        }

        "/api/sb/decision" => {
            let tab_id: u64 = query_get(&params, "tab_id").and_then(|v| v.parse().ok()).unwrap_or(0);
            if !comps.token_ok(tab_id, query_get(&params, "tok").unwrap_or("")) || !req.origin.as_deref().is_some_and(sb_origin_ok) {
                return Response::text(403, "application/json", r#"{"error":"not allowed"}"#);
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
                    json_ok(serde_json::json!({ "action": "none", "reason": if fetching { "fetching" } else { "not cached" } }),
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
                    json_ok(action)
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
            let tor = tor::port().is_some();
            let st = comps.settings.lock().unwrap();
            let web = st.search_suggestions && search::engine(&st, tor).predicts() && suggest::web::should_ask(q);
            json_ok(serde_json::json!({ "q": q, "autofill": local.autofill, "tabs": local.tabs, "pages": local.pages, "web": web, "engine": search::shown(&st, tor) }))
        }

        // Search predictions from your search engine, only while that setting is on.
        "/api/suggest/web" => {
            let q = query_get(&params, "q").unwrap_or("").to_string();
            let (on, engine) = {
                let st = comps.settings.lock().unwrap();
                (st.search_suggestions, search::engine(&st, tor::port().is_some()))
            };
            let items = if on { suggest::web::suggestions(engine, &q) } else { Vec::new() };
            json_ok(serde_json::json!({ "q": q, "items": items }))
        }

        // The address that searches for ?q= with your search engine. With &id= the tab goes there.
        "/api/search" => {
            let q = query_get(&params, "q").unwrap_or("").trim();
            if q.is_empty() {
                return json_err("nothing to search for");
            }
            let url = search::address(&comps.settings.lock().unwrap(), tor::port().is_some(), q);
            let Some(id) = query_get(&params, "id") else { return json_ok(serde_json::json!({ "url": url })) };
            if !id.parse().is_ok_and(|id| comps.navigate(id, &url)) {
                return json_err("no such tab");
            }
            json_ok(serde_json::json!({ "ok": true, "url": url }))
        }

        // The search engine: GET state, /set?engine=NAME[&custom=ADDRESS] to change.
        "/api/search/setting" | "/api/search/setting/set" => {
            let set = (route == "/api/search/setting/set").then(|| (query_get(&params, "engine"), query_get(&params, "custom")));
            json_ok(comps.search_setting(tor::port().is_some(), set))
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
            json_ok(serde_json::json!({ "on": on, "error": save_error }))
        }

        // Pop-up ads and forced redirects: GET state, /set?on=0|1 or ?remove=SITE to change.
        "/api/popups" | "/api/popups/set" => {
            let (on, gone) = (query_get(&params, "on"), query_get(&params, "remove"));
            let done = if route == "/api/popups/set" {
                comps.change_settings(|st| {
                    st.block_popups = on.map_or(st.block_popups, |v| v == "1");
                    st.popup_sites.retain(|s| Some(s.as_str()) != gone);
                })
            } else {
                Ok(())
            };
            let st = comps.settings.lock().unwrap();
            json_ok(serde_json::json!({ "on": st.block_popups, "sites": st.popup_sites, "error": done.err() }))
        }

        // About what was blocked on the page in front: open it after all, or let the site do
        // that from now on.
        "/api/popups/open" | "/api/popups/allow" => {
            let front = comps.active_in(win).unwrap_or(0);
            let Some(b) = comps.blocked.lock().unwrap().remove(&front) else { return json_err("nothing was blocked here") };
            if route == "/api/popups/allow" {
                let done = comps.change_settings(|st| if !st.popup_sites.contains(&b.site) { st.popup_sites.push(b.site) });
                return match done {
                    Ok(()) => json_ok(serde_json::json!({ "ok": true })),
                    Err(e) => json_err(&e),
                };
            }
            if !is_openable_url(&b.url) {
                return json_err("not a web address");
            }
            if b.redirect {
                let shown = comps.tabs.lock().unwrap().iter().find(|t| t.id == front).map(|t| t.url.clone()).unwrap_or_default();
                let url = comps.aim(front, &b.url, &shown);
                comps.tell(win, ShellCommand::NavigateTab { tab_id: front, url });
            } else {
                comps.open_tab(win, b.url);
            }
            json_ok(serde_json::json!({ "ok": true }))
        }

        // HTTPS first (https_first.rs): GET state, /set?on=0|1 to change.
        "/api/https-first" | "/api/https-first/set" => {
            let on = query_get(&params, "on").filter(|_| route == "/api/https-first/set");
            let done = on.map_or(Ok(()), |v| comps.change_settings(|st| st.https_first = v == "1"));
            let on = comps.settings.lock().unwrap().https_first;
            json_ok(serde_json::json!({ "on": on, "tor": tor::port().is_some(), "error": done.err() }))
        }

        // The page that warns, ?n=ID: what it says ...
        "/api/https-first/page" => match comps.https.lock().unwrap().warning(query_get(&params, "n").unwrap_or("")) {
            Some(w) => json_ok(serde_json::json!({ "url": w.url, "host": w.host, "why": w.why.name(), "private": is_private() })),
            None => json_err("no such warning"),
        },
        // ... and its two buttons.
        "/api/https-first/continue" => match comps.https.lock().unwrap().go_on(query_get(&params, "n").unwrap_or("")) {
            Some(url) => json_ok(serde_json::json!({ "ok": true, "url": url })),
            None => json_err("no such warning"),
        },
        "/api/https-first/back" => {
            let n = query_get(&params, "n").unwrap_or("");
            let shows = |url: &str| url.split_once("/insecure?n=").is_some_and(|(before, id)| !n.is_empty() && id == n && before == comps.start_url.trim_end_matches("/start"));
            let tab = comps.tabs.lock().unwrap().iter().find(|t| shows(&t.url)).map(|t| (t.win, t.id));
            let Some((win, tab_id)) = tab else { return json_err("no tab shows it") };
            json_ok(serde_json::json!({ "ok": comps.tell(win, ShellCommand::TabAction { tab_id, action: "back-or-start".into() }) }))
        }

        "/api/settings" => {
            // GET → current settings; POST → merge JSON body, persist, apply live.
            if req.body.trim().is_empty() {
                let s = comps.settings.lock().unwrap().clone();
                return json_ok(serde_json::to_value(&s).unwrap());
            }
            let incoming: Settings = match serde_json::from_str(&req.body) {
                Ok(s) => s,
                Err(e) => return json_err(&format!("bad settings json: {e}")),
            };
            // Apply SB categories live.
            let enabled: std::collections::HashSet<wl_sponsorblock::Category> = incoming
                .sb_skip_categories
                .iter()
                .map(|s| wl_sponsorblock::Category::parse(s))
                .collect();
            *comps.sb.config.lock().unwrap() = SkipConfig { enabled };
            // Only these two are on the form; the rest have requests of their own.
            let mut cur = comps.settings.lock().unwrap();
            let exceptions = incoming.exceptions.iter().map(|e| blocking::host(e.trim())).filter(|e| !e.is_empty()).collect();
            let new = Settings { exceptions, sb_skip_categories: incoming.sb_skip_categories, ..cur.clone() };
            return match new.save() {
                Ok(()) => {
                    let others = new.exceptions != cur.exceptions;
                    *cur = new;
                    if let (true, Some(tx)) = (others, &comps.shell_tx) {
                        let _ = tx.send(ShellCommand::Unblocked);
                    }
                    json_ok(serde_json::json!({ "ok": true }))
                }
                Err(e) => json_err(&format!("could not save settings: {e}")),
            };
        }

        // YouTube options. Read by youtube.js on YouTube pages (only YouTube's own
        // origin, WolfLite's pages and the shell may read them) and by Settings.
        "/api/youtube" => {
            let allowed = match req.origin.as_deref() {
                None => true,
                Some(o) => is_local_origin(o) || sb_origin_ok(o),
            };
            if !allowed {
                return Response::text(403, "application/json", r#"{"error":"not allowed"}"#);
            }
            let yt = comps.settings.lock().unwrap().youtube.clone();
            json_ok(serde_json::to_value(&yt).unwrap())
        }
        // Change YouTube options (Settings page only: not a page-facing endpoint).
        // POST a JSON object with any subset of the fields; the rest are kept.
        "/api/youtube/set" => {
            let patch: serde_json::Value = match serde_json::from_str(&req.body) {
                Ok(v @ serde_json::Value::Object(_)) => v,
                _ => return json_err("expected a JSON object"),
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
                    Err(e) => return json_err(&format!("bad value: {e}")),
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
            json_ok(v)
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
            json_ok(serde_json::json!({ "on": on, "supported": cfg!(windows), "error": save_error }))
        }

        // SmartScreen (Windows): GET state, /set?on=0|1 to change. It holds from the next start.
        "/api/smartscreen" | "/api/smartscreen/set" => {
            let mut save_error: Option<String> = None;
            let mut st = comps.settings.lock().unwrap();
            if route == "/api/smartscreen/set" {
                if is_private() {
                    return json_err("this is chosen in a normal window");
                }
                if !(cfg!(windows) || cfg!(test)) {
                    return json_err("only WolfLite for Windows has this");
                }
                if let Some(v) = query_get(&params, "on") {
                    let previous = std::mem::replace(&mut st.smartscreen, v == "1");
                    if let Err(e) = st.save() {
                        st.smartscreen = previous;
                        save_error = Some(format!("could not save settings: {e}"));
                    }
                }
            }
            let mut state = reputation::state(st.smartscreen, reputation::runs(), cfg!(windows), is_private(), tor::port().is_some());
            state["error"] = save_error.into();
            json_ok(state)
        }

        // Closes WolfLite and starts it again, with its tabs.
        "/api/restart" => {
            let Some(tx) = comps.shell_tx.clone() else { return json_err("only the desktop app can restart") };
            if is_private() {
                return json_err("only a normal window can restart WolfLite");
            }
            restart(comps, tx, || {
                let exe = wl_update::running_binary().map_err(|e| e.to_string())?;
                wl_update::spawn_detached(&exe, &["--after-update"]).map_err(|e| e.to_string())
            })
        }

        // Page dimming: GET state, or ?on=0|1, ?strength=5..40 and/or ?media=0|1 to change.
        // Light, dark or like the system: /set?to=system|light|dark
        "/api/theme" | "/api/theme/set" => {
            let mut save_error: Option<String> = None;
            let mut st = comps.settings.lock().unwrap();
            if route == "/api/theme/set" {
                let Some(theme) = query_get(&params, "to").and_then(Theme::named) else {
                    drop(st);
                    return json_err("to must be system, light or dark");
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
            json_ok(serde_json::json!({ "theme": theme, "error": save_error }))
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
            json_ok(state)
        }

        // How big each site is shown. /step changes that of the page in front (by=1, -1, or 0
        // for 100%), /forget that of the site it names.
        "/api/zoom" | "/api/zoom/step" | "/api/zoom/forget" => {
            match (route, query_get(&params, "by")) {
                ("/api/zoom/step", Some("1")) => drop(comps.zoom_step(&comps.front_url(win), 1)),
                ("/api/zoom/step", Some("-1")) => drop(comps.zoom_step(&comps.front_url(win), -1)),
                ("/api/zoom/step", Some("0")) => drop(comps.zoom_step(&comps.front_url(win), 0)),
                ("/api/zoom/step", _) => return json_err("by must be 1, -1 or 0"),
                ("/api/zoom/forget", _) => comps.zoom_set(query_get(&params, "site").unwrap_or(""), 100),
                _ => {}
            }
            let sites = comps.zoom.lock().unwrap().kept();
            json_ok(serde_json::json!({ "sites": sites, "here": comps.zoom_for(&comps.front_url(win)), "own": own::BASE, "private": is_private() }))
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
                    return json_err("updates are applied by the desktop app");
                };
                let upd = {
                    let mut st = comps.update.lock().unwrap();
                    if st.busy {
                        return json_err("an update is already in progress");
                    }
                    if comps.restarting.load(std::sync::atomic::Ordering::Relaxed) {
                        return json_err("WolfLite is restarting already");
                    }
                    let u = st.available.clone();
                    st.busy = u.is_some();
                    st.progress = 0;
                    u
                };
                let Some(u) = upd else { return json_err("no update available") };
                return match apply_update(&u, |p| comps.update.lock().unwrap().progress = p) {
                    Ok(()) => {
                        comps.restarting.store(true, std::sync::atomic::Ordering::Relaxed);
                        // (whoever asked hears of it before WolfLite is gone)
                        json_ok(serde_json::json!({ "ok": true, "restarting": true })).then(move || drop(tx.send(ShellCommand::Quit)))
                    }
                    Err(e) => {
                        comps.update.lock().unwrap().busy = false;
                        comps.update.lock().unwrap().error = Some(e.clone());
                        json_err(&e)
                    }
                };
            }
            let mut state = comps.update_state();
            if let (true, Some(e)) = (state["error"].is_null(), update_save_error) {
                state["error"] = e.into();
            }
            json_ok(state)
        }

        // The pop-up about this version is put away: ?version=V, for a day or ?until= (Unix seconds)
        "/api/update/later" => {
            let version = clean_text(query_get(&params, "version").unwrap_or(""), 40);
            if version.is_empty() {
                return json_err("which version?");
            }
            let most = now_secs() + 86_400;
            let until = query_get(&params, "until").and_then(|v| v.parse().ok()).unwrap_or(most).min(most);
            comps.remember(|st| st.update_later = Some(UpdateLater { version, until }));
            json_ok(comps.update_state()) // (and other windows hear of it: see `News`)
        }

        "/api/history" => {
            let limit: usize = query_get(&params, "limit")
                .and_then(|v| v.parse().ok())
                .unwrap_or(100);
            let history = comps.history.lock().unwrap();
            let items: Vec<_> = history.iter().take(limit.min(2_000)).cloned().collect();
            json_ok(serde_json::json!({ "items": items, "total": history.len() }),
            )
        }

        // Find other browsers on this machine (read-only, local).
        "/api/import/scan" => {
            let sources = wl_import::scan();
            json_ok(serde_json::json!({ "sources": sources }))
        }

        // ?id=chrome&profile=Default&bookmarks=1&history=1
        "/api/import/run" => {
            let id = query_get(&params, "id").unwrap_or("").to_string();
            let profile = query_get(&params, "profile").unwrap_or("").to_string();
            let want_b = query_get(&params, "bookmarks").map(|v| v == "1").unwrap_or(false);
            let want_h = query_get(&params, "history").map(|v| v == "1").unwrap_or(false);
            let data = match wl_import::load(&id, &profile, want_b, want_h, 5_000) {
                Ok(d) => d,
                Err(e) => return json_err(&e),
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
                if let Err(e) = serde_json::to_vec(&snapshot).map_err(Into::into).and_then(|v| write_atomic(&HistoryFiles::imported(), &v)) {
                    save_errors.push(format!("could not save history: {e}"));
                }
            }
            if !save_errors.is_empty() {
                return json_err(&save_errors.join("; "));
            }
            json_ok(serde_json::json!({
                "ok": true,
                "bookmarks_seen": b_seen, "bookmarks_added": b_added,
                "history_seen": data.history.len(), "history_added": h_added,
            }))
        }

        "/api/history/clear" => {
            comps.history.lock().unwrap().clear();
            comps.watched.lock().unwrap().clear();
            HistoryFiles::forget();
            comps.memory.lock().unwrap().clear();
            comps.save_tabs(true);
            json_ok(serde_json::json!({ "ok": true }))
        }

        // Cookies and what else websites have stored: /set?on_close=0|1, /clear (takes a moment)
        "/api/site-data" | "/api/site-data/set" | "/api/site-data/clear" => {
            let why = if is_private() {
                Some("A private window keeps none of this once it is closed, so there is nothing to clear here.")
            } else if comps.shell_tx.is_none() {
                Some("This works in the WolfLite app only.")
            } else {
                None
            };
            if let (Some(why), false) = (why, route == "/api/site-data") {
                return json_err(why);
            }
            if route == "/api/site-data/clear" {
                return match comps.clear_site_data() {
                    Ok(()) => {
                        *comps.clear_failed.lock().unwrap() = None;
                        json_ok(serde_json::json!({ "ok": true }))
                    }
                    Err(e) => json_err(&e),
                };
            }
            let on = query_get(&params, "on_close").filter(|_| route == "/api/site-data/set");
            let error = on.and_then(|v| comps.change_settings(|st| st.clear_on_close = v == "1").err());
            let on_close = why.is_none() && comps.settings.lock().unwrap().clear_on_close;
            let failed = comps.clear_failed.lock().unwrap().clone();
            json_ok(serde_json::json!({ "supported": why.is_none(), "why": why, "on_close": on_close, "failed": failed, "popups_stay": cfg!(windows), "error": error }))
        }

        "/api/stats" => {
            let sb_cache = comps.sb.cache.lock().unwrap().len();
            let history = comps.history.lock().unwrap().len();
            let exceptions = comps.settings.lock().unwrap().exceptions.len();
            json_ok(serde_json::json!({
                    "networks": blocking::networks().count(),
                    "version": APP_VERSION,
                    "sb_cache_prefixes": sb_cache,
                    "history_entries": history,
                    "exceptions": exceptions,
                }),
            )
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
            json_ok(serde_json::json!({ "recents": items }))
        }

        // Videos you watched, newest first (start page, app pages only).
        "/api/watching" => {
            let list = comps.watched.lock().unwrap().clone();
            json_ok(serde_json::json!({ "videos": list }))
        }

        _ => Response::text(404, "text/plain", "not found"),
    }
}

/// Server handle: the port everything is served on, and what the shell asks it directly.
#[derive(Clone)]
pub struct ServerHandle {
    pub port: u16,
    /// Window, id and address of the tab in front of each window at the start.
    first: Vec<(u64, u64, String)>,
    comps: Arc<Components>,
}

impl ServerHandle {
    /// Answers a request without the port. This waits for the answer, which can take 25 s
    /// (/api/state): on the thread that runs the window, use [`Self::answer_later`].
    pub fn answer(&self, req: &Request) -> Response {
        answer(req, &self.comps)
    }

    /// The same without waiting: `reply` gets the answer on a thread of its own.
    pub fn answer_later(&self, req: Request, reply: impl FnOnce(Response) + Send + 'static) {
        let comps = Arc::clone(&self.comps);
        std::thread::spawn(move || reply(answer(&req, &comps)));
    }

    /// What another WolfLite process asks for over the channel (see wl-channel).
    pub fn told(&self, command: wl_channel::Command) -> Result<serde_json::Value, String> {
        // What opens in a WolfLite that is about to end is lost. Who asked is told nothing until
        // that has happened, and then runs itself.
        if let (wl_channel::Command::Open { .. }, Some(tx)) = (&command, &self.comps.shell_tx) {
            let (reply, staying) = mpsc::channel();
            let _ = tx.send(ShellCommand::Staying { reply });
            if let Err(e) = staying.recv_timeout(Duration::from_secs(8)) {
                if e == mpsc::RecvTimeoutError::Disconnected {
                    std::thread::sleep(Duration::from_secs(8));
                }
                return Err("the window does not answer".into());
            }
        }
        self.told_as(is_private(), command)
    }
    fn told_as(&self, private: bool, command: wl_channel::Command) -> Result<serde_json::Value, String> {
        use wl_channel::Command as C;
        let win = self.comps.window_of(&[]);
        let answer = match command {
            C::Ping => serde_json::json!({ "wolflite": APP_VERSION, "private": private }),
            C::Open { url, private: p } if !private => self.comps.started_again(win, url.as_deref(), p),
            C::Bookmark(b) if !private => self.comps.change_bookmark(&b),
            // (only a private window is ever replaced)
            C::CloseReplaced if private => serde_json::json!({ "ok": self.comps.tell(win, ShellCommand::WindowClose) }),
            _ => return Err("not this window".into()),
        };
        self.comps.touch();
        Ok(answer)
    }

    /// For each window to start with, the tab to show first: its id, address and secret. A tab that was opened since the
    /// server started (requests are answered before the window is there) is not it: the
    /// window is told about that one separately, and would load it twice.
    pub fn first_tabs(&self) -> Vec<(u64, u64, String, String)> {
        self.first.iter().map(|(win, id, url)| (*win, *id, self.comps.aim(*id, url, ""), self.comps.token_for(*id))).collect()
    }

    /// You are using this window now.
    pub fn in_front(&self, win: u64) {
        self.comps.front.store(win, std::sync::atomic::Ordering::Relaxed);
    }
    pub fn window_height(&self, win: u64, height: u32) {
        self.comps.windows.lock().unwrap().iter_mut().filter(|(w, _)| *w == win).for_each(|(_, h)| *h = height);
    }
    pub fn window_closed(&self, win: u64) {
        self.comps.window_closed(win);
    }

    /// The add-ons the engine should have: its id for each, its folder, and whether it is on.
    pub fn addons(&self) -> Vec<(String, std::path::PathBuf, bool, bool)> {
        let a = &self.comps.addons;
        a.list.lock().unwrap().iter().map(|x| (x.engine_id.clone(), a.dir(&x.key), x.on, x.stale())).collect()
    }

    /// This private window can't have any: another one is open that was started without.
    pub fn no_addons(&self) {
        self.comps.addons.list.lock().unwrap().clear();
    }

    /// For when the engine gives an add-on another id than it had.
    pub fn addon_renamer(&self) -> impl Fn(&str, &str) + Clone + 'static {
        let c = Arc::clone(&self.comps);
        move |old, new| c.addons.renamed(old, new)
    }

    /// The first tab shows this page instead (before there is a window).
    pub fn open_first(&mut self, url: &str) {
        if !is_openable_url(url) {
        } else if self.first[0].2 != self.comps.start_url {
            self.comps.open_tab(self.first[0].0, url.to_string()); // the tabs from last time stay
        } else {
            let first = &mut self.first[0];
            first.2 = url.to_string();
            self.comps.tabs.lock().unwrap().iter_mut().filter(|t| t.id == first.1).for_each(|t| t.url = url.to_string());
        }
    }

    /// The id and secret of a tab that is to be made before it is asked for ...
    pub fn name_a_tab(&self) -> (u64, String) {
        let id = self.comps.new_tab_id();
        (id, self.comps.token_for(id))
    }
    /// ... and is there now: it will be the next new tab.
    pub fn tab_is_ready(&self, win: u64, id: u64) {
        self.comps.ready_tab.lock().unwrap().insert(win, id);
    }
    /// May it go again? Not if it was opened in the meantime.
    pub fn tab_not_needed(&self, win: u64, id: u64) -> bool {
        let free = self.comps.ready_tab.lock().unwrap().remove(&win).is_some();
        if free {
            self.comps.tab_tokens.lock().unwrap().remove(&id);
        }
        free
    }

    /// What the shell sees happen in a tab, told directly rather than by a request.
    pub fn page_loads(&self, tab_id: u64, url: &str, started: bool) {
        self.comps.page_loads(tab_id, url, started);
        self.comps.touch();
    }
    pub fn page_title(&self, tab_id: u64, title: &str) {
        self.comps.page_says(tab_id, title, None);
        self.comps.touch();
    }
    /// Does the tab play sound?
    pub fn tab_plays(&self, tab_id: u64, on: bool) {
        self.comps.sounds(tab_id, on);
    }
    /// This engine can't mute a tab: the toolbar doesn't offer it.
    pub fn no_mute(&self) {
        self.comps.no_mute.store(true, std::sync::atomic::Ordering::Relaxed);
        self.comps.touch();
    }
    /// A link that opens a new window.
    /// (The shell only passes on one to WolfLite's own pages if it is in one of them.)
    pub fn open_in_new_tab(&self, win: u64, url: String) {
        if is_openable_url(&url) || self.comps.is_addon_page(&url) || self.comps.is_own_page(&url) {
            self.comps.open_tab(win, url);
            self.comps.touch();
        }
    }

    // HTTPS first: what https_first.rs has for the shell.

    /// Is this address to be tried with https first?
    pub fn secure_must(&self, url: &str) -> bool {
        url.get(..5).is_some_and(|s| s.eq_ignore_ascii_case("http:")) && {
            let on = self.comps.https_first();
            self.comps.https.lock().unwrap().must(on, url)
        }
    }
    /// The same for a small window of a website, which must not find out where you continued to.
    pub fn secure_could(&self, url: &str) -> bool {
        let on = self.comps.https_first();
        self.comps.https.lock().unwrap().could(on, url)
    }
    pub fn secure_met(&self, tab_id: u64, url: &str, redirected: bool, clicked: bool) -> https_first::Next {
        let on = self.comps.https_first();
        let shown = self.tab_address(tab_id).unwrap_or_default();
        self.secure(|h| h.met(on, tab_id, url, redirected, clicked, &shown, std::time::Instant::now()))
    }
    pub fn secure_started(&self, tab_id: u64, going: &[&str]) -> Option<u64> {
        self.secure(|h| h.started(tab_id, going))
    }
    pub fn secure_answered(&self, tab_id: u64, led_on: bool) {
        self.secure(|h| h.answered(tab_id, led_on));
    }
    pub fn secure_arrived(&self, tab_id: u64, url: &str) {
        self.secure(|h| h.arrived(tab_id, url));
    }
    pub fn secure_over(&self, tab_id: u64) {
        self.secure(|h| h.over(tab_id));
    }
    pub fn secure_failed(&self, tab_id: u64, why: https_first::Why) -> Option<(String, u64)> {
        self.secure(|h| h.failed(tab_id, why))
    }
    pub fn secure_late(&self, tab_id: u64, n: u64) -> Option<(String, u64)> {
        self.secure(|h| h.late(tab_id, n))
    }
    pub fn secure_again(&self, tab_id: u64, url: &str) -> Option<(String, u64)> {
        self.comps.https.lock().unwrap().again(tab_id, url)
    }
    pub fn secure_current(&self, tab_id: u64, n: u64) -> bool {
        self.comps.https.lock().unwrap().current(tab_id, n)
    }
    /// Is this address only what was tried, with no page from it?
    pub fn secure_pending(&self, tab_id: u64, url: &str) -> bool {
        self.comps.https.lock().unwrap().bar(tab_id, url).is_some()
    }
    fn secure<T>(&self, f: impl FnOnce(&mut https_first::HttpsFirst) -> T) -> T {
        let r = f(&mut self.comps.https.lock().unwrap());
        self.comps.touch();
        r
    }
    /// The address that the toolbar shows for a tab.
    pub fn tab_address(&self, tab_id: u64) -> Option<String> {
        self.comps.tabs.lock().unwrap().iter().find(|t| t.id == tab_id).map(|t| t.url.clone())
    }
    /// Was the site that this warning is about on its way back to http? (Then its page is still
    /// there, and not an error page of the engine's.)
    pub fn secure_led_back(&self, id: &str) -> bool {
        self.comps.https.lock().unwrap().warning(id).is_some_and(|w| w.why == https_first::Why::Back)
    }
    pub fn start_address(&self) -> &str {
        &self.comps.start_url
    }
    /// The page that shows this warning ...
    pub fn warning_address(&self, id: &str) -> String {
        format!("{}insecure?n={id}", self.comps.start_url.trim_end_matches("start"))
    }
    /// ... and is this one of them?
    pub fn is_warning(&self, url: &str) -> bool {
        url.starts_with(&self.warning_address("")) && self.comps.https.lock().unwrap().warning_at(url).is_some()
    }

    /// Are pop-up ads blocked, and is this page one of a site that may do as it likes?
    pub fn popup_rules(&self, page: &str) -> (bool, bool) {
        let st = self.comps.settings.lock().unwrap();
        (st.block_popups, popups::is_on(&st.popup_sites, page) || popups::is_on(&st.exceptions, page))
    }
    /// The page in this tab wanted to open `url`, or (`redirect`) to go there, and may not.
    pub fn popup_blocked(&self, tab_id: u64, page: &str, url: &str, redirect: bool) {
        static PAGES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        {
            let mut all = self.comps.blocked.lock().unwrap();
            let site = popups::site(page);
            if all.get(&tab_id).is_some_and(|b| b.past) {
                all.remove(&tab_id);
            }
            let b = all.entry(tab_id).or_insert_with(|| popups::Blocked {
                site: site.clone(),
                url: String::new(),
                redirect,
                count: 0,
                page: PAGES.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                past: false,
            });
            (b.site, b.url, b.redirect, b.count) = (site, url.to_string(), redirect, b.count + 1);
        }
        self.comps.touch();
    }
    /// Another page is in this tab: what was blocked on the one before is past. `with_it`: the
    /// click that was used for an ad brought you here as well, so you haven't seen that yet.
    pub fn popup_page(&self, tab_id: u64, with_it: bool) {
        let mut all = self.comps.blocked.lock().unwrap();
        match all.get_mut(&tab_id) {
            Some(b) if with_it && !b.past => b.past = true,
            _ => drop(all.remove(&tab_id)),
        }
    }
    pub fn close_tab(&self, tab_id: u64) {
        self.comps.close(tab_id, true);
        self.comps.touch();
    }
    /// How much pages are dimmed, in percent, and whether pictures are too.
    pub fn dimming(&self) -> (u8, bool) {
        let st = self.comps.settings.lock().unwrap();
        (if st.dim_on { st.dim_strength } else { 0 }, st.dim_media)
    }

    /// What the size of the page at `url` is kept under, how big it is shown (in percent), and
    /// changing that by a step (see zoom.rs).
    pub fn zoom_site(&self, url: &str) -> String {
        self.comps.zoom_site(url)
    }
    pub fn zoom_for(&self, url: &str) -> u16 {
        self.comps.zoom_for(url)
    }
    pub fn zoom_step(&self, url: &str, by: i8) -> u16 {
        self.comps.zoom_step(url, by)
    }

    /// Should this request be stopped? `page` is the one in the tab that makes it;
    /// `behind_the_scenes`: a script of the page makes it (see blocking.rs).
    pub fn blocker(&self) -> impl Fn(&str, &str, bool) -> bool + Clone + 'static {
        let c = Arc::clone(&self.comps);
        move |url, page, behind_the_scenes| blocking::stops(url, page, behind_the_scenes) && !c.blocking_disabled_for(page)
    }

    /// The sites on which nothing is blocked.
    pub fn unblocked_sites(&self) -> Vec<String> {
        self.comps.settings.lock().unwrap().exceptions.clone()
    }

    /// Does the toolbar start with the bookmarks bar under it?
    pub fn marks_bar(&self) -> bool {
        self.comps.marks_bar()
    }

    /// Is what websites have stored to be cleared when WolfLite closes?
    pub fn clears_on_close(&self) -> bool {
        !is_private() && self.comps.settings.lock().unwrap().clear_on_close
    }
    /// It wasn't then, nor could it be now.
    pub fn clearing_at_start_failed(&self, why: String) {
        *self.comps.clear_failed.lock().unwrap() = Some(why);
    }

    /// WolfLite is closing: write down what is open.
    pub fn closing(&self) {
        self.comps.save_tabs(true);
        self.comps.save_visits(true);
        self.comps.save_zoom(true);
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
    serve(TcpListener::bind(("127.0.0.1", port))?, shell_tx, after_update)
}

/// The same on a port that the shell has taken already.
pub fn serve(listener: TcpListener, shell_tx: Option<Sender<ShellCommand>>, after_update: bool) -> std::io::Result<ServerHandle> {
    let port = listener.local_addr()?.port();
    let handle = ServerHandle::new(port, &format!("http://127.0.0.1:{port}/start"), shell_tx, after_update);
    handle.listen(listener);
    Ok(handle)
}

/// Without a port: the shell answers what WolfLite's own pages ask for (see [`own`]).
pub fn in_process(shell_tx: Option<Sender<ShellCommand>>, after_update: bool) -> ServerHandle {
    ServerHandle::new(0, &format!("{}/start", own::BASE), shell_tx, after_update)
}

impl ServerHandle {
    fn new(port: u16, start_url: &str, shell_tx: Option<Sender<ShellCommand>>, after_update: bool) -> Self {
        let comps = Components::with_shell(shell_tx, start_url, after_update);
        let first = {
            let tabs = comps.tabs.lock().unwrap();
            tabs.iter().filter(|t| t.active).map(|t| (t.win, t.id, t.url.clone())).collect()
        };
        ServerHandle { port, first, comps }
    }

    /// Answers requests on this port, by the rules for [`Via::Port`].
    pub fn listen(&self, listener: TcpListener) {
        let comps = Arc::clone(&self.comps);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let comps = Arc::clone(&comps);
                std::thread::spawn(move || handle_client(stream, &comps));
            }
        });
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{Read, Write};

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
        let _ = std::fs::remove_file(d.join("bookmarks.json")); // (another test's)
        bookmarks::Bookmarks::load(Vec::new()).add("t", "https://a.test", 0).unwrap();
        assert_eq!(bookmarks::Bookmarks::load(Vec::new()).tree().len(), 1);
        assert!(d.join("bookmarks.json").is_file());
        let _ = std::fs::remove_file(&f);
    }

    #[test]
    fn the_scheme_answers_only_what_has_the_key_and_comes_from_an_own_page() {
        let g = |own, key, route| gate(Via::Scheme { own, key }, true, route, None, None, None);
        for route in ["/api/history/clear", "/api/tabs", "/api/state", "/api/report-title", "/api/youtube", "/api/addons", "/api/site-data", "/api/site-data/set", "/api/site-data/clear", "/api/nowhere"] {
            assert_eq!(g(true, true, route), Ok(false), "{route}");
            assert!(g(false, true, route).is_err() && g(true, false, route).is_err() && g(false, false, route).is_err(), "{route}");
        }
        assert!(g(true, false, "/api/addons/icon").is_ok() && g(false, false, "/api/addons/icon").is_err() && g(false, true, "/api/addons/icon").is_err());
        assert!(g(false, false, "/start").is_ok() && g(false, false, "/icons.svg").is_ok());
        let via = |key| Request::from_scheme("/api/tabs", true, key, String::new()).via;
        assert_eq!(via(Some(own::key())), Via::Scheme { own: true, key: true });
        for bad in [None, Some(""), Some("0"), Some(&own::key()[1..])] {
            assert_eq!(via(bad), Via::Scheme { own: true, key: false });
        }
    }

    #[test]
    fn pages_from_the_scheme_bring_the_key_and_others_do_not() {
        let _turn = tabs::tests::turn();
        let server = in_process(None, false);
        for name in ["start", "chrome", "settings", "history", "about", "import", "bookmarks", "addons"] {
            let html = |req: &Request| String::from_utf8(server.answer(req).body).unwrap();
            let page = html(&Request::from_scheme(format!("/{name}"), false, None, String::new()));
            assert_eq!(page.matches(own::key()).count(), 1, "{name}");
            assert!(page.find(own::key()) < page.find("<script>"), "{name}: before its own script");
            assert!(!html(&Request::new(format!("/{name}"))).contains(own::key()), "{name}");
        }
        assert!(packed!("private.html").text().contains(r#"<script src="/api.js"></script>"#));
        for file in ["/api.js", "/suggest.js", "/ui.css", "/icons.svg"] {
            assert!(!String::from_utf8_lossy(&server.answer(&Request::from_scheme(file, true, None, String::new())).body).contains(own::key()), "{file}");
        }
    }

    #[test]
    fn with_the_scheme_own_pages_open_from_own_pages_only_and_are_not_remembered() {
        let _turn = tabs::tests::turn();
        HistoryFiles::forget();
        let file = data_dir().join("port.json");
        write_atomic(&file, b"40123").unwrap();
        let visit = |url: &str, ts| serde_json::json!({ "title": url, "url": url, "ts": ts });
        let old = [visit("http://127.0.0.1:8090/settings", 1), visit("http://127.0.0.1:40123/history", 2), visit("http://127.0.0.1:8090/ui", 3), visit("https://a.test/", 4), visit("wolf://localhost/about", 5)];
        write_atomic(&HistoryFiles::visits(), serde_json::json!(old).to_string().as_bytes()).unwrap();

        let server = in_process(None, false);
        let get = |p: &str| json_of(&server.answer(&Request::from_scheme(p, true, Some(own::key()), String::new())));
        let visited = || server.comps.history.lock().unwrap().iter().map(|h| h.url.clone()).collect::<Vec<_>>();
        assert_eq!(server.first_tabs()[0].2, "wolf://localhost/start");
        assert_eq!(visited(), ["https://a.test/", "http://127.0.0.1:8090/ui"]);
        for own in ["wolf://localhost/settings", "http://127.0.0.1:40123/settings", "http://127.0.0.1:18090/start#x"] {
            server.page_loads(1, own, false);
        }
        assert_eq!(visited().len(), 2);

        assert_eq!(get("/api/tabs/new?url=wolf%3A%2F%2Flocalhost%2Fsettings")["ok"], true);
        for bad in ["wolf%3A%2F%2Flocalhost%2Fapi%2Fhistory%2Fclear", "wolf%3A%2F%2Felsewhere%2F", "file%3A%2F%2F%2Fetc"] {
            assert_eq!(get(&format!("/api/tabs/new?url={bad}"))["error"], "not a web address", "{bad}");
        }
        // By another program or on the command line, no.
        let tabs = || server.comps.tabs.lock().unwrap().iter().map(|t| t.url.clone()).collect::<Vec<_>>();
        let before = tabs();
        server.told(wl_channel::Command::Open { url: Some("wolf://localhost/settings".into()), private: false }).unwrap();
        assert_eq!(tabs()[before.len()..], ["wolf://localhost/start"], "a window, without that page");
        // Nothing of them is written down with the open tabs.
        get("/api/tabs/new?url=https%3A%2F%2Fkept.test%2F");
        server.closing();
        let saved = std::fs::read_to_string(data_dir().join("tabs.json")).unwrap();
        assert!(saved.contains("kept.test") && !saved.contains("wolf:"), "{saved}");

        // Where there is a port, none of this is known.
        let other = no_port(None);
        assert_eq!(json_of(&other.answer(&Request::new("/api/tabs/new?url=wolf%3A%2F%2Flocalhost%2Fsettings")))["error"], "not a web address");
        assert!(other.comps.old_ports.is_empty());
        let _ = std::fs::remove_file(file);
        HistoryFiles::forget();
    }

    #[test]
    fn gate_rules() {
        let (h, local, site) = (Some("127.0.0.1:8090"), Some("http://127.0.0.1:8090"), Some("cross-site"));
        // (as where pages use the port, whatever this computer runs)
        let gate = |route: &str, host: Option<&str>, origin: Option<&str>, site: Option<&str>| super::gate(Via::Port, true, route, host, origin, site);
        // page-facing endpoints: open cross-origin
        assert_eq!(gate("/api/youtube", h, Some("https://evil.example"), site), Ok(true));
        assert_eq!(gate("/api/report-title", h, None, site), Ok(true));
        // everything else under /api/: closed to web pages
        for r in ["/api/history", "/api/history/clear", "/api/bookmarks", "/api/import/run", "/api/tabs/close", "/api/tabs/mute", "/api/zoom", "/api/zoom/step", "/api/zoom/forget", "/api/update/apply", "/api/settings", "/api/site-data", "/api/site-data/set", "/api/site-data/clear", "/api/smartscreen/set", "/api/restart"] {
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

        // Where they don't, those endpoints are like any other: for WolfLite's own pages.
        let gate = |route: &str, origin: Option<&str>, site: Option<&str>| super::gate(Via::Port, false, route, h, origin, site);
        for r in PAGE_API {
            assert!(gate(r, Some("https://www.youtube.com"), site).is_err(), "{r}");
            assert!(gate(r, None, site).is_err(), "{r} <img>, <script>");
            assert!(gate(r, Some("null"), None).is_err(), "{r} opaque origin");
            assert_eq!(gate(r, None, Some("same-origin")), Ok(false), "{r} Settings");
            assert_eq!(gate(r, None, None), Ok(false), "{r} curl");
        }
        // By way of the shell a page gets them, and nothing else.
        for pages_use_http in [true, false] {
            let gate = |route: &str, origin| super::gate(Via::Page, pages_use_http, route, None, Some(origin), None);
            for r in PAGE_API {
                assert_eq!(gate(r, "https://www.youtube.com"), Ok(false), "{r}");
            }
            for r in ["/api/history", "/api/tab-token", "/api/youtube/set", "/api/state", "/api/tabs/mute", "/start", "/", ""] {
                assert!(gate(r, "https://www.youtube.com").is_err() && gate(r, "http://127.0.0.1:8090").is_err(), "{r}");
            }
        }
    }

    /// Without a port at all.
    fn no_port(shell: Option<Sender<ShellCommand>>) -> ServerHandle {
        isolate();
        ServerHandle::new(0, "http://127.0.0.1:1/start", shell, false)
    }

    fn json_of(r: &Response) -> serde_json::Value {
        serde_json::from_slice(&r.body).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&r.body)))
    }

    #[test]
    fn requests_are_answered_without_a_port() {
        let _turn = tabs::tests::turn();
        let server = no_port(None);
        let ask = |p: &str| server.answer(&Request::new(p));
        let header = |r: &Response, name: &str| r.headers.iter().find(|(n, _)| *n == name).map(|(_, v)| v.to_string());

        // a page, packed only for who can unpack it
        let r = ask("/settings");
        assert_eq!((r.status, header(&r, "Content-Type").as_deref()), (200, Some("text/html; charset=utf-8")));
        assert!(r.body.starts_with(b"<!") && header(&r, "Content-Encoding").is_none());
        assert_eq!(header(&r, "X-Frame-Options").as_deref(), Some("DENY"));
        let r = server.answer(&Request { gzip: true, ..Request::new("/settings") });
        assert!(r.body.starts_with(&[0x1f, 0x8b]) && header(&r, "Content-Encoding").as_deref() == Some("gzip"));
        assert_eq!(ask("/nowhere").status, 404);

        // the API, with a query and with a body
        let id = json_of(&ask("/api/tabs/new?url=https%3A%2F%2Fa.test%2F"))["tab_id"].as_u64().unwrap();
        assert_eq!(json_of(&ask(&format!("/api/tabs?id={id}")))["tabs"][0]["url"], "https://a.test/");
        let set = |body: &str| server.answer(&Request { body: body.into(), ..Request::new("/api/youtube/set") });
        assert_eq!(json_of(&set(r#"{"click":"popout"}"#))["click"], "popout");
        assert_eq!(json_of(&set(r#"{"click":"video"}"#))["click"], "video");
        assert_eq!(set(&"x".repeat(1024 * 1024 + 1)).status, 413);

        // the gate is part of it
        let from = |origin: &str, site: &str| Request { origin: Some(origin.into()), site: Some(site.into()), ..Request::new("/api/history") };
        assert_eq!(server.answer(&from("https://evil.example", "cross-site")).status, 403);
        assert_eq!(server.answer(&from("http://127.0.0.1:1", "same-origin")).status, 200);
        assert_eq!(server.answer(&Request { host: Some("evil.example".into()), ..Request::new("/start") }).status, 403);
    }

    #[test]
    fn a_script_in_a_page_reaches_its_own_tab_without_a_port_and_nothing_else() {
        let _turn = tabs::tests::turn();
        let server = no_port(None);
        let tok = server.comps.token_for(1);
        let say = |path: &str, origin: &str| server.answer(&Request::from_page(path, origin));
        let title = || json_of(&server.answer(&Request::new("/api/tabs")))["tabs"][0]["title"].as_str().unwrap().to_string();
        let r = say(&format!("/api/report-title?tab_id=1&tok={tok}&title=Hello"), "https://a.test");
        assert_eq!((r.status, title().as_str()), (200, "Hello"));
        assert!(r.headers.iter().all(|(n, _)| *n != "Access-Control-Allow-Origin"));
        assert_eq!((say("/api/report-title?tab_id=1&tok=wrong&title=No", "https://a.test").status, title().as_str()), (403, "Hello"));
        let sb = format!("/api/sb/decision?video=x&t=1&tab_id=1&tok={tok}");
        assert_eq!((say(&sb, "https://www.youtube.com").status, say(&sb, "https://a.test").status), (200, 403));
        assert_eq!((say("/api/youtube", "https://www.youtube.com").status, say("/api/youtube", "https://a.test").status, say("/api/youtube", "").status), (200, 403, 403));
        for p in ["/api/history", "/api/tab-token?id=1", "/api/youtube/set", "/api/tabs/close?id=1", "/start"] {
            assert_eq!(say(p, "http://127.0.0.1:1").status, 403, "{p}");
        }
    }

    #[test]
    fn another_process_can_have_a_window_opened_and_a_bookmark_kept_and_nothing_else() {
        use wl_channel::{Bookmark, Change, Command as C};
        let _turn = tabs::tests::turn();
        let (tx, rx) = mpsc::channel();
        let server = no_port(Some(tx));
        let sent = || rx.try_iter().map(|c| format!("{c:?}")).collect::<Vec<_>>().join(" ");
        let open = |url: Option<&str>, private| server.told_as(false, C::Open { url: url.map(str::to_string), private }).unwrap();
        assert_eq!(server.told_as(false, C::Ping).unwrap()["wolflite"], APP_VERSION);
        assert_eq!(sent(), "");

        assert_eq!(open(Some("https://a.test/"), false)["wolflite"], APP_VERSION);
        let s = sent();
        assert!(s.contains("https://a.test/") && s.contains("WindowFront"), "{s}");
        open(None, false);
        assert!(sent().contains("NewWindow"));
        open(Some("https://b.test/"), true);
        let s = sent();
        assert!(s.contains("PrivateWindow") && s.contains("https://b.test/"), "{s}");
        // An address that isn't one opens an empty window, as it does over the port.
        open(Some("javascript:alert(1)"), false);
        assert!(!sent().contains("javascript"));

        let change = |change, id, title: &str, url: Option<&str>| Bookmark { change, id, title: Some(title.into()), url: url.map(str::to_string), folder: None, before: None };
        let news = json_of(&server.answer(&Request::new("/api/state")))["mark"].clone();
        let id = server.told_as(false, C::Bookmark(change(Change::Add, None, "Kept", Some("https://kept.test/")))).unwrap()["id"].as_u64().unwrap();
        let check = || json_of(&server.answer(&Request::new("/api/bookmarks/check?url=https%3A%2F%2Fkept.test%2F")));
        assert_eq!(check()["title"], "Kept");
        assert_ne!(json_of(&server.answer(&Request::new("/api/state")))["mark"], news, "the toolbar hears of it");
        server.told_as(false, C::Bookmark(change(Change::Edit, Some(id), "Other", None))).unwrap();
        assert_eq!(check()["title"], "Other");
        server.told_as(false, C::Bookmark(change(Change::Remove, Some(id), "", None))).unwrap();
        assert_eq!(check()["bookmarked"], false);
        assert!(server.told_as(false, C::Bookmark(change(Change::Remove, Some(id), "", None))).unwrap()["error"].is_string());

        // Each only does what it is there for.
        assert!(server.told_as(false, C::CloseReplaced).is_err());
        sent();
        assert!(server.told_as(true, C::Open { url: None, private: false }).is_err());
        assert!(server.told_as(true, C::Bookmark(change(Change::Add, None, "x", Some("https://x.test/")))).is_err());
        assert_eq!(sent(), "");
        assert_eq!(server.told_as(true, C::CloseReplaced).unwrap()["ok"], true);
        assert!(sent().contains("WindowClose"));

        // It opens once the window has said that it stays.
        let (s, asker) = (server.clone(), std::thread::spawn({
            let s = server.clone();
            move || s.told(C::Open { url: Some("https://late.test/".into()), private: false })
        }));
        let Ok(ShellCommand::Staying { reply }) = rx.recv_timeout(Duration::from_secs(5)) else { panic!("it does not ask") };
        assert!(!s.comps.tabs.lock().unwrap().iter().any(|t| t.url.contains("late.test")));
        reply.send(()).unwrap();
        asker.join().unwrap().unwrap();
        assert!(sent().contains("https://late.test/"));
    }

    #[test]
    fn waiting_for_news_keeps_nobody_else_waiting() {
        let _turn = tabs::tests::turn();
        let server = no_port(None);
        let mark = json_of(&server.answer(&Request::new("/api/state")))["mark"].as_str().unwrap().to_string();
        let (tx, rx) = mpsc::channel();
        let asked = std::time::Instant::now();
        server.answer_later(Request::new(format!("/api/state?seen={mark}")), move |r| tx.send(r).unwrap());
        assert!(asked.elapsed() < Duration::from_millis(200), "back at once");
        assert!(rx.recv_timeout(Duration::from_millis(700)).is_err(), "nothing new: no answer yet");
        // Closing a tab as the shell does it when the engine refuses one is news.
        let id = json_of(&server.answer(&Request::new("/api/tabs/new?url=https%3A%2F%2Fa.test%2F")))["tab_id"].as_u64().unwrap();
        let v = json_of(&rx.recv_timeout(Duration::from_secs(3)).unwrap());
        assert_eq!(v["tabs"].as_array().unwrap().len(), 2);
        let (tx, rx) = mpsc::channel();
        server.answer_later(Request::new(format!("/api/state?seen={}", v["mark"].as_str().unwrap())), move |r| tx.send(r).unwrap());
        server.close_tab(id);
        assert_eq!(json_of(&rx.recv_timeout(Duration::from_secs(3)).unwrap())["tabs"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn what_comes_after_an_answer_waits_until_that_was_passed_on() {
        let (tx, rx) = mpsc::channel();
        let r = json_ok(serde_json::json!({ "ok": true })).then(move || tx.send(()).unwrap());
        assert!(r.to_http(false).starts_with(b"HTTP/1.1 200 OK\r\n"));
        assert!(rx.try_recv().is_err());
        drop(r);
        assert!(rx.try_recv().is_ok());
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
        // injected page scripts work cross-origin on the page-facing endpoint, where they use it
        let r = get(port, "/api/youtube", "Origin: https://www.youtube.com\r\nSec-Fetch-Site: cross-site\r\n");
        assert!(r.starts_with(if PAGES_USE_HTTP { "HTTP/1.1 200" } else { "HTTP/1.1 403" }), "{r}");
        assert_eq!(r.to_lowercase().contains("access-control-allow-origin: *"), PAGES_USE_HTTP, "{r}");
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
        for (site, before) in [("last", 0), ("mid", page)] {
            get(&format!("/api/bookmarks/add?url=https%3A%2F%2F{site}.test%2F&title={site}&in=0&before={before}"));
        }
        let titles = |v: serde_json::Value| v["bookmarks"].as_array().unwrap().iter().map(|b| b["title"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(titles(get("/api/bookmarks")), ["Work stuff", "mid", "Better", "last"]);
        for b in get("/api/bookmarks")["bookmarks"].as_array().unwrap().iter().filter(|b| b["title"] == "mid" || b["title"] == "last") {
            get(&format!("/api/bookmarks/remove?id={}", b["id"]));
        }
        assert_eq!(get(&format!("/api/bookmarks/remove?id={folder}"))["ok"], true);
        assert_eq!(get(&format!("/api/bookmarks/remove?id={page}"))["ok"], true);
        assert_eq!(get("/api/bookmarks")["bookmarks"], serde_json::json!([]));
    }

    fn free_port() -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    }

    fn start_server() -> u16 {
        start().port
    }

    fn start() -> ServerHandle {
        isolate();
        spawn_with_commands(free_port(), None, false).unwrap()
    }

    /// What WolfLite's script in a page at `origin` asks for, the way it does on this system.
    fn by_page(server: &ServerHandle, path: &str, origin: &str) -> String {
        if PAGES_USE_HTTP {
            return request(server.port, &format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: {origin}\r\nSec-Fetch-Site: cross-site\r\n\r\n", server.port));
        }
        String::from_utf8(server.answer(&Request::from_page(path, origin)).to_http(false)).unwrap()
    }

    fn body_of(resp: &str) -> &str {
        resp.split_once("\r\n\r\n").map(|x| x.1).unwrap_or("")
    }

    #[test]
    fn youtube_settings_readable_by_youtube_only_and_changed_by_the_app_only() {
        let _turn = tabs::tests::turn();
        let server = start();
        let port = server.port;
        let get = |p: &str, hdr: &str| request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{hdr}\r\n"));
        // YouTube's own pages (where youtube.js runs) can read them...
        let r = by_page(&server, "/api/youtube", "https://www.youtube.com");
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        let v: serde_json::Value = serde_json::from_str(body_of(&r)).unwrap();
        assert_eq!(v["click"], "video");
        assert_eq!(v["thumb_width"], 320);
        assert_eq!(v["block_ads"], true, "ads are removed unless the user turns it off");
        // ...other sites cannot, and no page can change them
        assert!(by_page(&server, "/api/youtube", "https://evil.example").starts_with("HTTP/1.1 403"));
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
    fn a_blocked_popup_is_told_about_and_can_be_opened_once_or_always() {
        let _turn = tabs::tests::turn();
        let (port, sent, server) = start_with_window();
        let get = |p: &str| serde_json::from_str::<serde_json::Value>(body_of(&request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n")))).unwrap();
        let page = "https://www.films.example/watch";
        assert_eq!(server.popup_rules(page), (true, false));
        assert!(get("/api/state")["popup"].is_null());
        server.popup_blocked(1, page, "https://ads.test/1", false);
        server.popup_blocked(1, page, "https://ads.test/2", false);
        let p = get("/api/state")["popup"].clone();
        assert_eq!((p["count"].as_u64(), p["from"].as_str(), p["site"].as_str()), (Some(2), Some("ads.test"), Some("films.example")));
        sent();
        assert_eq!(get("/api/popups/open")["ok"], true);
        assert_eq!(sent(), ["load 2 https://ads.test/2"]);
        get("/api/tabs/activate?id=1");
        assert!(get("/api/state")["popup"].is_null() && !get("/api/popups/open")["error"].is_null(), "once");
        // A redirect goes on in the same tab.
        server.popup_blocked(1, page, "https://ads.test/3", true);
        server.popup_page(1, true);
        assert_eq!(get("/api/state")["popup"]["redirect"], true, "told on the next page");
        server.popup_blocked(1, page, "https://ads.test/3", true);
        assert_eq!(get("/api/state")["popup"]["count"], 1, "which counts for itself");
        server.popup_page(1, false);
        assert!(get("/api/state")["popup"].is_null());
        server.popup_blocked(1, page, "https://ads.test/3", true);
        sent();
        get("/api/popups/open");
        assert!(sent()[0].contains("NavigateTab { tab_id: 1"));
        // Always, for this site, until it is taken off the list again.
        server.popup_blocked(1, page, "about:blank", false);
        assert_eq!(get("/api/state")["popup"]["opens"], false);
        get("/api/popups/allow");
        assert_eq!(server.popup_rules("https://films.example/"), (true, true));
        assert_eq!(Settings::load().popup_sites, ["films.example"]);
        assert_eq!(get("/api/popups/set?remove=films.example")["sites"], serde_json::json!([]));
        assert_eq!(get("/api/popups/set?on=0")["on"], false);
        assert_eq!(server.popup_rules(page), (false, false));
        assert_eq!(get("/api/popups/set?on=1")["on"], true);
        // Websites can't get at any of it.
        let r = request(port, &format!("GET /api/popups/set?on=0 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nSec-Fetch-Site: cross-site\r\n\r\n"));
        assert!(r.starts_with("HTTP/1.1 403"), "{r}");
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
    fn windows_have_their_own_tabs_and_share_the_rest() {
        let _turn = tabs::tests::turn();
        let get = |port: u16, p: &str| {
            let r = request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"));
            serde_json::from_str::<serde_json::Value>(body_of(&r)).unwrap_or_else(|e| panic!("{p}: {e}: {r}"))
        };
        let tabs = |port: u16, w: u64| -> Vec<String> {
            get(port, &format!("/api/tabs?win={w}"))["tabs"].as_array().unwrap().iter()
                .map(|t| format!("{} {}{}", t["id"], t["url"].as_str().unwrap().rsplit("//").next().unwrap().split([':', '/']).next().unwrap(), if t["active"] == true { " (front)" } else { "" }))
                .collect()
        };
        let (port, sent, server) = start_with_window();
        get(port, "/api/tabs/new?url=https%3A%2F%2Fa.test%2F");
        sent();
        assert_eq!(get(port, "/api/window/new")["win"], 2);
        get(port, "/api/tabs/new?win=2&url=https%3A%2F%2Fb.test%2F");
        assert_eq!(sent(), [format!("window 2 with 3 http://127.0.0.1:{port}/start"), "in 2: load 4 https://b.test/".into()]);
        assert_eq!(tabs(port, 1), ["1 127.0.0.1", "2 a.test (front)"], "nothing changes there");
        assert_eq!(tabs(port, 2), ["3 127.0.0.1", "4 b.test (front)"]);
        assert_eq!(get(port, "/api/state?win=1")["tabs"].as_array().unwrap().len(), 2);
        assert_eq!(get(port, "/api/state?win=2")["windows"], 2);

        // Without a window named, it is the one used last.
        server.in_front(1);
        assert_eq!(get(port, "/api/tabs")["win"], 1);
        assert_eq!(get(port, "/api/tabs?win=77")["win"], 1);

        // Closing a tab shows its neighbour in that window, and split view is a window's own.
        get(port, "/api/tabs/close?win=2&id=4");
        assert_eq!(tabs(port, 2), ["3 127.0.0.1 (front)"]);
        get(port, "/api/tabs/split?win=1&id=1");
        assert_eq!(get(port, "/api/tabs/split?win=2&id=3")["ok"], false, "one tab can't be split");
        assert!(server.comps.split_with.lock().unwrap().contains_key(&1));

        // A tab from another window, chosen among the suggestions: that window comes forward.
        sent();
        get(port, "/api/tabs/activate?win=2&id=2");
        assert_eq!(sent(), ["show 2", "WindowFront"]);

        // Taking a tab along to a window of its own is not closing it.
        get(port, "/api/tabs/split?win=1&id=1");
        let new = get(port, "/api/window/new?move=2")["win"].as_u64().unwrap();
        assert_eq!((tabs(port, 1), tabs(port, new)), (vec!["1 127.0.0.1 (front)".to_string()], vec!["5 a.test (front)".to_string()]));
        assert_eq!(get(port, "/api/tabs/closed")["closed"].as_array().unwrap().len(), 1, "only the one that was closed");

        // Started again with an address: a tab in the window used last.
        server.in_front(new);
        assert!(get(port, "/api/window/start?private=0&url=https%3A%2F%2Fc.test%2F")["wolflite"].is_string());
        assert_eq!(tabs(port, new), ["5 a.test", "6 c.test (front)"]);

        // A window that closes leaves its tabs to be reopened.
        server.window_closed(new);
        assert_eq!(get(port, &format!("/api/tabs?win={new}"))["win"], 2);
        assert_eq!(get(port, "/api/tabs/closed")["closed"][0]["url"], "https://a.test/");
        get(port, "/api/tabs/reopen?win=1");
        assert_eq!(tabs(port, 1), ["7 a.test (front)", "1 127.0.0.1"], "in its old place");

        // An update brings all windows back as they were.
        get(port, "/api/tabs/new?win=2&url=https%3A%2F%2Fd.test%2F");
        server.comps.restarting.store(true, std::sync::atomic::Ordering::Relaxed);
        server.closing();
        let (port, _sent, server) = start_window(true);
        assert_eq!((tabs(port, 1), tabs(port, 2)), (vec!["1 a.test (front)".to_string()], vec!["2 d.test (front)".to_string()]));
        assert_eq!(server.first_tabs().len(), 2);

        // Websites can't open any.
        let r = request(port, &format!("GET /api/window/new HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\nSec-Fetch-Site: cross-site\r\n\r\n"));
        assert!(r.starts_with("HTTP/1.1 403"));
    }

    /// A stand-in for the window that answers. `staying` and `cleared` say what: `None` drops
    /// the reply. Returns the server and what it was told (without what is not about this).
    fn answering_window(staying: impl Fn() -> Option<()> + Send + 'static, cleared: impl Fn() -> Option<Result<(), String>> + Send + 'static) -> (ServerHandle, impl Fn() -> Vec<String>) {
        let (tx, rx) = mpsc::channel();
        let server = in_process(Some(tx), false);
        let told = Arc::new(Mutex::new(Vec::new()));
        let all = told.clone();
        std::thread::spawn(move || {
            for c in rx {
                let (win, c) = match c {
                    ShellCommand::In { win, cmd } => (win, *cmd),
                    c => (0, c),
                };
                let text = match &c {
                    ShellCommand::NewTab { tab_id, url, .. } => format!("{win}: load {tab_id} {url}"),
                    ShellCommand::ActivateTab { tab_id } => format!("{win}: show {tab_id}"),
                    ShellCommand::CloseTab { tab_id } => format!("{win}: close {tab_id}"),
                    ShellCommand::SplitLayout { left, right } => format!("{win}: split {left} {right:?}"),
                    ShellCommand::MuteTab { tab_id, on } => format!("{win}: mute {tab_id} {on}"),
                    ShellCommand::CloseSitePopups => "popups".into(),
                    ShellCommand::Staying { .. } => "staying?".into(),
                    ShellCommand::ClearSiteData { .. } => "clear".into(),
                    ShellCommand::MouseHeld { reply } => {
                        let _ = reply.send(false);
                        continue;
                    }
                    _ => continue,
                };
                all.lock().unwrap().push(text);
                match c {
                    ShellCommand::Staying { reply } => drop(staying().map(|a| reply.send(a))),
                    ShellCommand::ClearSiteData { reply, .. } => drop(cleared().map(|a| reply.send(a))),
                    _ => {}
                }
            }
        });
        let window = server.comps.shell_tx.clone().unwrap();
        let taken = move || {
            // (what was sent before is there once it has answered)
            let (reply, answer) = mpsc::channel();
            window.send(ShellCommand::MouseHeld { reply }).unwrap();
            let _ = answer.recv();
            std::mem::take(&mut *told.lock().unwrap())
        };
        (server, taken)
    }
    fn asked(server: &ServerHandle, path: &str) -> serde_json::Value {
        json_of(&server.answer(&Request::new(path)))
    }

    #[test]
    fn clearing_closes_websites_and_loads_again_what_you_see() {
        let _turn = tabs::tests::turn();
        let (server, told) = answering_window(|| Some(()), || Some(Ok(())));
        let get = |p: &str| asked(&server, p);
        let c = &server.comps;
        for (url, is) in [
            ("", false), ("about:blank", false), ("wolf://localhost/settings", false), ("wolf://localhost/insecure?n=1", false), ("chrome-extension://abc/x.html", false),
            ("https://a.test/", true), ("http://a.test/", true), ("blob:https://a.test/123", true), ("http://127.0.0.1:3000/", true), ("http://localhost/start", true),
        ] {
            assert_eq!(c.holds_website(url), is, "{url}");
        }
        get("/api/bookmarks/add?url=https%3A%2F%2Fmark.test%2F&title=Mark");
        for u in ["http%3A%2F%2F127.0.0.1%3A3000%2F", "wolf%3A%2F%2Flocalhost%2Fsettings", "https%3A%2F%2Fb.test%2F"] {
            get(&format!("/api/tabs/new?url={u}")); // 2, 3, 4
        }
        server.page_loads(4, "https://b.test/", false);
        get("/api/window/new"); // 5
        get("/api/tabs/new?win=2&url=https%3A%2F%2Fc.test%2F"); // 6
        get("/api/tabs/activate?id=5");
        told();
        let kept = || (serde_json::to_value(&*c.history.lock().unwrap()).unwrap(), get("/api/bookmarks"), get("/api/settings"));
        let before = kept();
        assert_eq!(get("/api/site-data/clear"), serde_json::json!({ "ok": true }));
        assert_eq!(told(), ["1: close 2", "1: close 4", "2: close 6", "popups", "staying?", "clear", "1: load 4 https://b.test/"]);
        assert_eq!(kept(), before);
        let asleep = || c.tabs.lock().unwrap().iter().filter(|t| t.asleep).map(|t| (t.id, t.url.clone())).collect::<Vec<_>>();
        assert_eq!(asleep(), [(2, "http://127.0.0.1:3000/".to_string()), (6, "https://c.test/".to_string())]);
        // What the closed page still says changes nothing.
        server.page_loads(6, "https://elsewhere.test/", true);
        assert_eq!(asleep()[1].1, "https://c.test/");
        // Those that sleep are left alone, and wake up as you look at them.
        assert_eq!(get("/api/site-data/clear")["ok"], true);
        assert_eq!(told(), ["1: close 4", "popups", "staying?", "clear", "1: load 4 https://b.test/"]);
        get("/api/tabs/activate?id=6");
        assert_eq!(told(), ["2: load 6 https://c.test/"]);

        // One that is muted stays so, but nothing is to be heard of it any more.
        get("/api/tabs/mute?id=6&on=1");
        server.tab_plays(6, true);
        told();
        get("/api/site-data/clear");
        assert_eq!(told().iter().rev().take(2).collect::<Vec<_>>(), ["2: mute 6 true", "2: load 6 https://c.test/"]);
        server.tab_plays(2, true); // (asleep)
        assert!(c.tabs.lock().unwrap().iter().all(|t| !t.sound && t.muted == (t.id == 6)));

        // An http address that has no page yet comes back as it was asked for.
        get("/api/tabs/new?win=1&url=http%3A%2F%2Fplain.example%2F"); // 7
        get("/api/tabs/activate?id=3");
        get("/api/site-data/clear");
        assert_eq!(c.tabs.lock().unwrap().iter().find(|t| t.id == 7).unwrap().url, "http://plain.example/");
        let id = get("/api/bookmarks")["bookmarks"][0]["id"].clone();
        get(&format!("/api/bookmarks/remove?id={id}"));
        HistoryFiles::forget();
    }

    #[test]
    fn clearing_brings_back_both_sides_of_split_view_as_they_are_by_then() {
        let _turn = tabs::tests::turn();
        let (hold, held) = (Arc::new(Mutex::new(())), Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let (h, is_held) = (hold.clone(), held.clone());
        let (server, told) = answering_window(|| Some(()), move || {
            is_held.store(true, std::sync::atomic::Ordering::SeqCst);
            drop(h.lock());
            Some(Ok(()))
        });
        let get = |p: &str| asked(&server, p);
        for u in ["https%3A%2F%2Fa.test%2F", "https%3A%2F%2Fb.test%2F", "wolf%3A%2F%2Flocalhost%2Fsettings"] {
            get(&format!("/api/tabs/new?url={u}")); // 2, 3, 4
        }
        get("/api/tabs/activate?id=2");
        get("/api/tabs/split?id=3");
        told();
        get("/api/site-data/clear");
        let t = told();
        assert_eq!(t[..5], ["1: close 2", "1: close 3", "popups", "staying?", "clear"]);
        assert!(t.contains(&"1: load 2 https://a.test/".into()) && t.contains(&"1: load 3 https://b.test/".into()));
        assert_eq!(t.last().unwrap(), "1: split 2 Some(3)");
        // One of WolfLite's own pages on the left.
        get("/api/tabs/activate?id=4");
        told();
        get("/api/site-data/clear");
        let t = told();
        assert!(!t.iter().any(|t| t.contains("close 4") || t.contains("load 4") || t.contains("load 2")), "{t:?}");
        assert_eq!((t.last().unwrap().as_str(), t.contains(&"1: load 3 https://b.test/".into())), ("1: split 4 Some(3)", true));

        // Meanwhile you go to another tab and close one. And a second time is refused.
        get("/api/tabs/activate?id=2");
        get("/api/tabs/split?id=3");
        get("/api/tabs/new?url=https%3A%2F%2Fd.test%2F"); // 5
        told();
        held.store(false, std::sync::atomic::Ordering::SeqCst);
        let g = hold.lock().unwrap();
        std::thread::scope(|s| {
            let first = s.spawn(|| get("/api/site-data/clear"));
            while !held.load(std::sync::atomic::Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(get("/api/site-data/clear")["error"], "they are being cleared already");
            get("/api/tabs/activate?id=4");
            get("/api/tabs/close?id=5");
            get("/api/tabs/activate?id=3");
            drop(g);
            assert_eq!(first.join().unwrap()["ok"], true);
        });
        let t = told();
        assert_eq!(t.iter().filter(|t| t.contains("load")).collect::<Vec<_>>(), ["1: load 3 https://b.test/"]);
        assert_eq!(get("/api/site-data/clear")["ok"], true, "and then again");
    }

    #[test]
    fn if_clearing_fails_it_says_why_and_the_pages_come_back() {
        let _turn = tabs::tests::turn();
        type Answer = Option<Result<(), String>>;
        let cases: [(Option<()>, Answer, &str); 3] = [(Some(()), Some(Err("no".into())), "no"), (Some(()), None, "the engine didn't answer"), (None, None, "WolfLite is closing")];
        for (staying, cleared, why) in cases {
            let (server, told) = answering_window(move || staying, move || cleared.clone());
            asked(&server, "/api/tabs/new?url=https%3A%2F%2Fa.test%2F");
            told();
            assert_eq!(asked(&server, "/api/site-data/clear")["error"], why);
            assert_eq!(told().last().unwrap(), "1: load 2 https://a.test/", "{why}");
            assert!(!server.comps.clearing.load(std::sync::atomic::Ordering::Relaxed));
        }
    }

    #[test]
    fn clearing_when_wolflite_closes_is_off_until_you_want_it() {
        let _turn = tabs::tests::turn();
        assert!(!Settings::default().clear_on_close);
        assert!(!serde_json::from_str::<Settings>("{}").unwrap().clear_on_close, "a file from before");
        let (server, _) = answering_window(|| Some(()), || Some(Ok(())));
        let get = |p: &str| asked(&server, p);
        let d = get("/api/site-data");
        assert_eq!(d, serde_json::json!({ "supported": true, "why": null, "on_close": false, "failed": null, "popups_stay": cfg!(windows), "error": null }));
        assert_eq!(get("/api/site-data?on_close=1")["on_close"], false, "only /set changes it");
        assert_eq!(get("/api/site-data/set?on_close=1")["on_close"], true);
        assert!(server.clears_on_close() && Settings::load().clear_on_close);
        let _ = server.answer(&Request { body: r#"{"exceptions":[],"sb_skip_categories":["sponsor"]}"#.into(), ..Request::new("/api/settings") });
        assert!(server.clears_on_close() && Settings::load().clear_on_close, "the form doesn't know it");
        server.clearing_at_start_failed("a reason".into());
        assert_eq!(get("/api/site-data")["failed"], "a reason");
        get("/api/site-data/clear");
        assert!(get("/api/site-data")["failed"].is_null());
        assert_eq!(get("/api/site-data/set?on_close=0")["on_close"], false);
        Settings::default().save().unwrap();

        // Without the app there is nothing to clear.
        let server = no_port(None);
        let d = asked(&server, "/api/site-data");
        assert_eq!((&d["supported"], &d["on_close"]), (&false.into(), &false.into()));
        for p in ["/api/site-data/clear", "/api/site-data/set?on_close=1"] {
            assert_eq!(asked(&server, p)["error"], d["why"]);
        }
        assert!(!server.clears_on_close());
    }

    #[test]
    fn a_put_away_update_and_the_last_folder_are_settings_and_not_web_storage() {
        let _turn = tabs::tests::turn();
        let server = no_port(None);
        let get = |p: &str| json_of(&server.answer(&Request::new(p)));
        let day = now_secs() + 86_400;
        assert!(get("/api/update/later")["error"].is_string() && get("/api/update/later?version=%01%20")["error"].is_string());
        assert!(get("/api/update")["later"].is_null());
        for (until, least) in [("", day - 5), ("&until=99999999999", day - 5), ("&until=77", 77), ("&until=x", day - 5)] {
            let later = get(&format!("/api/update/later?version=9.9.9{until}"))["later"].clone();
            assert_eq!(later["version"], "9.9.9");
            assert!((least..=if least == 77 { 77 } else { day + 60 }).contains(&later["until"].as_u64().unwrap()), "{until}: {later}");
        }
        assert_eq!(get("/api/update")["later"]["version"], "9.9.9");
        for (last, is) in [("7", 7), ("x", 0), ("8", 8), ("", 0), ("9", 9)] {
            assert_eq!(get(&format!("/api/bookmarks/last?in={last}"))["ok"], true);
            assert_eq!(get("/api/bookmarks")["last_in"], is);
        }
        let saved = Settings::load();
        assert_eq!((saved.marks_in, saved.update_later.unwrap().version.as_str()), (9, "9.9.9"));
        server.comps.settings.lock().unwrap().clone_from(&Settings::default());
        Settings::default().save().unwrap();

        // Web storage is cleared along with that of websites: own pages keep nothing there. The
        // toolbar only takes out what earlier versions left.
        for f in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/assets")).unwrap().flatten() {
            let text = String::from_utf8_lossy(&std::fs::read(f.path()).unwrap()).into_owned();
            let used = |w: &str| text.matches(w).count();
            let fine = if f.file_name() == "chrome.html" { 2 } else { 0 };
            assert_eq!((used("localStorage"), used("sessionStorage"), used("indexedDB")), (fine, 0, 0), "{:?}", f.file_name());
        }
        assert!(!packed!("chrome.html").text().contains("setItem"));
    }

    #[test]
    fn a_dragged_tab_goes_where_it_is_dropped() {
        let _turn = tabs::tests::turn();
        let (port, sent, server) = start_with_window();
        let get = |p: &str| {
            let r = request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"));
            serde_json::from_str::<serde_json::Value>(body_of(&r)).unwrap_or_else(|e| panic!("{p}: {e}: {r}"))
        };
        // The tabs of a window by the first letter of their site, the one in front in capitals.
        let strip = |w: u64| -> String {
            get(&format!("/api/tabs?win={w}"))["tabs"].as_array().unwrap().iter()
                .map(|t| { let c = t["url"].as_str().unwrap().split("//").nth(1).unwrap()[..1].to_string(); if t["active"] == true { c.to_uppercase() } else { c } })
                .collect()
        };
        for u in ["a", "b", "c"] {
            get(&format!("/api/tabs/new?win=1&url=https%3A%2F%2F{u}.test%2F")); // 2, 3, 4
        }
        get("/api/window/new"); // 5
        for u in ["d", "e"] {
            get(&format!("/api/tabs/new?win=2&url=https%3A%2F%2F{u}.test%2F")); // 6, 7
        }
        assert_eq!((strip(1), strip(2)), ("1abC".into(), "1dE".into()));
        sent();

        // One tab, asked for from another window.
        let one = get("/api/tabs?win=2&id=3");
        assert_eq!((one["tabs"].as_array().unwrap().len(), &one["tabs"][0]["url"]), (1, &"https://b.test/".into()));
        assert_eq!(get("/api/tabs?win=1&id=99")["tabs"], serde_json::json!([]));

        // In its own window: only the order is another one.
        assert_eq!(get("/api/tabs/move?win=1&id=4&index=1")["tab_id"], 4);
        assert_eq!(strip(1), "1Cab");
        get("/api/tabs/move?win=1&id=1&index=2");
        assert_eq!(strip(1), "Ca1b");
        get("/api/tabs/move?win=1&id=4&index=99");
        assert_eq!(strip(1), "a1bC");
        get("/api/tabs/move?win=1&id=2");
        assert_eq!((strip(1), strip(2)), ("1bCa".into(), "1dE".into()), "no place: the last");
        assert_eq!(sent(), Vec::<String>::new());

        // Into another window: shown there, and its old one shows a neighbour.
        assert_eq!(get("/api/tabs/move?win=2&id=4&index=1")["tab_id"], 8);
        assert_eq!((strip(1), strip(2)), ("1bA".into(), "1Cde".into()));
        assert_eq!(sent(), ["in 2: load 8 https://c.test/", "close 4", "show 2", "in 2: WindowFront"]);
        assert_eq!(get("/api/tabs/closed")["closed"].as_array().unwrap().len(), 0, "it wasn't closed");

        // The right pane of a split view: that ends in the window it leaves.
        get("/api/tabs/split?win=1&id=3");
        get("/api/tabs/move?win=2&id=3&index=0");
        assert_eq!((strip(1), strip(2)), ("1A".into(), "B1cde".into()));
        assert!(server.comps.split_with.lock().unwrap().is_empty());

        // What isn't there stays out of it.
        for bad in ["win=2&id=99&index=0", "win=2&id=&index=0", "win=2", "win=77&id=1&index=0", "id=1&index=0"] {
            assert!(get(&format!("/api/tabs/move?{bad}"))["error"].is_string(), "{bad}");
        }
        assert!(get("/api/window/new?move=99")["error"].is_string());
        assert_eq!((strip(1), strip(2)), ("1A".into(), "B1cde".into()));
        sent();

        // Dropped outside: a window there. Not for the only tab of one.
        assert_eq!(get("/api/window/new?move=2&x=300&y=-40")["win"], 3);
        assert_eq!((strip(1), strip(3)), ("1".to_uppercase(), "A".into()));
        assert_eq!(sent(), ["mouse?", "window 3 with 10 https://a.test/ at (1, 300, -40)", "close 2", "show 1"]);
        assert!(get("/api/window/new?move=10&x=300&y=0")["error"].is_string());
        assert_eq!(sent(), Vec::<String>::new());

        // The last tab leaves: its window closes.
        get("/api/tabs/move?win=1&id=10&index=0");
        assert_eq!((strip(1), sent()), ("A1".into(), vec!["load 11 https://a.test/".to_string(), "in 3: close 10".into(), "in 3: WindowClose".into(), "WindowFront".into()]));

        // Websites can't.
        let r = request(port, &format!("GET /api/tabs/move?win=1&id=1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\nSec-Fetch-Site: cross-site\r\n\r\n"));
        assert!(r.starts_with("HTTP/1.1 403"));
    }

    #[test]
    fn a_tab_whose_first_page_does_not_load_keeps_its_address() {
        let _turn = tabs::tests::turn();
        let server = no_port(None);
        let id = json_of(&server.answer(&Request::new("/api/tabs/new?url=https%3A%2F%2Fgone.invalid%2F")))["tab_id"].as_u64().unwrap();
        server.page_loads(id, "", false);
        let tabs = json_of(&server.answer(&Request::new(format!("/api/tabs?id={id}"))));
        assert_eq!(tabs["tabs"][0]["url"], "https://gone.invalid/");
        assert!(server.comps.history.lock().unwrap().iter().all(|h| !h.url.is_empty()));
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
                    ShellCommand::In { win: 1, cmd } => (*cmd, String::new()),
                    ShellCommand::In { win, cmd } => (*cmd, format!("in {win}: ")),
                    c => (c, String::new()),
                })
                .map(|(c, of)| of + &match c {
                    ShellCommand::NewWindow { win, tab_id, url, at, .. } => format!("window {win} with {tab_id} {url}{}", at.map_or(String::new(), |a| format!(" at {a:?}"))),
                    ShellCommand::MouseHeld { .. } => "mouse?".into(),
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
        assert_eq!(server.first_tabs()[0].2, "https://a.test/", "the front one is loaded");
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
    fn muting_a_tab_tells_the_shell_and_the_toolbar() {
        let _turn = tabs::tests::turn();
        let (_, sent, server) = start_with_window();
        let get = |p: &str| json_of(&server.answer(&Request::new(p)));
        let muted = || get("/api/state")["tabs"][0]["muted"].clone();
        assert_eq!(muted(), false);
        let r = get("/api/tabs/mute?id=1&on=1");
        assert_eq!((&r["ok"], &r["muted"]), (&true.into(), &true.into()));
        assert_eq!(muted(), true);
        assert_eq!(sent(), ["MuteTab { tab_id: 1, on: true }"]);
        for (bad, why) in [("id=1", "on must be 0 or 1"), ("id=1&on=2", "on must be 0 or 1"), ("id=99&on=0", "no such tab"), ("on=0", "no such tab")] {
            assert_eq!(get(&format!("/api/tabs/mute?{bad}"))["error"], why, "{bad}");
        }
        assert_eq!((muted(), sent().len()), (true.into(), 0));
        assert_eq!(get("/api/tabs/mute?id=1&on=0")["muted"], false);
        assert_eq!((muted(), sent()), (false.into(), vec!["MuteTab { tab_id: 1, on: false }".to_string()]));
    }

    #[test]
    fn each_site_has_its_own_size_in_all_its_tabs_and_keeps_it() {
        let _turn = tabs::tests::turn();
        let (_, sent, server) = start_with_window();
        let get = |p: &str| json_of(&server.answer(&Request::new(p)));
        let shown = || get("/api/state")["zoom"].clone();
        let sites = |d: &serde_json::Value| d["sites"].as_array().unwrap().iter().map(|s| format!("{} {}", s["site"].as_str().unwrap(), s["percent"])).collect::<Vec<_>>();
        get("/api/tabs/new?url=https%3A%2F%2Fwww.a.test%2F1");
        get("/api/tabs/new?url=https%3A%2F%2Fb.test%2F");
        get("/api/tabs/activate?id=2");
        sent();
        assert_eq!(shown(), 100);
        let d = get("/api/zoom/step?by=1");
        assert_eq!((&d["here"], sites(&d), &d["own"], &d["private"]), (&110.into(), vec!["a.test 110".to_string()], &own::BASE.into(), &false.into()));
        assert_eq!(sent(), [r#"Zoom { site: "a.test" }"#], "once, and for every window");
        assert_eq!(shown(), 110);
        get("/api/tabs/activate?id=3");
        assert_eq!(shown(), 100, "another site");
        assert_eq!((server.zoom_step("http://a.test:8080/x", 1), server.zoom_step("", 1), server.zoom_for("https://a.test/")), (125, 100, 125));
        get("/api/tabs/activate?id=2");
        sent();
        for bad in ["?by=2", "", "?by=", "?by=+1"] {
            assert_eq!(get(&format!("/api/zoom/step{bad}"))["error"], "by must be 1, -1 or 0", "{bad}");
        }
        assert_eq!((shown(), sent().len()), (125.into(), 0));

        // Clearing the history leaves it, and it is there the next time.
        get("/api/history/clear");
        server.comps.save_zoom(false);
        let kept = zoom::Levels::load();
        assert_eq!((kept.of("a.test"), kept.kept().len()), (125, 1));

        // WolfLite's own pages are one site. Back at 100%, a site is forgotten.
        get("/api/tabs/activate?id=1");
        assert_eq!(sites(&get("/api/zoom/step?by=-1")), ["a.test 125", "wolf://localhost 90"]);
        assert_eq!(sites(&get("/api/zoom/step?by=0")), ["a.test 125"]);
        assert_eq!(shown(), 100);
        sent();
        assert!(sites(&get("/api/zoom/forget?site=a.test")).is_empty());
        assert_eq!(sent(), [r#"Zoom { site: "a.test" }"#], "its tabs follow");
        server.closing();
        assert!(zoom::Levels::load().kept().is_empty());
    }

    #[test]
    fn no_website_can_see_or_change_the_size_of_sites() {
        let _turn = tabs::tests::turn();
        let server = no_port(None);
        server.zoom_step("https://a.test/", 1);
        for p in ["/api/zoom", "/api/zoom/step?by=1", "/api/zoom/forget?site=a.test"] {
            let web = Request { origin: Some("https://evil.example".into()), site: Some("cross-site".into()), ..Request::new(p) };
            for r in [web, Request::from_page(p, "https://a.test"), Request::from_scheme(p, true, None, String::new()), Request::from_scheme(p, false, Some(own::key()), String::new())] {
                assert_eq!(server.answer(&r).status, 403, "{r:?}");
            }
        }
        assert_eq!((server.zoom_for("https://a.test/"), server.zoom_for("http://127.0.0.1:1/start")), (110, 100));
    }

    #[test]
    fn the_toolbar_hears_of_sound_only_when_it_changes() {
        let _turn = tabs::tests::turn();
        let (_, _sent, server) = start_with_window();
        let state = || json_of(&server.answer(&Request::new("/api/state")));
        let quiet = state();
        server.tab_plays(1, true);
        let loud = state();
        assert_ne!(loud["mark"], quiet["mark"]);
        assert_eq!((&quiet["tabs"][0]["sound"], &loud["tabs"][0]["sound"]), (&false.into(), &true.into()));
        let news = || *server.comps.news.0.lock().unwrap();
        let before = news();
        server.tab_plays(1, true);
        server.tab_plays(99, true);
        assert_eq!((news(), state()), (before, loud), "nothing new");
        // It may stop while it is muted.
        server.comps.mute(1, true);
        server.tab_plays(1, false);
        let t = &state()["tabs"][0];
        assert_eq!((&t["sound"], &t["muted"]), (&false.into(), &true.into()));
    }

    #[test]
    fn a_muted_tab_stays_muted_in_another_window() {
        let _turn = tabs::tests::turn();
        let (_, sent, server) = start_with_window();
        let get = |p: &str| json_of(&server.answer(&Request::new(p)));
        let muted = |id: &serde_json::Value| get(&format!("/api/tabs?id={id}"))["tabs"][0]["muted"].clone();
        for u in ["a", "b"] {
            get(&format!("/api/tabs/new?url=https%3A%2F%2F{u}.test%2F")); // 2, 3
        }
        get("/api/tabs/mute?id=2&on=1");
        sent();
        // A window of its own.
        let win = get("/api/window/new?move=2")["win"].clone();
        let new = get(&format!("/api/tabs?win={win}"))["tabs"][0]["id"].clone();
        assert_eq!(muted(&new), true);
        let all = sent();
        let at = |what: String| all.iter().position(|c| c.contains(&what)).unwrap_or_else(|| panic!("{what}: {all:?}"));
        assert!(at(format!("window {win} with {new} ")) < at(format!("in {win}: MuteTab {{ tab_id: {new}, on: true }}")), "{all:?}");
        // And back.
        let back = get(&format!("/api/tabs/move?win=1&id={new}&index=0"))["tab_id"].clone();
        assert_eq!(muted(&back), true);
        let all = sent();
        assert_eq!(all[..2], [format!("load {back} https://a.test/"), format!("MuteTab {{ tab_id: {back}, on: true }}")]);
        // One that isn't muted sends nothing about it.
        let win = get("/api/window/new?move=3")["win"].clone();
        let new = get(&format!("/api/tabs?win={win}"))["tabs"][0]["id"].clone();
        let back = get(&format!("/api/tabs/move?win=1&id={new}&index=0"))["tab_id"].clone();
        assert_eq!(muted(&back), false);
        assert!(!sent().iter().any(|c| c.contains("MuteTab")));
    }

    #[test]
    fn a_muted_tab_that_sleeps_is_muted_once_it_loads() {
        let _turn = tabs::tests::turn();
        let (_, _sent, server) = start_with_window();
        let ask = |s: &ServerHandle, p: &str| json_of(&s.answer(&Request::new(p)));
        for u in ["a", "b", "c"] {
            ask(&server, &format!("/api/tabs/new?url=https%3A%2F%2F{u}.test%2F"));
        }
        server.closing();
        let (_, sent, server) = start_with_window();
        let get = |p: &str| ask(&server, p);
        get("/api/tabs/reopen?all=1&instead=1"); // 2, 3 and 4, which is in front
        sent();
        get("/api/tabs/mute?id=2&on=1");
        get("/api/tabs/mute?id=3&on=1");
        assert_eq!(sent(), [""; 0], "there is no page yet");
        get("/api/tabs/split?id=2");
        assert_eq!(sent(), ["load 2 https://a.test/", "MuteTab { tab_id: 2, on: true }", "split 4 Some(2)"]);
        get("/api/tabs/activate?id=3");
        assert_eq!(sent(), ["load 3 https://b.test/", "MuteTab { tab_id: 3, on: true }", "split 3 Some(2)"]);
    }

    #[test]
    fn muting_is_not_written_down() {
        let _turn = tabs::tests::turn();
        let (_, sent, server) = start_with_window();
        let get = |p: &str| json_of(&server.answer(&Request::new(p)));
        get("/api/tabs/new?url=https%3A%2F%2Fa.test%2F"); // 2
        server.tab_plays(2, true);
        get("/api/tabs/mute?id=2&on=1");
        server.comps.save_tabs(false);
        let saved = std::fs::read_to_string(data_dir().join("tabs.json")).unwrap();
        assert!(saved.contains("a.test") && !saved.contains("\"muted\"") && !saved.contains("\"sound\""), "{saved}");
        // A second one of the same page, and it closed and opened again, are new.
        sent();
        get("/api/tabs/new?url=https%3A%2F%2Fa.test%2F"); // 3
        get("/api/tabs/close?id=2");
        get("/api/tabs/reopen");
        let tabs = get("/api/tabs")["tabs"].as_array().unwrap().clone();
        assert_eq!(tabs.iter().filter(|t| t["url"] == "https://a.test/").count(), 2);
        assert!(tabs.iter().all(|t| t["muted"] == false && t["sound"] == false), "{tabs:?}");
        assert!(!sent().iter().any(|c| c.contains("MuteTab")));
    }

    #[test]
    fn an_engine_that_cannot_mute() {
        let _turn = tabs::tests::turn();
        let (_, sent, server) = start_with_window();
        let get = |p: &str| json_of(&server.answer(&Request::new(p)));
        assert_eq!(get("/api/state")["can_mute"], true);
        server.no_mute();
        assert_eq!(get("/api/state")["can_mute"], false);
        assert_eq!(get("/api/tabs/mute?id=1&on=1")["error"], "this version of the web engine can't mute tabs");
        assert_eq!((get("/api/tabs")["tabs"][0]["muted"].clone(), sent().len()), (false.into(), 0));
    }

    #[test]
    fn a_tab_opened_while_wolflite_is_starting_is_loaded_once() {
        let _turn = tabs::tests::turn();
        // Requests are answered before the window is there and asks for its first tab.
        let (port, sent, server) = start_with_window();
        request(port, &format!("GET /api/tabs/new?url=https%3A%2F%2Fearly.test%2F HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"));
        let (_, id, url, _) = server.first_tabs().remove(0);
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
        assert_eq!(server.first_tabs()[0].2, format!("http://127.0.0.1:{port}/start"));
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
        assert_eq!(server.first_tabs()[0].2, "https://b.test/");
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
    fn pages_you_visited_are_there_on_the_next_start_unless_you_dont_want_that() {
        let _turn = tabs::tests::turn();
        isolate();
        HistoryFiles::forget();
        let get = |port: u16, p: &str| serde_json::from_str::<serde_json::Value>(body_of(&request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n")))).unwrap();
        let urls = |port: u16| get(port, "/api/history")["items"].as_array().unwrap().iter().map(|h| h["title"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        std::fs::write(HistoryFiles::imported(), r#"[{"title":"Imported","url":"https://old.test/","ts":5}]"#).unwrap();

        let start = || spawn(free_port()).unwrap();
        let first = start();
        first.comps.record_visit("https://a.test/", "A");
        first.comps.record_visit(&format!("http://127.0.0.1:{}/settings", first.port), "Settings");
        first.comps.record_visit("https://b.test/", "https://b.test/");
        assert_eq!(urls(first.port), ["https://b.test/", "A", "Imported"]);
        first.comps.save_visits(false);
        first.comps.record_visit("https://c.test/", "C");
        first.comps.save_visits(false);
        assert_eq!(HistoryFiles::load(true, "-", &[]).len(), 3, "not more than once a minute");
        first.closing();
        let second = start();
        assert_eq!(urls(second.port), ["C", "https://b.test/", "A", "Imported"], "each once");
        assert_eq!(get(second.port, "/api/recents")["recents"].as_array().unwrap().len(), 4, "on the start page too");

        // Without the setting nothing of it is on disk, and what was imported stays.
        get(second.port, "/api/tabs/setting/set?remember=0");
        second.comps.record_visit("https://d.test/", "D");
        second.closing();
        assert!(!HistoryFiles::visits().exists());
        assert_eq!(urls(start().port), ["Imported"]);
        get(second.port, "/api/tabs/setting/set?remember=1");
        second.closing();
        assert_eq!(HistoryFiles::load(true, "-", &[]).len(), 5, "switched on again, it is all there");
        get(second.port, "/api/history/clear");
        second.closing();
        assert!(HistoryFiles::load(true, "-", &[]).is_empty(), "cleared is cleared");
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
        // They come from the search engine you chose, if it has any.
        assert_eq!(json("/api/suggest?q=wolf")["engine"], "DuckDuckGo");
        json("/api/search/setting/set?engine=startpage");
        let v = json("/api/suggest?q=wolf+facts");
        assert_eq!((&v["web"], &v["engine"]), (&false.into(), &"Startpage".into()), "it has none, though they are on");
        assert_eq!(json("/api/suggest/setting")["on"], true);
        assert_eq!(json("/api/suggest/web?q=wolf+facts")["items"], serde_json::json!([]));
        assert_eq!(json("/api/search/setting/set?engine=duckduckgo")["error"], serde_json::Value::Null);
    }

    #[test]
    fn the_search_engine_is_chosen_by_the_app_only_and_saved() {
        use search::Engine;
        let _turn = tabs::tests::turn();
        let port = start_server();
        let get = |p: &str, hdr: &str| request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{hdr}\r\n"));
        let json = |p: &str| serde_json::from_str::<serde_json::Value>(body_of(&get(p, ""))).unwrap();
        let set = |q: &str| json(&format!("/api/search/setting/set?{q}"));
        let saved = || {
            let s = Settings::load();
            (s.search_engine, s.search_custom)
        };
        let page = "Origin: https://evil.example\r\nSec-Fetch-Site: cross-site\r\n";
        for p in ["/api/search?q=wolf", "/api/search/setting", "/api/search/setting/set?engine=bing"] {
            assert!(get(p, page).starts_with("HTTP/1.1 403"), "{p}");
        }
        let v = json("/api/search/setting");
        assert_eq!((&v["engine"], &v["custom"], &v["label"], &v["predicts"], &v["tor"], &v["error"]), (&"duckduckgo".into(), &"".into(), &"DuckDuckGo".into(), &true.into(), &false.into(), &serde_json::Value::Null));
        assert_eq!(v["choices"].as_array().unwrap().len(), 6);
        assert_eq!(v["choices"][1], serde_json::json!({ "name": "brave", "label": "Brave Search" }));

        assert_eq!(set("engine=custom")["error"], "add the address of your search engine first");
        assert_eq!(set("engine=brave")["label"], "Brave Search");
        assert_eq!(saved(), (Engine::Brave, String::new()));
        for (bad, why) in [
            ("", "unknown search engine"),
            ("engine=altavista", "unknown search engine"),
            ("custom=https%3A%2F%2Fa.test%2F%25s", "unknown search engine"),
            ("engine=custom&custom=http%3A%2F%2Fa.test%2F%25s", "the address has to start with https://"),
            ("engine=custom&custom=https%3A%2F%2Fa.test%2F", "the address needs %s once, where the words go"),
            ("engine=custom&custom=https%3A%2F%2F%25s", "that isn't a web address"),
        ] {
            let v = set(bad);
            assert_eq!((&v["error"], &v["engine"]), (&why.into(), &"brave".into()), "{bad}");
            assert_eq!(saved(), (Engine::Brave, String::new()), "{bad}");
        }
        let own = "https://www.a.test/find?q=%s";
        let v = set("engine=custom&custom=+HTTPS%3A%2F%2Fwww.a.test%2Ffind%3Fq%3D%25s");
        assert_eq!((&v["engine"], &v["custom"], &v["label"], &v["predicts"]), (&"custom".into(), &own.into(), &"a.test".into(), &false.into()));
        assert_eq!(json("/api/search?q=c%2B%2B+%26+%25s")["url"], "https://www.a.test/find?q=c%2B%2B%20%26%20%25s");
        // Another engine leaves the saved address alone, whatever comes with it.
        assert_eq!(set("engine=brave&custom=nonsense")["error"], serde_json::Value::Null);
        assert_eq!(saved(), (Engine::Brave, own.into()));
        assert_eq!(set("engine=custom")["engine"], "custom");
        // Saving the main settings form keeps both.
        let form = r#"{"exceptions":[],"sb_skip_categories":["sponsor"]}"#;
        request(port, &format!("POST /api/settings HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: {}\r\n\r\n{form}", form.len()));
        assert_eq!(saved(), (Engine::Custom, own.into()));
        assert_eq!(json("/api/search/setting")["engine"], "custom");
        // A window that hides your address has no choice.
        let c = Components::new();
        let v = c.search_setting(true, Some((Some("google"), None)));
        assert_eq!((&v["error"], &v["tor"], &v["engine"], &v["predicts"]), (&"a window that hides your address always searches with DuckDuckGo".into(), &true.into(), &"duckduckgo".into(), &true.into()));
        assert_eq!(c.settings.lock().unwrap().search_engine, Engine::Custom);
        assert_eq!(saved(), (Engine::Custom, own.into()));
        // A file from before this setting, or with something odd in it, keeps everything else.
        for (more, want) in [
            ("", (Engine::DuckDuckGo, "")),
            (r#","search_engine":"altavista""#, (Engine::DuckDuckGo, "")),
            (r#","search_engine":"custom""#, (Engine::DuckDuckGo, "")),
            (r#","search_engine":"custom","search_custom":"http://a.test/%s""#, (Engine::DuckDuckGo, "")),
            (r#","search_engine":"bing","search_custom":"https://a.test/%s""#, (Engine::Bing, "https://a.test/%s")),
        ] {
            std::fs::write(data_dir().join("settings.json"), format!(r#"{{"dim_on":true{more}}}"#)).unwrap();
            assert!(Settings::load().dim_on, "{more}");
            assert_eq!(saved(), (want.0, want.1.to_string()), "{more}");
        }
        Settings::default().save().unwrap();
    }

    #[test]
    fn a_search_from_the_toolbar_goes_to_the_tab() {
        let _turn = tabs::tests::turn();
        let (port, sent, _server) = start_with_window();
        let json = |p: &str| serde_json::from_str::<serde_json::Value>(body_of(&request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n")))).unwrap();
        json("/api/search/setting/set?engine=brave");
        sent();
        let want = "https://search.brave.com/search?q=a%26b%20c%2B%2B";
        assert_eq!(json("/api/search?q=a%26b+c%2B%2B"), serde_json::json!({ "url": want }));
        for (q, why) in [("", "nothing to search for"), ("?q=++&id=1", "nothing to search for"), ("?q=x&id=99", "no such tab"), ("?q=x&id=", "no such tab")] {
            assert_eq!(json(&format!("/api/search{q}"))["error"], why, "{q}");
        }
        assert_eq!(sent(), [""; 0], "the window is told nothing");
        assert_eq!(json("/api/search?q=a%26b+c%2B%2B&id=1"), serde_json::json!({ "ok": true, "url": want }));
        assert_eq!(sent(), [format!("NavigateTab {{ tab_id: 1, url: {want:?} }}")]);
        assert_eq!(json("/api/tabs")["tabs"][0]["url"], want);
        // Going to an address is as it was.
        assert_eq!(json("/api/tabs/navigate?id=1&url=https%3A%2F%2Fa.test%2F"), serde_json::json!({ "ok": true }));
        assert_eq!(sent(), [r#"NavigateTab { tab_id: 1, url: "https://a.test/" }"#]);
        assert_eq!(json("/api/tabs/navigate?id=99&url=https%3A%2F%2Fa.test%2F"), serde_json::json!({ "ok": true }));
        assert_eq!(sent(), [""; 0]);
        json("/api/search/setting/set?engine=duckduckgo");
    }

    #[test]
    fn no_page_builds_a_search_address_itself() {
        for f in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/assets")).unwrap().flatten() {
            let text = String::from_utf8_lossy(&std::fs::read(f.path()).unwrap_or_default()).into_owned();
            assert!(!text.contains("duckduckgo.com/?q="), "{:?}", f.path());
        }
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
    fn smartscreen_is_off_until_you_choose_it() {
        let _turn = tabs::tests::turn();
        let server = no_port(None);
        let get = |p: &str| json_of(&server.answer(&Request::new(p)));
        let v = get("/api/smartscreen");
        assert_eq!((v["on"].clone(), v["running"].clone(), v["supported"].clone()), (false.into(), false.into(), cfg!(windows).into()));
        let from_a_site = Request { site: Some("cross-site".into()), ..Request::new("/api/smartscreen/set?on=1") };
        assert_eq!(server.answer(&from_a_site).status, 403);
        assert!(!Settings::load().smartscreen);

        let v = get("/api/smartscreen/set?on=1");
        assert_eq!((v["on"].clone(), v["running"].clone(), v["restart"].clone()), (true.into(), false.into(), cfg!(windows).into()));
        assert!(Settings::load().smartscreen);
        assert_eq!(get("/api/smartscreen/set")["on"], true, "without a value nothing changes");
        // The settings form keeps it.
        let form = Request { body: r#"{"exceptions":[],"sb_skip_categories":[]}"#.into(), ..Request::new("/api/settings") };
        assert_eq!(json_of(&server.answer(&form))["ok"], true);
        assert!(Settings::load().smartscreen);
        assert_eq!(get("/api/smartscreen/set?on=0")["restart"], false);
        assert!(!Settings::load().smartscreen);
        // It can't be saved: the choice is what the file says. (A folder is in its place.)
        let file = data_dir().join("settings.json");
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir_all(file.join("in the way")).unwrap();
        let v = get("/api/smartscreen/set?on=1");
        std::fs::remove_dir_all(&file).unwrap();
        assert!(v["error"].as_str().unwrap().starts_with("could not save settings"), "{v}");
        assert_eq!(v["on"], false);
        assert_eq!(get("/api/smartscreen")["on"], false, "nor does it come back later");
        // A file from before there was the switch.
        std::fs::write(data_dir().join("settings.json"), r#"{"dim_on":true}"#).unwrap();
        assert!(Settings::load().dim_on && !Settings::load().smartscreen);
    }

    /// (Never by asking for /api/restart: that would start the test program again.)
    #[test]
    fn a_restart_waits_for_the_answer_and_happens_once() {
        let _turn = tabs::tests::turn();
        let server = no_port(None);
        let (tx, rx) = mpsc::channel();
        let restarting = || server.comps.restarting.load(std::sync::atomic::Ordering::Relaxed);
        let never = || -> Result<(), String> { panic!("started") };

        server.comps.update.lock().unwrap().busy = true;
        assert!(json_of(&restart(&server.comps, tx.clone(), never))["error"].is_string(), "during an update");
        server.comps.update.lock().unwrap().busy = false;

        assert_eq!(json_of(&restart(&server.comps, tx.clone(), || Err("no such file".into())))["error"], "no such file");
        assert!(!restarting() && rx.try_recv().is_err(), "WolfLite stays");

        let answer = restart(&server.comps, tx.clone(), || Ok(()));
        assert_eq!(json_of(&answer)["restarting"], true);
        assert!(restarting() && rx.try_recv().is_err(), "not before the answer is delivered");
        drop(answer);
        assert!(matches!(rx.try_recv(), Ok(ShellCommand::Quit)));

        assert!(json_of(&restart(&server.comps, tx, never))["error"].is_string(), "a second click");
        assert!(rx.try_recv().is_err());
        assert_eq!(json_of(&server.answer(&Request::new("/api/restart")))["error"], "only the desktop app can restart");

        // Nor does an update begin then. (There is none here, so nothing is downloaded.)
        let (tx, _rx) = mpsc::channel();
        let app = no_port(Some(tx));
        let update = || json_of(&app.answer(&Request::new("/api/update/apply")))["error"].clone();
        assert_eq!(update(), "no update available");
        app.comps.restarting.store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(update(), "WolfLite is restarting already");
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
        let server = start();
        let port = server.port;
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
        let r = by_page(&server, "/api/report-title?tab_id=1&title=PAYPAL", "https://evil.example");
        assert!(r.starts_with("HTTP/1.1 403"), "{r}");
        let r = by_page(&server, "/api/report-title?tab_id=1&tok=deadbeefdeadbeefdeadbeefdeadbeef&title=PAYPAL", "https://evil.example");
        assert!(r.starts_with("HTTP/1.1 403"), "{r}");
        assert!(!body_of(&get("/api/tabs", "")).contains("PAYPAL"));
        // a tab's own secret works; titles are capped and stripped of control characters
        let long = "x".repeat(500);
        let r = by_page(&server, &format!("/api/report-title?tab_id=1&tok={tok}&title=Hello%0A{long}"), "https://evil.example");
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        let tabs: serde_json::Value = serde_json::from_str(body_of(&get("/api/tabs", ""))).unwrap();
        let title = tabs["tabs"][0]["title"].as_str().unwrap();
        assert_eq!(title.chars().count(), 200);
        assert!(title.starts_with("Hellox"), "newline removed: {title}");
        // and the secret for tab 1 does not unlock another tab id
        let r = by_page(&server, &format!("/api/report-title?tab_id=2&tok={tok}&title=Nope"), "https://evil.example");
        assert!(r.starts_with("HTTP/1.1 403"), "{r}");
    }

    #[test]
    fn sponsorblock_answers_only_a_youtube_page_with_its_own_secret() {
        let _turn = tabs::tests::turn();
        let server = start();
        let port = server.port;
        let tok = {
            let r = request(port, &format!("GET /api/tab-token?id=1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"));
            serde_json::from_str::<serde_json::Value>(body_of(&r)).unwrap()["token"].as_str().unwrap().to_string()
        };
        let ask = |origin: &str, tok: &str| {
            by_page(&server, &format!("/api/sb/decision?video=abcdefghijk&t=1&tab_id=1&tok={tok}"), origin)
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
        let server = start();
        let port = server.port;
        let tok = tab1_token(port);
        let ask = |video: &str| {
            let r = by_page(&server, &format!("/api/sb/decision?video={video}&t=5&tab_id=1&tok={tok}"), "https://www.youtube.com");
            serde_json::from_str::<serde_json::Value>(body_of(&r)).unwrap()
        };
        assert_eq!(ask("lookupVid01")["reason"], "fetching", "a playing video that isn't cached is looked up");
        assert_eq!(ask("lookupVid01")["reason"], "not cached", "and only once, not on every poll");
        assert_eq!(ask("bad%21id%2Fx")["reason"], "not cached", "nothing is fetched for a malformed id");
    }

    #[test]
    fn videos_you_play_are_remembered_for_the_start_page_and_only_it_can_read_them() {
        let _turn = tabs::tests::turn();
        let server = start();
        let port = server.port;
        let tok = tab1_token(port);
        let play = |q: &str| {
            let r = by_page(&server, &format!("/api/sb/decision?tab_id=1&tok={tok}&{q}"), "https://www.youtube.com");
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
        let server = start();
        let port = server.port;
        let tok = tab1_token(port);
        let get = |p: &str, hdr: &str| request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{hdr}\r\n"));
        for u in ["https://example.com/a", "http://127.0.0.1:8090/start", "https://example.com/a", "https://example.org/b"] {
            assert!(get(&format!("/api/report-load?tab_id=1&url={}", u.replace(':', "%3A").replace('/', "%2F")), "").starts_with("HTTP/1.1 200"));
        }
        assert!(by_page(&server, &format!("/api/report-title?tab_id=1&tok={tok}&title=Example%20B"), "https://example.org").starts_with("HTTP/1.1 200"));
        let v: serde_json::Value = serde_json::from_str(body_of(&get("/api/recents", ""))).unwrap();
        let urls: Vec<&str> = v["recents"].as_array().unwrap().iter().map(|r| r["url"].as_str().unwrap()).collect();
        assert_eq!(urls, ["https://example.org/b", "https://example.com/a"]);
        assert_eq!(v["recents"][0]["title"], "Example B");

        // The usual order: loading starts, the title arrives, loading finishes.
        assert!(get("/api/report-load?tab_id=1&phase=start&url=https%3A%2F%2Fexample.net%2Fc", "").starts_with("HTTP/1.1 200"));
        let v: serde_json::Value = serde_json::from_str(body_of(&get("/api/recents", ""))).unwrap();
        assert_eq!(v["recents"][0]["url"], "https://example.org/b", "starting to load is not a visit yet");
        assert!(by_page(&server, &format!("/api/report-title?tab_id=1&tok={tok}&title=Example%20C"), "https://example.org").starts_with("HTTP/1.1 200"));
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
        let server = start();
        let port = server.port;
        let tok = tab1_token(port);
        let get = |p: &str, hdr: &str| request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{hdr}\r\n"));
        let json = |p: &str| serde_json::from_str::<serde_json::Value>(body_of(&get(p, ""))).unwrap();
        let load = |u: &str| get(&format!("/api/report-load?tab_id=1&url={}", u.replace(':', "%3A").replace('/', "%2F")), "");
        let say = |tok: &str, title: &str, playing: &str| by_page(&server, &format!("/api/report-title?tab_id=1&tok={tok}&title={title}&playing={playing}"), "https://www.youtube.com");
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

    /// Fails the try in a tab: the number of its warning.
    fn warned(server: &ServerHandle, tab: u64, secure: &str) -> String {
        server.secure_started(tab, &[secure]).unwrap();
        server.secure_failed(tab, https_first::Why::Refused).unwrap().0
    }

    #[test]
    fn the_https_first_switch_is_on_unless_you_say_otherwise_and_for_the_app_only() {
        let _turn = tabs::tests::turn();
        isolate();
        assert!(serde_json::from_str::<Settings>("{}").unwrap().https_first && Settings::default().https_first);
        let _ = std::fs::remove_file(Settings::path());
        let server = start();
        let get = |p: &str| json_of(&server.answer(&Request::new(p)));
        assert_eq!(get("/api/https-first"), serde_json::json!({ "on": true, "tor": false, "error": null }));
        assert!(server.secure_must("http://bank.example/") && server.secure_must("HTTP://bank.example/"));
        assert_eq!(get("/api/https-first?on=0")["on"], true, "only /set changes it");
        assert_eq!(get("/api/https-first/set?on=0")["on"], false);
        assert!(!Settings::load().https_first && !server.secure_must("http://bank.example/"));
        let id = get("/api/tabs/new?url=http%3A%2F%2Fbank.example%2F")["tab_id"].clone();
        assert_eq!(get(&format!("/api/tabs?id={id}"))["tabs"][0]["url"], "http://bank.example/", "off, all is as it was");
        assert_eq!(get("/api/https-first/set?on=1")["on"], true);
        for route in ["", "/set?on=0", "/page?n=1", "/continue?n=1", "/back?n=1"] {
            for from in ["Origin: https://evil.example\r\nSec-Fetch-Site: cross-site\r\n", "Sec-Fetch-Site: none\r\n"] {
                let r = self::get(server.port, &format!("/api/https-first{route}"), from);
                assert!(r.starts_with("HTTP/1.1 403"), "{route} {r}");
            }
        }
        assert!(get("/api/tabs/action?action=back-or-start")["error"].is_string());
    }

    #[test]
    fn the_warning_is_there_for_whoever_knows_its_number_only() {
        let _turn = tabs::tests::turn();
        let (tx, rx) = mpsc::channel();
        isolate();
        let server = ServerHandle::new(0, "wolf://localhost/start", Some(tx), false);
        let api = |p: &str| json_of(&server.answer(&Request::new(p)));
        let tab = api("/api/tabs/new?url=http%3A%2F%2Fbank.example%2Fa%3Fb%23c")["tab_id"].as_u64().unwrap();
        let id = warned(&server, tab, "https://bank.example/a?b#c");
        for (n, status) in [("", 404), ("?n=", 404), ("?n=0123456789abcdef0123456789abcdef", 404), (&*format!("?n={id}"), 200)] {
            for req in [Request::new(format!("/insecure{n}")), Request::from_scheme(format!("/insecure{n}"), false, None, String::new())] {
                let r = server.answer(&req);
                assert_eq!(r.status, status, "{n} {:?}", req.via);
                assert!(HARDENING.iter().all(|h| r.headers.contains(h)));
            }
        }
        let address = server.warning_address(&id);
        assert_eq!(address, format!("wolf://localhost/insecure?n={id}"));
        assert!(server.is_warning(&address) && !server.is_warning("wolf://localhost/insecure?n=1") && !server.is_warning(&format!("https://evil.example/insecure?n={id}")));
        assert_eq!(api(&format!("/api/https-first/page?n={id}")), serde_json::json!({ "url": "http://bank.example/a?b#c", "host": "bank.example", "why": "refused", "private": false }));

        // Its buttons.
        assert!(api(&format!("/api/https-first/back?n={id}"))["error"].is_string(), "no tab shows it yet");
        server.page_loads(tab, &address, true);
        rx.try_iter().for_each(drop);
        assert_eq!(api(&format!("/api/https-first/back?n={id}"))["ok"], true);
        let sent = format!("{:?}", rx.try_iter().collect::<Vec<_>>());
        assert!(sent.contains(&format!("TabAction {{ tab_id: {tab}, action: \"back-or-start\" }}")), "{sent}");
        for route in ["page", "continue", "back"] {
            assert!(api(&format!("/api/https-first/{route}?n=1"))["error"].is_string());
        }
        assert_eq!(api(&format!("/api/https-first/continue?n={id}"))["url"], "http://bank.example/a?b#c");
        assert!(!server.secure_must("http://bank.example/") && server.secure_must("http://other.example/"));
    }

    #[test]
    fn whatever_wolflite_opens_goes_to_https_first() {
        let _turn = tabs::tests::turn();
        let (port, sent, mut server) = start_with_window();
        let get = |p: &str| serde_json::from_str::<serde_json::Value>(body_of(&request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n")))).unwrap();
        server.open_first("http://first.example/x");
        assert_eq!(server.first_tabs()[0].2, "https://first.example/x");
        assert_eq!(get("/api/tabs")["tabs"][0]["url"], "https://first.example/x");
        assert_eq!(get("/api/state")["attempt"], "trying");
        server.secure_started(1, &["https://first.example/x"]).unwrap();
        server.secure_arrived(1, "https://first.example/x");
        assert!(get("/api/state")["attempt"].is_null());

        let first = |v: Vec<String>| v.into_iter().next().unwrap_or_default();
        get("/api/tabs/new?url=http%3A%2F%2Fa.example%2F");
        assert_eq!(first(sent()), "load 2 https://a.example/");
        get("/api/tabs/navigate?id=2&url=http%3A%2F%2Fb.example%2F");
        assert!(first(sent()).contains("NavigateTab { tab_id: 2, url: \"https://b.example/\" }"));
        assert_eq!(get("/api/tabs?id=2")["tabs"][0]["url"], "https://b.example/");
        get("/api/tabs/navigate?id=2&url=http%3A%2F%2F192.168.1.1%2F");
        assert!(first(sent()).contains("http://192.168.1.1/"));
        server.popup_blocked(2, "https://films.example/", "http://ads.example/", true);
        get("/api/popups/open");
        assert!(first(sent()).contains("NavigateTab { tab_id: 2, url: \"https://ads.example/\" }"));
        get("/api/tabs/new?url=http%3A%2F%2Fc.example%2F");
        sent();
        get("/api/window/new?url=http%3A%2F%2Fw.example%2F");
        assert_eq!(first(sent()), "window 2 with 4 https://w.example/");
        server.in_front(1);
        server.told_as(false, wl_channel::Command::Open { url: Some("http://told.example/".into()), private: false }).unwrap();
        assert_eq!(first(sent()), "load 5 https://told.example/");
        get("/api/tabs/close?id=5");
        sent();
        get("/api/tabs/reopen");
        assert_eq!(first(sent()), "load 6 https://told.example/", "(kept as http: see the next test)");
        get("/api/tabs/move?id=6&win=2");
        assert!(sent().contains(&"in 2: load 7 https://told.example/".into()));
        assert_eq!(server.comps.https.lock().unwrap().asked_for(7, "https://told.example/").as_deref(), Some("http://told.example/"));
    }

    #[test]
    fn a_tab_without_its_page_is_kept_with_the_address_you_asked_for() {
        let _turn = tabs::tests::turn();
        let file = data_dir().join("tabs.json");
        let _ = std::fs::remove_file(&file);
        Settings { restore_tabs: true, ..Settings::default() }.save().unwrap();
        let (port, _sent, server) = start_with_window();
        let get = |port: u16, p: &str| serde_json::from_str::<serde_json::Value>(body_of(&request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n")))).unwrap();
        for u in ["warned", "trying", "secure", "closed"] {
            get(port, &format!("/api/tabs/new?url=http%3A%2F%2F{u}.example%2F"));
        }
        let id = warned(&server, 2, "https://warned.example/");
        server.page_loads(2, &server.warning_address(&id), true);
        server.secure_started(4, &["https://secure.example/"]).unwrap();
        server.secure_arrived(4, "https://secure.example/");
        get(port, "/api/tabs/close?id=5");
        assert_eq!(server.comps.memory.lock().unwrap().closed[0].url, "http://closed.example/");
        assert_eq!(get(port, &format!("/api/https-first/continue?n={id}"))["ok"], true);
        server.closing();
        let written = std::fs::read_to_string(&file).unwrap();
        let v: serde_json::Value = serde_json::from_str(&written).unwrap();
        let open: Vec<_> = v["open"].as_array().unwrap().iter().map(|t| t["url"].as_str().unwrap()).collect();
        assert_eq!(open, ["http://warned.example/", "http://trying.example/", "https://secure.example/"]);
        let settings = std::fs::read_to_string(Settings::path()).unwrap();
        assert!(!written.contains(&id) && !written.contains("continued") && !settings.contains("warned.example"));

        // Woken up on the next start, they are tried securely again, whatever you continued to.
        let (port, sent, server) = start_with_window();
        assert!(server.secure_must("http://warned.example/"));
        get(port, "/api/tabs/activate?id=1");
        assert!(sent().contains(&"load 1 https://warned.example/".into()));
        let _ = std::fs::remove_file(&file);
        Settings::default().save().unwrap();
    }
}
