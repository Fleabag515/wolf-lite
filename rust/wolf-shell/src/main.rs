//! LiteWolf windowed browser shell v3 — the real chrome.
//!
//! Undecorated native window; the webview draws the browser anatomy itself:
//! tab strip with OS-style window controls (min/max/close in line with the
//! tabs, Firefox/Chrome anatomy), + new-tab button, toolbar with URL pill,
//! bookmarks star, history, extensions menu, settings.
//!
//! One webview per tab, created/destroyed/shown on commands that flow from
//! the chrome UI → local component server → tao event-loop proxy. All the
//! LiteWolf machinery rides along: per-tab engine defense + SponsorBlock,
//! live history/bookmarks feeding the unified search.
//!
//! The embedded engine is the OS WebView2 (demo vehicle); the LiteWolf
//! product engine is Firefox/Gecko built in CI.

// Release builds are a windowed app on Windows, so no console window opens
// behind the browser. Debug builds keep the console for log output.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::collections::HashMap;

#[cfg(windows)]
mod addons;
#[cfg(target_os = "linux")]
mod addons_linux;
#[cfg(windows)]
mod blocking;
#[cfg(target_os = "linux")]
mod blocking_linux;
#[cfg(target_os = "linux")]
mod private_linux;
#[cfg(windows)]
mod resize_edges;
#[cfg(target_os = "linux")]
mod resize_edges_linux;
#[cfg(windows)]
mod overlay;
#[cfg(target_os = "linux")]
mod overlay_linux;
#[cfg(target_os = "linux")]
mod video_linux;
#[cfg(windows)]
mod start_menu;
mod default_browser;
#[cfg(windows)]
mod tab_events;
#[cfg(target_os = "linux")]
mod tab_events_linux;
#[cfg(target_os = "linux")]
mod find_linux;
#[cfg(target_os = "linux")]
mod downloads_linux;
#[cfg(target_os = "linux")]
mod drag_linux;
#[cfg(target_os = "linux")]
mod scheme_linux;
#[cfg(target_os = "linux")]
mod look_linux;
#[cfg(target_os = "linux")]
mod shown_linux;
#[cfg(target_os = "linux")]
mod test_linux;
mod otp;
mod passwords;
mod qr;
#[cfg(target_os = "linux")]
mod passwords_linux;
#[cfg(windows)]
mod passwords_windows;
mod popup_guard;
mod shortcuts;
mod toolbar;
mod launch;
mod port;
#[cfg(windows)]
mod jump_list;

use serde_json::json;
use tao::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use std::time::{Duration, Instant};
use wl_demo::packed;
use wry::WebViewBuilder;

/// LiteWolf's own pages and settings are served on this port of this computer only.
/// A private window runs next to the others, on any port that is free.
/// (Linux: there is no port. See scheme_linux.rs.)
const PORT: port::Port = port::Port;
/// A copy started for testing leaves the Start menu entry of the installed one alone.
fn is_test_copy() -> bool {
    std::env::var_os("WOLFLITE_PORT").is_some()
}
/// With WOLFLITE_HIDDEN=1 it is never seen or heard either.
fn is_hidden() -> bool {
    is_test_copy() && std::env::var_os("WOLFLITE_HIDDEN").is_some()
}

/// FOR TESTS ONLY: WOLFLITE_SLOW_START=SECONDS puts off the first window, as a slow disk does.
fn be_slow_for_a_test() {
    if let Some(s) = std::env::var("WOLFLITE_SLOW_START").ok().and_then(|s| s.parse().ok()).filter(|_| is_test_copy()) {
        std::thread::sleep(Duration::from_secs(s));
    }
}

/// Default chrome webview height in logical px: tab strip (40) + toolbar (44).
/// Must match --strip-h + --bar-h in assets/chrome.html. Scaled by the
/// window DPI factor in apply_layout; the bookmarks bar makes it taller, via
/// /api/window/chrome?h=N. (What drops down from it lies over the page: ChromeOverlay.)
const CHROME_HEIGHT: u32 = 84;
/// The bookmarks bar under it: --marks-h in the same file.
const MARKS_HEIGHT: u32 = 34;

/// Where child webviews live.
/// Windows/macOS: native children of the window (no container needed).
/// Linux: a gtk::Layout inside the window's box. wry's plain child-window mode is
/// X11-only there; a GTK container works on both X11 and Wayland. A Layout (not a
/// Fixed) so the window can still shrink: its size request ignores its children.
#[cfg(target_os = "linux")]
type Container = gtk::Layout;
#[cfg(not(target_os = "linux"))]
type Container = ();

#[cfg(target_os = "linux")]
fn make_container(window: &tao::window::Window) -> Container {
    use gtk::prelude::*;
    use tao::platform::unix::WindowExtUnix;
    let layout = gtk::Layout::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    let vbox = window.default_vbox().expect("tao window has no gtk box");
    let edged = resize_edges_linux::around(&layout, window.gtk_window());
    vbox.pack_start(&edged, true, true, 0);
    edged.show_all();
    layout
}
#[cfg(not(target_os = "linux"))]
fn make_container(_window: &tao::window::Window) -> Container {}

/// Linux page-to-app bridge. WebKit blocks http://127.0.0.1 calls from https pages,
/// so injected scripts post {i, p} to WebKit's message handler `ipc` instead. The server answers
/// them right here, without a port, and only the page-facing endpoints; the reply goes back by
/// evaluating `window.__wlReply(i, text)` in the page. What it refuses gets `null`.
/// Pages can send messages of their own, and as many as they like: see [`from_script`].
///
/// wry registers that handler, but isn't given a function to call: it would first turn the
/// page's address into an `http::Uri`, and any page can have one that isn't accepted there (one of
/// more than 64 KB, say), which ended all of LiteWolf.
#[cfg(target_os = "linux")]
fn install_bridge(webview: &wry::WebView, tab_id: u64, proxy: Teller, guard: std::rc::Rc<popup_guard::Guard>, server: wl_demo::ServerHandle, token: &str, shown: shown_linux::Shown) {
    use javascriptcore::ValueExt;
    use webkit2gtk::{UserContentManagerExt, WebViewExt};
    use wry::WebViewExtUnix;
    let Some(manager) = webview.webview().user_content_manager() else { return };
    let (token, open) = (token.to_string(), std::sync::Arc::new(()));
    manager.connect_script_message_received(Some("ipc"), move |_, message| {
        // (Only a string: what a page made of something else may have no text at all.)
        let Some(message) = message.js_value().filter(ValueExt::is_string) else { return };
        let message = message.to_string();
        if guard.heard(&message) {
            return;
        }
        let Some((i, path, one)) = from_script(&message, &token, &open) else { return };
        let proxy = proxy.clone();
        // The page cannot forge this. It is the origin the server checks. (Not the address that
        // comes with the message: that may be of a page that was only asked for.)
        let origin = {
            let u = shown.borrow();
            u.split_once("://").map(|(scheme, rest)| format!("{scheme}://{}", rest.split('/').next().unwrap_or(""))).unwrap_or_default()
        };
        server.answer_later(wl_demo::Request::from_page(path, origin), move |r| {
            let body = if r.status == 200 { String::from_utf8_lossy(&r.body) } else { "null".into() };
            let js = format!("window.__wlReply({i},{})", js_str(&body));
            let _ = proxy.send_event(wl_demo::ShellCommand::EvalScript { tab_id, js });
            drop(one);
        });
    });
}

/// A message to the bridge: the tab's token, then {i, p}. Gives i, p, and one more of `open`, to
/// be kept until the request is answered. Each takes a thread and memory of the process that
/// all windows share, so there is no answer at all to one that is longer than any script of
/// LiteWolf's sends (their longest is under 3 KB; the port has the same limit), that lacks the
/// token, or that comes while many others of this tab are still open.
#[cfg(target_os = "linux")]
fn from_script(message: &str, token: &str, open: &std::sync::Arc<()>) -> Option<(u64, String, std::sync::Arc<()>)> {
    const LONGEST: usize = 16 * 1024;
    const AT_ONCE: usize = 8;
    if message.len() > LONGEST || std::sync::Arc::strong_count(open) > AT_ONCE {
        return None;
    }
    let msg: serde_json::Value = serde_json::from_str(message.strip_prefix(token)?).ok()?;
    Some((msg["i"].as_u64()?, msg["p"].as_str()?.to_string(), open.clone()))
}

/// Init-script flag telling defense.js to use the bridge.
fn ipc_flag() -> &'static str {
    if cfg!(target_os = "linux") { "window.WL_IPC=true;" } else { "" }
}

/// Where the web engine keeps its files. A private window's is deleted when the window closes.
/// (Windows: its pages live in memory, and aren't in there. Linux: the folder is in memory.)
fn engine_dir(private: bool) -> std::path::PathBuf {
    if private {
        #[cfg(target_os = "linux")]
        return private_linux::folder();
        #[cfg(not(target_os = "linux"))]
        private_dir(std::process::id(), wl_demo::tor::port().is_some())
    } else {
        wl_demo::data_dir().join("webview")
    }
}

/// Windows: all private windows share one, and with it their cookies; one that goes through
/// Tor has its own. Linux: this is where 0.4.2 and older had it, and these start `--forget` of
/// the program that is there now, after an update; for this version see private_linux.rs.
fn private_dir(window: u32, tor: bool) -> std::path::PathBuf {
    if cfg!(windows) {
        return wl_demo::data_dir().join(if tor { format!("{TOR_WINDOW}{window}") } else { "private".into() });
    }
    let memory = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()).map(std::path::PathBuf::from);
    memory.unwrap_or_else(wl_demo::data_dir).join(format!("{PRIVATE_WINDOW}{window}"))
}

/// Up to version 0.4.2 private windows had the same cache and the same list of sites that want
/// encryption as the others. What they left there can't be told apart, so all of it goes, once.
/// (To be called before the web engine starts.)
#[cfg(target_os = "linux")]
fn drop_what_was_shared() {
    let done = wl_demo::data_dir().join("cache-was-shared");
    // (a test run with its own data folder leaves the user's files alone)
    let not_ours = std::env::var_os("WOLFLITE_DATA_DIR").is_some() && ["XDG_CACHE_HOME", "XDG_DATA_HOME"].iter().any(|v| std::env::var_os(v).is_none());
    if not_ours || done.exists() {
        return;
    }
    // (until 0.4.4 the folders had the name of the program's file, whatever that was)
    let file = wl_update::running_binary().ok().and_then(|b| b.file_name()?.to_str().map(str::to_string)).filter(|f| f != PROGRAM && f != "litewolf");
    let mut all = Vec::new();
    for name in [Some(PROGRAM.to_string()), file].into_iter().flatten() {
        let cache = gtk::glib::user_cache_dir().join(&name);
        all.extend(["WebKitCache", "CacheStorage"].map(|d| cache.join(d)));
        // (the last two are SQLite's)
        let sites = gtk::glib::user_data_dir().join(name);
        all.extend(["", "-wal", "-shm"].map(|end| sites.join(format!("hsts-storage.sqlite{end}"))));
    }
    for f in &all {
        let _ = if f.is_dir() { std::fs::remove_dir_all(f) } else { std::fs::remove_file(f) };
    }
    if !all.iter().any(|f| f.exists()) {
        let _ = wl_demo::write_atomic(&done, b"");
    }
}

/// Lies in a private window's folder if add-ons run there.
const WITH_ADDONS: &str = "with-addons";

/// Do add-ons run in this private window?
#[cfg_attr(not(windows), allow(dead_code))]
static PRIVATE_ADDONS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

const TOR_WINDOW: &str = "private-tor-";
/// (Linux)
const PRIVATE_WINDOW: &str = "wolflite-private-";

/// `wolf-shell --forget WINDOW [--tor]`: started when a private window closes, to delete that
/// folder as soon as the engine has let go of it. Another private window may still be using
/// it, and then deletes it later. (A busy computer can take long to end the engine, and what
/// was private isn't to stay because of that.)
fn forget(window: u32, tor: bool) {
    let dir = private_dir(window, tor);
    let in_use = || dir.join("EBWebView").join("lockfile").exists();
    for _ in 0..240 {
        std::thread::sleep(std::time::Duration::from_millis(250));
        if !in_use() && dir.join(WITH_ADDONS).exists() {
            wl_demo::addons::keep_private_data(&dir.join("EBWebView").join("Default"));
            let _ = std::fs::remove_file(dir.join(WITH_ADDONS));
        }
        if !in_use() && std::fs::remove_dir_all(&dir).is_ok() || !dir.exists() {
            return;
        }
    }
}

