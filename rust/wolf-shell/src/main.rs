//! WolfLite windowed browser shell v3 — the real chrome.
//!
//! Undecorated native window; the webview draws the browser anatomy itself:
//! tab strip with OS-style window controls (min/max/close in line with the
//! tabs, Firefox/Chrome anatomy), + new-tab button, toolbar with URL pill,
//! bookmarks star, history, extensions menu, settings.
//!
//! One webview per tab, created/destroyed/shown on commands that flow from
//! the chrome UI → local component server → tao event-loop proxy. All the
//! WolfLite machinery rides along: per-tab engine defense + SponsorBlock,
//! live history/bookmarks feeding the unified search.
//!
//! The embedded engine is the OS WebView2 (demo vehicle); the WolfLite
//! product engine is Firefox/Gecko built in CI.

// Release builds are a windowed app on Windows, so no console window opens
// behind the browser. Debug builds keep the console for log output.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::collections::HashMap;

#[cfg(windows)]
mod addons;
#[cfg(windows)]
mod blocking;
#[cfg(target_os = "linux")]
mod blocking_linux;
#[cfg(windows)]
mod resize_edges;
#[cfg(target_os = "linux")]
mod resize_edges_linux;
#[cfg(windows)]
mod overlay;
#[cfg(windows)]
mod start_menu;
#[cfg(windows)]
mod tab_events;
#[cfg(target_os = "linux")]
mod tab_events_linux;
#[cfg(target_os = "linux")]
mod find_linux;
#[cfg(target_os = "linux")]
mod downloads_linux;
mod downloads_private;
#[cfg(target_os = "linux")]
mod drag_linux;
#[cfg(target_os = "linux")]
mod scheme_linux;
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

/// WolfLite's own pages and settings are served on this port of this computer only.
/// A private window runs next to the others, on any port that is free.
/// (Linux: there is no port. See scheme_linux.rs.)
const PORT: port::Port = port::Port;
/// For Tor.
#[cfg(not(target_os = "linux"))]
fn free_port() -> u16 {
    std::net::TcpListener::bind(("127.0.0.1", 0)).and_then(|l| l.local_addr()).expect("no free port").port()
}
/// The same, without anything ever listening there.
#[cfg(target_os = "linux")]
fn free_port() -> u16 {
    use gtk::{gio, prelude::*};
    let any = gio::InetSocketAddress::new(&gio::InetAddress::new_loopback(gio::SocketFamily::Ipv4), 0);
    let given = gio::Socket::new(gio::SocketFamily::Ipv4, gio::SocketType::Stream, gio::SocketProtocol::Tcp).and_then(|s| {
        s.bind(&any, false)?;
        s.local_address()
    });
    given.ok().and_then(|a| a.downcast::<gio::InetSocketAddress>().ok()).expect("no free port").port()
}
/// A copy started for testing leaves the Start menu entry of the installed one alone.
fn is_test_copy() -> bool {
    std::env::var_os("WOLFLITE_PORT").is_some()
}
/// With WOLFLITE_HIDDEN=1 it is never seen or heard either.
fn is_hidden() -> bool {
    is_test_copy() && std::env::var_os("WOLFLITE_HIDDEN").is_some()
}

/// Default chrome webview height in logical px: tab strip (40) + toolbar (44).
/// Must match --strip-h + --bar-h in assets/chrome.html. Scaled by the
/// window DPI factor in apply_layout; the extensions shelf can grow it at
/// runtime via /api/window/chrome?h=N.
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
/// so injected scripts post {i, p} over wry's IPC channel instead. The server answers them
/// right here, without a port, and only the page-facing endpoints; the reply goes back by
/// evaluating `window.__wlReply(i, text)` in the page. What it refuses gets `null`.
#[cfg(target_os = "linux")]
fn with_bridge<'a>(
    builder: WebViewBuilder<'a>,
    tab_id: u64,
    proxy: Teller,
    guard: std::rc::Rc<popup_guard::Guard>,
    server: wl_demo::ServerHandle,
) -> WebViewBuilder<'a> {
    builder.with_ipc_handler(move |req: wry::http::Request<String>| {
        if guard.heard(req.body()) {
            return;
        }
        let Ok(msg) = serde_json::from_str::<serde_json::Value>(req.body()) else { return };
        let (Some(i), Some(path)) = (msg["i"].as_u64(), msg["p"].as_str()) else { return };
        let proxy = proxy.clone();
        // The webview reports the real URL of the page that sent this message; the
        // page cannot forge it. It is the origin the server checks.
        let origin = {
            let u = req.uri().to_string();
            u.split_once("://").map(|(scheme, rest)| format!("{scheme}://{}", rest.split('/').next().unwrap_or(""))).unwrap_or_default()
        };
        server.answer_later(wl_demo::Request::from_page(path, origin), move |r| {
            let body = if r.status == 200 { String::from_utf8_lossy(&r.body) } else { "null".into() };
            let js = format!("window.__wlReply({i},{})", js_str(&body));
            let _ = proxy.send_event(wl_demo::ShellCommand::EvalScript { tab_id, js });
        });
    })
}
#[cfg(not(target_os = "linux"))]
fn with_bridge<'a>(
    builder: WebViewBuilder<'a>,
    _tab_id: u64,
    _proxy: Teller,
    _guard: std::rc::Rc<popup_guard::Guard>, // (see tab_events.rs)
    _server: wl_demo::ServerHandle,
) -> WebViewBuilder<'a> {
    builder
}

/// Init-script flag telling defense.js to use the bridge.
fn ipc_flag() -> &'static str {
    if cfg!(target_os = "linux") { "window.WL_IPC=true;" } else { "" }
}

/// Where the web engine keeps its files. A private window's holds nothing about you (its
/// pages live in memory) and is deleted when the window closes.
fn engine_dir(private: bool) -> std::path::PathBuf {
    if private {
        private_dir(std::process::id(), wl_demo::tor::port().is_some(), BESIDE.load(std::sync::atomic::Ordering::Relaxed))
    } else {
        wl_demo::data_dir().join("webview")
    }
}

/// Windows: private windows share one, and with it their cookies. One that goes through Tor has
/// its own, and while add-ons run in one, the others share a second folder without any
/// (`beside`; see [`prepare_private`]). Linux: each has its own, in a folder that is itself in memory (never the
/// one with WolfLite's data).
fn private_dir(window: u32, tor: bool, beside: bool) -> std::path::PathBuf {
    if cfg!(windows) {
        return wl_demo::data_dir().join(if tor { format!("{TOR_WINDOW}{window}") } else if beside { BESIDE_ADDONS.into() } else { "private".into() });
    }
    let memory = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from).filter(|d| is_mine(d));
    let shared = || Some(std::path::PathBuf::from(SHARED_MEMORY)).filter(|d| d.is_dir());
    memory.or_else(shared).unwrap_or_else(std::env::temp_dir).join(format!("{PRIVATE_WINDOW}{window}"))
}

