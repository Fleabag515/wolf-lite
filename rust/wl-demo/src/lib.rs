//! What is behind LiteWolf's own pages (toolbar, start page, settings and so on) and
//! everything it remembers: tabs, history, bookmarks, settings, add-ons.
//!
//! Every [`Request`] becomes a [`Response`] in one function that knows nothing of connections
//! (`answer`). On Linux the pages come from a scheme of LiteWolf's (see [`own`]), which the
//! shell answers with [`ServerHandle::answer_later`]: there is no port ([`in_process`]).
//! Elsewhere they come from a port of 127.0.0.1 ([`serve`]), which answers only them.
//! LiteWolf's scripts in websites can reach the few routes in PAGE_API with the secret of
//! their tab (on Linux by way of the shell). What is to be done with the window goes to the
//! shell as a [`ShellCommand`], and what LiteWolf's own processes ask each other for comes
//! over a channel (`told`).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

pub mod addons;
pub mod blocking;
pub mod bookmarks;
pub mod own;
mod place;
pub mod popups;
pub mod suggest;
pub mod tab_icon;
pub mod tabs;
pub mod tor;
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

/// LiteWolf's own pages, and what they are made with.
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
        "/passwords" => (HTML, packed!("passwords.html")),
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
    /// That list was looked at since only sponsors are skipped by default: see [`Settings::load`].
    #[serde(default)]
    pub sb_sponsor_default: bool,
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
    /// Windows: keep a Start menu shortcut so LiteWolf shows up in Start search.
    #[serde(default = "default_true")]
    pub start_menu: bool,
    /// Address bar: search predictions from DuckDuckGo as you type (not for addresses).
    #[serde(default = "default_true")]
    pub search_suggestions: bool,
    /// Keep the tabs that are open, and the ones closed lately, after LiteWolf closes.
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
    /// Linux: run add-ons, which is still being tried out. It counts from the next start on.
    #[serde(default)]
    pub try_addons: bool,
}

/// How LiteWolf itself looks: its toolbar, pages and menus, and what it tells websites that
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
    vec!["sponsor".to_string()]
}

/// The default up to 0.4.3: all there were. (Saved in any order.)
const OLD_SB_CATEGORIES: [&str; 7] = ["sponsor", "selfpromo", "interaction", "intro", "outro", "preview", "music_offtopic"];