/// How the engine is started: the same for every webview, or it refuses to make one.
/// Add-ons are switched on, and LiteWolf's own address is declared their shop: that is the
/// one place the engine never lets add-ons read, change or send requests to, so they can't
/// get at your history or settings there. Only 127.0.0.1 counts in that, not the port, and so
/// the port isn't said: it differs from one private window to the next, and they share an
/// engine. (9 is one that no page is ever loaded from.) The rest is what wry passes by itself.
#[cfg(windows)]
fn engine(builder: WebViewBuilder<'_>) -> WebViewBuilder<'_> {
    use wry::WebViewBuilderExtWindows;
    let mut args = String::from("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --autoplay-policy=no-user-gesture-required --apps-gallery-url=http://127.0.0.1:9/");
    // A test copy can be looked into with developer tools from outside.
    let private = wl_demo::is_private();
    if let Some(tor) = wl_demo::tor::port() {
        // Everything goes to Tor, and only Tor looks up the names of sites. Where it isn't
        // running, nothing loads.
        args.push_str(&format!(" --proxy-server=socks5://127.0.0.1:{tor} --host-resolver-rules=\"MAP * ~NOTFOUND , EXCLUDE 127.0.0.1\" --force-webrtc-ip-handling-policy=disable_non_proxied_udp"));
    } else if private {
        // (a local address, or the real one behind a VPN, is what WebRTC tells sites)
        args.push_str(" --force-webrtc-ip-handling-policy=default_public_interface_only");
    }
    if let Some(port) = std::env::var("WOLFLITE_DEVTOOLS_PORT").ok().and_then(|p| p.parse::<u16>().ok()).filter(|_| is_test_copy()) {
        let port = port + private as u16 + wl_demo::tor::port().is_some() as u16;
        args.push_str(&format!(" --remote-debugging-port={port}"));
    }
    if is_hidden() {
        args.push_str(" --mute-audio");
    }
    // ... and be given other switches, to see what they do.
    if let (true, Ok(more)) = (is_test_copy(), std::env::var("WOLFLITE_ENGINE_ARGS")) {
        args = format!("{args} {more}");
    }
    // With add-ons a private window's pages aren't in memory only, because the engine runs none
    // there: they are in its own folder, which is deleted when it closes.
    let addons = PRIVATE_ADDONS.load(std::sync::atomic::Ordering::Relaxed);
    builder.with_browser_extensions_enabled(!private || addons).with_incognito(private && !addons).with_additional_browser_args(args)
}
#[cfg(not(windows))]
fn engine(builder: WebViewBuilder<'_>) -> WebViewBuilder<'_> {
    builder
}

fn attach<'a>(
    builder: WebViewBuilder<'a>,
    window: &'a tao::window::Window,
    container: &'a Container,
) -> wry::Result<wry::WebView> {
    #[cfg(target_os = "linux")]
    {
        use wry::WebViewBuilderExtUnix;
        let _ = window;
        builder.build_gtk(container)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = container;
        builder.build_as_child(window)
    }
}

struct TabEntry {
    id: u64,
    webview: wry::WebView,
    guard: std::rc::Rc<popup_guard::Guard>,
    /// Since when it is out of sight.
    hidden: Option<Instant>,
    /// The engine was told to keep less of it in memory.
    resting: bool,
}

impl TabEntry {
    fn new(id: u64, (webview, guard): (wry::WebView, std::rc::Rc<popup_guard::Guard>)) -> Self {
        TabEntry { id, webview, guard, hidden: None, resting: false }
    }

    /// Runs a script of LiteWolf's in the page without that counting as a click. (To the page
    /// the usual way does, and it may open windows for five seconds then. Something is run in
    /// every page once it is loaded.)
    fn run(&self, js: &str) {
        #[cfg(windows)]
        {
            use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
            use windows::core::{w, HSTRING};
            use wry::WebViewExtWindows;
            let what = HSTRING::from(json!({ "expression": js, "userGesture": false }).to_string());
            let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
            let ran = unsafe { self.webview.controller().CoreWebView2().and_then(|c| c.CallDevToolsProtocolMethod(w!("Runtime.evaluate"), &what, &done)) };
            if ran.is_ok() {
                return;
            }
        }
        #[cfg(target_os = "linux")] // (there is no other way there)
        self.guard.ran();
        let _ = self.webview.evaluate_script(js);
    }

    /// Back, forward or reload, by the engine itself. (A script in the page would do nothing
    /// if the page may run none or its process is gone.)
    fn act(&self, action: &str) {
        #[cfg(target_os = "linux")]
        {
            use webkit2gtk::WebViewExt;
            use wry::WebViewExtUnix;
            let page = self.webview.webview();
            match action {
                "back" => page.go_back(),
                "fwd" => page.go_forward(),
                _ => page.reload(),
            }
        }
        #[cfg(windows)]
        {
            use wry::WebViewExtWindows;
            let done = unsafe {
                self.webview.controller().CoreWebView2().and_then(|c| match action {
                    "back" => c.GoBack(),
                    "fwd" => c.GoForward(),
                    _ => c.Reload(),
                })
            };
            if let Err(e) = done {
                eprintln!("LiteWolf: {action} in tab {}: {e}", self.id);
            }
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        let _ = self.webview.evaluate_script(match action {
            "back" => "history.back()",
            "fwd" => "history.forward()",
            _ => "location.reload()",
        });
    }

    fn show(&mut self, visible: bool) {
        let _ = self.webview.set_visible(visible);
        if visible {
            self.hidden = None;
            self.rest(false);
        } else {
            self.hidden.get_or_insert_with(Instant::now);
        }
    }

    /// A tab you haven't looked at for a while goes on working, but takes up less memory.
    fn rest(&mut self, on: bool) {
        if std::mem::replace(&mut self.resting, on) != on {
            #[cfg(windows)]
            {
                use wry::{MemoryUsageLevel::*, WebViewExtWindows};
                let _ = self.webview.set_memory_usage_level(if on { Low } else { Normal });
            }
        }
    }
}

/// Sends the event loop something about one window.
#[derive(Clone)]
pub struct Teller {
    win: u64,
    proxy: tao::event_loop::EventLoopProxy<wl_demo::ShellCommand>,
}
impl Teller {
    pub fn send_event(&self, cmd: wl_demo::ShellCommand) -> Result<(), ()> {
        self.proxy.send_event(wl_demo::ShellCommand::In { win: self.win, cmd: Box::new(cmd) }).map_err(drop)
    }
}

/// How long a tab is out of sight before it rests.
const REST_AFTER: Duration = Duration::from_secs(60);

fn js_str(s: &str) -> String {
    // JSON string literals are valid JS string literals.
    json!(s).to_string()
}

/// The page-dim setting now: the level, plus 256 when images and videos dim too.
static DIM_NOW: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
fn dim_key(level: u8, media: bool) -> u32 {
    level as u32 | (media as u32) << 8
}

/// A tab's page-load handler. A tab's page scripts carry the dim setting from when
/// the tab was created, so a page that starts loading in an older tab after dimming
/// was turned on, off or changed is sent the current setting. That script may run
/// just before the page scripts, which then keep the values it set (WL_DIM ?? ...),
/// or just after, when __wlDim applies them. When the page is there it is checked once
/// more: a change made while it was on its way reached the page before it instead.
fn on_page_load(
    tab_id: u64,
    created_with: u32,
    proxy: Teller,
    server: wl_demo::ServerHandle,
    guard: std::rc::Rc<popup_guard::Guard>,
) -> impl Fn(wry::PageLoadEvent, String) + 'static {
    let own = std::cell::Cell::new(None);
    move |ev: wry::PageLoadEvent, url: String| {
        // From one of LiteWolf's pages to a website, or back.
        let is_own = own_page(&url).is_some();
        if own.replace(Some(is_own)).is_some_and(|was| was || is_own) {
            let _ = proxy.send_event(wl_demo::ShellCommand::Backdrop { tab_id, url: url.clone() });
        }
        passwords::page_is(tab_id, &url);
        let now = DIM_NOW.load(std::sync::atomic::Ordering::Relaxed);
        let finished = matches!(ev, wry::PageLoadEvent::Finished);
        if finished || now != created_with {
            let (level, media) = (now & 0xFF, now >> 8 != 0);
            let set = format!("window.WL_DIM={level};window.WL_DIM_MEDIA={media};window.__wlDim&&window.__wlDim({level},{media})");
            let js = if finished { format!("if(window.WL_DIM!=={level}||window.WL_DIM_MEDIA!=={media}){{{set}}}") } else { set };
            let _ = proxy.send_event(wl_demo::ShellCommand::EvalScript { tab_id, js });
        }
        if !finished {
            guard.new_page();
        }
        // This runs before the title event for the new page is handled, so the server already
        // knows the new address when that page's title arrives.
        server.page_loads(tab_id, &url, !finished);
    }
}

/// A page changed its own address from `before` to `now`: `None` if it's the same,
/// `Some(true)` for a new page (a visit for history), `Some(false)` if only the part
/// after '#' changed.
pub fn address_change(before: &str, now: &str) -> Option<bool> {
    let page = |u: &str| u.split('#').next().unwrap_or("").to_string();
    if before == now {
        None
    } else {
        Some(page(before) != page(now))
    }
}

/// In the environment of a private window that another window opens: the address to show. Not on
/// its command line, which every user of the computer can read for as long as it runs.
const OPEN: &str = "WOLFLITE_OPEN";

/// Linux: what the program is called for the web engine and the desktop, whatever its file is
/// called. WebKit puts a few things into folders of that name (~/.local/share/wolf-shell and
/// ~/.cache/wolf-shell), which so stay where they always were; "litewolf" there is the data folder.
/// Windows have it as their class (StartupWMClass in litewolf.desktop).
#[cfg(target_os = "linux")]
const PROGRAM: &str = "wolf-shell";

fn main() {
    let to_open = std::env::var(OPEN).ok();
    std::env::remove_var(OPEN); // (not for the programs that this one starts)
    // (asked now, because later there may be another file, or none, in the program's place)
    let _ = wl_update::running_binary();
    let args = launch::only_the_link(std::env::args().collect());
    if let Some(i) = args.iter().position(|a| a == "--forget") {
        return forget(args.get(i + 1).and_then(|w| w.parse().ok()).unwrap_or(0), args.iter().any(|a| a == "--tor"));
    }
    #[cfg(target_os = "linux")]
    video_linux::choose_decoders();
    #[cfg(target_os = "linux")]
    gtk::glib::set_prgname(Some(PROGRAM));
    // `--private PORT`: opened from the LiteWolf on PORT, to show the address in OPEN. (A version
    // that still runs after an update puts it here: `--private PORT URL`.) With `--tor`
    // it goes through Tor, and with `--instead PORT` it takes the place of that window.
    // `--opener-channel NAME` and `--instead-channel NAME` say how to talk to those two; a
    // version that has no channels leaves them out, and then it goes over the ports.
    let after = |name: &str, n: usize| args.iter().position(|a| a == name).and_then(|i| args.get(i + n));
    let mut private = args.iter().any(|a| a == "--private");
    let asked = launch::asked(&args);
    let after_update = args.iter().any(|a| a == "--after-update");
    let to_addons = args.iter().any(|a| a == wl_demo::TO_ADDONS);
    let named = |flag: &str| after(flag, 1).and_then(|n| wl_channel::Name::parse(n));
    let mut opened_from: u16 = after("--private", 1).and_then(|p| p.parse().ok()).unwrap_or(0);
    let mut opener_channel = named("--opener-channel");
    let mut mine = None;
    if !private {
        // (An update from LiteWolf: the one that it replaces is about to end.)
        wl_demo::carry_over(Duration::from_secs(if after_update { 15 } else { 0 }));
        begin_start(&asked);
    }
    let start_is_over = || wl_update::start_is_over(&wl_demo::data_dir());
    if !private && !after_update {
        match launch::start(&asked) {
            Ok(launch::Start::HandedOver) => return start_is_over(),
            // (left to the window that isn't private, if there will be one)
            Ok(launch::Start::Runs(l, channel)) if asked.private => {
                start_is_over();
                private = true;
                opened_from = port::of(&l);
                opener_channel = channel.map(|_| launch::which().name);
            }
            Ok(launch::Start::Runs(l, channel)) => mine = Some((l, channel)),
            Err(e) => could_not_start(&asked, &e),
        }
    }
    if private {
        let (mut opener, has_channel) = (launch::which(), opener_channel.is_some());
        opener.name = opener_channel.unwrap_or(opener.name);
        wl_demo::go_private(opened_from, opener, has_channel);
        if args.iter().any(|a| a == "--tor") {
            wl_demo::tor::go_through().unwrap_or_else(|e| port::give_up(&e));
        }
        #[cfg(target_os = "linux")]
        private_linux::keep_in_memory();
    }
    if after_update && !private && !launch::the_replaced_one_ends(to_addons) {
        could_not_start(&asked, &port::OLD_STAYS.into());
    }
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<wl_demo::ShellCommand>();
    let mine = match mine {
        Some(m) => Ok(m),
        None if private => port::any().map(|l| (l, None)),
        // After an update. (LiteWolf may have been started by hand in the meantime.)
        None => match launch::start(&asked) {
            Ok(launch::Start::HandedOver) => return start_is_over(),
            Ok(launch::Start::Runs(l, channel)) => Ok((l, channel)),
            Err(e) => could_not_start(&asked, &e),
        },
    };
    // Counted only now: a start that another LiteWolf took over says nothing about this version.
    let probation = if private { None } else { count_start(&asked, true) };
    let (mut server, channel) = mine
        .and_then(|(l, channel)| Ok((port::serve(l, private, cmd_tx, after_update)?, channel)))
        .unwrap_or_else(|e| port::give_up(&e));
    // Where other LiteWolf processes find this one.
    let serving = if private {
        let ours = launch::which().name.of_a_private_window();
        match ours.and_then(|name| wl_channel::Listener::open(&name).map(|l| (name, l))) {
            Ok((name, l)) => Some(launch::serve(name, l, server.clone())),
            Err(e) => {
                eprintln!("LiteWolf: no channel for other windows: {e}");
                None
            }
        }
    } else {
        let listener = channel.and_then(wl_channel::Held::until_the_end);
        launch::get_the_lock_later(server.clone(), listener.is_some());
        listener.map(|l| launch::serve(launch::which().name, l, server.clone()))
    };
    #[cfg(target_os = "linux")]
    std::thread::spawn(private_linux::forget_ended);
    if !private {
        sync_start_menu(wl_demo::Settings::load().start_menu);
        // What a private window that crashed left behind.
        #[cfg(windows)]
        if private_dir(0, false).exists() {
            std::thread::spawn(|| forget(0, false));
        }
    } else {
        prepare_private(&server);
        if let Some(url) = to_open.as_ref().or(after("--private", 2)).filter(|_| asked.url.is_none()) {
            server.open_first(url);
        }
        wl_demo::tor::start(engine_dir(true));
    }

    if let Some(url) = &asked.url {
        server.open_first(url);
    }
    if to_addons {
        server.addons_first();
    }

    #[cfg(target_os = "linux")]
    allow_more_files();
    // (The passwords that are used go through here. The engine's processes are others. A test wants
    // to look at this one, and never has the vault you use.)
    if !port::is_tested() {
        wl_vault::hide_memory();
    }
    let event_loop = EventLoopBuilder::<wl_demo::ShellCommand>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    passwords::begin(event_loop.create_proxy());
    #[cfg(target_os = "linux")]
    {
        test_linux::listen();
        let proxy = event_loop.create_proxy();
        look_linux::begin(move || {
            if wl_demo::Settings::load().theme == wl_demo::Theme::System {
                let _ = proxy.send_event(wl_demo::ShellCommand::Theme { theme: wl_demo::Theme::System });
            }
        });
        look_linux::set(wl_demo::Settings::load().theme);
    }

    // Forward server commands into the event loop.
    std::thread::spawn(move || {
        for cmd in cmd_rx {
            if proxy.send_event(cmd).is_err() {
                break;
            }
        }
    });

    // Page-dim level (0 = off) and media flag from saved settings, so new pages dim
    // from first paint.
    let (dim, dim_media) = server.dimming();
    DIM_NOW.store(dim_key(dim, dim_media), std::sync::atomic::Ordering::Relaxed);
    // The web engine's profile (cookies, site storage) lives in LiteWolf's data
    // folder, not next to the executable (which may be read-only, e.g. /usr/bin).
    // (Linux: a private window has nothing there; see private_linux::keep_in_memory)
    let profile = Some(engine_dir(private)).filter(|_| !(private && cfg!(target_os = "linux")));
    #[cfg(target_os = "linux")]
    if !private {
        drop_what_was_shared();
    }
    let web_context = std::rc::Rc::new(std::cell::RefCell::new(wry::WebContext::new(profile)));
    let tell = event_loop.create_proxy();
    let making = server.clone();
    let make = move |target: &tao::event_loop::EventLoopWindowTarget<wl_demo::ShellCommand>, win: u64, place: Place, first: (u64, String, String)| {
        Win::open(target, Teller { win, proxy: tell.clone() }, making.clone(), web_context.clone(), place, first)
    };

    // One window, or the ones that were open when an update restarted LiteWolf.
    let given = after("--at", 1).map(|a| match a.split(',').filter_map(|n| n.parse().ok()).collect::<Vec<i32>>()[..] {
        [x, y, w, h] => Place { at: Some((x, y)), size: Some((w, h)), maximized: false },
        _ => Place { maximized: true, ..Place::default() },
    });
    be_slow_for_a_test();
    #[cfg(target_os = "linux")]
    addons_linux::begin(&server);
    let mut wins: Vec<Win> = Vec::new();
    for (win, id, url, token) in server.first_tabs() {
        let place = match wins.last() {
            Some(before) => before.place().beside(),
            None => given.clone().unwrap_or_else(|| Place::last_time(&event_loop)),
        };
        wins.push(make(&event_loop, win, place, (id, url, token)).unwrap_or_else(|e| {
            server.no_window(); // (who asks for something while the message is up is told so)
            port::give_up(&std::io::Error::new(port::NO_WINDOW, e))
        }));
    }
    #[cfg(target_os = "linux")]
    blocking_linux::set(&engine_dir(private), wl_demo::blocking::webkit_rules(&server.unblocked_sites()));

    // The windows are there: a version on probation has to stay up from here on.
    let mut probation = probation.map(|version| (version, Instant::now()));
    toolbar::keep_checking(event_loop.create_proxy());
    let mut instead: Option<u16> = after("--instead", 1).and_then(|p| p.parse().ok());
    let instead_channel = named("--instead-channel");
    #[cfg(any(windows, target_os = "linux"))]
    let mut addons_due = true;
    // Those that are to close, and wait for what LiteWolf has said it will open.
    let mut closing: Vec<u64> = Vec::new();

    event_loop.run(move |event, target, control_flow| {
        use wl_demo::ShellCommand as C;
        let ending = matches!(*control_flow, ControlFlow::ExitWithCode(_));
        server.loop_runs();
        *control_flow = ControlFlow::Wait;

        match event {
            Event::UserEvent(C::Staying { reply }) => {
                if !ending {
                    let _ = reply.send(server.promise());
                }
            }
            Event::UserEvent(C::Kept) => {
                server.kept();
                if !server.has_promised() {
                    for id in std::mem::take(&mut closing) {
                        if let Some(i) = wins.iter().position(|w| w.id == id) {
                            close_window(&mut wins, i, &server, control_flow);
                        }
                    }
                }
            }
            // It was closed and started again in the same moment. That is the window it had, with
            // the tabs that are in it.
            Event::UserEvent(C::NewWindow { win, at: None, .. }) if !closing.is_empty() && server.take_back(win) => {
                let again = closing.pop();
                if let Some(w) = wins.iter_mut().find(|w| Some(w.id) == again) {
                    server.in_front(w.id);
                    w.run(C::WindowFront);
                }
            }
            Event::UserEvent(C::ToolbarCheck) => {
                if let Some((version, _)) = probation.take_if(|(_, since)| since.elapsed() >= PROBATION) {
                    // (not if the next update was installed meanwhile: that one isn't proven yet)
                    let data = wl_demo::data_dir();
                    if let (true, Ok(exe)) = (wl_update::pending_version(&data).unwrap_or_default() == version, wl_update::running_binary()) {
                        wl_update::confirm_healthy(&data, &exe);
                    }
                }
                for w in &mut wins {
                    let there = w.check_toolbar(false);
                    if !there {
                        continue;
                    }
                    // Not before the toolbar is up: giving the engine an add-on while the first
                    // pages load is asking for trouble.
                    #[cfg(windows)]
                    if std::mem::take(&mut addons_due) {
                        addons::sync(&w.chrome, server.addons(), server.addon_renamer());
                    }
                    #[cfg(target_os = "linux")]
                    if std::mem::take(&mut addons_due) {
                        addons_linux::start(&w.chrome);
                    }
                    if let Some(old) = instead.take() {
                        let channel = instead_channel.clone();
                        std::thread::spawn(move || match channel {
                            Some(c) => {
                                if let Err(e) = wl_channel::ask(&c, &wl_channel::Command::CloseReplaced, Duration::from_secs(5)) {
                                    eprintln!("LiteWolf: the window this one replaces stays open: {e}");
                                }
                            }
                            None => drop(wl_net::get(&format!("http://127.0.0.1:{old}/api/window/close")).call()),
                        });
                    }
                    keep_ready(&w.window, &mut w.state);
                }
                for e in wins.iter_mut().flat_map(|w| w.tabs.values_mut()).filter(|e| !e.resting && e.hidden.is_some_and(|h| h.elapsed() > REST_AFTER)) {
                    e.rest(true);
                }
            }
            #[cfg(target_os = "linux")]
            Event::UserEvent(C::MouseHeld { reply }) => drag_linux::was_cancelled(reply),
            #[cfg(not(target_os = "linux"))]
            Event::UserEvent(C::MouseHeld { reply }) => drop(reply.send(mouse_held())),
            Event::UserEvent(C::NewWindow { win, tab_id, url, token, at }) => {
                let dropped = at.and_then(|(from, x, y)| {
                    let w = wins.iter().find(|w| w.id == from)?;
                    let (corner, scale) = (w.window.outer_position().ok()?, w.window.scale_factor());
                    #[cfg(target_os = "linux")] // (there x and y count from the mouse)
                    let corner = drag_linux::ended_at().map_or(corner, |p| p.to_physical(scale));
                    let px = |v: i32| (v as f64 * scale).round() as i32;
                    let screens: Vec<_> = target.available_monitors().map(|m| (m.position().into(), m.size().into())).collect();
                    w.place().dropped((corner.x + px(x), corner.y + px(y)), px(100), &screens)
                });
                let place = dropped.or_else(|| wins.iter().max_by_key(|w| w.used).map(|w| w.place().beside())).unwrap_or_default();
                match make(target, win, place, (tab_id, url, token)) {
                    Ok(w) => {
                        w.window.set_focus();
                        wins.push(w);
                    }
                    Err(e) => {
                        eprintln!("LiteWolf: could not open a window: {e}");
                        server.window_closed(win);
                    }
                }
            }
            Event::UserEvent(C::Passwords) => passwords::run(&mut wins),
            Event::UserEvent(C::Quit) => {
                server.ending();
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(C::In { win, cmd }) => {
                let Some(i) = wins.iter().position(|w| w.id == win) else { return };
                match *cmd {
                    C::WindowClose if server.has_promised() => closing.push(win),
                    C::WindowClose => close_window(&mut wins, i, &server, control_flow),
                    C::ToolbarGone => drop(wins[i].check_toolbar(true)),
                    cmd => {
                        // (what LiteWolf was started again for is in it now)
                        if matches!(cmd, C::WindowFront) {
                            closing.retain(|w| *w != win);
                        }
                        wins[i].run(cmd)
                    }
                }
            }
            // The settings hold for all windows ...
            Event::UserEvent(cmd @ (C::Dim { .. } | C::YouTube { .. } | C::Theme { .. })) => {
                for w in &mut wins {
                    w.run(cmd.clone());
                }
            }
            // ... and the rest isn't about a window.
            Event::UserEvent(cmd) => {
                if let Some(w) = wins.first_mut() {
                    w.run(cmd);
                }
            }
            Event::WindowEvent { event, window_id, .. } => {
                let Some(i) = wins.iter().position(|w| w.window.id() == window_id) else { return };
                match event {
                    // (Linux: that counts the window's shadow; see `watch_size`)
                    WindowEvent::Resized(size) if cfg!(not(target_os = "linux")) => {
                        let w = &wins[i];
                        apply_layout(&w.chrome, &w.tabs, &w.state, size, w.window.scale_factor());
                    }
                    WindowEvent::Focused(true) => {
                        wins[i].used = Instant::now();
                        server.in_front(wins[i].id);
                    }
                    WindowEvent::CloseRequested if server.has_promised() => closing.push(wins[i].id),
                    WindowEvent::CloseRequested => close_window(&mut wins, i, &server, control_flow),
                    _ => {}
                }
            }
            Event::LoopDestroyed => {
                // (a LiteWolf that is started now waits until this one has ended)
                if let Some(s) = &serving {
                    s.stop();
                }
                if let Some(w) = wins.iter().max_by_key(|w| w.used) {
                    w.place().remember();
                }
                server.closing();
                #[cfg(target_os = "linux")]
                addons_linux::end();
                // Closed before the time was up, but it did not fail.
                if probation.is_some() {
                    wl_update::take_back_start(&wl_demo::data_dir());
                    wl_update::start_is_over(&wl_demo::data_dir());
                }
                wl_demo::tor::stop();
                #[cfg(target_os = "linux")]
                private_linux::forget();
                #[cfg(not(target_os = "linux"))]
                if let (true, Ok(exe)) = (private, wl_update::running_binary()) {
                    let tor = if wl_demo::tor::port().is_some() { "--tor" } else { "" };
                    let _ = wl_update::spawn_detached(&exe, &["--forget", &std::process::id().to_string(), tor]);
                }
            }
            _ => {}
        }
    });
}

/// How long a new version's window has to be open before the previous version is deleted.
const PROBATION: Duration = Duration::from_secs(20);

/// Notes that a version which an update installed is being started: if it crashes before it can
/// be counted, the next start knows. After too many, the previous version is started instead.
fn begin_start(asked: &launch::Asked) {
    let Ok(exe) = wl_update::running_binary() else { return };
    if wl_update::begin_start(&wl_demo::data_dir(), &exe) == wl_update::Startup::RolledBack {
        start_previous(asked, &exe);
    }
}

/// The previous version has been put back: it does what this one was started for.
fn start_previous(asked: &launch::Asked, exe: &std::path::Path) -> ! {
    let mut args = vec!["--after-update"];
    // (it would open a private one in a window that isn't)
    args.extend(asked.url.as_deref().filter(|_| !asked.private));
    let _ = wl_update::spawn_detached(exe, &args);
    std::process::exit(0);
}

/// Counts a start of a version that an update installed, and says which one is on probation. If
/// too many failed before this one, the previous version is put back and started instead.
/// `runs`: this one isn't failing itself.
fn count_start(asked: &launch::Asked, runs: bool) -> Option<String> {
    let exe = wl_update::running_binary().ok()?;
    let data = wl_demo::data_dir();
    match wl_update::startup_check(&data, &exe) {
        wl_update::Startup::Probation => Some(wl_update::pending_version(&data).unwrap_or_default()),
        wl_update::Startup::RolledBack => start_previous(asked, &exe),
        wl_update::Startup::Normal => {
            if runs {
                wl_update::cleanup_old(&exe);
            }
            None
        }
    }
}

/// As many open files as the system lets this process have. It usually starts with fewer (1024),
/// and if it runs out of them the web engine ends the whole program.
#[cfg(target_os = "linux")]
fn allow_more_files() {
    let mut l = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut l) == 0 && l.rlim_cur < l.rlim_max {
            l.rlim_cur = l.rlim_max;
            libc::setrlimit(libc::RLIMIT_NOFILE, &l);
        }
    }
}