/// A folder of this user's. (After `su` or `sudo -E`, XDG_RUNTIME_DIR can name another's, or none.)
fn is_mine(folder: &std::path::Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let user = |path: &std::path::Path| std::fs::metadata(path).ok().filter(|m| m.is_dir()).map(|m| m.uid());
        user(folder).is_some_and(|u| Some(u) == user("/proc/self".as_ref()))
    }
    #[cfg(not(target_os = "linux"))]
    folder.is_dir()
}

const PRIVATE_WINDOW: &str = "wolflite-private-";
const SHARED_MEMORY: &str = "/dev/shm";

/// Linux: the web engine is only told where to keep a page's own data. Its cache, and the list
/// of sites to open encrypted, go where GLib says that this user's files go. So for a private
/// window GLib is made to remember the window's own folder for that.
///
/// To be called before there is any thread, GTK or web engine. The variables are then what they
/// were, because programs that are started from here must not get them.
#[cfg(target_os = "linux")]
fn keep_engine_files_together(dir: &std::path::Path) {
    use gtk::glib;
    wl_demo::data_dir(); // (goes by one of them too, and remembers the answer)
    const NAMES: [&str; 3] = ["XDG_CACHE_HOME", "XDG_DATA_HOME", "XDG_DATA_DIRS"];
    let before = NAMES.map(std::env::var_os);
    let set = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    let home = set("XDG_DATA_HOME").unwrap_or_else(|| glib::home_dir().join(".local/share").into());
    // Your themes and icons are still found: your own folder is now the first of the system's.
    let mut dirs = home;
    dirs.push(":");
    dirs.push(set("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into()));
    let (cache, data) = (dir.join("cache"), dir.join("data"));
    std::env::set_var("XDG_CACHE_HOME", &cache);
    std::env::set_var("XDG_DATA_HOME", &data);
    std::env::set_var("XDG_DATA_DIRS", dirs);
    let done = glib::user_cache_dir() == cache && glib::user_data_dir() == data;
    glib::system_data_dirs();
    for (name, value) in NAMES.iter().zip(before) {
        match value {
            Some(v) => std::env::set_var(name, v),
            None => std::env::remove_var(name),
        }
    }
    // Where the desktop keeps notes about files (gvfs), the web engine notes the address of each
    // download there. Without that part of GLib it can't.
    std::env::set_var("GIO_USE_VFS", "local");
    // The graphics driver writes down the shaders of pages, too.
    std::env::set_var("MESA_SHADER_CACHE_DISABLE", "true");
    std::env::set_var("__GL_SHADER_DISK_CACHE", "0");
    if !done {
        eprintln!("WolfLite: no private window: the web engine would keep files outside its folder");
        std::process::exit(1);
    }
}

/// What private windows that crashed left behind. At every start.
fn sweep_private() {
    #[cfg(target_os = "linux")]
    {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from);
        // (the last one: from an older version)
        for place in runtime.into_iter().chain([SHARED_MEMORY.into(), std::env::temp_dir(), wl_demo::data_dir()]) {
            for f in std::fs::read_dir(place).into_iter().flatten().flatten() {
                let window = f.file_name().to_str().and_then(|n| n.strip_prefix(PRIVATE_WINDOW)?.parse::<u32>().ok());
                if window.is_some_and(|w| !std::path::Path::new("/proc").join(w.to_string()).exists()) {
                    let _ = std::fs::remove_dir_all(f.path());
                }
            }
        }
    }
    #[cfg(windows)]
    {
        // (a window that is just opening isn't using its folder yet)
        let left = |f: &std::fs::DirEntry| {
            let old = f.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|t| t.as_secs() > 60));
            let name = f.file_name();
            old && (name.to_string_lossy().starts_with(TOR_WINDOW) || name == BESIDE_ADDONS) && !f.path().join("EBWebView").join("lockfile").exists()
        };
        for f in std::fs::read_dir(wl_demo::data_dir()).into_iter().flatten().flatten().filter(left) {
            let _ = std::fs::remove_dir_all(f.path());
        }
    }
}

/// Linux: private windows of 0.4.2 and before shared the web engine's cache with the others.
/// What they left there can't be told apart, so all of it goes, once.
#[cfg(target_os = "linux")]
fn forget_shared_cache() {
    use gtk::glib;
    if is_test_copy() || std::env::var_os("WOLFLITE_DATA_DIR").is_some() {
        return;
    }
    let cache = glib::user_cache_dir().join("wolf-shell");
    let done = cache.join(".private-apart");
    if !done.exists() {
        let _ = std::fs::remove_dir_all(&cache);
        let _ = std::fs::remove_file(glib::user_data_dir().join("wolf-shell").join("hsts-storage.sqlite"));
        let _ = std::fs::create_dir_all(&cache).and_then(|()| std::fs::write(done, ""));
    }
}

/// Do add-ons run in this private window? (What says so is wl_demo::addons::MARKER.)
#[cfg_attr(not(windows), allow(dead_code))]
static PRIVATE_ADDONS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

const TOR_WINDOW: &str = "private-tor-";
const BESIDE_ADDONS: &str = "private-beside";
/// Is this private window's folder that one?
static BESIDE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `wolf-shell --forget WINDOW [--tor | --beside]`: started when a private window closes, to delete that
/// folder as soon as the engine has let go of it. Another private window may still be using
/// it, and then deletes it later. (A busy computer can take long to end the engine, and what
/// was private isn't to stay because of that.)
fn forget(window: u32, tor: bool, beside: bool) {
    let dir = private_dir(window, tor, beside);
    let in_use = || dir.join("EBWebView").join("lockfile").exists();
    for _ in 0..240 {
        std::thread::sleep(std::time::Duration::from_millis(250));
        // (a private window that is just opening puts something in there before its engine runs)
        #[cfg(windows)]
        let Some(_nobody_opens) = hold(&wl_demo::data_dir().join(FOLDERS_LOCK)) else { continue };
        // (asked once: if the engine ended between two answers, the folder would be deleted and
        // what add-ons stored not kept)
        let free = !in_use();
        if free && dir.join(wl_demo::addons::MARKER).exists() {
            wl_demo::addons::keep_private_data(&dir);
            let _ = std::fs::remove_file(dir.join(wl_demo::addons::MARKER));
        }
        if free && wl_demo::own::broken("folder-left") { return; }
        if free && std::fs::remove_dir_all(&dir).is_ok() || !dir.exists() {
            return;
        }
    }
}

/// Do extensions run in the engine, and does it keep nothing on disk (InPrivate)? It can't be
/// both. A window that goes through Tor never has any, whatever else is said.
#[cfg_attr(not(windows), allow(dead_code))]
fn engine_mode(private: bool, tor: bool, addons: bool) -> (bool, bool) {
    let extensions = (!tor || wl_demo::own::broken("tor")) && (!private || addons);
    (extensions, !extensions)
}