impl Default for Settings {
    fn default() -> Self {
        Settings {
            exceptions: Vec::new(),
            sb_skip_categories: default_sb_categories(),
            sb_sponsor_default: true,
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
            try_addons: false,
            popup_sites: Vec::new(),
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
        s.new_sb_default();
        s
    }

    /// Who never changed what SponsorBlock skips gets the new default. Once: the mark is saved
    /// along with the next change, so all of them turned on after this stays as it is.
    fn new_sb_default(&mut self) {
        let list = &self.sb_skip_categories;
        if !std::mem::replace(&mut self.sb_sponsor_default, true) && list.len() == OLD_SB_CATEGORIES.len() && OLD_SB_CATEGORIES.iter().all(|c| list.iter().any(|l| l == c)) {
            self.sb_skip_categories = default_sb_categories();
        }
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
    /// Split view: `left` and `right` next to each other, one of them in front (the toolbar and the
    /// keys are for that one). `right: None`: only `left`, which is in front.
    SplitLayout { left: u64, right: Option<u64>, front: u64 },
    /// The tab goes from one of LiteWolf's pages to a website, or back. Sent by the shell itself.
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
    /// Has the shell got this far? If the last window was closed before, there is no reply.
    Staying { reply: Sender<Promise> },
    /// All that a [`Promise`] was about has been sent to the window (see [`ServerHandle::kept`]).
    Kept,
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
    /// Back / forward / reload the given tab (sent natively, never through the page).
    TabAction { tab_id: u64, action: String },
    /// Run JavaScript in one tab's webview (used by the page-to-app bridge).
    EvalScript { tab_id: u64, js: String },
    /// New YouTube settings (JSON) for every open tab's youtube.js.
    YouTube { json: String },
    /// Add (true) or remove (false) the Windows Start menu shortcut.
    StartMenu { on: bool },
    /// Is LiteWolf the default browser? `make`: it is to be, as far as the system lets a program do that.
    DefaultBrowser { make: bool, reply: Sender<DefaultBrowser> },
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
    /// The space for the pages has another size. Sent by the shell itself.
    Resized,
    /// Time to say whether a new window that a page asked for a moment ago opens (see
    /// wolf-shell/src/popup_guard.rs). Sent by the shell itself.
    PopupWaited { tab_id: u64 },
    /// Time to see whether the toolbar is still there. Sent by the shell itself.
    ToolbarCheck,
    /// Its process has ended. Sent by the shell itself.
    ToolbarGone,
    /// There is something to do about passwords (wolf-shell/src/passwords.rs). Sent by the shell
    /// itself; what it is about isn't in here, and never goes through the server.
    Passwords,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct DefaultBrowser {
    pub is: bool,
    /// It can't be made so from here: what to do instead.
    pub instead: Option<&'static str>,
    pub error: Option<String>,
}

/// With `--after-update`: it is no update, but the same LiteWolf that was started again for the
/// add-ons, and shows their page.
pub const TO_ADDONS: &str = "--to-addons";

/// For so long the address a tab was sent to is shown, if nothing comes of it.
const GOING_FOR: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Half {
    Left,
    Right,
}

/// Two tabs next to each other in a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Halves {
    left: u64,
    right: u64,
    /// The one of them that was in front last.
    front: u64,
}
impl Halves {
    fn of(&self, tab: u64) -> Option<Half> {
        match tab {
            t if t == self.left => Some(Half::Left),
            t if t == self.right => Some(Half::Right),
            _ => None,
        }
    }
    /// The one next to this one.
    fn beside(&self, tab: u64) -> u64 {
        if tab == self.left { self.right } else { self.left }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct TabInfo {
    pub id: u64,
    /// The window it is in.
    pub win: u64,
    pub url: String,
    pub title: String,
    pub active: bool,
    /// The half of the window it has in split view.
    pub split: Option<Half>,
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
    /// A page has come up in it. Until then `url` is only what it was opened with.
    pub there: bool,
    /// LiteWolf sent it to this address, and `url` is still what you see. (A page can cancel
    /// that, so this is only ever shown as what it is.)
    pub going_to: Option<String>,
    #[serde(skip)]
    pub going_since: Option<std::time::Instant>,
    /// The number of its icon, another one for each change. The toolbar then asks for it
    /// (/api/tabs/icon). None: nothing is known about it yet. (Set by `shown`.)
    pub icon: Option<u64>,
    #[serde(skip)]
    pub site_icon: tab_icon::TabIcon,
}

impl TabInfo {
    fn start_page(id: u64, win: u64, start_url: &str) -> TabInfo {
        TabInfo { id, win, url: start_url.to_string(), title: "New Tab".to_string(), active: true, split: None, asleep: false, title_url: String::new(), playing: None, there: false, going_to: None, going_since: None, icon: None, site_icon: Default::default() }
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
        let still = self.going_since.is_some_and(|t| t.elapsed() < GOING_FOR);
        TabInfo { url: self.address(), icon: self.site_icon.mark_at(&self.url), going_to: self.going_to.clone().filter(|_| still), ..self.clone() }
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
    /// Open tabs (chrome UI state); the native shell owns the webviews.
    pub tabs: Mutex<Vec<TabInfo>>,
    pub next_tab_id: Mutex<u64>,
    /// Per-tab secrets handed only to that tab's own page scripts. A web page
    /// cannot guess another tab's token, so it cannot act on another tab.
    pub tab_tokens: Mutex<std::collections::HashMap<u64, String>>,
    /// For each window in split view, the two tabs in it. (Locked after `tabs`, never before.)
    split_with: Mutex<std::collections::HashMap<u64, Halves>>,
    /// The tabs that were in front, the last one at the end.
    recent: Mutex<Vec<u64>>,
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
    /// An update is about to restart LiteWolf: what is open is written down for the new version.
    restarting: std::sync::atomic::AtomicBool,
    /// This run was started by an update.
    updated: bool,
    pub addons: addons::Addons,
    /// Add-ons work in this LiteWolf.
    runs_addons: bool,
    /// Persisted bookmarks; mirrored into the search index as Bookmark docs.
    pub bookmarks: Mutex<bookmarks::Bookmarks>,
    /// The address of the start page.
    start_url: String,
    /// The tab each window has made already for the next new one.
    ready_tab: Mutex<std::collections::HashMap<u64, u64>>,
    /// What was blocked on the page in each tab (popups.rs).
    blocked: Mutex<std::collections::HashMap<u64, popups::Blocked>>,
    icon_watch: Mutex<tab_icon::Watch>,
    /// Counts what happened, for those who wait for it (/api/state).
    news: (Mutex<u64>, std::sync::Condvar),
    pub update: Mutex<UpdateState>,
    /// Channel to the native shell — None in the standalone demo server.
    pub shell_tx: Option<Sender<ShellCommand>>,
    stay: Mutex<Stay>,
}

/// Whether what LiteWolf is asked to open will be there.
struct Stay {
    since: std::time::Instant,
    /// The window's event loop has run. Until then it is still starting.
    loop_ran: bool,
    /// There will be no window.
    failed: bool,
    /// How many were told that it stays, and what they asked for isn't open yet.
    promised: usize,
    /// The last window was closed: nothing opens here any more.
    ending: bool,
}

/// Longer than this no start takes: one that has no window then hangs.
const TO_START: Duration = Duration::from_secs(60);

/// LiteWolf has said that it stays, and doesn't close before this is kept: when it is dropped,
/// what was asked for has been sent to the window.
#[derive(Debug)]
pub struct Promise(Option<Sender<ShellCommand>>);
impl Drop for Promise {
    fn drop(&mut self) {
        if let Some(tx) = &self.0 {
            let _ = tx.send(ShellCommand::Kept);
        }
    }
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
        let scheme = start_url.starts_with(own::BASE);
        let mut bookmarks = bookmarks::Bookmarks::load(scheme);
        if scheme {
            own::move_saved(&mut bookmarks);
        }
        let mut memory = if settings.remember_tabs || after_update { tabs::TabMemory::load() } else { Default::default() };
        if after_update && !settings.remember_tabs {
            memory.forget_file(); // it was only for the restart
        }
        // The tabs from last time, only the front one loaded; without them, or if one of
        // LiteWolf's own pages was in front, the start page. After an update you go on where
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
            let site_icon = tab_icon::TabIcon::remembered(&t.url, &t.icon);
            open.push(TabInfo { id: i as u64 + 1, win, title_url: t.url.clone(), url: t.url, title: t.title, active: front, split: None, asleep: !front, playing: None, there: false, going_to: None, going_since: None, icon: None, site_icon });
        }
        for win in 1..=windows.len().max(1) as u64 {
            if !open.iter().any(|t| t.win == win && t.active) {
                open.push(TabInfo::start_page(open.len() as u64 + 1, win, start_url));
            }
        }
        let watched = std::mem::take(&mut memory.watched);
        let remember = settings.remember_tabs;
        let try_addons = settings.try_addons;
        let comps = Arc::new(Components {
            visits: Default::default(),
            visits_saved: Default::default(),
            sb,
            history: Mutex::new(if is_private() { Vec::new() } else { HistoryFiles::load(remember, start_url.trim_end_matches("start")) }),
            watched: Mutex::new(watched),
            settings: Mutex::new(settings),
            next_tab_id: Mutex::new(open.len() as u64),
            tabs: Mutex::new(open),
            tab_tokens: Mutex::new(Default::default()),
            split_with: Default::default(),
            recent: Default::default(),
            run: random_name(),
            windows: Mutex::new((1..=windows.len().max(1) as u64).map(|w| (w, 0)).collect()),
            next_window: std::sync::atomic::AtomicU64::new(windows.len().max(1) as u64 + 1),
            front: std::sync::atomic::AtomicU64::new(1),
            memory: Mutex::new(memory),
            restarting: Default::default(),
            updated: after_update && wl_update::pending_version(&data_dir()).as_deref() == Some(APP_VERSION),
            runs_addons: cfg!(windows) || cfg!(target_os = "linux") && !is_private() && try_addons,
            addons: if is_private() && cfg!(windows) && tor::port().is_none() { addons::Addons::load_private() } else if is_private() { Default::default() } else { addons::Addons::load() },
            bookmarks: Mutex::new(bookmarks),
            blocked: Default::default(),
            icon_watch: Default::default(),
            news: Default::default(),
            start_url: start_url.to_string(),
            ready_tab: Default::default(),
            update: Mutex::new(UpdateState::default()),
            shell_tx,
            stay: Mutex::new(Stay { since: std::time::Instant::now(), loop_ran: false, failed: false, promised: 0, ending: false }),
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
                            eprintln!("LiteWolf: could not look for newer add-ons: {e}");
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
        let tx = self.shell_tx.as_ref().filter(|_| self.runs_addons || cfg!(test)).ok_or("add-ons only work in LiteWolf for Windows so far")?;
        let (reply, answer) = mpsc::channel();
        tx.send(ShellCommand::Engine { op, reply }).map_err(|_| "LiteWolf is closing")?;
        answer.recv_timeout(Duration::from_secs(30)).unwrap_or_else(|_| Err("the engine didn't answer".into()))
    }

    /// One of LiteWolf's own pages, where they have a scheme.
    fn is_own_page(&self, url: &str) -> bool {
        self.start_url.starts_with(own::BASE) && own::path(url).is_some()
    }

    /// A page of an add-on you have, such as its settings.
    fn is_addon_page(&self, url: &str) -> bool {
        let id = url.strip_prefix(addons::SCHEME).and_then(|r| r.strip_prefix("://")).and_then(|r| r.split('/').next()).unwrap_or("");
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

    /// Does the window answer, and is it not about to close? What opens in a LiteWolf that is about
    /// to end is lost. Who asked is told nothing until that has happened, and then runs itself.
    ///
    /// While it is still starting nobody can answer. It is about to stay then, and what is opened
    /// waits until the window is there.
    fn is_staying(&self, patience: Duration) -> Result<Promise, &'static str> {
        let Some(tx) = &self.shell_tx else { return Ok(Promise(None)) };
        {
            let mut stay = self.stay.lock().unwrap();
            if stay.failed {
                return Err("it could not open its window");
            }
            if !stay.loop_ran && stay.since.elapsed() < TO_START {
                stay.promised += 1;
                return Ok(Promise(Some(tx.clone())));
            }
        }
        let (reply, staying) = mpsc::channel();
        let _ = tx.send(ShellCommand::Staying { reply });
        let said = staying.recv_timeout(patience);
        if matches!(said, Err(mpsc::RecvTimeoutError::Disconnected)) {
            std::thread::sleep(patience);
        }
        said.map_err(|_| "the window does not answer")
    }

    /// LiteWolf was started once more: with an address, that opens in a tab of the window
    /// you used last; without one it gets another window.
    fn started_again(&self, win: u64, url: Option<&str>, private: bool) -> serde_json::Value {
        let url = url.filter(|u| is_openable_url(u) || is_file_page(u));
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

    /// The bookmarks, to be shown: as they are now, whichever LiteWolf changed them.
    fn marks(&self) -> std::sync::MutexGuard<'_, bookmarks::Bookmarks> {
        let mut bs = self.bookmarks.lock().unwrap();
        bs.refresh();
        bs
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

    /// Opens a new tab in front of a window.
    fn open_tab(&self, win: u64, url: String) -> u64 {
        // A new tab the window has ready is only shown.
        let ready = Some(&url).filter(|u| **u == self.start_url).and_then(|_| self.ready_tab.lock().unwrap().remove(&win));
        let id = ready.unwrap_or_else(|| self.new_tab_id());
        {
            let mut tabs = self.tabs.lock().unwrap();
            tabs.iter_mut().filter(|t| t.win == win).for_each(|t| t.active = false);
            tabs.push(TabInfo { id, win, url, title: "New Tab".to_string(), active: true, split: None, asleep: ready.is_none(), title_url: String::new(), playing: None, there: ready.is_some(), going_to: None, going_since: None, icon: None, site_icon: Default::default() });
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
        let mut memory = self.memory.lock().unwrap();
        for (at, t) in gone.iter().enumerate().rev() {
            memory.note_closed(&t.shown(), at);
        }
        drop(memory);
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
        let (win, asleep) = {
            let mut tabs = self.tabs.lock().unwrap();
            let Some(t) = tabs.iter_mut().find(|t| t.id == id) else { return };
            (t.win, std::mem::take(&mut t.asleep).then(|| t.url.clone()))
        };
        let (halves, others) = self.halves_now(win);
        let made = asleep.is_some();
        self.tell(win, match asleep {
            Some(url) => ShellCommand::NewTab { tab_id: id, url, token: self.token_for(id) },
            None => ShellCommand::ActivateTab { tab_id: id },
        });
        // (One that is made now fills the window at first.)
        if let Some(h) = halves.filter(|_| made || others) {
            self.tell(win, ShellCommand::SplitLayout { left: h.left, right: Some(h.right), front: h.front });
        }
    }

    /// The two halves of a window in split view, now that maybe another tab is in front: that one
    /// takes the half that was in front before it. And whether they are other tabs than before.
    fn halves_now(&self, win: u64) -> (Option<Halves>, bool) {
        let mut tabs = self.tabs.lock().unwrap();
        let mut split = self.split_with.lock().unwrap();
        let before = split.get(&win).copied();
        if let Some(front) = tabs.iter().find(|t| t.win == win && t.active).map(|t| t.id) {
            let mut recent = self.recent.lock().unwrap();
            recent.retain(|r| *r != front && tabs.iter().any(|t| t.id == *r));
            recent.push(front);
            if let Some(h) = split.get_mut(&win) {
                match h.of(front) {
                    Some(_) => {}
                    None if h.front == h.right => h.right = front,
                    None => h.left = front,
                }
                h.front = front;
            }
        }
        let now = split.get(&win).copied();
        tabs.iter_mut().filter(|t| t.win == win).for_each(|t| t.split = now.and_then(|h| h.of(t.id)));
        (now, now.map(|h| (h.left, h.right)) != before.map(|h| (h.left, h.right)))
    }

    /// Puts a tab in front of its window. Gives that window.
    fn activate(&self, id: u64) -> Option<u64> {
        let win = {
            let mut tabs = self.tabs.lock().unwrap();
            // An unknown id (a tab that just closed, say) would leave no tab active and the window blank.
            let win = tabs.iter().find(|t| t.id == id)?.win;
            tabs.iter_mut().filter(|t| t.win == win).for_each(|t| t.active = t.id == id);
            win
        };
        self.show_tab(id);
        Some(win)
    }

    /// Split view on or off. `beside`: the tab that comes next to the one in front (or that leaves
    /// it). None: the one that was in front before it, or a new one if there is no other.
    fn split(&self, win: u64, beside: Option<u64>) -> Option<Option<u64>> {
        let front = self.active_in(win)?;
        let now = self.split_with.lock().unwrap().get(&win).copied();
        if let Some(h) = now {
            if beside.is_none_or(|b| h.of(b).is_some()) {
                self.split_with.lock().unwrap().remove(&win);
                self.halves_now(win);
                self.tell(win, ShellCommand::SplitLayout { left: front, right: None, front });
                return Some(None);
            }
        }
        let other = beside.or_else(|| {
            let tabs = self.tabs.lock().unwrap();
            let here: Vec<u64> = tabs.iter().filter(|t| t.win == win).map(|t| t.id).collect();
            let at = here.iter().position(|t| *t == front)?;
            self.recent.lock().unwrap().iter().rev().chain(here.get(at + 1)).chain(here[..at].last()).copied().find(|t| *t != front && here.contains(t))
        });
        let Some(other) = other else {
            // (the new one takes the right half, which nobody has yet)
            self.split_with.lock().unwrap().insert(win, Halves { left: front, right: 0, front: 0 });
            return Some(Some(self.open_tab(win, self.start_url.clone())));
        };
        if other == front || !self.tabs.lock().unwrap().iter().any(|t| t.id == other && t.win == win) {
            return None;
        }
        let h = match now {
            Some(h) if h.front == h.right => Halves { left: other, ..h },
            Some(h) => Halves { right: other, ..h },
            None => Halves { left: front, right: other, front },
        };
        self.split_with.lock().unwrap().insert(win, h);
        self.halves_now(win);
        // A tab that is still asleep has to be loaded before it can be shown.
        if self.tabs.lock().unwrap().iter().any(|t| t.id == other && t.asleep) {
            self.show_tab(other);
        } else {
            self.tell(win, ShellCommand::SplitLayout { left: h.left, right: Some(h.right), front });
        }
        Some(Some(other))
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
                let site_icon = tab_icon::TabIcon::remembered(&t.url, &t.icon);
                tabs.insert(at, TabInfo { id, win, title_url: t.url.clone(), url: t.url, title: t.title, active: i == front, split: None, asleep: true, playing: None, there: false, going_to: None, going_since: None, icon: None, site_icon });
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
        // Split view ends with either of its tabs, and the other one stays.
        let beside = self.split_with.lock().unwrap().values().find(|h| h.of(id).is_some()).map(|h| h.beside(id));
        let win = {
            let mut tabs = self.tabs.lock().unwrap();
            let i = tabs.iter().position(|t| t.id == id)?;
            let win = tabs[i].win;
            let at = tabs[..i].iter().filter(|t| t.win == win).count();
            let closed = tabs.remove(i);
            if note {
                self.memory.lock().unwrap().note_closed(&closed.shown(), at);
            }
            // The tab that moves into its place is shown next, or the one before it if it was
            // the last one.
            if closed.active {
                let mut others: Vec<&mut TabInfo> = tabs.iter_mut().filter(|t| t.win == win).collect();
                let last = others.len().wrapping_sub(1);
                let at = others.iter().position(|t| Some(t.id) == beside).unwrap_or(at.min(last));
                if let Some(next) = others.get_mut(at) {
                    next.active = true;
                    activate = Some(next.id);
                }
            }
            win
        };
        if beside.is_some() {
            self.split_with.lock().unwrap().remove(&win);
            self.halves_now(win);
        }
        self.tell(win, ShellCommand::CloseTab { tab_id: id });
        if let Some(a) = activate {
            self.show_tab(a);
        }
        if let Some(front) = beside.and_then(|_| activate.or_else(|| self.active_in(win))) {
            self.tell(win, ShellCommand::SplitLayout { left: front, right: None, front });
        }
        activate
    }

    /// Puts a tab at place `index` (not counting itself; past the end: last) among the tabs of
    /// a window. In another window than its own it is loaded anew and shown, and its old
    /// window closes if it was the only one there. Returns its number, which is another one then.
    fn move_tab(&self, id: u64, win: u64, index: usize) -> Option<u64> {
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
            let (from, url, title, site_icon, new) = (tabs[i].win, tabs[i].address(), tabs[i].title.clone(), tabs[i].site_icon.clone(), self.new_tab_id());
            tabs.iter_mut().filter(|t| t.win == win).for_each(|t| t.active = false);
            let at = place(&tabs);
            tabs.insert(at, TabInfo { id: new, win, title_url: url.clone(), url, title, active: true, split: None, asleep: true, playing: None, there: false, going_to: None, going_since: None, icon: None, site_icon });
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

    fn toolbar_state(&self, win: u64) -> serde_json::Value {
        let (bar, marks) = (self.marks_bar(), self.marks().rev);
        serde_json::json!({ "run": self.run, "tabs": self.tabs_in(win), "windows": self.windows.lock().unwrap().len(), "dim": self.dim_state(), "update": self.update_state(), "marks": marks, "bar": bar, "private": is_private(), "tor": tor::told(), "popup": self.blocked_in(win) })
    }

    /// What was blocked on the page in front.
    fn blocked_in(&self, win: u64) -> Option<serde_json::Value> {
        let front = self.active_in(win)?;
        self.blocked.lock().unwrap().get(&front).map(popups::Blocked::told)
    }

    /// Changes the settings about pop-ups.
    fn set_popups(&self, change: impl FnOnce(&mut Settings)) -> Result<(), String> {
        let mut st = self.settings.lock().unwrap();
        let mut new = st.clone();
        change(&mut new);
        new.save().map_err(|e| format!("could not save settings: {e}"))?;
        *st = new;
        Ok(())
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
        chosen.unwrap_or_else(|| !self.marks().tree().is_empty())
    }

    /// The open tabs, each with the address to show for it.
    fn shown_tabs(&self) -> Vec<TabInfo> {
        self.tabs.lock().unwrap().iter().map(TabInfo::shown).collect()
    }

    fn tabs_in(&self, win: u64) -> Vec<TabInfo> {
        let mut tabs = self.tabs.lock().unwrap();
        // (the toolbar asks for these at least twice a second)
        tabs.iter_mut().for_each(|t| t.site_icon.catch_up(Instant::now()));
        tabs.iter().filter(|t| t.win == win).map(TabInfo::shown).collect()
    }
    fn active_in(&self, win: u64) -> Option<u64> {
        self.tabs.lock().unwrap().iter().find(|t| t.win == win && t.active).map(|t| t.id)
    }

    /// Writes down what is open, if the setting says so (`now`: LiteWolf is closing).
    fn save_tabs(&self, now: bool) {
        if !self.settings.lock().unwrap().remember_tabs && !self.restarting.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let (open, watched) = (self.shown_tabs(), self.watched.lock().unwrap().clone());
        if let Err(e) = self.memory.lock().unwrap().save(&open, &watched, now) {
            eprintln!("LiteWolf: could not save the open tabs: {e}");
        }
    }

    /// Writes down the pages visited, if the setting says so: at most once a minute, unless
    /// `now` (LiteWolf is closing).
    fn save_visits(&self, now: bool) {
        let visits = self.visits.load(std::sync::atomic::Ordering::Relaxed);
        let mut saved = self.visits_saved.lock().unwrap();
        if visits == saved.0 || !now && now_secs() < saved.1 + 60 || !self.settings.lock().unwrap().remember_tabs {
            return;
        }
        let newest: Vec<HistoryEntry> = self.history.lock().unwrap().iter().take(HistoryFiles::VISITS_MAX).cloned().collect();
        match serde_json::to_vec(&newest).map_err(Into::into).and_then(|v| write_atomic(&HistoryFiles::visits(), &v)) {
            Ok(()) => *saved = (visits, now_secs()),
            Err(e) => eprintln!("LiteWolf: could not save the history: {e}"),
        }
    }

    fn going(&self, tab_id: u64, to: Option<&str>) {
        if let Some(tab) = self.tabs.lock().unwrap().iter_mut().find(|t| t.id == tab_id) {
            if to.is_none() && tab.going_to.is_none() {
                return;
            }
            tab.going_to = to.map(str::to_string);
            tab.going_since = to.map(|_| std::time::Instant::now());
        }
        self.touch();
    }

    /// Another page is in the tab, `url` (`started`), or it has finished loading.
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
            if tab.title_url == url && !tab.title.is_empty() {
                title = Some(tab.title.clone());
            }
            tab.url = url.to_string();
            tab.there = true;
            if started {
                tab.going_to = None;
            }
        }
        if !started && !url.strip_prefix(addons::SCHEME).is_some_and(|r| r.starts_with(':')) {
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

    /// The page at `page`, in this tab, declares this icon (empty: none; or, on a second line, also
    /// the next best). Is that news for the toolbar? Both come from the web engine: `page` can be relied on, `icon` can't at all.
    fn page_icon(&self, tab_id: u64, page: &str, icon: &str) -> bool {
        let Some(site) = tab_icon::origin_of(page).filter(|s| Some(s) != tab_icon::origin_of(&self.start_url).as_ref()) else { return false };
        // The toolbar has no blocker of its own: this must not become a way around it.
        let stopped = |i: &str| !i.starts_with("data:") && blocking::stops(i, page, false) && !self.blocking_disabled_for(page);
        let icon = tab_icon::icon_addresses(page, icon, tor::port().is_some(), |i| !stopped(i));
        let mut tabs = self.tabs.lock().unwrap();
        // (a page that is gone may still be heard)
        let tab = tabs.iter_mut().find(|t| t.id == tab_id).filter(|t| tab_icon::origin_of(&t.url).as_ref() == Some(&site));
        tab.is_some_and(|t| t.site_icon.set(site, icon.as_deref(), Instant::now()))
    }

    /// The site in a tab, the addresses to try for its icon, the best first, and in how many
    /// seconds to ask again (0: not needed).
    fn icons_for(&self, tab_id: u64) -> (String, Vec<String>, u64) {
        let known = self.tabs.lock().unwrap().iter().find(|t| t.id == tab_id).and_then(|t| Some((tab_icon::origin_of(&t.url)?, t.site_icon.clone())));
        let Some((site, icon)) = known.filter(|(s, _)| Some(s) != tab_icon::origin_of(&self.start_url).as_ref()) else { return Default::default() };
        if let Some(wait) = self.icon_watch.lock().unwrap().ask(&site, Instant::now()) {
            return (site, Vec::new(), wait.as_secs() + 1);
        }
        let icons = icon.candidates(&site, tor::port().is_some());
        (site, icons, 0)
    }

    /// Record a visit. `title` is the page's title when it is already known, else the address.
    fn record_visit(&self, url: &str, title: &str) {
        // LiteWolf's own pages are not something you visited.
        if is_private() || url.starts_with(self.start_url.trim_end_matches("start")) {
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
/// /api/ is for LiteWolf's own pages and the shell, and is never reachable from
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
    /// Whoever can reach the port: LiteWolf's own pages, scripts, other programs and, in a
    /// browser, any website. The headers say which.
    Port,
    /// A script of LiteWolf's in a web page, by way of the shell and not of the port. The
    /// shell says what page it is (`origin`), which the page can't forge.
    Page,
    /// LiteWolf's scheme (see [`own`]). `own`: the shell says that it comes from a tab, or the
    /// toolbar, that shows one of LiteWolf's own pages. `key`: it brought [`own::key`].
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
    /// One that says nothing about who asks, as LiteWolf itself does.
    pub fn new(path: impl Into<String>) -> Self {
        Request { via: Via::Port, path: path.into(), host: None, origin: None, site: None, gzip: false, body: String::new() }
    }

    /// From a script of LiteWolf's in the page at `origin` (see [`Via::Page`]).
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

/// Do LiteWolf's scripts in web pages ask over the port? On Linux they go through the shell
/// (`install_bridge` there), so nothing in a web page has any business with the port. Elsewhere
/// they use fetch(), and a website that isn't local has to be let in for that.
const PAGES_USE_HTTP: bool = !cfg!(target_os = "linux");

/// Decide whether a request may be served. `Ok(cors)` = serve it (and, if
/// `cors`, let any origin read the reply); `Err` = reject with 403.
///
/// - A script in a web page gets the page-facing endpoints from the shell, and nothing else.
/// - Over the scheme, whatever does or tells something needs both: a page of LiteWolf's own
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
        return if may { Ok(false) } else { Err("only for LiteWolf's own pages") };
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

/// Behind Tor, the toolbar loads no picture unencrypted (.onion sites are encrypted anyway), and
/// that also goes for where a site's icon redirects to, which only the web engine can see.
fn toolbar_pictures(tor: bool) -> Option<(&'static str, &'static str)> {
    tor.then_some(("Content-Security-Policy", "img-src 'self' wolf: data: https: http://*.onion:*"))
}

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

/// The address of a page that is a file on this computer (file:///...html). Only what LiteWolf is
/// started with may be one: no website and no add-on opens files.
pub fn is_file_page(u: &str) -> bool {
    let Some(path) = url::Url::parse(u).ok().filter(|u| u.scheme() == "file" && u.host().is_none()).map(|u| u.path().to_ascii_lowercase()) else { return false };
    // (two slashes: on Windows, another computer's)
    !path.starts_with("//") && [".html", ".htm"].iter().any(|end| path.ends_with(end)) && !u.chars().any(|c| c.is_whitespace() || c.is_control())
}

pub use place::{carry_over, usual_data_dirs};

/// The per-user folder that holds LiteWolf's data: settings, bookmarks, imported
/// history, caches and the web engine's profile (cookies, site storage).
///   Windows  %APPDATA%\LiteWolf
///   macOS    ~/Library/Application Support/LiteWolf
///   Linux    $XDG_DATA_HOME/litewolf  (default ~/.local/share/litewolf)
/// (LiteWolf in there, until it is renamed; see place.rs.)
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
        let dir = overridden.clone().unwrap_or_else(place::usual);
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

/// Deletes a file with something LiteWolf remembers. A private window leaves it alone: it
/// belongs to the other windows.
pub(crate) fn remove_kept(path: &std::path::Path) {
    if !is_private() {
        let _ = std::fs::remove_file(path);
    }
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
    match read_json(path) {
        Ok(v) => v.unwrap_or_default(),
        Err(Unreadable::Not(e)) => {
            eprintln!("LiteWolf: cannot read {}: {e}; leaving it untouched", path.display());
            blocked_files().lock().unwrap_or_else(|e| e.into_inner()).insert(path.to_path_buf());
            T::default()
        }
        Err(Unreadable::Broken(why)) => {
            quarantine(path, &why);
            T::default()
        }
    }
}

/// Why a data file could not be read.
#[derive(Debug)]
enum Unreadable {
    /// It could not be opened or read.
    Not(String),
    /// There is something else in it.
    Broken(String),
}

/// What [`load_json`] reads. None: the file is missing or empty.
fn read_json<T: serde::de::DeserializeOwned>(path: &std::path::Path) -> Result<Option<T>, Unreadable> {
    let mut bytes = None;
    for attempt in 0..3 {
        match std::fs::read(path) {
            Ok(b) => {
                bytes = Some(b);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) if attempt < 2 => std::thread::sleep(Duration::from_millis(60)),
            Err(e) => return Err(Unreadable::Not(e.to_string())),
        }
    }
    let bytes = bytes.unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    if text.trim().is_empty() {
        return Ok(None);
    }
    serde_json::from_str(text).map(Some).map_err(|e| Unreadable::Broken(e.to_string()))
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
        Ok(()) => eprintln!("LiteWolf: {} was unreadable ({why}); kept as {}", path.display(), dest.display()),
        Err(e) => {
            eprintln!("LiteWolf: {} is unreadable ({why}) and could not be set aside ({e}); not overwriting it", path.display());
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

/// The port of the LiteWolf that a private window was opened from; 0 in any other window.
/// A private window is a process of its own. It has your settings and bookmarks, starts
/// without your history, tabs and add-ons, and writes nothing down.
static PRIVATE_OF: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// That LiteWolf, and whether it has a channel (an older version only has the port).
static OPENER: std::sync::OnceLock<(wl_channel::Which, bool)> = std::sync::OnceLock::new();

pub fn go_private(opened_from: u16, opener: wl_channel::Which, has_channel: bool) {
    PRIVATE_OF.store(opened_from.max(1).into(), std::sync::atomic::Ordering::Relaxed);
    let _ = OPENER.set((opener, has_channel));
}
pub fn opener_channel() -> Option<&'static wl_channel::Name> {
    OPENER.get().filter(|o| o.1).map(|o| &o.0.name)
}
pub fn is_private() -> bool {
    opened_from().is_some()
}
pub fn opened_from() -> Option<u16> {
    u16::try_from(PRIVATE_OF.load(std::sync::atomic::Ordering::Relaxed)).ok().filter(|p| *p != 0)
}
/// Has the window it was opened from make this change, if that is still open. `path`: the same
/// as a request, for one without a channel. That is an older version, which would not know of a
/// change made here, and would undo it with its next one: if it is open and can't be reached,
/// the answer is an error.
fn ask_opener(change: &wl_channel::Bookmark, path: &str) -> Result<serde_json::Value, wl_channel::Failed> {
    let Some((opener, has_channel)) = OPENER.get() else {
        return Err(wl_channel::Failed::NotTold(std::io::ErrorKind::NotFound.into()));
    };
    if *has_channel {
        return opener.ask(&wl_channel::Command::Bookmark(change.clone()), Duration::from_secs(3));
    }
    let answer = ask_port(path);
    if answer.is_ok() {
        return answer;
    }
    // (it may be closing just now)
    for _ in 0..10 {
        if opener.has_ended() {
            return answer;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(serde_json::json!({ "error": "The other LiteWolf window can't be reached, so your bookmarks were not changed." }))
}
fn ask_port(path: &str) -> Result<serde_json::Value, wl_channel::Failed> {
    use wl_channel::Failed;
    let patience = Duration::from_secs(3);
    let port = PRIVATE_OF.load(std::sync::atomic::Ordering::Relaxed);
    let answer = wl_net::get(&format!("http://127.0.0.1:{port}{path}")).timeout(patience).call().map_err(|e| match e {
        wl_net::ureq::Error::Status(..) => Failed::Refused(e.to_string()),
        _ if e.kind() == wl_net::ureq::ErrorKind::ConnectionFailed => Failed::NotTold(std::io::Error::other(e.to_string())),
        _ => Failed::NoAnswer(std::io::Error::other(e.to_string())),
    })?;
    let answer = answer.into_string().map_err(Failed::NoAnswer)?;
    serde_json::from_str(&answer).map_err(|e| Failed::NoAnswer(e.into()))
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

/// How this LiteWolf is updated (see [`wl_update::kind`]).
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
    fn load(visits: bool, own: &str) -> Vec<HistoryEntry> {
        let mut all: Vec<HistoryEntry> = if visits { load_json(&Self::visits()) } else { Vec::new() };
        let here: std::collections::HashSet<(u64, String)> = all.iter().map(|h| (h.ts, h.url.clone())).collect();
        all.extend(load_json::<Vec<HistoryEntry>>(&Self::imported()).into_iter().filter(|h| !here.contains(&(h.ts, h.url.clone()))));
        all.retain(|h| !h.url.starts_with(own)); // (they used to be in it)
        all.sort_by_key(|h| std::cmp::Reverse(h.ts));
        all
    }
    /// Only for [`own::move_saved`]: takes out LiteWolf's own pages with the addresses they had.
    fn leave_out(old_ports: &[u16]) -> Result<(), String> {
        for file in [Self::visits(), Self::imported()] {
            // (One that is broken is set aside when it is loaded.)
            let mut all: Vec<HistoryEntry> = match read_json(&file) {
                Ok(all) => all.unwrap_or_default(),
                Err(Unreadable::Broken(_)) => continue,
                Err(Unreadable::Not(why)) => return Err(why),
            };
            let before = all.len();
            all.retain(|h| own::old_page(&h.url, old_ports).is_none());
            if all.len() != before {
                serde_json::to_vec(&all).map_err(Into::into).and_then(|v| write_atomic(&file, &v)).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
    fn forget_visits() {
        remove_kept(&Self::visits());
    }
    fn forget() {
        remove_kept(&Self::imported());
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
const QUIET: &[&str] = &["/api/state", "/api/tabs", "/api/sb/decision", "/api/suggest", "/api/suggest/web", "/api/watching", "/api/addons/icon", "/api/tabs/icon", "/api/tor", "/api/default-browser"];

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

/// The answer to a request, wherever it came from: everything LiteWolf serves goes through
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

    if let Some((kind, page)) = page(route) {
        let mut r = if matches!(req.via, Via::Scheme { .. }) && kind.starts_with("text/html") {
            Response::text(200, kind, &own::with_key(&page.text()))
        } else {
            Response::packed(kind, page, req.gzip)
        };
        if route == "/chrome" {
            r.headers.extend(toolbar_pictures(tor::port().is_some()));
        }
        return r;
    }
    if is_private() && route.starts_with("/api/addons/") && !matches!(route, "/api/addons/open" | "/api/addons/icon") {
        return json_err("add-ons are chosen in a normal window");
    }
    if is_private() && matches!(route, "/api/import/run" | "/api/update/apply" | "/api/start-menu/set" | "/api/default-browser/set") {
        return json_err("this is done in a normal window");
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
            let Some(there) = comps.activate(id) else { return json_err("no such tab") };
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
            json_ok(serde_json::json!({ "supported": comps.runs_addons && !is_private(), "addons": list, "scheme": addons::SCHEME,
                // (only said where it is a choice)
                "try": Some(comps.settings.lock().unwrap().try_addons).filter(|_| cfg!(target_os = "linux") && !is_private()) }))
        }

        // Linux: ?on=1 or 0. From the next start on.
        "/api/addons/try" => {
            let mut st = comps.settings.lock().unwrap();
            let new = Settings { try_addons: query_get(&params, "on") == Some("1"), ..st.clone() };
            match new.save() {
                Ok(()) => {
                    *st = new;
                    json_ok(serde_json::json!({ "ok": true, "restart": st.try_addons != comps.runs_addons }))
                }
                Err(e) => json_err(&format!("could not save settings: {e}")),
            }
        }

        // Starts LiteWolf again, with the tabs that are open, and the Add-ons page in front.
        "/api/addons/restart" => {
            let Some(tx) = comps.shell_tx.clone() else { return json_err("this is done by the desktop app") };
            if let Err(e) = wl_update::running_binary().and_then(|exe| wl_update::spawn_detached(&exe, &["--after-update", TO_ADDONS])) {
                return json_err(&format!("LiteWolf could not start itself again ({e}). Close it and open it again"));
            }
            comps.restarting.store(true, std::sync::atomic::Ordering::Relaxed);
            // (whoever asked hears of it before LiteWolf is gone)
            json_ok(serde_json::json!({ "ok": true })).then(move || drop(tx.send(ShellCommand::Quit)))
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
            let url = format!("{}://{}/{page}", addons::SCHEME, a.engine_id);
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

        // ?id=TAB: what the toolbar loads as its icon. The addresses are the website's choice, only
        // looked through by tab_icon.rs: they may be the src of an <img> and nothing else.
        "/api/tabs/icon" => {
            let (site, icons, wait) = comps.icons_for(query_get(&params, "id").and_then(|v| v.parse().ok()).unwrap_or(0));
            json_ok(serde_json::json!({ "site": site, "icons": icons, "wait": wait }))
        }

        // Tabs you can get back: closed ones, and the ones from last time.
        "/api/tabs/closed" => {
            let m = comps.memory.lock().unwrap();
            json_ok(serde_json::json!({ "last": m.last, "last_ts": m.last_ts, "closed": m.closed }))
        }

        // ?id=N opens that one again (with &here=1 the page that asked goes there itself),
        // ?all=1 every tab from last time; without either, whatever was closed last
        // (Ctrl+Shift+T). &instead=TAB closes that tab afterwards, if it is one of
        // LiteWolf's own pages: the start page the tabs were brought back from.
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

        // What happens to tabs when LiteWolf closes: GET state, /set?remember=0|1 and/or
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
            // Only when it is switched off: asking how it stands deletes nothing.
            if route == "/api/tabs/setting/set" && query_get(&params, "remember").is_some() && !remember && save_error.is_none() {
                comps.memory.lock().unwrap().forget_file();
                HistoryFiles::forget_visits();
                *comps.visits_saved.lock().unwrap() = (u64::MAX, 0); // all of it, once it is on again
            }
            json_ok(serde_json::json!({ "remember": remember, "restore": restore, "error": save_error }))
        }

        // Split view on or off: see `split`. ?id=TAB: with that one.
        "/api/tabs/split" => {
            let id: Option<u64> = query_get(&params, "id").and_then(|v| v.parse().ok());
            let there = id.and_then(|id| comps.tabs.lock().unwrap().iter().find(|t| t.id == id).map(|t| t.win)).unwrap_or(win);
            json_ok(match comps.split(there, id) {
                Some(beside) => serde_json::json!({ "ok": true, "split_with": beside }),
                None => serde_json::json!({ "ok": false }),
            })
        }

        "/api/tabs/navigate" => {
            let id: u64 = query_get(&params, "id").and_then(|v| v.parse().ok()).unwrap_or(0);
            let url = query_get(&params, "url").unwrap_or("").to_string();
            // Its address stays what it is until the page is there (see `tab_goes_to`). But one
            // that is asleep has no page: it is loaded with this address when you switch to it.
            let there = comps.tabs.lock().unwrap().iter_mut().find(|t| t.id == id).map(|t| {
                if t.asleep {
                    t.url = url.clone();
                }
                t.win
            });
            if let Some(there) = there {
                comps.tell(there, ShellCommand::NavigateTab { tab_id: id, url });
            }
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
            let (x, y, w, h) = (n("x").min(8000), n("y").clamp(40, 8000), n("w").min(8000), n("h").min(1200));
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
            let url = match moved {
                Some(id) => comps.tabs.lock().unwrap().iter().find(|t| t.id == id).map(TabInfo::address),
                None => query_get(&params, "url").filter(|u| is_openable_url(u)).map(str::to_string),
            };
            if is_private() {
                let sent = comps.tell(win, ShellCommand::PrivateWindow { url: url.unwrap_or_default(), tor: tor::port().is_some(), instead: false });
                return json_ok(serde_json::json!({ "ok": sent }));
            }
            let new = comps.open_window(url, at);
            if let Some(id) = moved {
                comps.close(id, false);
            }
            json_ok(serde_json::json!({ "ok": true, "win": new }))
        }

        // LiteWolf was started once more. (That uses the channel, see `told`; an older version this.)
        // (Who asks waits 5 seconds. What is said no to must not open later all the same. On Linux
        // only tests ask here: there is no port.)
        "/api/window/start" => match comps.is_staying(Duration::from_secs(4)) {
            Ok(_promise) => json_ok(comps.started_again(win, query_get(&params, "url"), query_get(&params, "private") == Some("1"))),
            Err(why) => json_ok(serde_json::json!({ "error": why })),
        },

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
            let on = comps.marks_bar();
            let bs = comps.marks();
            json_ok(serde_json::json!({ "bookmarks": bs.tree(), "bar": on }))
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
            // opened from makes the change. If that one is closed, or doesn't do it, it is made
            // here; that window reads the file again before it shows or changes anything.
            if is_private() {
                use wl_channel::Failed;
                let before = comps.marks().tree().to_vec();
                match ask_opener(&change, &req.path) {
                    Ok(answer) => return json_ok(answer),
                    Err(Failed::NotTold(_)) => {}
                    Err(e) => {
                        eprintln!("LiteWolf: the window this one was opened from did not save a bookmark ({e}), so this one does");
                        // It may have done so just now, only too late to say it.
                        let made = matches!(e, Failed::NoAnswer(_)).then(|| comps.bookmarks.lock().unwrap().made_meanwhile(&before, &change)).flatten();
                        if let Some(id) = made {
                            return json_ok(serde_json::json!({ "ok": true, "id": id }));
                        }
                    }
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
            let bs = comps.marks();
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
                let bookmarks = comps.marks();
                let tabs = comps.shown_tabs();
                suggest::local(q, &history, &bookmarks.all(), &tabs, now_secs())
            };
            let web = comps.settings.lock().unwrap().search_suggestions && suggest::web::should_ask(q);
            json_ok(serde_json::json!({ "q": q, "autofill": local.autofill, "tabs": local.tabs, "pages": local.pages, "web": web }))
        }

        // Search predictions from DuckDuckGo, only while that setting is on.
        "/api/suggest/web" => {
            let q = query_get(&params, "q").unwrap_or("").to_string();
            let on = comps.settings.lock().unwrap().search_suggestions;
            let items = if on { suggest::web::suggestions(&q) } else { Vec::new() };
            json_ok(serde_json::json!({ "q": q, "items": items }))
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
                comps.set_popups(|st| {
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
                let done = comps.set_popups(|st| if !st.popup_sites.contains(&b.site) { st.popup_sites.push(b.site) });
                return match done {
                    Ok(()) => json_ok(serde_json::json!({ "ok": true })),
                    Err(e) => json_err(&e),
                };
            }
            if !is_openable_url(&b.url) {
                return json_err("not a web address");
            }
            if b.redirect {
                comps.tell(win, ShellCommand::NavigateTab { tab_id: front, url: b.url });
            } else {
                comps.open_tab(win, b.url);
            }
            json_ok(serde_json::json!({ "ok": true }))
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
        // origin, LiteWolf's pages and the shell may read them) and by Settings.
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

        // GET whether LiteWolf is the default browser, /set to make it that.
        "/api/default-browser" | "/api/default-browser/set" => {
            let (reply, answer) = mpsc::channel();
            let make = route == "/api/default-browser/set";
            let sent = comps.shell_tx.as_ref().is_some_and(|tx| tx.send(ShellCommand::DefaultBrowser { make, reply }).is_ok());
            match answer.recv_timeout(Duration::from_secs(10)) {
                Ok(state) if sent => json_ok(serde_json::json!(state)),
                _ => json_err("LiteWolf could not ask the system."),
            }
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
                    let u = st.available.clone();
                    st.busy = u.is_some();
                    st.progress = 0;
                    u
                };
                let Some(u) = upd else { return json_err("no update available") };
                return match apply_update(&u, |p| comps.update.lock().unwrap().progress = p) {
                    Ok(()) => {
                        comps.restarting.store(true, std::sync::atomic::Ordering::Relaxed);
                        // (whoever asked hears of it before LiteWolf is gone)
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

        "/api/history" => {
            let limit: usize = query_get(&params, "limit")
                .and_then(|v| v.parse().ok())
                .unwrap_or(100);
            let history = comps.history.lock().unwrap();
            let items: Vec<_> = history.iter().take(limit.min(2_000)).collect();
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
            // Recent web pages, newest first: each address once, LiteWolf's own pages left out.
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

    /// What another LiteWolf process asks for over the channel (see wl-channel).
    pub fn told(&self, command: wl_channel::Command) -> Result<serde_json::Value, String> {
        if !matches!(command, wl_channel::Command::Open { .. }) {
            return self.told_as(is_private(), command);
        }
        // Not on Linux: nothing opens in a window that does not answer, and who asked says so in a
        // message. On Windows no word means that it hangs: what is said to have failed must not
        // open later all the same. On Linux it mostly means that the window is busy: the print
        // dialog, which any page can open, keeps its thread for as long as it is open. So there
        // the address waits, and only a LiteWolf that is closing does not take it.
        //
        // That is once the event loop has run. Until then all systems are alike: it is starting,
        // and takes everything (see `is_staying`).
        if cfg!(not(target_os = "linux")) || !self.comps.stay.lock().unwrap().loop_ran {
            let _promise = self.comps.is_staying(Duration::from_secs(8))?;
            return self.told_as(is_private(), command);
        }
        // What opens in a LiteWolf that is about to end is lost. Who asked is told nothing until
        // that has happened (it doesn't wait longer than this), and then runs itself.
        let is_closing = || {
            std::thread::sleep(if cfg!(test) { Duration::from_millis(200) } else { Duration::from_secs(15) });
            Err("it is closing".into())
        };
        // What is said yes to here is still to be opened if the window is closed before it gets to
        // it. So the window waits for that, from now on.
        let Some(_promise) = self.promise_unless_ending() else { return is_closing() };
        let answer = self.told_as(is_private(), command)?;
        // The window may have been closing at this very moment, and not get to it. No word is no
        // reason to worry: the window is busy, and opens it later.
        if let Some(tx) = &self.comps.shell_tx {
            let (reply, there) = mpsc::channel();
            let _ = tx.send(ShellCommand::Staying { reply });
            if there.recv_timeout(Duration::from_secs(1)).is_err() && self.comps.stay.lock().unwrap().ending {
                return is_closing();
            }
        }
        Ok(answer)
    }
    /// The last window was closed, LiteWolf is about to end.
    pub fn ending(&self) {
        self.comps.stay.lock().unwrap().ending = true;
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
        self.first.iter().map(|(win, id, url)| (*win, *id, url.clone(), self.comps.token_for(*id))).collect()
    }

    /// The window's event loop runs: from now on no answer means that it hangs.
    pub fn loop_runs(&self) {
        self.comps.stay.lock().unwrap().loop_ran = true;
    }
    /// There will be no window: from now on nothing is accepted.
    pub fn no_window(&self) {
        self.comps.stay.lock().unwrap().failed = true;
    }
    /// LiteWolf stays until what is asked for now is open.
    pub fn promise(&self) -> Promise {
        self.comps.stay.lock().unwrap().promised += 1;
        Promise(self.comps.shell_tx.clone())
    }
    fn promise_unless_ending(&self) -> Option<Promise> {
        let mut stay = self.comps.stay.lock().unwrap();
        if stay.ending {
            return None;
        }
        stay.promised += 1;
        Some(Promise(self.comps.shell_tx.clone()))
    }
    /// The window has heard of one of them ([`ShellCommand::Kept`]).
    pub fn kept(&self) {
        let mut stay = self.comps.stay.lock().unwrap();
        stay.promised = stay.promised.saturating_sub(1);
    }
    /// Is something still to be opened that LiteWolf has said yes to?
    pub fn has_promised(&self) -> bool {
        self.comps.stay.lock().unwrap().promised > 0
    }
    /// Takes back a new window that isn't made yet, if it only has the start page. Not if
    /// something else is still to be opened: that may be meant for this window.
    pub fn take_back(&self, win: u64) -> bool {
        let stay = self.comps.stay.lock().unwrap(); // (nothing new is accepted meanwhile)
        let empty = matches!(&self.comps.tabs_in(win)[..], [t] if t.url == self.comps.start_url);
        let may = stay.promised == 1 && empty;
        if may {
            self.comps.window_closed(win);
        }
        may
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
        a.list.lock().unwrap().iter().map(|x| (x.engine_id.clone(), place::engine_folder(a.dir(&x.key), &x.engine_id), x.on, x.stale())).collect()
    }

    /// Do add-ons work in this LiteWolf?
    pub fn runs_addons(&self) -> bool {
        self.comps.runs_addons
    }

    /// For add-ons: every tab, and the window used last.
    pub fn all_tabs(&self) -> (Vec<TabInfo>, u64) {
        (self.comps.tabs.lock().unwrap().clone(), self.comps.front.load(std::sync::atomic::Ordering::Relaxed))
    }
    /// An add-on opens a tab: a website or a page of an add-on.
    pub fn open_for_addon(&self, url: &str) -> Option<u64> {
        let win = self.comps.front.load(std::sync::atomic::Ordering::Relaxed);
        (is_openable_url(url) || self.comps.is_addon_page(url)).then(|| {
            let id = self.comps.open_tab(win, url.to_string());
            self.comps.touch();
            id
        })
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
        if !is_openable_url(url) && !is_file_page(url) {
        } else if self.first[0].2 != self.comps.start_url {
            self.comps.open_tab(self.first[0].0, url.to_string()); // the tabs from last time stay
        } else {
            let first = &mut self.first[0];
            first.2 = url.to_string();
            self.comps.tabs.lock().unwrap().iter_mut().filter(|t| t.id == first.1).for_each(|t| t.url = url.to_string());
        }
    }

    /// The Add-ons page in front, in the place of a start page (see [`TO_ADDONS`]).
    pub fn addons_first(&mut self) {
        let url = self.comps.start_url.trim_end_matches("start").to_string() + "addons";
        if self.first[0].2 != self.comps.start_url {
            self.comps.open_tab(self.first[0].0, url);
        } else {
            let first = &mut self.first[0];
            first.2 = url.clone();
            self.comps.tabs.lock().unwrap().iter_mut().filter(|t| t.id == first.1).for_each(|t| t.url = url.clone());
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
    /// The shell sends a tab to this address now. What is in the tab stays there until
    /// `page_loads` says otherwise, and may see to it that it does.
    pub fn tab_goes_to(&self, tab_id: u64, url: &str) {
        self.comps.going(tab_id, Some(url));
    }
    /// The tab isn't on the way to anywhere (any more).
    pub fn tab_settled(&self, tab_id: u64) {
        self.comps.going(tab_id, None);
    }
    pub fn page_title(&self, tab_id: u64, title: &str) {
        self.comps.page_says(tab_id, title, None);
        self.comps.touch();
    }
    /// The page in a tab says what its icon is (icon.js). `page`: an address of the site it is
    /// from, which only the shell can say. `icon`: empty if it declares none; one a line.
    pub fn page_icon(&self, tab_id: u64, page: &str, icon: &str) {
        if self.comps.page_icon(tab_id, page, icon) {
            self.comps.touch();
        }
    }
    /// The toolbar hung or crashed and gets replaced.
    pub fn toolbar_lost(&self) {
        self.comps.icon_watch.lock().unwrap().toolbar_lost(Instant::now());
    }
    /// A link that opens a new window.
    /// (The shell only passes on one to LiteWolf's own pages if it is in one of them.)
    pub fn open_in_new_tab(&self, win: u64, url: String) {
        if is_openable_url(&url) || self.comps.is_addon_page(&url) || self.comps.is_own_page(&url) {
            self.comps.open_tab(win, url);
            self.comps.touch();
        }
    }
    /// A half of split view was clicked: it comes to the front.
    pub fn half_clicked(&self, tab_id: u64) {
        let is_half = self.comps.split_with.lock().unwrap().values().any(|h| h.of(tab_id).is_some() && h.front != tab_id);
        if is_half {
            self.comps.activate(tab_id);
            self.comps.touch();
        }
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

    /// LiteWolf is closing: write down what is open.
    pub fn closing(&self) {
        self.comps.save_tabs(true);
        self.comps.save_visits(true);
    }
}

/// Start the component server (no native shell — standalone demo mode).
pub fn spawn(port: u16) -> std::io::Result<ServerHandle> {
    spawn_with_commands(port, None, false)
}

/// Start the component server with a channel to the native shell. The shell
/// receives tab/window commands through `shell_tx` and applies them to its
/// tao window + webviews. `after_update`: an update just restarted LiteWolf.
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

/// Without a port: the shell answers what LiteWolf's own pages ask for (see [`own`]).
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
            let d = std::env::temp_dir().join(format!("litewolf-test-data-{}", std::process::id()));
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
        bookmarks::Bookmarks::load(false).add("t", "https://a.test", 0).unwrap();
        assert_eq!(bookmarks::Bookmarks::load(false).tree().len(), 1);
        assert!(d.join("bookmarks.json").is_file());
        let _ = std::fs::remove_file(&f);
    }

    #[test]
    fn the_scheme_answers_only_what_has_the_key_and_comes_from_an_own_page() {
        let g = |own, key, route| gate(Via::Scheme { own, key }, true, route, None, None, None);
        for route in ["/api/history/clear", "/api/tabs", "/api/tabs/icon", "/api/state", "/api/report-title", "/api/youtube", "/api/addons", "/api/nowhere"] {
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
        let _ = std::fs::remove_file(own::moved());
        let visit = |url: &str, ts| serde_json::json!({ "title": url, "url": url, "ts": ts });
        let old = [visit("http://127.0.0.1:8090/settings", 1), visit("http://127.0.0.1:40123/history", 2), visit("http://127.0.0.1:8090/ui", 3), visit("https://a.test/", 4), visit("wolf://localhost/about", 5)];
        write_atomic(&HistoryFiles::visits(), serde_json::json!(old).to_string().as_bytes()).unwrap();

        let server = in_process(None, false);
        let get = |p: &str| json_of(&server.answer(&Request::from_scheme(p, true, Some(own::key()), String::new())));
        let visited = || server.comps.history.lock().unwrap().iter().map(|h| h.url.clone()).collect::<Vec<_>>();
        assert_eq!(server.first_tabs()[0].2, "wolf://localhost/start");
        assert_eq!(visited(), ["https://a.test/", "http://127.0.0.1:8090/ui"]);
        server.page_loads(1, "wolf://localhost/settings", false);
        assert_eq!(visited().len(), 2);
        server.page_loads(1, "http://127.0.0.1:40123/settings", false);
        assert_eq!(visited()[0], "http://127.0.0.1:40123/settings", "another program's: LiteWolf has left the port");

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
        std::fs::remove_file(own::moved()).unwrap();
        let other = no_port(None);
        assert_eq!(json_of(&other.answer(&Request::new("/api/tabs/new?url=wolf%3A%2F%2Flocalhost%2Fsettings")))["error"], "not a web address");
        assert!(!own::moved().exists(), "and the old addresses are still in use");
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
        for r in ["/api/history", "/api/history/clear", "/api/bookmarks", "/api/import/run", "/api/tabs/close", "/api/tabs/icon", "/api/update/apply", "/api/settings"] {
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

        // Where they don't, those endpoints are like any other: for LiteWolf's own pages.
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
            for r in ["/api/history", "/api/tab-token", "/api/youtube/set", "/api/state", "/api/tabs/icon", "/start", "/", ""] {
                assert!(gate(r, "https://www.youtube.com").is_err() && gate(r, "http://127.0.0.1:8090").is_err(), "{r}");
            }
        }
    }

    #[test]
    fn a_window_that_hangs_or_closes_opens_nothing() {
        let _turn = tabs::tests::turn();
        let start = "/api/window/start?private=0&url=https%3A%2F%2Flate.test%2F";
        let (tx, rx) = mpsc::channel();
        let server = no_port(Some(tx));
        let opened = |s: &ServerHandle| String::from_utf8_lossy(&s.answer(&Request::new("/api/tabs")).body).contains("late.test");
        server.loop_runs();
        // it hangs: nobody takes what is sent to the window
        let r = json_of(&server.answer(&Request::new(start)));
        assert!(r["wolflite"].is_null() && r["error"].is_string() && !opened(&server), "{r}");
        // it closes: the question is dropped (that is what the loop does then); after that it answers
        let mut promise = Some(server.promise());
        let window = std::thread::spawn(move || {
            let mut asked = 0;
            for c in rx {
                if let ShellCommand::Staying { reply } = c {
                    asked += 1;
                    if asked == 3 {
                        let _ = reply.send(promise.take().unwrap());
                        return;
                    }
                }
            }
        });
        let r = json_of(&server.answer(&Request::new(start)));
        assert!(r["wolflite"].is_null() && !opened(&server), "{r}");
        let r = json_of(&server.answer(&Request::new(start)));
        assert!(r["wolflite"].is_string() && opened(&server), "{r}");
        window.join().unwrap();
    }

    #[test]
    fn a_window_that_is_still_starting_opens_it_later() {
        use wl_channel::Command::Open;
        let _turn = tabs::tests::turn();
        let (tx, rx) = mpsc::channel();
        let server = no_port(Some(tx));
        let early = |n: u8| Some(format!("https://early.test/{n}"));
        // Nobody takes what is sent to the window yet: that is not a window that hangs.
        let asked = std::time::Instant::now();
        assert!(server.told(Open { url: early(1), private: false }).is_ok());
        let r = json_of(&server.answer(&Request::new("/api/window/start?private=0&url=https%3A%2F%2Fearly.test%2F2")));
        assert!(r["wolflite"].is_string(), "{r}");
        assert!(server.told(Open { url: early(3), private: true }).is_ok());
        assert!(asked.elapsed() < Duration::from_secs(2), "at once: {:?}", asked.elapsed());
        // All of it is there for the window, in that order, and nothing was asked.
        let sent = rx.try_iter().map(|c| format!("{c:?}")).collect::<Vec<_>>().join("\n");
        let at = |n| sent.find(&early(n).unwrap());
        assert!(at(1).is_some() && at(1) < at(2) && at(2) < at(3) && !sent.contains("Staying"), "{sent}");
        // It doesn't close before the window has heard of all three.
        assert_eq!(sent.lines().filter(|l| *l == "Kept").count(), 3, "{sent}");
        server.loop_runs();
        for _ in 0..3 {
            assert!(server.has_promised());
            server.kept();
        }
        assert!(!server.has_promised());
        // A window that is asked for is only taken back if nothing else can be meant for it.
        let ask = |url| server.told(Open { url, private: false }).unwrap();
        server.comps.stay.lock().unwrap().loop_ran = false;
        ask(None);
        let win = server.comps.window_of(&[]);
        ask(early(7));
        assert!(!server.take_back(win) && server.comps.tabs_in(win).len() == 2);
        server.kept();
        assert!(!server.take_back(win), "there is a page in it");
        ask(None);
        let win = server.comps.window_of(&[]);
        server.kept();
        assert!(server.take_back(win) && server.comps.tabs_in(win).is_empty() && server.comps.window_of(&[]) != win);
        server.kept();
        server.loop_runs();
        // Once it has run, silence does mean that. (Not on Linux: there it is busy, see `told`.)
        assert_eq!(server.told(Open { url: early(4), private: false }).is_ok(), cfg!(target_os = "linux"));
        rx.try_iter().filter(|c| matches!(c, ShellCommand::Kept)).for_each(|_| server.kept());
        // Nor does a start take forever.
        {
            let mut stay = server.comps.stay.lock().unwrap();
            stay.loop_ran = false;
            stay.since = std::time::Instant::now().checked_sub(TO_START).unwrap();
        }
        assert!(server.told(Open { url: early(5), private: false }).is_err());
        assert!(!server.has_promised());
        // And if there will be no window, that is said at once.
        server.no_window();
        assert!(server.told(Open { url: early(6), private: false }).unwrap_err().contains("could not open"));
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
    fn a_tab_has_the_icon_its_page_declares() {
        let _turn = tabs::tests::turn();
        let server = no_port(None);
        let ask = |p: &str| json_of(&server.answer(&Request::new(p)));
        let id = ask("/api/tabs/new?url=https%3A%2F%2Fa.test%2F")["tab_id"].as_u64().unwrap();
        let number = || ask(&format!("/api/tabs?id={id}"))["tabs"][0]["icon"].as_u64();
        let icons = || ask(&format!("/api/tabs/icon?id={id}"));
        let news = || *server.comps.news.0.lock().unwrap();
        let usual = "https://a.test/favicon.ico";
        assert_eq!((number(), icons()), (None, serde_json::json!({ "site": "https://a.test", "icons": [usual], "wait": 0 })));

        // Only for the tab it is in, and only from the page that is there now.
        let before = news();
        for (tab, page) in [(id, "https://b.test/"), (id, "http://a.test/"), (id, "wolf://localhost/start"), (id, ""), (id + 7, "https://a.test/")] {
            server.page_icon(tab, page, "https://cdn.test/no.png");
        }
        assert_eq!((number(), news()), (None, before));
        server.page_icon(id, "https://a.test", "https://cdn.test/1.png?SECRET");
        let first = number();
        assert!(first.is_some() && news() == before + 1);
        assert_eq!(icons()["icons"], serde_json::json!(["https://cdn.test/1.png?SECRET", usual]));
        server.page_icon(id, "https://a.test", "https://cdn.test/1.png?SECRET");
        assert_eq!((number(), news()), (first, before + 1), "nothing new");

        // It goes with the site.
        server.page_loads(id, "https://a.test/other#x", true);
        assert_eq!(number(), first);
        server.page_loads(id, "https://b.test/", true);
        assert_eq!((number(), icons()), (None, serde_json::json!({ "site": "https://b.test", "icons": ["https://b.test/favicon.ico"], "wait": 0 })));
        server.page_loads(id, "https://a.test/", true);
        assert_eq!(number(), first);

        // What may not be loaded is as good as none. An ad network's isn't, unless you allow the site its ads.
        let ad = "https://www.google-analytics.com/i.png";
        for bad in ["http://127.0.0.1:8090/api/window/close", "javascript:x", ad, &format!("data:image/png,{}", "x".repeat(tab_icon::PICTURE_MAX))] {
            server.page_icon(id, "https://a.test", "https://cdn.test/2.png");
            server.page_icon(id, "https://a.test", bad);
            assert_eq!(icons()["icons"], serde_json::json!([usual]), "{}", &bad[..15]);
        }
        server.comps.settings.lock().unwrap().exceptions.push("a.test".into());
        server.page_icon(id, "https://a.test", ad);
        assert_eq!(icons()["icons"], serde_json::json!([ad, usual]));

        // The next best is there too, if it may be.
        let id3 = ask("/api/tabs/new?url=https%3A%2F%2Fd.test%2F")["tab_id"].as_u64().unwrap();
        server.page_icon(id3, "https://d.test", "https://cdn.test/gone.svg\nhttps://cdn.test/32.png");
        assert_eq!(ask(&format!("/api/tabs/icon?id={id3}"))["icons"], serde_json::json!(["https://cdn.test/gone.svg", "https://cdn.test/32.png", "https://d.test/favicon.ico"]));

        // The state stays small.
        let id2 = ask("/api/tabs/new?url=https%3A%2F%2Fc.test%2F")["tab_id"].as_u64().unwrap();
        server.page_icon(id2, "https://c.test", "data:image/png,PICTURE");
        let state = ask("/api/state").to_string();
        assert!(!state.contains("data:") && !state.contains("PICTURE") && !state.contains("google-analytics"), "{state}");

        // After the toolbar was lost, a site whose icon it had just been given gets none.
        server.toolbar_lost();
        assert_eq!(icons(), serde_json::json!({ "site": "https://a.test", "icons": [], "wait": 600 }));
        assert_eq!(ask(&format!("/api/tabs/icon?id={id2}"))["icons"], serde_json::json!(["data:image/png,PICTURE", "https://c.test/favicon.ico"]));

        // (no website: none)
        assert_eq!(ask("/api/tabs/icon?id=1"), serde_json::json!({ "site": "", "icons": [], "wait": 0 }));
        assert_eq!(ask("/api/tabs/icon"), serde_json::json!({ "site": "", "icons": [], "wait": 0 }));
    }

    #[test]
    fn a_tab_comes_back_with_its_icon_if_that_may_be_loaded() {
        let _turn = tabs::tests::turn();
        let tab = |url: &str, icon: &str| serde_json::json!({ "title": "T", "url": url, "icon": icon });
        let open = [tab("https://a.test/", "https://cdn.test/a.svg"), tab("https://b.test/", "http://127.0.0.1:8090/api/window/close"), tab("https://c.test/", "")];
        write_atomic(&data_dir().join("tabs.json"), serde_json::json!({ "open": open, "active": 0 }).to_string().as_bytes()).unwrap();
        write_atomic(&data_dir().join("settings.json"), br#"{"remember_tabs":true,"restore_tabs":true}"#).unwrap();
        let server = no_port(None);
        let ask = |p: &str| json_of(&server.answer(&Request::new(p)));
        let icons: Vec<_> = (1..=3).map(|id| ask(&format!("/api/tabs/icon?id={id}"))["icons"].clone()).collect();
        assert_eq!(icons, [serde_json::json!(["https://cdn.test/a.svg", "https://a.test/favicon.ico"]), serde_json::json!(["https://b.test/favicon.ico"]), serde_json::json!(["https://c.test/favicon.ico"])]);
        assert!(ask("/api/tabs")["tabs"].as_array().unwrap().iter().all(|t| t["icon"].is_u64()));
        // In a window of its own it still has it.
        let moved = server.comps.move_tab(2, 1, 0).and_then(|_| server.comps.move_tab(1, server.comps.open_window(None, None), 0)).unwrap();
        assert_eq!(ask(&format!("/api/tabs/icon?id={moved}"))["icons"][0], "https://cdn.test/a.svg");
    }

    #[test]
    fn the_toolbar_loads_no_unencrypted_picture_behind_tor() {
        let policy = |r: &Response| r.headers.iter().filter(|(n, _)| *n == "Content-Security-Policy").map(|(_, v)| *v).collect::<Vec<_>>();
        for page in ["/chrome", "/start"] {
            assert_eq!(policy(&no_port(None).answer(&Request::new(page))), ["frame-ancestors 'none'"], "{page}");
        }
        assert_eq!(toolbar_pictures(false), None);
        assert_eq!(toolbar_pictures(true), Some(("Content-Security-Policy", "img-src 'self' wolf: data: https: http://*.onion:*")));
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

        // Not on Linux: it opens once the window has said that it stays (see `told`).
        server.loop_runs();
        if cfg!(not(target_os = "linux")) {
            let asker = std::thread::spawn({
                let s = server.clone();
                move || s.told(C::Open { url: Some("https://late.test/".into()), private: false })
            });
            let Ok(ShellCommand::Staying { reply }) = rx.recv_timeout(Duration::from_secs(5)) else { panic!("it does not ask") };
            assert!(!server.comps.tabs.lock().unwrap().iter().any(|t| t.url.contains("late.test")));
            reply.send(server.promise()).unwrap();
            asker.join().unwrap().unwrap();
            assert!(server.has_promised(), "it doesn't close before that is open");
            let s = sent();
            assert!(s.contains("https://late.test/") && s.ends_with("Kept"), "{s}");
            server.kept();
            assert!(!server.has_promised());
            return;
        }
        // Linux: the thread of the window is busy (it is while the print dialog is open) and says
        // nothing: the address waits for it.
        let told = |url: &str| server.told(C::Open { url: Some(url.into()), private: false });
        assert_eq!(told("https://late.test/").unwrap()["wolflite"], APP_VERSION);
        // It was said yes to, so the window doesn't close before it has got to that ...
        assert!(server.has_promised());
        let s = sent();
        assert!(s.contains("https://late.test/") && s.ends_with("Kept"), "{s}");
        server.kept();
        assert!(!server.has_promised());
        // ... also if it answers at once.
        std::thread::scope(|s| {
            let asker = s.spawn(|| told("https://prompt.test/"));
            let mut before = String::new();
            let reply = loop {
                match rx.recv_timeout(Duration::from_secs(5)).expect("it does not ask") {
                    ShellCommand::Staying { reply } => break reply,
                    other => before += &format!("{other:?}\n"),
                }
            };
            assert!(before.contains("https://prompt.test/") && !before.contains("Kept"), "{before}");
            assert!(server.has_promised(), "closed now, it waits for this one");
            reply.send(server.promise()).unwrap();
            assert!(asker.join().unwrap().is_ok());
            for _ in 0..2 {
                assert!(server.has_promised() && matches!(rx.try_recv(), Ok(ShellCommand::Kept)));
                server.kept();
            }
            assert!(!server.has_promised());
        });
        // The last window was closed before it got to that: who asked hears that it wasn't done.
        std::thread::scope(|s| {
            let asker = s.spawn(|| told("https://between.test/"));
            // (with the command goes the way to answer it, and that has to come last)
            let mut asks = rx.recv_timeout(Duration::from_secs(5)).expect("it does not ask");
            while !matches!(asks, ShellCommand::Staying { .. }) {
                asks = rx.recv_timeout(Duration::from_secs(5)).expect("it does not ask");
            }
            server.ending();
            drop(asks);
            assert!(asker.join().unwrap().is_err());
        });
        // From then on nothing opens here.
        assert_eq!(sent(), "Kept");
        server.kept();
        assert!(told("https://lost.test/").is_err());
        assert_eq!(sent(), "");
        assert!(!server.has_promised(), "nothing was promised to that one");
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
        get("/api/dim/set?on=1&strength=33");
        let changed = std::time::Instant::now(); // (not before: it is written to the disk first, which can take long)
        let (at, r) = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let v: serde_json::Value = serde_json::from_str(body_of(&r)).unwrap();
        assert_eq!(v["dim"]["strength"], 33);
        assert_ne!(v["mark"], mark.as_str());
        let late = at.saturating_duration_since(changed);
        assert!(late < Duration::from_millis(400), "{late:?}");
        get("/api/dim/set?on=0");
        // It is for LiteWolf's own toolbar only.
        assert!(request(port, &format!("GET /api/state HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\n\r\n")).starts_with("HTTP/1.1 403"));
    }

    #[test]
    fn bookmarks_are_kept_in_folders_by_requests_from_litewolf_only() {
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

    /// What LiteWolf's script in a page at `origin` asks for, the way it does on this system.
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
    fn only_sponsors_are_skipped_unless_you_chose() {
        let _turn = tabs::tests::turn();
        let from = |json: &str| {
            write_atomic(&Settings::path(), json.as_bytes()).unwrap();
            Settings::load().sb_skip_categories
        };
        assert_eq!(Settings::default().sb_skip_categories, ["sponsor"]);
        assert_eq!(from("{}"), ["sponsor"]);
        // the old default, in any order
        let all = r#"["outro","sponsor","selfpromo","music_offtopic","interaction","preview","intro"]"#;
        assert_eq!(from(&format!(r#"{{"sb_skip_categories":{all}}}"#)), ["sponsor"]);
        // a list of your own
        assert_eq!(from(r#"{"sb_skip_categories":["sponsor","intro"]}"#), ["sponsor", "intro"]);
        assert!(from(r#"{"sb_skip_categories":[]}"#).is_empty());
        let six = r#"["sponsor","sponsor","selfpromo","interaction","intro","outro","preview"]"#;
        assert_eq!(from(&format!(r#"{{"sb_skip_categories":{six}}}"#)).len(), 7);
        // all of them turned on afterwards, in Settings
        from(&format!(r#"{{"sb_skip_categories":{all}}}"#));
        let server = no_port(None);
        let now = || serde_json::from_slice::<Settings>(&server.answer(&Request::new("/api/settings")).body).unwrap().sb_skip_categories;
        assert_eq!(now(), ["sponsor"]);
        let form = Request { body: format!(r#"{{"exceptions":[],"sb_skip_categories":{all}}}"#), ..Request::new("/api/settings") };
        assert_eq!(server.answer(&form).status, 200);
        assert_eq!((now().len(), Settings::load().sb_skip_categories.len()), (7, 7));
        let _ = std::fs::remove_file(Settings::path());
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
        assert_eq!(sent(), ["show 2", "WindowFront"], "it is in one of the halves");

        // (the halves, left and right)
        let halves = |w: u64| ["left", "right"].map(|h| get(port, &format!("/api/tabs?win={w}"))["tabs"].as_array().unwrap().iter().find(|t| t["split"] == h).and_then(|t| t["id"].as_u64()));
        assert_eq!(halves(1), [Some(2), Some(1)]);
        server.half_clicked(1);
        assert_eq!((tabs(port, 1), halves(1)), (vec!["1 127.0.0.1 (front)".into(), "2 a.test".into()], [Some(2), Some(1)]), "each stays in its place");
        server.half_clicked(2);
        get(port, "/api/tabs/split?win=1");
        assert_eq!(halves(1), [None, None]);
        get(port, "/api/tabs/split?win=1");
        assert_eq!(halves(1), [Some(2), Some(1)], "with the one that was in front before");

        // Taking a tab along to a window of its own is not closing it.
        get(port, "/api/tabs/split?win=1&id=1");
        let new = get(port, "/api/window/new?move=2")["win"].as_u64().unwrap();
        assert_eq!((tabs(port, 1), tabs(port, new)), (vec!["1 127.0.0.1 (front)".to_string()], vec!["5 a.test (front)".to_string()]));
        assert_eq!(get(port, "/api/tabs/closed")["closed"].as_array().unwrap().len(), 1, "only the one that was closed");

        // Started again with an address: a tab in the window used last.
        server.in_front(new);
        let again = wl_channel::Command::Open { url: Some("https://c.test/".into()), private: false };
        assert!(server.told_as(false, again).unwrap()["wolflite"].is_string());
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
    fn a_tab_keeps_the_address_of_its_page_until_another_one_is_there() {
        let _turn = tabs::tests::turn();
        let server = no_port(None);
        let ask = |p: &str| json_of(&server.answer(&Request::new(p)));
        let id = ask("/api/tabs/new?url=https%3A%2F%2Fevil.test%2F")["tab_id"].as_u64().unwrap();
        let tab = || ask(&format!("/api/tabs?id={id}"))["tabs"][0].clone();
        let shows = |url: &str, to: Option<&str>| assert_eq!((tab()["url"].as_str(), tab()["going_to"].as_str()), (Some(url), to));
        assert_eq!(tab()["there"], false);
        server.page_loads(id, "https://evil.test/", true);
        assert_eq!(tab()["there"], true);
        ask(&format!("/api/tabs/navigate?id={id}&url=https%3A%2F%2Fbank.test%2F"));
        shows("https://evil.test/", None);
        server.tab_goes_to(id, "https://bank.test/");
        shows("https://evil.test/", Some("https://bank.test/"));
        // The page before it has loaded, or changes its address: it is still that one.
        server.page_loads(id, "https://evil.test/x", false);
        shows("https://evil.test/x", Some("https://bank.test/"));
        server.tab_settled(id);
        shows("https://evil.test/x", None);
        server.tab_goes_to(id, "https://bank.test/");
        server.page_loads(id, "https://bank.test/", true);
        shows("https://bank.test/", None);
        // Not for good, if nothing says how it ended.
        server.tab_goes_to(id, "https://other.test/");
        let long_ago = std::time::Instant::now().checked_sub(GOING_FOR);
        server.comps.tabs.lock().unwrap().iter_mut().filter(|t| t.id == id).for_each(|t| t.going_since = long_ago);
        shows("https://bank.test/", None);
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
                    ShellCommand::SplitLayout { left, right, front } => format!("split {left} {right:?} front {front}"),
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
    fn a_tab_opened_while_litewolf_is_starting_is_loaded_once() {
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

        // Three sites open, the middle one in front; then LiteWolf closes.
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

        // One that is asleep can be sent elsewhere: that is what it loads when you switch to it.
        for u in ["elsewhere", "c"] {
            get(port, &format!("/api/tabs/navigate?id=4&url=https%3A%2F%2F{u}.test%2F"));
            assert_eq!(strip(port)[2], format!("{u}.test/ (asleep)"));
        }
        sent();

        // Switching to a sleeping tab loads it, once.
        get(port, "/api/tabs/activate?id=4");
        get(port, "/api/tabs/activate?id=3");
        get(port, "/api/tabs/activate?id=4");
        assert_eq!(sent(), ["load 4 https://c.test/", "show 3", "show 4"]);
        // So does putting one in the right half of split view.
        get(port, "/api/tabs/split?id=2");
        assert_eq!(sent(), ["load 2 https://a.test/", "split 4 Some(2) front 4"]);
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
        for file in ["tabs.json", "history.json"] {
            std::fs::write(data_dir().join(file), "[]").unwrap();
        }
        get(port, "/api/tabs/setting");
        get(port, "/api/tabs/setting/set?restore=0");
        assert!(data_dir().join("tabs.json").exists() && data_dir().join("history.json").exists(), "asking how it stands deletes nothing");
        get(port, "/api/tabs/setting/set?remember=0");
        assert!(!data_dir().join("tabs.json").exists() && !data_dir().join("history.json").exists());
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
        assert_eq!(HistoryFiles::load(true, "-").len(), 3, "not more than once a minute");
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
        assert_eq!(HistoryFiles::load(true, "-").len(), 5, "switched on again, it is all there");
        get(second.port, "/api/history/clear");
        second.closing();
        assert!(HistoryFiles::load(true, "-").is_empty(), "cleared is cleared");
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
    fn no_website_makes_it_the_default_browser() {
        let _turn = tabs::tests::turn();
        let (tx, rx) = mpsc::channel();
        let port = serve(TcpListener::bind(("127.0.0.1", 0)).unwrap(), Some(tx), false).unwrap().port;
        let made = std::thread::spawn(move || {
            let mut made = vec![];
            while let Ok(c) = rx.recv_timeout(Duration::from_secs(5)) {
                if let ShellCommand::DefaultBrowser { make, reply } = c {
                    made.push(make);
                    let _ = reply.send(DefaultBrowser { is: make, ..Default::default() });
                    if make { break; }
                }
            }
            made
        });
        let get = |p: &str, hdr: &str| request(port, &format!("GET {p} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{hdr}\r\n"));
        let page = "Origin: https://evil.example\r\nSec-Fetch-Site: cross-site\r\n";
        for path in ["/api/default-browser", "/api/default-browser/set"] {
            assert!(get(path, page).starts_with("HTTP/1.1 403"), "{path}");
        }
        let local = format!("Origin: http://127.0.0.1:{port}\r\nSec-Fetch-Site: same-origin\r\n");
        let json = |p| serde_json::from_str::<serde_json::Value>(body_of(&get(p, &local))).unwrap();
        assert_eq!(json("/api/default-browser")["is"], false);
        assert_eq!(json("/api/default-browser/set")["is"], true);
        assert_eq!(made.join().unwrap(), [false, true]);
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
    fn recent_pages_have_real_titles_appear_once_and_leave_out_litewolfs_own_pages() {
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
}