/// Says why, and ends. A new version that never gets further has to make room for the previous one.
fn could_not_start(asked: &launch::Asked, why: &std::io::Error) -> ! {
    let data = wl_demo::data_dir();
    wl_update::start_is_over(&data);
    // (too long an address: the one that runs is well, and so is this one)
    if why.kind() != port::TOO_LONG && !wl_update::another_is_judged(&data) {
        count_start(asked, false);
    }
    port::give_up(why)
}

/// Is a mouse button down? A drag that Escape ended leaves it so. (Linux: see drag_linux.rs.)
#[cfg(not(target_os = "linux"))]
fn mouse_held() -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
        // (a hidden copy is not what the mouse is used for)
        return !is_hidden() && [VK_LBUTTON, VK_RBUTTON].iter().any(|b| unsafe { GetAsyncKeyState(b.0 as i32) } < 0);
    }
    #[cfg(not(windows))]
    false
}

/// The last one is what LiteWolf ends with; what is open in it is there the next time.
fn close_window(wins: &mut Vec<Win>, i: usize, server: &wl_demo::ServerHandle, control_flow: &mut ControlFlow) {
    if wins.len() == 1 {
        server.ending();
        *control_flow = ControlFlow::Exit;
        return;
    }
    let w = wins.remove(i);
    w.window.set_visible(false);
    server.window_closed(w.id);
    #[cfg(target_os = "linux")]
    for page in w.tabs.values().map(|e| &e.webview).chain([&w.chrome]) {
        passwords_linux::hear_no_more(page);
    }
}