/// What the engine is started with. It has to be the same for every webview in a folder, or the
/// engine refuses to make one, also when they belong to two WolfLite processes.
///
/// WolfLite's own address is declared the shop for add-ons: that is the one place the engine never
/// lets add-ons read, change or send requests to, so they can't get at your history or settings
/// there. Only 127.0.0.1 counts in that, not the port, and so the port isn't said: it differs from
/// one private window to the next, and they share an engine. (9 is one that no page is ever loaded
/// from.) The rest is what wry passes by itself.
#[cfg_attr(not(windows), allow(dead_code))]
fn engine_args(private: bool, tor: Option<u16>) -> String {
    let mut args = String::from("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --autoplay-policy=no-user-gesture-required");
    if !wl_demo::own::broken("gallery") { args.push_str(" --apps-gallery-url=http://127.0.0.1:9/"); }
    if let Some(tor) = tor {
        // Everything goes to Tor, and only Tor looks up the names of sites. Where it isn't
        // running, nothing loads.
        args.push_str(&format!(" --proxy-server=socks5://127.0.0.1:{tor} --host-resolver-rules=\"MAP * ~NOTFOUND , EXCLUDE 127.0.0.1\" --force-webrtc-ip-handling-policy=disable_non_proxied_udp"));
    } else if private {
        // (a local address, or the real one behind a VPN, is what WebRTC tells sites)
        args.push_str(" --force-webrtc-ip-handling-policy=default_public_interface_only");
    }
    args
}