/// Where a window is and how big (physical px).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Place {
    at: Option<(i32, i32)>,
    size: Option<(i32, i32)>,
    maximized: bool,
}

impl Place {
    fn file() -> std::path::PathBuf {
        wl_demo::data_dir().join("window.json")
    }
    /// For the next one: not exactly on top of this.
    fn beside(self) -> Place {
        Place { at: self.at.map(|(x, y)| (x + 32, y + 32)), maximized: false, ..self }
    }
    /// For a tab dropped outside of its window: a window like this one with its corner at
    /// (x, y), moved so far that it can be taken hold of (`grip` px) on the screen it is on.
    /// None if that isn't on any. (Under Wayland the system decides where it goes.)
    fn dropped(self, (x, y): (i32, i32), grip: i32, screens: &[((i32, i32), (i32, i32))]) -> Option<Place> {
        let on = |((sx, sy), (sw, sh)): &((i32, i32), (i32, i32))| (*sx..sx + sw).contains(&(x + grip)) && (*sy..sy + sh).contains(&(y + grip / 5));
        let ((sx, sy), (sw, sh)) = *screens.iter().find(|s| on(s))?;
        let at = (x.min(sx + sw - 2 * grip).max(sx), y.min(sy + sh - grip).max(sy));
        Some(Place { at: Some(at), maximized: false, ..self })
    }
    fn remember(self) {
        // A maximized window keeps the size it had before that.
        let before: Place = if self.size.is_none() { wl_demo::load_json(&Self::file()) } else { Place::default() };
        let place = Place { at: self.at.or(before.at), size: self.size.or(before.size), ..self };
        let _ = serde_json::to_vec(&place).map(|v| wl_demo::write_atomic(&Self::file(), &v));
    }
    /// As it was when LiteWolf closed, if that is still on a screen.
    fn last_time<T>(screens: &tao::event_loop::EventLoopWindowTarget<T>) -> Place {
        let p: Place = wl_demo::load_json(&Self::file());
        let there = screens.available_monitors().any(|m| p.fits(m.position().into(), m.size().into()));
        let p = Place { at: p.at.filter(|_| there), size: p.size.filter(|(w, h)| *w >= 400 && *h >= 300), maximized: p.maximized };
        #[cfg(windows)]
        if let (Some(at), Some(size)) = (p.at, p.size) {
            let (at, size) = inside(at, size, work_area(at, size));
            return Place { at: Some(at), size: Some(size), ..p };
        }
        p
    }
    /// Enough of its top is on this screen to take hold of it.
    fn fits(&self, (sx, sy): (i32, i32), (sw, sh): (i32, i32)) -> bool {
        let (Some((x, y)), Some((w, _))) = (self.at, self.size) else { return false };
        y >= sy - 10 && y + 40 <= sy + sh && (x + w).min(sx + sw) - x.max(sx) >= 200
    }
}

/// A window that lies in this area with all of it: moved as little as that takes, and made
/// smaller only if it doesn't fit. Both are a corner and a size.
#[cfg(any(windows, test))]
fn inside((x, y): (i32, i32), (w, h): (i32, i32), ((ax, ay), (aw, ah)): ((i32, i32), (i32, i32))) -> ((i32, i32), (i32, i32)) {
    let (w, h) = (w.min(aw), h.min(ah));
    ((x.min(ax + aw - w).max(ax), y.min(ay + ah - h).max(ay)), (w, h))
}

/// The screen that a window is on (or nearest to), without the taskbar.
#[cfg(windows)]
fn work_area(at: (i32, i32), size: (i32, i32)) -> ((i32, i32), (i32, i32)) {
    use windows::Win32::{Foundation::RECT, Graphics::Gdi::*};
    let r = RECT { left: at.0, top: at.1, right: at.0 + size.0, bottom: at.1 + size.1 };
    let mut m = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if !unsafe { GetMonitorInfoW(MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST), &mut m) }.as_bool() {
        return (at, size);
    }
    let a = m.rcWork;
    ((a.left, a.top), (a.right - a.left, a.bottom - a.top))
}

/// A window with its toolbar and tabs.
struct Win {
    id: u64,
    /// (The pages go before the window they are in.)
    chrome: wry::WebView,
    tabs: HashMap<u64, TabEntry>,
    state: ShellState,
    window: tao::window::Window,
    watch: toolbar::Watch,
    /// When it last had the keyboard.
    used: Instant,
}

impl Win {
    fn open(
        target: &tao::event_loop::EventLoopWindowTarget<wl_demo::ShellCommand>,
        proxy: Teller,
        server: wl_demo::ServerHandle,
        web_context: std::rc::Rc<std::cell::RefCell<wry::WebContext>>,
        place: Place,
        (first, url, token): (u64, String, String),
    ) -> Result<Win, String> {
        let builder = WindowBuilder::new()
            .with_title(if wl_demo::is_private() { "LiteWolf (private)" } else { "LiteWolf" })
            .with_inner_size(LogicalSize::new(1280.0, 840.0))
            .with_decorations(false) // we draw the chrome: tabs + window controls
            .with_visible(!is_hidden() && cfg!(not(target_os = "linux"))) // (Linux: once it has its border)
            .with_maximized(place.maximized)
            .with_window_icon(app_icon(false));
        #[cfg(windows)]
        let builder = {
            use tao::platform::windows::WindowBuilderExtWindows;
            builder.with_taskbar_icon(app_icon(true))
        };
        let builder = match place.size {
            Some((w, h)) => builder.with_inner_size(PhysicalSize::new(w, h)),
            None => builder,
        };
        let builder = match place.at {
            Some((x, y)) => builder.with_position(PhysicalPosition::new(x, y)),
            None => builder,
        };
        let window = builder.build(target).map_err(|e| e.to_string())?;
        #[cfg(target_os = "linux")]
        {
            use tao::platform::unix::WindowExtUnix;
            resize_edges_linux::border(window.gtk_window());
            window.set_visible(true);
        }
        #[cfg(windows)]
        if !place.maximized {
            use tao::platform::windows::WindowExtWindows;
            use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};
            let (at, now) = (window.outer_position().unwrap_or_default(), window.outer_size());
            // (tao adds the frame of a window with a title bar, which this one doesn't have)
            let (mut at, mut size) = ((at.x, at.y), place.size.unwrap_or((now.width as i32, now.height as i32)));
            if place.at.is_none() {
                // Windows chose the corner, and doesn't look whether the rest is on the screen.
                (at, size) = inside(at, size, work_area(at, size));
            }
            let _ = unsafe { SetWindowPos(HWND(window.hwnd() as _), None, at.0, at.1, size.0, size.1, SWP_NOZORDER | SWP_NOACTIVATE) };
        }
        let backdrop = Backdrop::of(wl_demo::Settings::load().theme, &window);
        window.set_background_color(Some(backdrop.toolbar()));
        let (dim, dim_media) = server.dimming();
        let marks = server.marks_bar();
        let mut state = ShellState {
            id: proxy.win,
            backdrop,
            spare: None,
            spare_token: String::new(),
            spare_gone: Default::default(),
            spare_used: Default::default(),
            spare_due: Instant::now() + Duration::from_secs(2),
            spare_until: Instant::now() + READY_FOR,
            server,
            halves: None,
            active: first,
            chrome_h: CHROME_HEIGHT + if marks { MARKS_HEIGHT } else { 0 },
            dim,
            dim_media,
            container: make_container(&window),
            proxy,
            web_context,
            fullscreen: None,
            fullscreen_from_maximized: false,
            #[cfg(target_os = "linux")]
            becomes: None,
            #[cfg(target_os = "linux")]
            size_before: Default::default(),
            overlay: None,
            overlay_h: 0,
            #[cfg(target_os = "linux")]
            shape: Default::default(),
            #[cfg(target_os = "linux")]
            find: None,
            #[cfg(windows)]
            edges: 0,
            #[cfg(any(windows, target_os = "linux"))]
            addon: None,
            #[cfg(any(windows, target_os = "linux"))]
            addon_closed: None,
        };
        let chrome = make_toolbar(&window, &mut state).map_err(|e| e.to_string())?;
        #[cfg(target_os = "linux")]
        {
            use tao::platform::unix::WindowExtUnix;
            if let Some(tor) = wl_demo::tor::port() {
                blocking_linux::go_through(&chrome, tor);
            }
            let (bar, win) = (wry::WebViewExtUnix::webview(&chrome), window.gtk_window().clone());
            shortcuts::install(window.gtk_window(), state.proxy.clone(), state.id, move || gtk::prelude::GtkWindowExt::focused_widget(&win).is_some_and(|w| w == bar));
            drag_linux::watch_keys(window.gtk_window());
            watch_size(&state.container, state.proxy.clone());
            static ONCE: std::sync::Once = std::sync::Once::new(); // (all windows share the web context)
            ONCE.call_once(|| downloads_linux::install(&chrome));
        }
        let made = open_tab(first, &url, &token, true, &window, &mut state).map_err(|e| e.to_string())?;
        let tabs = HashMap::from([(first, TabEntry::new(first, made))]);
        #[cfg(windows)]
        {
            use tao::platform::windows::WindowExtWindows;
            state.edges = resize_edges::install(window.hwnd());
        }
        apply_layout(&chrome, &tabs, &state, layout_size(&window, &state.container), window.scale_factor());
        Ok(Win { id: state.id, chrome, tabs, state, window, watch: toolbar::Watch::new(), used: Instant::now() })
    }

    fn run(&mut self, cmd: wl_demo::ShellCommand) {
        handle_command(cmd, &self.window, &self.chrome, &mut self.tabs, &mut self.state);
    }

    /// Where the page of the tab in front is: left, top, right and bottom in logical px.
    fn page_area(&self) -> [f64; 4] {
        let (size, scale) = (layout_size(&self.window, &self.state.container), self.window.scale_factor());
        let (x, w) = self.state.across(self.state.active, size.width, scale);
        [x as f64 / scale, self.state.chrome_h as f64, (x + w) as f64 / scale, size.height as f64 / scale]
    }

    /// Is the toolbar there? If it is gone (`crashed`: the engine says so), it gets a new one.
    /// (To load the page again isn't enough: while its old process is still on the way out,
    /// the engine takes no notice of that.)
    fn check_toolbar(&mut self, crashed: bool) -> bool {
        let there = !crashed && self.watch.check(&self.chrome);
        if if crashed { self.watch.crashed() } else { self.watch.is_gone() } {
            eprintln!("LiteWolf: the toolbar was gone; making another one");
            self.state.server.toolbar_lost();
            // (By itself a process that hangs goes on for minutes after its page is closed.)
            #[cfg(target_os = "linux")]
            webkit2gtk::WebViewExt::terminate_web_process(&wry::WebViewExtUnix::webview(&self.chrome));
            (self.state.overlay, self.state.overlay_h) = (None, 0);
            match make_toolbar(&self.window, &mut self.state) {
                Ok(new) => self.chrome = new,
                Err(e) => eprintln!("LiteWolf: no toolbar: {e}"),
            }
            let _ = self.chrome.set_visible(self.state.fullscreen.is_none());
            apply_layout(&self.chrome, &self.tabs, &self.state, layout_size(&self.window, &self.state.container), self.window.scale_factor());
        }
        there
    }

    fn place(&self) -> Place {
        let (w, maximized) = (&self.window, self.window.is_maximized());
        let size = place_size(w, &self.state.container);
        // (a maximized window's own size isn't told: the usual one is used after that)
        let normal = !maximized && self.state.fullscreen.is_none() && !w.is_minimized();
        Place {
            at: w.outer_position().ok().filter(|_| normal).map(|p| (p.x, p.y)),
            size: normal.then_some((size.width as i32, size.height as i32)),
            maximized,
        }
    }
}