/// How the engine is started: see [`engine_args`].
#[cfg(windows)]
fn engine(builder: WebViewBuilder<'_>) -> WebViewBuilder<'_> {
    use wry::WebViewBuilderExtWindows;
    let (private, tor) = (wl_demo::is_private(), wl_demo::tor::port());
    // With add-ons a private window's pages aren't in memory only, because the engine runs none
    // there: they are in its own folder, which is deleted when it closes.
    let (extensions, incognito) = engine_mode(private, tor.is_some(), tor.is_some() || PRIVATE_ADDONS.load(std::sync::atomic::Ordering::Relaxed));
    let mut args = engine_args(private, tor);
    // A test copy can be looked into with developer tools from outside.
    if let Some(port) = std::env::var("WOLFLITE_DEVTOOLS_PORT").ok().and_then(|p| p.parse::<u16>().ok()).filter(|_| is_test_copy()) {
        let port = port + private as u16 + tor.is_some() as u16;
        args.push_str(&format!(" --remote-debugging-port={port}"));
    }
    if is_hidden() {
        args.push_str(" --mute-audio");
    }
    // ... and be given other switches, to see what they do.
    if let (true, Ok(more)) = (is_test_copy(), std::env::var("WOLFLITE_ENGINE_ARGS")) {
        args = format!("{args} {more}");
    }
    builder.with_browser_extensions_enabled(extensions).with_incognito(incognito).with_additional_browser_args(args)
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

    /// Runs a script of WolfLite's in the page without that counting as a click. (To the page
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
        // From one of WolfLite's pages to a website, or back.
        let is_own = own_page(&url).is_some();
        if own.replace(Some(is_own)).is_some_and(|was| was || is_own) {
            let _ = proxy.send_event(wl_demo::ShellCommand::Backdrop { tab_id, url: url.clone() });
        }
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

fn main() {
    wl_demo::own::take_keys(); // (first of all: nothing that is started from here is to get them)
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--forget") {
        let has = |flag: &str| args.iter().any(|a| a == flag);
        return forget(args.get(i + 1).and_then(|w| w.parse().ok()).unwrap_or(0), has("--tor"), has("--beside"));
    }
    // `--private PORT URL`: opened from the WolfLite on PORT (URL may be empty). With `--tor`
    // it goes through Tor, and with `--instead PORT` it takes the place of that window.
    // `--opener-channel NAME` and `--instead-channel NAME` say how to talk to those two; a
    // version that has no channels leaves them out, and then it goes over the ports.
    let after = |name: &str, n: usize| args.iter().position(|a| a == name).and_then(|i| args.get(i + n));
    let mut private = args.iter().any(|a| a == "--private");
    let asked = launch::asked(&args);
    let after_update = args.iter().any(|a| a == "--after-update");
    let named = |flag: &str| after(flag, 1).and_then(|n| wl_channel::Name::parse(n));
    let mut opened_from: u16 = after("--private", 1).and_then(|p| p.parse().ok()).unwrap_or(0);
    let mut opener_channel = named("--opener-channel");
    let mut mine = None;
    if !private && !after_update {
        match launch::start(&asked) {
            Ok(launch::Start::HandedOver) => return,
            // (left to the window that isn't private, if there will be one)
            Ok(launch::Start::Runs(l, channel)) if asked.private => {
                private = true;
                opened_from = port::of(&l);
                opener_channel = channel.map(|_| launch::which().name);
            }
            Ok(launch::Start::Runs(l, channel)) => mine = Some((l, channel)),
            Err(e) => port::give_up(&e),
        }
    }
    if private {
        wl_demo::go_private(opened_from, opener_channel);
        if args.iter().any(|a| a == "--tor") {
            wl_demo::tor::use_port(free_port());
        }
        #[cfg(target_os = "linux")]
        keep_engine_files_together(&engine_dir(true));
    }
    // Tidy up after a previous update, and if we were just relaunched by one,
    // wait for the old instance to end before starting our server.
    if let (Ok(exe), false) = (wl_update::running_binary(), private) {
        let data = wl_demo::data_dir();
        match wl_update::startup_check(&data, &exe) {
            // A freshly installed build is on probation: keep the previous build
            // until we have stayed up for a while.
            wl_update::Startup::Probation => {
                let (d, e) = (data.clone(), exe.clone());
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(20));
                    wl_update::confirm_healthy(&d, &e);
                });
            }
            // The new build kept failing: the previous one is back in place. Start it.
            wl_update::Startup::RolledBack => {
                let _ = wl_update::spawn_detached(&exe, &["--after-update"]);
                std::process::exit(0);
            }
            wl_update::Startup::Normal => wl_update::cleanup_old(&exe),
        }
    }
    if after_update && !private {
        #[cfg(target_os = "linux")]
        use port::older::has_ended as its_port_is_free;
        #[cfg(not(target_os = "linux"))]
        use port::first_choice_is_free as its_port_is_free;
        // The old WolfLite is still closing. Its lock (an older version has none) and its port
        // come free when it has ended, its web engine a moment later: until then the engine
        // refuses to start in the same data folder if the new version starts it any differently.
        let engine = wl_demo::data_dir().join("webview").join("EBWebView").join("lockfile");
        let old = launch::which();
        for _ in 0..60 {
            if old.has_ended() && its_port_is_free() && !engine.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    }
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<wl_demo::ShellCommand>();
    let mine = match mine {
        Some(m) => Ok(m),
        None if private => port::any().map(|l| (l, None)),
        // After an update. (WolfLite may have been started by hand in the meantime.)
        None => match launch::start(&asked) {
            Ok(launch::Start::HandedOver) => return,
            Ok(launch::Start::Runs(l, channel)) => Ok((l, channel)),
            Err(e) => Err(e),
        },
    };
    let (mut server, channel) = mine
        .and_then(|(l, channel)| Ok((port::serve(l, private, cmd_tx, after_update)?, channel)))
        .unwrap_or_else(|e| port::give_up(&e));
    // Where other WolfLite processes find this one.
    let serving = if private {
        let ours = launch::which().name.of_a_private_window();
        match ours.and_then(|name| wl_channel::Listener::open(&name).map(|l| (name, l))) {
            Ok((name, l)) => Some(launch::serve(name, l, server.clone())),
            Err(e) => {
                eprintln!("WolfLite: no channel for other windows: {e}");
                None
            }
        }
    } else {
        channel.map(|(lock, l)| {
            std::mem::forget(lock); // The system lets go of it when this process has ended.
            launch::serve(launch::which().name, l, server.clone())
        })
    };
    sweep_private();
    let mut opening = None;
    if !private {
        #[cfg(target_os = "linux")]
        forget_shared_cache();
        sync_start_menu(wl_demo::Settings::load().start_menu);
        // What a private window that crashed left behind.
        #[cfg(windows)]
        if private_dir(0, false, false).exists() {
            std::thread::spawn(|| forget(0, false, false));
        }
    } else {
        opening = prepare_private(&server);
        if let Some(url) = after("--private", 2).filter(|_| asked.url.is_none()) {
            server.open_first(url);
        }
        wl_demo::tor::start(engine_dir(true));
    }

    if let Some(url) = &asked.url {
        server.open_first(url);
    }

    let event_loop = EventLoopBuilder::<wl_demo::ShellCommand>::with_user_event().build();
    let proxy = event_loop.create_proxy();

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
    // The web engine's profile (cookies, site storage) lives in WolfLite's data
    // folder, not next to the executable (which may be read-only, e.g. /usr/bin).
    let web_context = std::rc::Rc::new(std::cell::RefCell::new(wry::WebContext::new(Some(engine_dir(private)))));
    let tell = event_loop.create_proxy();
    let making = server.clone();
    let make = move |target: &tao::event_loop::EventLoopWindowTarget<wl_demo::ShellCommand>, win: u64, place: Place, first: (u64, String, String)| {
        Win::open(target, Teller { win, proxy: tell.clone() }, making.clone(), web_context.clone(), place, first)
    };

    // One window, or the ones that were open when an update restarted WolfLite.
    let given = after("--at", 1).map(|a| match a.split(',').filter_map(|n| n.parse().ok()).collect::<Vec<i32>>()[..] {
        [x, y, w, h] => Place { at: Some((x, y)), size: Some((w, h)), maximized: false },
        _ => Place { maximized: true, ..Place::default() },
    });
    let mut wins: Vec<Win> = Vec::new();
    for (win, id, url, token) in server.first_tabs() {
        let place = match wins.last() {
            Some(before) => before.place().beside(),
            None => given.clone().unwrap_or_else(|| Place::last_time(&event_loop)),
        };
        wins.push(make(&event_loop, win, place, (id, url, token)).unwrap_or_else(|e| port::cant_start(&format!("The web engine did not open a window.\n\nClose all WolfLite windows and try again.\n\n({e})"))));
    }
    drop(opening); // (now the engine runs in its folder)
    #[cfg(target_os = "linux")]
    blocking_linux::set(&engine_dir(private), wl_demo::blocking::webkit_rules(&server.unblocked_sites()));

    #[cfg(target_os = "linux")]
    if private {
        close_when_told(event_loop.create_proxy());
    }

    toolbar::keep_checking(event_loop.create_proxy());
    let mut instead: Option<u16> = after("--instead", 1).and_then(|p| p.parse().ok());
    let instead_channel = named("--instead-channel");
    #[cfg(windows)]
    let mut addons_due = true;

    event_loop.run(move |event, target, control_flow| {
        use wl_demo::ShellCommand as C;
        let ending = matches!(*control_flow, ControlFlow::ExitWithCode(_));
        *control_flow = ControlFlow::Wait;

        match event {
            Event::UserEvent(C::Staying { reply }) => {
                if !ending {
                    let _ = reply.send(());
                }
            }
            Event::UserEvent(C::ToolbarCheck) => {
                for w in &mut wins {
                    let there = w.check_toolbar(false);
                    if !there {
                        continue;
                    }
                    // Not before the toolbar is up: giving the engine an add-on while the first
                    // pages load is asking for trouble.
                    #[cfg(windows)]
                    if std::mem::take(&mut addons_due) {
                        addons::sync(&w.chrome, server.addons(), server.addon_renamer(), server.addons_settled());
                    }
                    if let Some(old) = instead.take() {
                        let channel = instead_channel.clone();
                        std::thread::spawn(move || match channel {
                            Some(c) => {
                                if let Err(e) = wl_channel::ask(&c, &wl_channel::Command::CloseReplaced, Duration::from_secs(5)) {
                                    eprintln!("WolfLite: the window this one replaces stays open: {e}");
                                }
                            }
                            None => {
                                let ask = wl_net::get(&format!("http://127.0.0.1:{old}/api/window/close"));
                                let ask = match wl_demo::own::key_of(wl_demo::own::REPLACED) {
                                    Some(key) => ask.set(wl_demo::own::KEY_HEADER, key),
                                    None => ask, // (0.4.2 and before ask for none)
                                };
                                if let Err(e) = ask.call() {
                                    eprintln!("WolfLite: the window this one replaces stays open: {e}");
                                }
                            }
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
                        eprintln!("WolfLite: could not open a window: {e}");
                        server.window_closed(win);
                    }
                }
            }
            Event::UserEvent(C::Quit) => *control_flow = ControlFlow::Exit,
            Event::UserEvent(C::In { win, cmd }) => {
                let Some(i) = wins.iter().position(|w| w.id == win) else { return };
                match *cmd {
                    C::WindowClose => close_window(&mut wins, i, &server, control_flow),
                    C::ToolbarGone => drop(wins[i].check_toolbar(true)),
                    cmd => wins[i].run(cmd),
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
                    WindowEvent::CloseRequested => close_window(&mut wins, i, &server, control_flow),
                    _ => {}
                }
            }
            Event::LoopDestroyed => {
                // (a WolfLite that is started now waits until this one has ended)
                if let Some(s) = &serving {
                    s.stop();
                }
                if let Some(w) = wins.iter().max_by_key(|w| w.used) {
                    w.place().remember();
                }
                server.closing();
                downloads_private::closing();
                wl_demo::tor::stop();
                if let (true, Ok(exe)) = (private, wl_update::running_binary()) {
                    let which = if wl_demo::tor::port().is_some() { "--tor" } else if BESIDE.load(std::sync::atomic::Ordering::Relaxed) { "--beside" } else { "" };
                    let _ = wl_update::spawn_detached(&exe, &["--forget", &std::process::id().to_string(), which]);
                }
            }
            _ => {}
        }
    });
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

/// The last one is what WolfLite ends with; what is open in it is there the next time.
fn close_window(wins: &mut Vec<Win>, i: usize, server: &wl_demo::ServerHandle, control_flow: &mut ControlFlow) {
    if wins.len() == 1 {
        *control_flow = ControlFlow::Exit;
        return;
    }
    let w = wins.remove(i);
    w.window.set_visible(false);
    server.window_closed(w.id);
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
    /// As it was when WolfLite closed, if that is still on a screen.
    fn last_time<T>(screens: &tao::event_loop::EventLoopWindowTarget<T>) -> Place {
        let p: Place = wl_demo::load_json(&Self::file());
        let there = screens.available_monitors().any(|m| p.fits(m.position().into(), m.size().into()));
        Place { at: p.at.filter(|_| there), size: p.size.filter(|(w, h)| *w >= 400 && *h >= 300), maximized: p.maximized }
    }
    /// Enough of its top is on this screen to take hold of it.
    fn fits(&self, (sx, sy): (i32, i32), (sw, sh): (i32, i32)) -> bool {
        let (Some((x, y)), Some((w, _))) = (self.at, self.size) else { return false };
        y >= sy - 10 && y + 40 <= sy + sh && (x + w).min(sx + sw) - x.max(sx) >= 200
    }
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
            .with_title(if wl_demo::is_private() { "WolfLite (private)" } else { "WolfLite" })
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
        if let (Some((w, h)), false) = (place.size, place.maximized) {
            // (tao adds the frame of a window with a title bar, which this one doesn't have)
            use tao::platform::windows::WindowExtWindows;
            use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};
            let _ = unsafe { SetWindowPos(HWND(window.hwnd() as _), None, 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE) };
        }
        let backdrop = Backdrop::of(wl_demo::Settings::load().theme, &window);
        window.set_background_color(Some(backdrop.toolbar()));
        let (dim, dim_media) = server.dimming();
        let marks = server.marks_bar();
        let mut state = ShellState {
            id: proxy.win,
            backdrop,
            spare: None,
            spare_due: Instant::now() + Duration::from_secs(2),
            spare_until: Instant::now() + READY_FOR,
            server,
            split_right: None,
            active: first,
            chrome_h: CHROME_HEIGHT + if marks { MARKS_HEIGHT } else { 0 },
            dim,
            dim_media,
            container: make_container(&window),
            proxy,
            web_context,
            fullscreen: None,
            fullscreen_from_maximized: false,
            overlay: None,
            overlay_h: 0,
            #[cfg(target_os = "linux")]
            find: None,
            #[cfg(windows)]
            edges: 0,
            #[cfg(windows)]
            addon: None,
            #[cfg(windows)]
            addon_closed: None,
        };
        let chrome = make_toolbar(&window, &mut state).map_err(|e| e.to_string())?;
        #[cfg(target_os = "linux")]
        {
            use tao::platform::unix::WindowExtUnix;
            if let Some(tor) = wl_demo::tor::port() {
                blocking_linux::go_through(&chrome, tor);
            }
            shortcuts::install(window.gtk_window(), state.proxy.clone());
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

    /// Is the toolbar there? If it is gone (`crashed`: the engine says so), it gets a new one.
    /// (To load the page again isn't enough: while its old process is still on the way out,
    /// the engine takes no notice of that.)
    fn check_toolbar(&mut self, crashed: bool) -> bool {
        let there = !crashed && self.watch.check(&self.chrome);
        if if crashed { self.watch.crashed() } else { self.watch.is_gone() } {
            eprintln!("WolfLite: the toolbar was gone; making another one");
            (self.state.overlay, self.state.overlay_h) = (None, 0);
            match make_toolbar(&self.window, &mut self.state) {
                Ok(new) => self.chrome = new,
                Err(e) => eprintln!("WolfLite: no toolbar: {e}"),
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
    let chrome = attach(
        builder
            .with_focused(false)
            .with_background_color(state.backdrop.toolbar())
            .with_initialization_script(&key_for_own_pages())
            .with_initialization_script(&format!("{}window.WL_WIN={};window.WL_BAR={};window.WL_PRIVATE={private};window.WL_TOR={tor};", port_for_scripts(), state.id, state.server.marks_bar())),
        window,
        &state.container,
    )?;
    set_theme(wl_demo::Settings::load().theme, window, &chrome);
    #[cfg(target_os = "linux")]
    {
        drag_linux::install(&chrome);
        // (The scheme can only be registered once there is a webview, and has to be before
        // the first one loads anything.)
        scheme_linux::install(&chrome, &url, &state.server);
        chrome.load_url(&url)?;
    }
    #[cfg(windows)]
    {
        toolbar::say_when_gone(&chrome, state.proxy.clone());
        if private {
            addons::protect(&chrome);
        }
    }
    Ok(chrome)
}

/// The script for every page, knowing the sites on which nothing is blocked.
fn page_script(unblocked: &[String]) -> String {
    let sites: Vec<String> = unblocked.iter().map(|s| js_str(s.trim().trim_start_matches("www.")).replace("*/", "")).collect();
    packed!("defense.js").text().replace("/*OFF*/", &sites.join(","))
}

/// Tells page scripts where WolfLite's port is. (Linux: it has none, and see `with_bridge`.)
fn port_for_scripts() -> String {
    if cfg!(target_os = "linux") { String::new() } else { format!("window.WL_PORT={PORT};") }
}

/// Windows: gives the pages of this process's own port the key they ask with (see wl_demo::own).
/// Those of another WolfLite's port don't get it, nor that one's.
fn key_for_own_pages() -> String {
    if !cfg!(windows) {
        return String::new();
    }
    let (base, key) = (js_str(&port::own_base()), js_str(wl_demo::own::key()));
    format!("if(window===top&&location.origin==={base})Object.defineProperty(window,\"WL_KEY\",{{value:{key}}});")
}

/// Makes a tab's webview: the page at `url`, with WolfLite's page scripts.
fn open_tab(id: u64, url: &str, token: &str, visible: bool, window: &tao::window::Window, state: &mut ShellState) -> wry::Result<(wry::WebView, std::rc::Rc<popup_guard::Guard>)> {
    let server = state.server.clone();
    let guard = std::rc::Rc::new(popup_guard::Guard::new(id, state.id, state.server.clone(), state.proxy.clone()));
    let init = format!(
        "{}window.WL_TAB_ID={id};window.WL_TOKEN={};window.WL_DIM=window.WL_DIM??{};window.WL_DIM_MEDIA=window.WL_DIM_MEDIA??{};{}",
        port_for_scripts(), js_str(token), state.dim, state.dim_media, ipc_flag()
    );
    let allowed = encrypted_only(id, state.proxy.clone(), guard.clone());
    let context = state.web_context.clone();
    let mut context = context.borrow_mut();
    let builder = with_bridge(engine(WebViewBuilder::with_web_context(&mut context)), id, state.proxy.clone(), guard.clone(), server.clone());
    #[cfg(not(target_os = "linux"))] // (there it is one of the things tab_events_linux.rs looks at)
    let builder = builder.with_navigation_handler(allowed);
    let webview = attach(
        builder
            .with_url(url)
            .with_visible(visible)
            .with_focused(visible) // (else one that is made ahead of time takes the keyboard from the page)
            .with_background_color(state.backdrop.page(url))
            .with_initialization_script(&init)
            .with_initialization_script(&key_for_own_pages())
            .with_initialization_script(&if cfg!(windows) { guard.script() } else { String::new() }) // (Linux: tab_events_linux.rs)
            .with_initialization_script(&page_script(&state.server.unblocked_sites()))
            .with_initialization_script(&packed!("dim.js").text())
            .with_initialization_script(&packed!("youtube.js").text())
            .with_initialization_script(&if cfg!(windows) && !wl_demo::is_private() { packed!("stores.js").text() } else { String::new() })
            .with_document_title_changed_handler(move |title| server.page_title(id, &title))
            .with_on_page_load_handler(on_page_load(id, dim_key(state.dim, state.dim_media), state.proxy.clone(), state.server.clone(), guard.clone())),
        window,
        &state.container,
    )?;
    #[cfg(windows)]
    {
        // A page that changed its own address (YouTube going to the next video) counts as a
        // visit; a jump within the page only changes the tab's address.
        let (win, opens, moves) = (state.id, state.server.clone(), state.server.clone());
        tab_events::install(&webview, id, state.proxy.clone(), Some(guard.clone()), move |url| opens.open_in_new_tab(win, url), move |url, visit| moves.page_loads(id, url, !visit));
        blocking::install(&webview, state.server.blocker());
        downloads_private::install(&webview);
    }
    #[cfg(target_os = "linux")]
    {
        let (win, opens, moves) = (state.id, state.server.clone(), state.server.clone());
        scheme_linux::install(&webview, url, &state.server);
        tab_events_linux::install(&webview, guard.clone(), move |url| opens.open_in_new_tab(win, url), move |url, visit| moves.page_loads(id, url, !visit), allowed);
        blocking_linux::install(&webview);
    }
    Ok((webview, guard))
}

/// Behind Tor, whoever runs the last computer on the way could read and change a page that is
/// not encrypted: its encrypted address is opened instead. (.onion sites are encrypted anyway.)
fn encrypted_only(tab_id: u64, proxy: Teller, guard: std::rc::Rc<popup_guard::Guard>) -> impl Fn(String) -> bool {
    let last = std::cell::RefCell::new(None::<(String, Instant)>);
    move |url| {
        let Some(rest) = url.strip_prefix("http://").filter(|_| wl_demo::tor::port().is_some()) else { return true };
        let host = rest.split(['/', ':', '?', '#']).next().unwrap_or("");
        if ["127.0.0.1", "localhost"].contains(&host) || host.ends_with(".onion") {
            return true;
        }
        // (a site that sends its visitors back to the other address gets one try)
        let again = last.borrow().as_ref().is_some_and(|(u, t)| *u == url && t.elapsed() < Duration::from_secs(10));
        if !again {
            let instead = format!("https://{rest}");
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
    fn of(theme: wl_demo::Theme, window: &tao::window::Window) -> Self {
        Backdrop {
            dark: match theme {
                wl_demo::Theme::Light => false,
                wl_demo::Theme::Dark => true,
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
    /// The start page is a night sky; WolfLite's other pages follow the theme (--bg). Behind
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

/// The path of one of WolfLite's own pages.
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
    if now > state.spare_until {
        if state.spare.as_ref().is_some_and(|s| state.server.tab_not_needed(state.id, s.id)) {
            state.spare = None;
        }
    } else if state.spare.is_none() && now > state.spare_due && room_to_spare() {
        make_ready(window, state);
    }
}

fn make_ready(window: &tao::window::Window, state: &mut ShellState) {
    if state.spare.is_some() {
        return;
    }
    state.spare_due = Instant::now() + Duration::from_secs(30); // (not again and again if it fails)
    let (id, token) = state.server.name_a_tab();
    if let Ok(made) = open_tab(id, &(port::own_base() + "/start"), &token, false, window, state) {
        let mut ready = TabEntry::new(id, made);
        ready.show(false);
        ready.rest(true);
        state.spare = Some(ready);
        state.server.tab_is_ready(state.id, id);
    }
}

/// Makes WolfLite light, dark or like the system: the toolbar, its own pages, the engine's
/// menus, and what websites with a light and a dark look are told (prefers-color-scheme).
#[cfg_attr(target_os = "linux", allow(unused_variables))]
fn set_theme(theme: wl_demo::Theme, window: &tao::window::Window, chrome: &wry::WebView) {
    use wl_demo::Theme::*;
    #[cfg(windows)]
    {
        use wry::WebViewExtWindows;
        // All tabs share the engine's profile, and this is a setting of the profile.
        let _ = chrome.set_theme(match theme { System => wry::Theme::Auto, Light => wry::Theme::Light, Dark => wry::Theme::Dark });
        window.set_theme(match theme { System => None, Light => Some(tao::window::Theme::Light), Dark => Some(tao::window::Theme::Dark) });
    }
    #[cfg(target_os = "linux")]
    if let Some(s) = gtk::Settings::default() {
        use gtk::prelude::*;
        // WebKitGTK takes it for dark if the app asks for that, or if the desktop's theme has
        // a name that ends in -dark.
        let now = || (s.gtk_theme_name().map(|n| n.to_string()).unwrap_or_default(), s.is_gtk_application_prefer_dark_theme());
        let set = |name: &str, dark: bool| {
            s.set_gtk_theme_name(Some(name));
            s.set_gtk_application_prefer_dark_theme(dark);
        };
        // What the desktop had set before anything was changed here.
        static DESKTOP: std::sync::OnceLock<(String, bool)> = std::sync::OnceLock::new();
        let first = DESKTOP.get().is_none();
        let (name, dark) = DESKTOP.get_or_init(now);
        match theme {
            System if first => {} // nothing to undo: GTK follows the desktop by itself
            System => {
                s.reset_property("gtk-theme-name");
                s.reset_property("gtk-application-prefer-dark-theme");
                // That asks the desktop again, but not the file some desktops write it to.
                if now().0 == "Adwaita" && name != "Adwaita" {
                    set(name, *dark);
                }
            }
            Dark => set(name, true),
            Light => set(name.strip_suffix("-dark").or(name.strip_suffix("-Dark")).unwrap_or(name), false),
        }
    }
}

/// Linux: a private window that is told to end (logging out, `kill`) closes as it does when you
/// close it, so that its folder goes, too.
#[cfg(target_os = "linux")]
fn close_when_told(proxy: tao::event_loop::EventLoopProxy<wl_demo::ShellCommand>) {
    const SIGNALS: [i32; 3] = [1, 2, 15]; // SIGHUP, SIGINT, SIGTERM
    for signal in SIGNALS {
        let proxy = proxy.clone();
        gtk::glib::unix_signal_add_local(signal, move || {
            let _ = proxy.send_event(wl_demo::ShellCommand::Quit);
            gtk::glib::ControlFlow::Break // (a second one ends it at once)
        });
    }
}

/// Windows: something that only one process at a time can have, until it closes the file. The
/// system deletes that then, also after a crash.
#[cfg(windows)]
fn hold(file: &std::path::Path) -> Option<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    const DELETE_ON_CLOSE: u32 = 0x0400_0000;
    std::fs::OpenOptions::new().write(true).create(true).truncate(true).share_mode(0).custom_flags(DELETE_ON_CLOSE).open(file).ok()
}
/// Only one private window at a time has add-ons. It holds this as long as it runs.
#[cfg(windows)]
fn claim_addons() -> Option<std::fs::File> {
    hold(&wl_demo::data_dir().join("private-addons.lock"))
}
/// Held while a private window opens, until its engine uses its folder, and while such a folder
/// is deleted (see [`forget`]): else one that opens just when another has closed could lose what
/// it has put there.
#[cfg(windows)]
const FOLDERS_LOCK: &str = "private-folders.lock";

/// Before a private window's engine starts: what one that crashed left behind goes, and
/// site names are to be looked up over an encrypted connection only. What is returned is to be
/// kept until the engine runs.
#[cfg_attr(not(windows), allow(unused_variables))]
fn prepare_private(server: &wl_demo::ServerHandle) -> Option<std::fs::File> {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut dir = engine_dir(true);
    #[cfg(windows)]
    {
        use std::sync::atomic::Ordering::Relaxed;
        if wl_demo::tor::port().is_some() {
            return None; // Tor looks up the names
        }
        // `f`, once there is something, or after some seconds
        fn patiently<T>(f: impl Fn() -> Option<T>) -> Option<T> {
            (0..40).find_map(|i| f().or_else(|| { std::thread::sleep(Duration::from_millis(if i < 39 { 250 } else { 0 })); None }))
        }
        let opening = patiently(|| hold(&wl_demo::data_dir().join(FOLDERS_LOCK)));
        let in_use = |dir: &std::path::Path| dir.join("EBWebView").join("lockfile").exists();
        let has_addons = || in_use(&dir) && dir.join(wl_demo::addons::MARKER).exists();
        let claim = claim_addons();
        // (the window that had them has closed, and its engine is about to end)
        let ended = claim.is_some() && patiently(|| (!has_addons()).then_some(())).is_some();
        if !ended {
            // Add-ons run in another private window, which looks after them (it takes away what you
            // don't allow any more, and keeps their data). In the same engine they would see this
            // window's tabs too: so this one is apart.
            BESIDE.store(true, Relaxed);
            dir = engine_dir(true);
        }
        if in_use(&dir) {
            // Another private window without add-ons is open: this one shares its cookies. What
            // you allowed since then has to wait until all of them have closed.
            server.only_addons(&[]);
            return opening;
        }
        let engine = dir.join("EBWebView");
        // The window before this one may have left that to `forget`, which is too late now.
        if dir.join(wl_demo::addons::MARKER).exists() {
            wl_demo::addons::keep_private_data(&dir);
        }
        let _ = std::fs::remove_dir_all(&dir);
        if dir.exists() || BESIDE.load(Relaxed) {
            // What is still in there can't be told from what add-ons may see: so there are none.
            let _ = std::fs::remove_file(dir.join(wl_demo::addons::MARKER));
            server.only_addons(&[]);
        }
        let dns = json!({ "dns_over_https": { "mode": "secure", "templates": "https://cloudflare-dns.com/dns-query https://dns.quad9.net/dns-query" } });
        let _ = std::fs::create_dir_all(&engine).and_then(|()| std::fs::write(engine.join("Local State"), dns.to_string()));
        let keys = server.addon_keys();
        if !keys.is_empty() && wl_demo::addons::mark(&dir, &keys).is_ok() {
            PRIVATE_ADDONS.store(true, Relaxed);
            std::mem::forget(claim);
            wl_demo::addons::bring_private_data(&dir);
        } else {
            server.only_addons(&[]);
        }
        opening
    }
    #[cfg(not(windows))]
    {
        // (whoever made it, nobody else is to look into it)
        let _ = std::fs::remove_dir_all(&dir);
        let mut new = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut new, 0o700);
        if let Err(e) = new.create(&dir) {
            port::cant_start(&format!("There is no folder for a private window at {}, and it would leave traces elsewhere.\n\n({e})", dir.display()));
        }
        None
    }
}

/// Windows: add or remove the Start menu shortcut, off the UI thread (COM, disk).
fn sync_start_menu(on: bool) {
    if is_test_copy() {
        return;
    }
    #[cfg(windows)]
    std::thread::spawn(move || {
        if let Err(e) = start_menu::sync(on) {
            eprintln!("WolfLite: Start menu shortcut: {e}");
        }
        if let Err(e) = jump_list::sync() {
            eprintln!("WolfLite: the taskbar icon's menu: {e}");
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
    tao::window::Icon::from_rgba(include_bytes!("../assets/wolflite-64.rgba").to_vec(), 64, 64).ok()
}

/// Native-shell view state the web server doesn't own.
struct ShellState {
    /// The window it is for.
    id: u64,
    backdrop: Backdrop,
    /// The next new tab, made already and out of sight, so that it is there at once.
    spare: Option<TabEntry>,
    /// Not before, and not after.
    spare_due: Instant,
    spare_until: Instant,
    server: wl_demo::ServerHandle,
    /// Tab id shown in the right split pane, if split view is on.
    split_right: Option<u64>,
    /// The active (left pane / single-view) tab.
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
    /// The address bar's suggestions panel (x, y, w, h in logical px), while open.
    overlay: Option<[u32; 4]>,
    /// How tall the toolbar's webview has grown for the panel since it opened (logical
    /// px). It only grows while the panel is open, so typing doesn't resize it each time.
    overlay_h: u32,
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
#[cfg(not(windows))]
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
                    eprintln!("WolfLite: could not open tab {tab_id}: {e}");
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
            if let Some(ready) = state.spare.take_if(|s| s.id == tab_id) {
                tabs.insert(tab_id, ready);
                state.spare_due = Instant::now() + Duration::from_secs(1);
                state.spare_until = Instant::now() + READY_FOR;
                apply_layout(chrome, tabs, state, layout_size(window, &state.container), window.scale_factor());
            }
            for e in tabs.values_mut() {
                e.show(e.id == tab_id || state.split_right == Some(e.id));
            }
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
                // tao keeps a maximized window's inside area to the screen minus the
                // taskbar, even in fullscreen, which left the taskbar's strip unpainted.
                // So leave maximized first, staying on this monitor, and maximize again
                // when the page leaves fullscreen.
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
                apply_layout(chrome, tabs, state, layout_size(window, &state.container), window.scale_factor());
            } else if !on && state.fullscreen == Some(tab_id) {
                leave_fullscreen(window, chrome, tabs, state);
                for e in tabs.values_mut() {
                    e.show(e.id == state.active || state.split_right == Some(e.id));
                }
                apply_layout(chrome, tabs, state, layout_size(window, &state.container), window.scale_factor());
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
            if key == "l" {
                let _ = chrome.focus();
            }
            let _ = chrome.evaluate_script(&format!("window.__wlShortcut&&window.__wlShortcut({})", js_str(&key)));
        }

        wl_demo::ShellCommand::CloseTab { tab_id } => {
            if state.fullscreen == Some(tab_id) {
                leave_fullscreen(window, chrome, tabs, state);
            }
            if let Some(entry) = tabs.remove(&tab_id) {
                let _ = entry.webview.set_visible(false);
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
                // (a website may not send itself there, and a script would do it in its name)
                #[cfg(target_os = "linux")]
                if own_page(&url).is_some() {
                    scheme_linux::send_to(&entry.webview, &url);
                    return;
                }
                let js = format!("location.href = {};", js_str(&url));
                let _ = entry.webview.evaluate_script(&js);
            }
        }

        wl_demo::ShellCommand::SplitLayout { left, right } => {
            leave_fullscreen(window, chrome, tabs, state);
            state.split_right = right;
            state.active = left;
            for e in tabs.values_mut() {
                e.show(Some(e.id) == right || e.id == left);
            }
            apply_layout(chrome, tabs, state, layout_size(window, &state.container), window.scale_factor());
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
                let js = match action.as_str() {
                    "back" => "history.back()",
                    "fwd" => "history.forward()",
                    "reload" => "location.reload()",
                    _ => return,
                };
                entry.guard.expect("");
                let _ = entry.webview.evaluate_script(js);
            }
        }

        wl_demo::ShellCommand::YouTube { json } => {
            // serde_json output is a valid JavaScript object literal.
            for e in tabs.values() {
                e.run(&format!("window.__wlYT&&window.__wlYT({json})"));
            }
        }

        wl_demo::ShellCommand::StartMenu { on } => sync_start_menu(on),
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
                    downloads_private::install(&webview);
                    let (win, server) = (state.id, state.server.clone());
                    tab_events::install(&webview, 0, state.proxy.clone(), None, move |url| server.open_in_new_tab(win, url), |_, _| {});
                    state.addon = Some(AddonView { webview, url, right, size: None });
                    apply_layout(chrome, tabs, state, layout_size(window, &state.container), window.scale_factor());
                }
                Err(e) => eprintln!("WolfLite: could not open an add-on's window: {e}"),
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
        #[cfg(not(windows))]
        C::Engine { reply, .. } => drop(reply.send(Err("add-ons only work in WolfLite for Windows so far".into()))),
        #[cfg(not(windows))]
        C::AddonWindow { .. } | C::AddonWindowSize { .. } => {}
        C::Resized => apply_layout(chrome, tabs, state, layout_size(window, &state.container), window.scale_factor()),
        // (the event loop's own)
        C::In { .. } | C::NewWindow { .. } | C::MouseHeld { .. } | C::Staying { .. } | C::WindowClose | C::Quit | C::ToolbarCheck | C::ToolbarGone => {}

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
            let mut args = vec!["--private".to_string(), wl_demo::opened_from().unwrap_or(PORT.get()).to_string(), url];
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
            if let Err(e) = wl_update::running_binary().and_then(|exe| wl_update::spawn_detached_with(&exe, &args, &launch::keys_for(instead))) {
                eprintln!("WolfLite: could not open a private window: {e}");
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
    // The address bar's suggestions panel. Windows: the toolbar's webview grows over the
    // page, clipped to the toolbar and the panel (see overlay.rs). Elsewhere it pushes
    // the page down while it is open.
    let panel = state.overlay.map(|[x, y, w, h]| [px(x), px(y), px(w), px(h)]);
    #[cfg(windows)]
    {
        let view_h = (px(state.overlay_h) as u32).max(chrome_px).min(size.height);
        place(&state.container, chrome, 0, 0, size.width, view_h, scale);
        if panel.is_some() || state.overlay_h > 0 {
            let shape = panel.map(|[x, y, w, h]| {
                let r = windows::Win32::Foundation::RECT { left: x, top: y, right: x + w, bottom: y + h };
                (size.width as i32, chrome_px as i32, r, px(12))
            });
            overlay::clip(chrome, shape);
        }
    }
    #[cfg(not(windows))]
    let chrome_px = match panel {
        Some([_, y, _, h]) => chrome_px.max((y + h) as u32),
        None => chrome_px,
    };
    #[cfg(not(windows))]
    place(&state.container, chrome, 0, 0, size.width, chrome_px, scale);
    let height = size.height.saturating_sub(chrome_px);
    let (left_w, right_w) = match state.split_right {
        Some(_) => (size.width / 2, size.width - size.width / 2),
        None => (size.width, 0),
    };
    for e in tabs.values() {
        let (x, w) = if state.split_right == Some(e.id) {
            (left_w as i32, right_w)
        } else {
            // the active tab takes the left pane; hidden tabs park there too
            (0, left_w)
        };
        place(&state.container, &e.webview, x, chrome_px as i32, w, height, scale);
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
    #[cfg(windows)]
    resize_edges::update(state.edges, false);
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
    fn add_ons_run_only_where_they_may() {
        for tor in [false, true] {
            for addons in [false, true] {
                assert_eq!(engine_mode(true, tor, addons), if addons && !tor { (true, false) } else { (false, true) });
                assert_eq!(engine_mode(false, tor, addons), if tor { (false, true) } else { (true, false) });
            }
        }
    }

    /// Else the engine refuses to open the second one, or its add-ons see the tabs of both.
    #[test]
    fn two_private_windows_start_the_engine_alike_and_add_ons_never_run_in_both() {
        // (a port in it that isn't always the same would be a difference)
        let shared = engine_args(true, None);
        assert!(shared.ends_with(" --apps-gallery-url=http://127.0.0.1:9/ --force-webrtc-ip-handling-policy=default_public_interface_only"), "{shared}");
        let tor = engine_args(true, Some(9999));
        assert!(tor.contains(" --apps-gallery-url=http://127.0.0.1:9/ --proxy-server=socks5://127.0.0.1:9999 "), "{tor}");
        if cfg!(windows) {
            assert_ne!(private_dir(1, false, false), private_dir(1, false, true));
        }
    }

    #[cfg(windows)]
    #[test]
    fn one_private_window_at_a_time_can_have_add_ons() {
        let file = std::env::temp_dir().join(format!("wolflite-hold-test-{}.lock", std::process::id()));
        let first = hold(&file);
        assert!(first.is_some() && hold(&file).is_none());
        drop(first);
        assert!(!file.exists(), "nothing is left of it");
        assert!(hold(&file).is_some());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_runtime_folder_counts_only_if_it_is_there_and_yours() {
        assert!(is_mine(&std::env::current_dir().unwrap()));
        assert!(!is_mine("/run/user/no-such-user".as_ref()));
        assert!(!is_mine(&std::env::current_exe().unwrap()), "a file");
        assert!(!is_mine("/proc/1/root/no".as_ref()));
    }

    /// (GLib remembers it for the whole process. No other test here uses it.)
    #[cfg(target_os = "linux")]
    #[test]
    fn a_private_windows_engine_keeps_its_files_in_one_folder() {
        std::env::set_var("WOLFLITE_DATA_DIR", std::env::temp_dir().join(format!("wolflite-shell-test-{}", std::process::id())));
        std::env::set_var("XDG_CACHE_HOME", "/before/cache");
        std::env::remove_var("XDG_DATA_HOME");
        std::env::set_var("XDG_DATA_DIRS", "/one:/two");
        let dir = std::path::Path::new("/run/a-private-window");
        keep_engine_files_together(dir);
        assert_eq!((gtk::glib::user_cache_dir(), gtk::glib::user_data_dir()), (dir.join("cache"), dir.join("data")));
        let system = gtk::glib::system_data_dirs();
        assert!(system[0].ends_with(".local/share") && system[1..] == ["/one", "/two"].map(std::path::PathBuf::from), "{system:?}");
        let now = |n: &str| std::env::var(n).ok();
        assert_eq!((now("XDG_CACHE_HOME").as_deref(), now("XDG_DATA_HOME"), now("XDG_DATA_DIRS").as_deref()), (Some("/before/cache"), None, Some("/one:/two")), "as they were");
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