/// The toolbar: a page like any other, in a webview above the tabs.
fn make_toolbar(window: &tao::window::Window, state: &mut ShellState) -> wry::Result<wry::WebView> {
    let (private, tor) = (wl_demo::is_private(), wl_demo::tor::port().is_some());
    let (context, url) = (state.web_context.clone(), port::own_base() + "/chrome");
    let mut context = context.borrow_mut();
    let builder = engine(WebViewBuilder::with_web_context(&mut context));
    #[cfg(not(target_os = "linux"))]
    let builder = builder.with_url(&url);
    let only = url.clone();
    let chrome = attach(
        builder
            // It never shows anything else: a website in its place could draw a false address bar.
            // (Linux asks for frames too: that is the empty one an icon is loaded in, see chrome.html.)
            .with_navigation_handler(move |to| to == only || to == "about:srcdoc")
            .with_new_window_req_handler(|_| false)
            .with_focused(false)
            .with_background_color(state.backdrop.toolbar())
            .with_initialization_script(&format!("{}window.WL_WIN={};window.WL_BAR={};window.WL_PRIVATE={private};window.WL_TOR={tor};", port_for_scripts(), state.id, state.server.marks_bar())),
        window,
        &state.container,
    )?;
    set_theme(wl_demo::Settings::load().theme, window, &chrome);
    #[cfg(target_os = "linux")]
    {
        drag_linux::install(&chrome);
        overlay_linux::install(&chrome, &state.shape);
        if tor {
            blocking_linux::ask_only_tor(&chrome);
        }
        blocking_linux::no_cookies(&chrome, &engine_dir(private));
        // (The scheme can only be registered once there is a webview, and has to be before
        // the first one loads anything.)
        scheme_linux::install(&chrome, &url, &state.server, Default::default(), |_| {});
        passwords_linux::listen(&chrome, state.id, true);
        chrome.load_url(&url)?;
    }
    #[cfg(windows)]
    {
        let proxy = state.proxy.clone();
        toolbar::when_gone(&chrome, move || {
            let _ = proxy.send_event(wl_demo::ShellCommand::ToolbarGone);
        });
        if private {
            addons::protect(&chrome);
        }
        passwords_windows::listen(&chrome, state.id);
    }
    Ok(chrome)
}

/// The script for every page, knowing the sites on which nothing is blocked.
fn page_script(unblocked: &[String]) -> String {
    let sites: Vec<String> = unblocked.iter().map(|s| js_str(s.trim().trim_start_matches("www.")).replace("*/", "")).collect();
    packed!("defense.js").text().replace("/*OFF*/", &sites.join(","))
}

/// Tells page scripts where LiteWolf's port is. (Linux: it has none, and see `install_bridge`.)
fn port_for_scripts() -> String {
    if cfg!(target_os = "linux") { String::new() } else { format!("window.WL_PORT={PORT};") }
}

/// How a message of icon.js begins. Then come the origin of its page, a new line, and the
/// address of the icon the page declares (or nothing).
const ICON_REPORT: &str = "wlicon";

/// The origin and the icon's address in such a message, unless it is longer than one can be.
fn icon_report(said: &str) -> Option<(&str, &str)> {
    said.strip_prefix(ICON_REPORT).filter(|s| s.len() < 103_000)?.split_once('\n')
}

/// Makes a tab's webview: the page at `url`, with LiteWolf's page scripts.
fn open_tab(id: u64, url: &str, token: &str, visible: bool, window: &tao::window::Window, state: &mut ShellState) -> wry::Result<(wry::WebView, std::rc::Rc<popup_guard::Guard>)> {
    let server = state.server.clone();
    let guard = std::rc::Rc::new(popup_guard::Guard::new(id, state.id, state.server.clone(), state.proxy.clone()));
    let init = format!(
        "{}window.WL_TAB_ID={id};window.WL_TOKEN={};window.WL_DIM=window.WL_DIM??{};window.WL_DIM_MEDIA=window.WL_DIM_MEDIA??{};{}",
        port_for_scripts(), js_str(token), state.dim, state.dim_media, ipc_flag()
    );
    let context = state.web_context.clone();
    let mut context = context.borrow_mut();
    #[cfg(target_os = "linux")]
    let shown = shown_linux::Shown::default();
    let builder = engine(WebViewBuilder::with_web_context(&mut context));
    let loads = on_page_load(id, dim_key(state.dim, state.dim_media), state.proxy.clone(), state.server.clone(), guard.clone());
    #[cfg(not(target_os = "linux"))] // (there tab_events_linux.rs does it)
    let builder = builder.with_navigation_handler(encrypted_only(id, state.proxy.clone(), guard.clone())).with_on_page_load_handler(loads).with_url(url); // (Linux: below)
    let webview = attach(
        builder
            .with_visible(visible)
            .with_focused(visible) // (else one that is made ahead of time takes the keyboard from the page)
            .with_background_color(state.backdrop.page(url))
            .with_initialization_script(&init)
            .with_initialization_script(&if cfg!(windows) { guard.script() } else { String::new() }) // (Linux: tab_events_linux.rs)
            .with_initialization_script(&page_script(&state.server.unblocked_sites()))
            .with_initialization_script(&packed!("dim.js").text())
            .with_initialization_script(&packed!("youtube.js").text())
            .with_initialization_script(&if cfg!(windows) { packed!("stores.js").text() } else { String::new() })
            .with_initialization_script(&if cfg!(windows) { packed!("icon.js").text() } else { String::new() }) // (Linux: tab_events_linux.rs)
            .with_document_title_changed_handler(move |title| server.page_title(id, &title)),
        window,
        &state.container,
    )?;
    #[cfg(windows)]
    {
        // A page that changed its own address (YouTube going to the next video) counts as a
        // visit; a jump within the page only changes the tab's address.
        let (win, opens, moves, settles, icons) = (state.id, state.server.clone(), state.server.clone(), state.server.clone(), state.server.clone());
        let icon = move |page: &str, said: &str| {
            if let Some((_, icon)) = icon_report(said) {
                icons.page_icon(id, page, icon);
            }
        };
        tab_events::install(&webview, id, state.proxy.clone(), Some(guard.clone()), move |url| opens.open_in_new_tab(win, url), move |url, visit| moves.page_loads(id, url, !visit), icon, move || settles.tab_settled(id));
        blocking::install(&webview, state.server.blocker());
        let server = state.server.clone();
        tab_events::when_entered(&webview, move || server.half_clicked(id));
        passwords_windows::hear_logins(&webview, state.id, id);
    }
    #[cfg(target_os = "linux")]
    {
        use shown_linux::News;
        let (win, opens, icons, server) = (state.id, state.server.clone(), state.server.clone(), state.server.clone());
        // (wry's own handler for pages that load would give the address that was asked for last.)
        scheme_linux::install(&webview, url, &state.server, shown.clone(), move |news| match news {
            News::Page(url) => loads(wry::PageLoadEvent::Started, url.to_string()),
            News::Loaded(url) => loads(wry::PageLoadEvent::Finished, url.to_string()),
            News::Moved { before, now, loaded } => {
                if let Some(visit) = address_change(before, now) {
                    server.page_loads(id, now, !(visit && loaded)); // (else it is one once it has loaded)
                }
            }
            News::Settled => server.tab_settled(id),
            News::StillTo(url) => server.tab_goes_to(id, url),
            News::SetsOut => {}
        });
        // (The page can't say this itself. The one the tab shows by now may be another one.)
        let icon = move |said: &str| {
            if let Some((page, icon)) = icon_report(said) {
                icons.page_icon(id, page, icon);
            }
        };
        install_bridge(&webview, id, state.proxy.clone(), guard.clone(), state.server.clone(), token, shown.clone());
        addons_linux::install(&webview, id, url, shown.clone(), guard.clone());
        tab_events_linux::install(&webview, guard.clone(), shown, move |url| opens.open_in_new_tab(win, url), icon, |page| passwords::watcher(page, passwords_linux::SEND));
        passwords_linux::listen(&webview, win, false);
        passwords_linux::hear_logins(&webview, id);
        blocking_linux::install(&webview);
        {
            use gtk::prelude::*;
            use webkit2gtk::WebViewExt;
            use wry::WebViewExtUnix;
            // A page goes fullscreen, or leaves it. (false: WebKit then does so with the window.)
            let proxy = state.proxy.clone();
            let tell = move |page: &webkit2gtk::WebView, on| {
                tab_events_linux::keep_videos(page);
                let _ = proxy.send_event(wl_demo::ShellCommand::Fullscreen { tab_id: id, on });
                false
            };
            let told = tell.clone();
            webview.webview().connect_enter_fullscreen(move |page| told(page, true));
            webview.webview().connect_leave_fullscreen(move |page| tell(page, false));
            let server = state.server.clone();
            webview.webview().connect_button_press_event(move |_, _| {
                server.half_clicked(id);
                gtk::glib::Propagation::Proceed
            });
        }
        // (Not `with_url`: there wry lets one page load at a time, over all tabs. The others wait
        // until it has finished, and for good if its tab is closed before that.)
        webview.load_url(url)?;
    }
    Ok((webview, guard))
}

/// Behind Tor, the encrypted address of a page is opened instead of the other one: see
/// wl_demo::tor::encrypted.
#[cfg(not(target_os = "linux"))]
fn encrypted_only(tab_id: u64, proxy: Teller, guard: std::rc::Rc<popup_guard::Guard>) -> impl Fn(String) -> bool {
    let last = std::cell::RefCell::new(None::<(String, Instant)>);
    move |url| {
        let Some(instead) = wl_demo::tor::port().and_then(|_| wl_demo::tor::encrypted(&url)) else { return true };
        // (a site that sends its visitors back to the other address gets one try)
        let again = last.borrow().as_ref().is_some_and(|(u, t)| *u == url && t.elapsed() < Duration::from_secs(10));
        if !again {
            guard.instead(&instead);
            let _ = proxy.send_event(wl_demo::ShellCommand::NavigateTab { tab_id, url: instead });
            *last.borrow_mut() = Some((url, Instant::now()));
        }
        false
    }
}

/// What is seen until a page or the toolbar is drawn. Without it, that is white.
#[derive(Clone, Copy)]
struct Backdrop {
    dark: bool,
}

impl Backdrop {
    #[cfg_attr(target_os = "linux", allow(unused_variables))]
    fn of(theme: wl_demo::Theme, window: &tao::window::Window) -> Self {
        Backdrop {
            dark: match theme {
                wl_demo::Theme::Light => false,
                wl_demo::Theme::Dark => true,
                #[cfg(target_os = "linux")]
                wl_demo::Theme::System => look_linux::is_dark(),
                #[cfg(not(target_os = "linux"))]
                wl_demo::Theme::System => window.theme() == tao::window::Theme::Dark,
            },
        }
    }
    /// --chrome-bar in ui.css, and in chrome.html for a private window.
    fn toolbar(self) -> wry::RGBA {
        match (self.dark, wl_demo::is_private()) {
            (true, false) => (0x1c, 0x1d, 0x20, 255),
            (true, true) => (0x28, 0x1c, 0x40, 255),
            (false, false) => (0xf9, 0xf9, 0xfb, 255),
            (false, true) => (0xf3, 0xee, 0xfd, 255),
        }
    }
    /// The start page is a night sky; LiteWolf's other pages follow the theme (--bg). Behind
    /// a website it has to be white: many leave out to say so.
    fn page(self, url: &str) -> wry::RGBA {
        match own_page(url) {
            Some("/start") if wl_demo::is_private() => (0x1d, 0x14, 0x30, 255),
            Some("/start") => (0x07, 0x0a, 0x18, 255),
            Some(_) if self.dark => (0x13, 0x14, 0x16, 255),
            _ => (255, 255, 255, 255),
        }
    }
}

/// The path of one of LiteWolf's own pages.
fn own_page(url: &str) -> Option<&str> {
    if cfg!(target_os = "linux") {
        return wl_demo::own::path(url);
    }
    let path = url.strip_prefix("http://127.0.0.1:")?.strip_prefix(&PORT.to_string())?;
    path.starts_with('/').then(|| path.split(['?', '#']).next().unwrap_or(path))
}

/// Is a quarter of the computer's memory free?
fn room_to_spare() -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        unsafe { GlobalMemoryStatusEx(&mut m) }.is_ok() && m.dwMemoryLoad < 75
    }
    #[cfg(not(windows))]
    {
        let info = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let kb = |name: &str| info.lines().find_map(|l| l.strip_prefix(name)?.trim().split(' ').next()?.parse::<u64>().ok()).unwrap_or(0);
        kb("MemAvailable:") > kb("MemTotal:") / 4
    }
}

/// For how long the next new tab is kept ready: after the start, after a new tab, and once
/// the mouse is on the button for one.
const READY_FOR: Duration = Duration::from_secs(5 * 60);

/// Once a second: makes the next new tab, or drops it again if none was wanted for a while
/// (it takes up some 20 MB).
fn keep_ready(window: &tao::window::Window, state: &mut ShellState) {
    let now = Instant::now();
    drop_dead(state);
    if now > state.spare_until {
        if state.spare.as_ref().is_some_and(|s| state.server.tab_not_needed(state.id, s.id)) {
            state.spare = None;
        }
    } else if state.spare.is_none() && now > state.spare_due && room_to_spare() {
        make_ready(window, state);
    }
}

/// The tab that is kept ready goes if its page's process has ended.
fn drop_dead(state: &mut ShellState) {
    if state.spare_gone.get() && state.spare.as_ref().is_some_and(|s| state.server.tab_not_needed(state.id, s.id)) {
        state.spare = None;
    }
}

fn make_ready(window: &tao::window::Window, state: &mut ShellState) {
    drop_dead(state);
    if state.spare.is_some() {
        return;
    }
    state.spare_due = Instant::now() + Duration::from_secs(30); // (not again and again if it fails)
    let (id, token) = state.server.name_a_tab();
    if let Ok(made) = open_tab(id, &(port::own_base() + "/start"), &token, false, window, state) {
        let mut ready = TabEntry::new(id, made);
        ready.show(false);
        ready.rest(true);
        (state.spare_gone, state.spare_used) = Default::default();
        #[cfg(any(target_os = "linux", windows))]
        {
            let (gone, used, proxy) = (state.spare_gone.clone(), state.spare_used.clone(), state.proxy.clone());
            toolbar::when_gone(&ready.webview, move || {
                gone.set(true);
                // It was opened just before the engine said so: its page is loaded again, once.
                if used.take().is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
                    let _ = proxy.send_event(wl_demo::ShellCommand::NavigateTab { tab_id: id, url: port::own_base() + "/start" });
                }
            });
        }
        state.spare_token = token;
        state.spare = Some(ready);
        state.server.tab_is_ready(state.id, id);
    }
}

/// Makes LiteWolf light, dark or like the system: the toolbar, its own pages, the engine's
/// menus, and what websites with a light and a dark look are told (prefers-color-scheme).
#[cfg_attr(target_os = "linux", allow(unused_variables))]
fn set_theme(theme: wl_demo::Theme, window: &tao::window::Window, chrome: &wry::WebView) {
    #[cfg(windows)]
    {
        use wl_demo::Theme::*;
        use wry::WebViewExtWindows;
        // All tabs share the engine's profile, and this is a setting of the profile.
        let _ = chrome.set_theme(match theme { System => wry::Theme::Auto, Light => wry::Theme::Light, Dark => wry::Theme::Dark });
        window.set_theme(match theme { System => None, Light => Some(tao::window::Theme::Light), Dark => Some(tao::window::Theme::Dark) });
    }
    #[cfg(target_os = "linux")]
    look_linux::set(theme);
}

/// Before a private window's engine starts: what one that crashed left behind goes, and
/// site names are to be looked up over an encrypted connection only.
#[cfg_attr(not(windows), allow(unused_variables))]
fn prepare_private(server: &wl_demo::ServerHandle) {
    let dir = engine_dir(true);
    #[cfg(windows)]
    {
        if wl_demo::tor::port().is_some() {
            // (a window that is just opening isn't using its folder yet)
            let left = |f: &std::fs::DirEntry| {
                let old = f.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|t| t.as_secs() > 60));
                old && f.file_name().to_string_lossy().starts_with(TOR_WINDOW) && !f.path().join("EBWebView").join("lockfile").exists()
            };
            for f in std::fs::read_dir(wl_demo::data_dir()).into_iter().flatten().flatten().filter(left) {
                let _ = std::fs::remove_dir_all(f.path());
            }
            return; // Tor looks up the names
        }
        let engine = dir.join("EBWebView");
        let addons = |on| PRIVATE_ADDONS.store(on, std::sync::atomic::Ordering::Relaxed);
        if engine.join("lockfile").exists() {
            // Another private window is open: this one shares its cookies, and how it was started.
            let on = dir.join(WITH_ADDONS).exists();
            addons(on);
            if !on {
                server.no_addons();
            }
            return;
        }
        let _ = std::fs::remove_dir_all(&dir);
        let dns = json!({ "dns_over_https": { "mode": "secure", "templates": "https://cloudflare-dns.com/dns-query https://dns.quad9.net/dns-query" } });
        let _ = std::fs::create_dir_all(&engine).and_then(|()| std::fs::write(engine.join("Local State"), dns.to_string()));
        if !server.addons().is_empty() && std::fs::write(dir.join(WITH_ADDONS), "").is_ok() {
            addons(true);
            wl_demo::addons::bring_private_data(&engine.join("Default"));
        }
    }
}

/// In a window of its own, which nothing waits for.
fn say_no_private_window(window: &tao::window::Window, why: &std::io::Error) {
    const TITLE: &str = "No private window";
    let text = format!("LiteWolf could not start its program again to open a private window. It may have been moved, removed or updated.\n\nClose LiteWolf, start it again and try once more.\n\n({why})");
    if is_hidden() {
        return;
    }
    #[cfg(target_os = "linux")]
    {
        use gtk::prelude::*;
        use tao::platform::unix::WindowExtUnix;
        let d = gtk::MessageDialog::new(Some(window.gtk_window()), gtk::DialogFlags::DESTROY_WITH_PARENT, gtk::MessageType::Error, gtk::ButtonsType::Close, TITLE);
        d.set_title(TITLE);
        d.set_secondary_text(Some(&text));
        d.connect_response(|d, _| unsafe { d.destroy() });
        d.show();
    }
    #[cfg(windows)]
    std::thread::spawn(move || {
        use windows::core::HSTRING;
        use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        unsafe { MessageBoxW(None, &HSTRING::from(text), &HSTRING::from(TITLE), MB_OK | MB_ICONERROR) };
    });
    #[cfg(not(target_os = "linux"))]
    let _ = window;
    #[cfg(not(any(windows, target_os = "linux")))]
    let _ = (TITLE, text);
}

/// Windows: add or remove the Start menu shortcut, off the UI thread (COM, disk).
fn sync_start_menu(on: bool) {
    if is_test_copy() {
        return;
    }
    #[cfg(windows)]
    std::thread::spawn(move || {
        if let Err(e) = start_menu::sync(on) {
            eprintln!("LiteWolf: Start menu shortcut: {e}");
        }
        if let Err(e) = start_menu::rename_what_was_installed() {
            eprintln!("LiteWolf: what install.ps1 made: {e}");
        }
        if let Err(e) = default_browser::refresh() {
            eprintln!("LiteWolf: what Windows knows of it as a browser: {e}");
        }
        if let Err(e) = jump_list::sync() {
            eprintln!("LiteWolf: the taskbar icon's menu: {e}");
        }
    });
    // Linux: the .desktop file from the package or install.sh does this.
    #[cfg(target_os = "linux")]
    std::thread::spawn(launch::refresh_menu_entry);
    #[cfg(not(windows))]
    let _ = on;
}

/// The app icon. Windows: the icon group build.rs embedded in the executable, small
/// (title bar, Alt-Tab) or big (taskbar). Elsewhere: a 64 px copy built into the binary.
#[cfg(windows)]
fn app_icon(big: bool) -> Option<tao::window::Icon> {
    use tao::platform::windows::IconExtWindows;
    let px = if big { 32 } else { 16 };
    tao::window::Icon::from_resource(1, Some(tao::dpi::PhysicalSize::new(px, px))).ok()
}
#[cfg(not(windows))]
fn app_icon(_big: bool) -> Option<tao::window::Icon> {
    tao::window::Icon::from_rgba(include_bytes!("../assets/litewolf-64.rgba").to_vec(), 64, 64).ok()
}

/// Native-shell view state the web server doesn't own.
struct ShellState {
    /// The window it is for.
    id: u64,
    backdrop: Backdrop,
    /// The next new tab, made already and out of sight, so that it is there at once.
    spare: Option<TabEntry>,
    spare_token: String,
    /// The process its page was in has ended. (Nobody would see that until it is opened.)
    spare_gone: std::rc::Rc<std::cell::Cell<bool>>,
    /// When it was opened, if it was.
    spare_used: std::rc::Rc<std::cell::Cell<Option<Instant>>>,
    /// Not before, and not after.
    spare_due: Instant,
    spare_until: Instant,
    server: wl_demo::ServerHandle,
    /// The tabs in the left and the right half, if split view is on.
    halves: Option<(u64, u64)>,
    /// The tab in front: the toolbar and the keys are for this one.
    active: u64,
    /// Chrome webview height in logical px.
    chrome_h: u32,
    /// Page dimming level in percent (0 = off), applied to every tab.
    dim: u8,
    /// Whether dimming also covers images, video and canvas.
    dim_media: bool,
    /// Parent for new tab webviews (see [`Container`]).
    container: Container,
    /// Lets per-tab bridges (Linux) send results back into the event loop.
    proxy: Teller,
    /// Shared engine profile for every webview.
    web_context: std::rc::Rc<std::cell::RefCell<wry::WebContext>>,
    /// The tab whose page is fullscreen, if any: it covers the screen, with no toolbar.
    fullscreen: Option<u64>,
    /// Whether the window was maximized when the page went fullscreen.
    fullscreen_from_maximized: bool,
    /// The size the window is about to have, as a page goes fullscreen or leaves it, and until
    /// when to wait for that.
    #[cfg(target_os = "linux")]
    becomes: Option<(tao::dpi::PhysicalSize<u32>, Instant)>,
    /// Its size before that.
    #[cfg(target_os = "linux")]
    size_before: tao::dpi::PhysicalSize<u32>,
    /// What the toolbar lays over the page (x, y, w, h in logical px), while open: the
    /// address bar's suggestions, a bookmark folder or another drop-down.
    overlay: Option<[u32; 4]>,
    /// How tall the toolbar's webview has grown for the panel since it opened (logical
    /// px). It only grows while the panel is open, so typing doesn't resize it each time.
    overlay_h: u32,
    /// The part of the toolbar's webview that can be seen, and takes the mouse.
    #[cfg(target_os = "linux")]
    shape: overlay_linux::Shape,
    /// The bar for searching in a page, and the tab it is for.
    #[cfg(target_os = "linux")]
    find: Option<(u64, find_linux::Bar)>,
    /// See resize_edges.rs.
    #[cfg(windows)]
    edges: isize,
    /// The add-on window that is open.
    #[cfg(windows)]
    addon: Option<AddonView>,
    /// The one that closed last, and when: pressing its button closes it (you clicked
    /// elsewhere) just before the press itself arrives, which must not open it again.
    #[cfg(windows)]
    addon_closed: Option<(String, std::time::Instant)>,
    /// (Linux has the same.)
    #[cfg(target_os = "linux")]
    addon: Option<addons_linux::Window>,
    #[cfg(target_os = "linux")]
    addon_closed: Option<(String, std::time::Instant)>,
}

/// Between the two halves of split view, in logical px.
const GAP: u32 = 4;

impl ShellState {
    /// Can this tab be seen (as far as no page is fullscreen)?
    fn shows(&self, tab: u64) -> bool {
        tab == self.active || self.halves.is_some_and(|(l, r)| (l == self.active || r == self.active) && (l == tab || r == tab))
    }

    /// Where a tab's page is, and how wide, in a window of this width (all in physical px). One that
    /// is out of sight lies where the one in front would be without split view, or in its left half.
    fn across(&self, tab: u64, width: u32, scale: f64) -> (u32, u32) {
        let Some((_, right)) = self.halves else { return (0, width) };
        let left = width.saturating_sub((GAP as f64 * scale).round() as u32) / 2;
        let from = width - left;
        if tab == right { (from, left) } else { (0, left) }
    }
}

/// An add-on's little window under the toolbar.
#[cfg(windows)]
struct AddonView {
    webview: wry::WebView,
    url: String,
    /// Where its right edge goes (logical px; 0: the window's edge).
    right: u32,
    /// Its content's size in logical px, once known. Until then it stays out of sight.
    size: Option<(u32, u32)>,
}

#[cfg(windows)]
fn close_addon(state: &mut ShellState) {
    if let Some(a) = state.addon.take() {
        let _ = a.webview.set_visible(false);
        state.addon_closed = Some((a.url, std::time::Instant::now()));
    }
}
#[cfg(target_os = "linux")]
fn close_addon(state: &mut ShellState) {
    if let Some(a) = state.addon.take() {
        state.addon_closed = Some((a.url.clone(), std::time::Instant::now()));
    }
}
#[cfg(not(any(windows, target_os = "linux")))]
fn close_addon(_state: &mut ShellState) {}

fn handle_command(
    cmd: wl_demo::ShellCommand,
    window: &tao::window::Window,
    chrome: &wry::WebView,
    tabs: &mut HashMap<u64, TabEntry>,
    state: &mut ShellState,
) {
    use wl_demo::ShellCommand as C;
    // Another tab in front, or a tab gone: an add-on's window is about the page it was opened on.
    if matches!(cmd, C::NewTab { .. } | C::ActivateTab { .. } | C::CloseTab { .. } | C::SplitLayout { .. } | C::NavigateTab { .. } | C::Fullscreen { on: true, .. }) {
        #[cfg(target_os = "linux")]
        {
            state.find = None;
        }
        close_addon(state);
    }
    match cmd {
        wl_demo::ShellCommand::NewTab { tab_id, url, token } => {
            let (webview, guard) = match open_tab(tab_id, &url, &token, true, window, state) {
                Ok(w) => w,
                Err(e) => {
                    // The engine refused this tab: drop it and keep the browser running.
                    eprintln!("LiteWolf: could not open tab {tab_id}: {e}");
                    state.server.close_tab(tab_id);
                    return;
                }
            };
            leave_fullscreen(window, chrome, tabs, state);
            // hide every other tab, show the new one — then, if split view is
            // active, the server's follow-up SplitLayout re-asserts the panes
            for e in tabs.values_mut() {
                e.show(false);
            }
            let _ = webview.set_visible(true);
            // Typing goes to the new tab: the start page's search box, or the page a link opened.
            let _ = webview.focus();
            tabs.insert(tab_id, TabEntry::new(tab_id, (webview, guard)));
            state.active = tab_id;
            apply_layout(chrome, tabs, state, layout_size(window, &state.container), window.scale_factor());
        }

        wl_demo::ShellCommand::ActivateTab { tab_id } => {
            if state.fullscreen != Some(tab_id) {
                leave_fullscreen(window, chrome, tabs, state);
            }
            state.active = tab_id;
            // A new tab: the one that was kept ready for it.
            if let Some(mut ready) = state.spare.take_if(|s| s.id == tab_id) {
                if state.spare_gone.get() {
                    // Its page's process has ended in the meantime: it would stay empty.
                    match open_tab(tab_id, &(port::own_base() + "/start"), &state.spare_token.clone(), true, window, state) {
                        Ok(made) => ready = TabEntry::new(tab_id, made),
                        Err(e) => eprintln!("LiteWolf: tab {tab_id} is empty: {e}"),
                    }
                }
                state.spare_used.set(Some(Instant::now()));
                tabs.insert(tab_id, ready);
                state.spare_due = Instant::now() + Duration::from_secs(1);
                state.spare_until = Instant::now() + READY_FOR;
                apply_layout(chrome, tabs, state, layout_size(window, &state.container), window.scale_factor());
            }
            for e in tabs.values_mut() {
                e.show(state.shows(e.id));
            }
            // On Linux a tab out of sight doesn't take on another size: it would still have the
            // one from before split view ended, or before the window grew.
            #[cfg(target_os = "linux")]
            apply_layout(chrome, tabs, state, layout_size(window, &state.container), window.scale_factor());
            // Keys go to the tab you switched to. After Ctrl+W in a page, focus would
            // otherwise stay on the closed page and the next Ctrl+W would do nothing.
            if let Some(e) = tabs.get(&tab_id) {
                let _ = e.webview.focus();
            }
        }

        wl_demo::ShellCommand::Fullscreen { tab_id, on } => {
            if on && tabs.contains_key(&tab_id) && state.fullscreen != Some(tab_id) {
                leave_fullscreen(window, chrome, tabs, state);
                state.fullscreen = Some(tab_id);
                let _ = chrome.set_visible(false);
                // In split view the other pane is hidden until the page leaves fullscreen.
                for e in tabs.values_mut() {
                    e.show(e.id == tab_id);
                }
                // On Linux WebKit asks the desktop for a fullscreen window itself, and the desktop
                // remembers that it was maximized. Elsewhere:
                // tao keeps a maximized window's inside area to the screen minus the
                // taskbar, even in fullscreen, which left the taskbar's strip unpainted.
                // So leave maximized first, staying on this monitor, and maximize again
                // when the page leaves fullscreen.
                #[cfg(not(target_os = "linux"))]
                {
                    let monitor = window.current_monitor();
                    state.fullscreen_from_maximized = window.is_maximized();
                    if state.fullscreen_from_maximized {
                        window.set_maximized(false);
                    }
                    // The drop shadow needs a 1 px border on the top and left, which would
                    // show as a dark line along those edges of the screen.
                    #[cfg(windows)]
                    {
                        use tao::platform::windows::WindowExtWindows;
                        window.set_undecorated_shadow(false);
                    }
                    window.set_fullscreen(Some(tao::window::Fullscreen::Borderless(monitor)));
                }
                layout_when_sized(chrome, tabs, state, window);
            } else if !on && state.fullscreen == Some(tab_id) {
                leave_fullscreen(window, chrome, tabs, state);
                for e in tabs.values_mut() {
                    e.show(state.shows(e.id));
                }
                layout_when_sized(chrome, tabs, state, window);
            }
        }

        wl_demo::ShellCommand::ChromeOverlay { rect } => {
            state.overlay = rect;
            state.overlay_h = match rect {
                Some([_, y, _, h]) => state.overlay_h.max(y + h + 2),
                None => 0,
            };
            apply_layout(chrome, tabs, state, layout_size(window, &state.container), window.scale_factor());
            #[cfg(windows)]
            if rect.is_none() {
                // Closed: back to the toolbar's own height, no clip.
                overlay::clip(chrome, None);
            }
        }

        #[cfg(target_os = "linux")]
        C::Shortcut { key } if key.starts_with("page:") => {
            use webkit2gtk::WebViewExt;
            use wry::WebViewExtUnix;
            let Some(e) = tabs.get(&state.active) else { return };
            let page = e.webview.webview();
            let zoom = |by: f64| page.set_zoom_level((page.zoom_level() * by).clamp(0.3, 5.0));
            match &key[5..] {
                "reload" => page.reload(),
                "bigger" => zoom(1.1),
                "smaller" => zoom(1.0 / 1.1),
                "usual" => page.set_zoom_level(1.0),
                "back" => page.go_back(),
                "forward" => page.go_forward(),
                "print" => drop(e.webview.print()),
                _ => match state.find.as_ref().filter(|(id, bar)| *id == state.active && bar.is_open()) {
                    Some((_, bar)) => bar.select(),
                    None => {
                        state.find = None;
                        state.find = find_linux::Bar::open(&state.container, &e.webview, state.chrome_h as i32).map(|b| (state.active, b));
                    }
                },
            }
        }
        wl_demo::ShellCommand::Shortcut { key } => {
            // Ctrl+L puts the cursor in the address bar, which is in the toolbar's webview.
            if key == "l" || key == "pass" {
                let _ = chrome.focus();
            }
            let _ = chrome.evaluate_script(&format!("window.__wlShortcut&&window.__wlShortcut({})", js_str(&key)));
        }

        wl_demo::ShellCommand::CloseTab { tab_id } => {
            if state.fullscreen == Some(tab_id) {
                leave_fullscreen(window, chrome, tabs, state);
            }
            passwords::tab_closed(tab_id);
            if let Some(entry) = tabs.remove(&tab_id) {
                let _ = entry.webview.set_visible(false);
                #[cfg(target_os = "linux")]
                passwords_linux::hear_no_more(&entry.webview);
                // dropping the WebView destroys the child view
                drop(entry.webview);
            }
            // If the split pane itself closed, the server follows up with a
            // SplitLayout{right: None}; geometry otherwise unchanged.
            apply_layout(chrome, tabs, state, layout_size(window, &state.container), window.scale_factor());
        }

        wl_demo::ShellCommand::NavigateTab { tab_id, url } => {
            if let Some(entry) = tabs.get(&tab_id) {
                entry.guard.expect(&url);
                state.server.tab_goes_to(tab_id, &url);
                // (by the engine, not a script in the page, whose process may be gone; on Linux
                // it has to be known that this is LiteWolf, and not the page)
                #[cfg(target_os = "linux")]
                addons_linux::sent(&entry.webview, &url);
                #[cfg(target_os = "linux")]
                let sent = scheme_linux::send_to(&entry.webview, &url);
                #[cfg(not(target_os = "linux"))]
                let sent = entry.webview.load_url(&url);
                if let Err(e) = sent {
                    eprintln!("LiteWolf: tab {tab_id} can't go there: {e}");
                }
            }
        }

        wl_demo::ShellCommand::SplitLayout { left, right, front } => {
            leave_fullscreen(window, chrome, tabs, state);
            state.halves = right.map(|r| (left, r));
            state.active = front;
            for e in tabs.values_mut() {
                e.show(state.shows(e.id));
            }
            apply_layout(chrome, tabs, state, layout_size(window, &state.container), window.scale_factor());
            if let Some(e) = tabs.get(&front) {
                let _ = e.webview.focus();
            }
        }

        wl_demo::ShellCommand::Dim { level, media } => {
            state.dim = level;
            state.dim_media = media;
            DIM_NOW.store(dim_key(level, media), std::sync::atomic::Ordering::Relaxed);
            for e in tabs.values() {
                e.run(&format!("window.__wlDim&&window.__wlDim({level},{media})"));
            }
        }

        wl_demo::ShellCommand::TabAction { tab_id, action } => {
            if let Some(entry) = tabs.get(&tab_id) {
                if !["back", "fwd", "reload"].contains(&action.as_str()) {
                    return;
                }
                entry.guard.expect("");
                entry.act(&action);
            }
        }

        wl_demo::ShellCommand::YouTube { json } => {
            // serde_json output is a valid JavaScript object literal.
            for e in tabs.values() {
                e.run(&format!("window.__wlYT&&window.__wlYT({json})"));
            }
        }

        wl_demo::ShellCommand::StartMenu { on } => sync_start_menu(on),
        wl_demo::ShellCommand::DefaultBrowser { make, reply } => default_browser::answer(make, reply),
        wl_demo::ShellCommand::Theme { theme } => {
            set_theme(theme, window, chrome);
            state.backdrop = Backdrop::of(theme, window);
            window.set_background_color(Some(state.backdrop.toolbar()));
            let _ = chrome.set_background_color(state.backdrop.toolbar());
        }

        #[cfg(windows)]
        C::Engine { op, reply } => addons::run(chrome, op, reply),
        #[cfg(windows)]
        C::AddonWindow { url: None, .. } => close_addon(state),
        #[cfg(windows)]
        C::AddonWindow { url: Some(url), right } => {
            close_addon(state);
            if state.addon_closed.take().is_some_and(|(u, at)| u == url && at.elapsed().as_millis() < 400) {
                return;
            }
            let proxy = state.proxy.clone();
            let context = state.web_context.clone();
            let mut context = context.borrow_mut();
            let builder = engine(WebViewBuilder::with_web_context(&mut context))
                .with_url(&url)
                .with_initialization_script(&addons::window_script())
                .with_focused(false) // not before it is shown
                .with_ipc_handler(move |m: wry::http::Request<String>| {
                    if let Some((width, height)) = addons::size(m.body()) {
                        let _ = proxy.send_event(C::AddonWindowSize { width, height });
                    }
                });
            match attach(builder, window, &state.container) {
                Ok(webview) => {
                    addons::close_when_left(&webview, state.proxy.clone());
                    let (win, server) = (state.id, state.server.clone());
                    tab_events::install(&webview, 0, state.proxy.clone(), None, move |url| server.open_in_new_tab(win, url), |_, _| {}, |_, _| {}, || {});
                    state.addon = Some(AddonView { webview, url, right, size: None });
                    apply_layout(chrome, tabs, state, layout_size(window, &state.container), window.scale_factor());
                }
                Err(e) => eprintln!("LiteWolf: could not open an add-on's window: {e}"),
            }
        }
        #[cfg(windows)]
        C::AddonWindowSize { width, height } => {
            let Some(a) = &mut state.addon else { return };
            let first = a.size.replace((width, height)).is_none();
            apply_layout(chrome, tabs, state, layout_size(window, &state.container), window.scale_factor());
            if let (true, Some(a)) = (first, &state.addon) {
                let _ = a.webview.focus();
            }
        }
        #[cfg(target_os = "linux")]
        C::Engine { op, reply } => addons_linux::run(op, reply),
        #[cfg(target_os = "linux")]
        C::AddonWindow { url: None, .. } => close_addon(state),
        #[cfg(target_os = "linux")]
        C::AddonWindow { url: Some(url), right } => {
            close_addon(state);
            if state.addon_closed.take().is_some_and(|(u, at)| u == url && at.elapsed().as_millis() < 400) {
                return;
            }
            state.addon = addons_linux::Window::open(&url, right, &state.container, state.proxy.clone());
            apply_layout(chrome, tabs, state, layout_size(window, &state.container), window.scale_factor());
        }
        #[cfg(target_os = "linux")]
        C::AddonWindowSize { width, height } => {
            use gtk::prelude::WidgetExt;
            let Some(a) = &mut state.addon else { return };
            let first = a.size.replace((width, height)).is_none();
            apply_layout(chrome, tabs, state, layout_size(window, &state.container), window.scale_factor());
            if let (true, Some(a)) = (first, &state.addon) {
                a.view.grab_focus();
            }
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        C::Engine { reply, .. } => drop(reply.send(Err("add-ons only work in LiteWolf for Windows so far".into()))),
        #[cfg(not(any(windows, target_os = "linux")))]
        C::AddonWindow { .. } | C::AddonWindowSize { .. } => {}
        // (one of the sizes the window has on its way into fullscreen or out of it)
        #[cfg(target_os = "linux")]
        C::Resized if state.becomes.is_some_and(|(size, until)| Instant::now() < until && size != layout_size(window, &state.container)) => {}
        C::Resized => apply_layout(chrome, tabs, state, layout_size(window, &state.container), window.scale_factor()),
        // (the event loop's own)
        C::In { .. } | C::NewWindow { .. } | C::MouseHeld { .. } | C::Staying { .. } | C::Kept | C::WindowClose | C::Quit | C::ToolbarCheck | C::ToolbarGone | C::Passwords => {}

        wl_demo::ShellCommand::EvalScript { tab_id, js } => {
            if let Some(entry) = tabs.get(&tab_id) {
                entry.run(&js);
            }
        }

        C::Backdrop { tab_id, url } => {
            if let Some(e) = tabs.get(&tab_id) {
                let _ = e.webview.set_background_color(state.backdrop.page(&url));
            }
        }

        C::PopupWaited { tab_id } => {
            if let Some(e) = tabs.get(&tab_id) {
                e.guard.waited();
            }
        }

        C::NewTabSoon => {
            state.spare_until = state.spare_until.max(Instant::now() + Duration::from_secs(60));
            make_ready(window, state);
        }

        C::Unblocked => {
            // (Windows asks for each request anyway.)
            #[cfg(target_os = "linux")]
            blocking_linux::set(&engine_dir(wl_demo::is_private()), wl_demo::blocking::webkit_rules(&state.server.unblocked_sites()));
        }

        C::PrivateWindow { url, tor, instead } => {
            // (what a private window keeps, a bookmark, goes to the one with your bookmarks)
            let mut args = vec!["--private".to_string(), wl_demo::opened_from().unwrap_or(PORT.get()).to_string()];
            if tor {
                args.push("--tor".into());
            }
            args.extend(launch::channel_args(instead));
            if instead {
                let (at, size) = (window.outer_position().unwrap_or_default(), place_size(window, &state.container));
                let place = if window.is_maximized() { "max".into() } else { format!("{},{},{},{}", at.x, at.y, size.width, size.height) };
                args.extend(["--instead".into(), PORT.to_string(), "--at".into(), place]);
            }
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let open = [(OPEN, url.as_str())];
            let open = if url.is_empty() { &open[..0] } else { &open[..] };
            if let Err(e) = wl_update::running_binary().and_then(|exe| wl_update::spawn_detached_with(&exe, &args, open)) {
                eprintln!("LiteWolf: could not open a private window: {e}");
                say_no_private_window(window, &e);
            }
        }

        C::StartTor => wl_demo::tor::start(engine_dir(true)),

        wl_demo::ShellCommand::WindowMinimize => {
            window.set_minimized(true);
        }

        wl_demo::ShellCommand::WindowMaximizeToggle => {
            if window.is_maximized() {
                window.set_maximized(false);
            } else {
                window.set_maximized(true);
            }
        }

        C::WindowFront => {
            window.set_minimized(false);
            window.set_focus();
        }

        wl_demo::ShellCommand::WindowDrag => {
            let _ = window.drag_window();
        }

        wl_demo::ShellCommand::ChromeHeight { height } => {
            state.chrome_h = height;
            apply_layout(chrome, tabs, state, layout_size(window, &state.container), window.scale_factor());
        }
    }
}

/// The size to lay the views out in: the same size the window's Resized events carry.
/// On Windows tao gives this window (no title bar) a 1 px border on the top and left
/// for its drop shadow, and its inside area runs 1 px past the right and bottom edges.
/// tao's inner_size() takes 1 px off every side, so tabs laid out with it, like a
/// newly opened tab, were 2 px short until the next resize.
/// Linux: the space for the pages, which is the window without its shadow.
#[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
fn layout_size(window: &tao::window::Window, container: &Container) -> tao::dpi::PhysicalSize<u32> {
    #[cfg(target_os = "linux")]
    {
        use gtk::prelude::*;
        let (w, h) = (container.allocated_width(), container.allocated_height());
        if w > 1 && h > 1 {
            return tao::dpi::LogicalSize::new(w, h).to_physical(window.scale_factor());
        }
    }
    #[cfg(windows)]
    {
        use tao::platform::windows::WindowExtWindows;
        let mut r = windows::Win32::Foundation::RECT::default();
        let hwnd = windows::Win32::Foundation::HWND(window.hwnd() as _);
        if unsafe { windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut r) }.is_ok() {
            return tao::dpi::PhysicalSize::new((r.right - r.left).max(0) as u32, (r.bottom - r.top).max(0) as u32);
        }
    }
    window.inner_size()
}

/// The size that brings a window back as it is (see [`Place`]).
fn place_size(window: &tao::window::Window, container: &Container) -> tao::dpi::PhysicalSize<u32> {
    if cfg!(target_os = "linux") { layout_size(window, container) } else { window.outer_size() }
}

/// Position and size a webview (x/y/w/h in physical pixels).
/// Windows/macOS: wry's set_bounds. Linux: wry 0.46 only size_allocates a webview
/// inside a GTK container, which GTK undoes on its next layout pass, so we move
/// the widget and set its size request ourselves (GTK units are logical pixels).
fn place(container: &Container, wv: &wry::WebView, x: i32, y: i32, w: u32, h: u32, scale: f64) {
    #[cfg(target_os = "linux")]
    {
        use gtk::prelude::*;
        use wry::WebViewExtUnix;
        let s = scale.max(1.0);
        let widget = wv.webview();
        container.move_(&widget, (x as f64 / s).round() as i32, (y as f64 / s).round() as i32);
        widget.set_size_request((w as f64 / s).ceil() as i32, (h as f64 / s).ceil() as i32);
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (container, scale);
        let _ = wv.set_bounds(wry::Rect {
            position: wry::dpi::Position::Physical(tao::dpi::PhysicalPosition::new(x, y)),
            size: wry::dpi::Size::Physical(tao::dpi::PhysicalSize::new(w, h)),
        });
    }
}

/// Lays the pages out anew whenever their space has another size.
#[cfg(target_os = "linux")]
fn watch_size(container: &Container, proxy: Teller) {
    use gtk::prelude::*;
    let last = std::cell::Cell::new((0, 0));
    container.connect_size_allocate(move |_, a| {
        let size = (a.width(), a.height());
        if last.replace(size) != size {
            let _ = proxy.send_event(wl_demo::ShellCommand::Resized);
        }
    });
}

fn apply_layout(
    chrome: &wry::WebView,
    tabs: &HashMap<u64, TabEntry>,
    state: &ShellState,
    size: tao::dpi::PhysicalSize<u32>,
    scale: f64,
) {
    state.server.window_height(state.id, (size.height as f64 / scale) as u32);
    // A fullscreen page covers the whole window, which then covers the screen.
    if let Some(e) = state.fullscreen.and_then(|f| tabs.get(&f)) {
        place(&state.container, &e.webview, 0, 0, size.width, size.height, scale);
        #[cfg(windows)]
        resize_edges::update(state.edges, true);
        return;
    }
    let px = |v: u32| (v as f64 * scale).round() as i32;
    let chrome_px = px(state.chrome_h) as u32;
    // What drops down from the toolbar lies over the page, which keeps its size: the toolbar's
    // webview grows over it, clipped to the toolbar and the panel (overlay.rs, overlay_linux.rs).
    let view_h = (px(state.overlay_h) as u32).max(chrome_px).min(size.height);
    place(&state.container, chrome, 0, 0, size.width, view_h, scale);
    #[cfg(windows)]
    if let Some(panel) = state.overlay {
        let [x, y, w, h] = panel.map(px);
        let r = windows::Win32::Foundation::RECT { left: x, top: y, right: x + w, bottom: y + h };
        overlay::clip(chrome, Some((size.width as i32, chrome_px as i32, r, px(12))));
    }
    #[cfg(target_os = "linux")]
    overlay_linux::clip(chrome, &state.shape, state.overlay.map(|panel| (state.chrome_h, panel)));
    let height = size.height.saturating_sub(chrome_px);
    for e in tabs.values() {
        let (x, w) = state.across(e.id, size.width, scale);
        place(&state.container, &e.webview, x as i32, chrome_px as i32, w, height, scale);
    }
    #[cfg(windows)]
    if let Some(a) = &state.addon {
        // Under the toolbar, its right edge below its button, inside the window. Out of
        // sight (but laid out) until its size is known.
        let (w, h) = a.size.unwrap_or((800, 600));
        let (w, h) = ((px(w) as u32).min(size.width.max(1)), (px(h) as u32).min(height.saturating_sub(px(12) as u32).max(1)));
        let right = if a.right == 0 { size.width as i32 - px(8) } else { px(a.right).min(size.width as i32 - px(8)) };
        let x = if a.size.is_some() { (right - w as i32).max(0) } else { size.width as i32 + 10 };
        place(&state.container, &a.webview, x, chrome_px as i32 + px(4), w, h, scale);
        overlay::round(&a.webview, w as i32, h as i32, px(10));
    }
    #[cfg(target_os = "linux")]
    if let Some(a) = &state.addon {
        let px = |v: u32| (v as f64 / scale) as i32;
        a.place(&state.container, state.chrome_h as i32, px(size.width), px(height));
    }
    #[cfg(windows)]
    resize_edges::update(state.edges, false);
}

/// The layout after a page went fullscreen or left it.
fn layout_when_sized(chrome: &wry::WebView, tabs: &HashMap<u64, TabEntry>, state: &mut ShellState, window: &tao::window::Window) {
    // On Linux the desktop gives the window its new size a moment later, by way of others, and
    // `watch_size` tells of each. The page is to change its size once. (The timer: for a window
    // that gets another size than this, or keeps the one it has.)
    #[cfg(target_os = "linux")]
    {
        let _ = (chrome, tabs);
        let wait = Duration::from_millis(250);
        let size = if state.fullscreen.is_some() {
            state.size_before = layout_size(window, &state.container);
            window.current_monitor().map_or(state.size_before, |m| m.size())
        } else {
            state.size_before
        };
        state.becomes = Some((size, Instant::now() + wait));
        let proxy = state.proxy.clone();
        gtk::glib::timeout_add_local_once(wait + Duration::from_millis(10), move || {
            let _ = proxy.send_event(wl_demo::ShellCommand::Resized);
        });
    }
    #[cfg(not(target_os = "linux"))]
    apply_layout(chrome, tabs, state, layout_size(window, &state.container), window.scale_factor());
}

/// Takes the window out of fullscreen if a page had it there, and tells that page to
/// leave fullscreen too (its tab is being switched away from or closed).
fn leave_fullscreen(window: &tao::window::Window, chrome: &wry::WebView, tabs: &HashMap<u64, TabEntry>, state: &mut ShellState) {
    let Some(f) = state.fullscreen.take() else { return };
    if let Some(e) = tabs.get(&f) {
        let _ = e.webview.evaluate_script("document.fullscreenElement&&document.exitFullscreen()");
    }
    window.set_fullscreen(None);
    #[cfg(windows)]
    {
        use tao::platform::windows::WindowExtWindows;
        window.set_undecorated_shadow(true);
    }
    if std::mem::take(&mut state.fullscreen_from_maximized) {
        window.set_maximized(true);
    }
    let _ = chrome.set_visible(true);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn a_page_can_not_flood_the_bridge() {
        let open = std::sync::Arc::new(());
        let hear = |m: &str| from_script(m, "tok", &open);
        let (i, path, one) = hear(r#"tok{"i":3,"p":"/api/youtube"}"#).unwrap();
        assert_eq!((i, path.as_str()), (3, "/api/youtube"));
        for bad in [r#"{"i":3,"p":"/api/youtube"}"#, r#"tak{"i":3,"p":"/api/youtube"}"#, "tok", "to", "", r#"tok{"i":-1,"p":"/"}"#, r#"tok{"i":3}"#] {
            assert!(hear(bad).is_none(), "{bad}");
        }
        let long = |n: usize| hear(&format!(r#"tok{{"i":3,"p":"/api/youtube?{}"}}"#, "a&".repeat(n / 2))).is_some();
        assert!(long(16_000) && !long(16_384));
        // This many at once, and more when one has been answered.
        let mut kept: Vec<_> = (0..20).filter_map(|_| hear(r#"tok{"i":3,"p":"/"}"#)).collect();
        assert_eq!(kept.len(), 7, "and the first");
        drop(one);
        kept.extend(hear(r#"tok{"i":3,"p":"/"}"#));
        assert_eq!(kept.len(), 8);
        assert!(hear(r#"tok{"i":3,"p":"/"}"#).is_none());
    }

    #[test]
    fn what_a_page_says_about_its_icon() {
        assert_eq!(icon_report("wliconhttps://a.test\nhttps://b.test/i.png"), Some(("https://a.test", "https://b.test/i.png")));
        assert_eq!(icon_report("wliconhttps://a.test\n"), Some(("https://a.test", "")));
        assert_eq!(icon_report("wliconhttps://a.test\nx\ny"), Some(("https://a.test", "x\ny")));
        for no in ["", "wlicon", "wlicon\u{e9}", "wlclick\nx", "xwlicona\nb"] {
            assert_eq!(icon_report(no), None, "{no}");
        }
        assert_eq!(icon_report(&format!("wlicona\n{}", "x".repeat(103_000))), None);
    }

    #[test]
    fn a_window_for_a_dropped_tab_is_where_it_can_be_moved_again() {
        let screens = [((0, 0), (1920, 1080)), ((1920, 0), (2560, 1440))];
        let from = Place { at: Some((10, 10)), size: Some((1200, 800)), maximized: true };
        let at = |x, y| from.clone().dropped((x, y), 100, &screens).map(|p| p.at.unwrap());
        assert_eq!(from.clone().dropped((500, 300), 100, &screens), Some(Place { at: Some((500, 300)), size: Some((1200, 800)), maximized: false }));
        assert_eq!(at(2500, 200), Some((2500, 200)), "on the second screen");
        assert_eq!(at(-60, -15), Some((0, 0)));
        assert_eq!(at(1800, 1050), Some((1720, 980)));
        assert_eq!(at(-900, 300), None);
    }

    #[test]
    fn a_window_is_put_on_the_screen_with_all_of_it() {
        let screen = ((0, 0), (1024, 728));
        assert_eq!(inside((104, 104), (1280, 840), screen), ((0, 0), (1024, 728)), "the usual size on a small screen");
        assert_eq!(inside((600, 500), (900, 600), screen), ((124, 128), (900, 600)));
        assert_eq!(inside((-300, -8), (900, 600), screen), ((0, 0), (900, 600)));
        assert_eq!(inside((50, 40), (800, 600), screen), ((50, 40), (800, 600)), "it was all there");
        // A second screen on the left, with a taskbar at the top
        assert_eq!(inside((-2000, 0), (1280, 840), ((-1920, 40), (1920, 1040))), ((-1920, 40), (1280, 840)));
    }

    #[test]
    fn a_new_address_is_a_visit_but_a_jump_within_the_page_is_not() {
        let a = "https://www.youtube.com/watch?v=aaa";
        assert_eq!(address_change(a, "https://www.youtube.com/watch?v=bbb"), Some(true));
        assert_eq!(address_change("https://www.youtube.com/", a), Some(true));
        assert_eq!(address_change("https://en.wikipedia.org/wiki/Wolf", "https://en.wikipedia.org/wiki/Wolf#Diet"), Some(false));
        assert_eq!(address_change("https://x.org/a#one", "https://x.org/a#two"), Some(false));
        assert_eq!(address_change(a, a), None);
    }
}
