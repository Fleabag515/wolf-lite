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
mod shortcuts;
mod toolbar;

use serde_json::json;
use tao::dpi::LogicalSize;
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use wry::WebViewBuilder;

/// WolfLite's own pages and settings are served on this port of this computer only.
/// WOLFLITE_PORT runs a second copy next to the one in use (for testing; see is_test_copy).
struct Port;
const PORT: Port = Port;
impl Port {
    fn get(&self) -> u16 {
        static P: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
        *P.get_or_init(|| {
            // A private window runs next to the others, on any port that is free.
            let free = || std::net::TcpListener::bind(("127.0.0.1", 0)).and_then(|l| l.local_addr()).map(|a| a.port());
            if wl_demo::is_private() {
                return free().expect("no free port");
            }
            std::env::var("WOLFLITE_PORT").ok().and_then(|v| v.parse().ok()).filter(|p| *p > 1023).unwrap_or(8090)
        })
    }
}
impl std::fmt::Display for Port {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        self.get().fmt(f)
    }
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
/// so injected scripts post {i, p} over wry's IPC channel instead. We forward only
/// the page-facing endpoints to the local server and send the reply back by
/// evaluating `window.__wlReply(i, text)` in the page. Anything else gets `null`.
#[cfg(target_os = "linux")]
fn with_bridge<'a>(
    builder: WebViewBuilder<'a>,
    tab_id: u64,
    proxy: tao::event_loop::EventLoopProxy<wl_demo::ShellCommand>,
) -> WebViewBuilder<'a> {
    builder.with_ipc_handler(move |req: wry::http::Request<String>| {
        let Ok(msg) = serde_json::from_str::<serde_json::Value>(req.body()) else { return };
        let (Some(i), Some(path)) = (msg["i"].as_u64(), msg["p"].as_str().map(str::to_owned)) else { return };
        let proxy = proxy.clone();
        // The webview reports the real URL of the page that sent this message; the
        // page cannot forge it. Pass it on as the Origin the server checks.
        let origin = {
            let u = req.uri().to_string();
            u.split_once("://").map(|(scheme, rest)| format!("{scheme}://{}", rest.split('/').next().unwrap_or(""))).unwrap_or_default()
        };
        std::thread::spawn(move || {
            let route = path.split('?').next().unwrap_or("");
            let body = if wl_demo::is_page_api(route) {
                ureq::get(&format!("http://127.0.0.1:{PORT}{path}"))
                    .set("Origin", &origin)
                    .timeout(std::time::Duration::from_secs(5))
                    .call()
                    .ok()
                    .and_then(|r| r.into_string().ok())
                    .unwrap_or_else(|| "null".into())
            } else {
                "null".into()
            };
            let js = format!("window.__wlReply({i},{})", js_str(&body));
            let _ = proxy.send_event(wl_demo::ShellCommand::EvalScript { tab_id, js });
        });
    })
}
#[cfg(not(target_os = "linux"))]
fn with_bridge<'a>(
    builder: WebViewBuilder<'a>,
    _tab_id: u64,
    _proxy: tao::event_loop::EventLoopProxy<wl_demo::ShellCommand>,
) -> WebViewBuilder<'a> {
    builder
}

/// Init-script flag telling defense.js to use the bridge.
fn ipc_flag() -> &'static str {
    if cfg!(target_os = "linux") { "window.WL_IPC=true;" } else { "" }
}

/// How the engine is started: the same for every webview, or it refuses to make one.
/// Add-ons are switched on, and WolfLite's own address is declared their shop: that is the
/// one place the engine never lets add-ons read, change or send requests to, so they can't
/// get at your history or settings there. The rest is what wry passes by itself.
/// Where the web engine keeps its files. A private window's holds nothing about you (its
/// pages live in memory) and is deleted when the window closes.
fn engine_dir(private: bool) -> std::path::PathBuf {
    if private {
        private_dir(std::process::id())
    } else {
        wl_demo::data_dir().join("webview")
    }
}

/// Windows: all private windows share one, and with it their cookies. Linux: each has its
/// own, in a folder that is itself in memory.
fn private_dir(window: u32) -> std::path::PathBuf {
    if cfg!(windows) {
        return wl_demo::data_dir().join("private");
    }
    let memory = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()).map(std::path::PathBuf::from);
    memory.unwrap_or_else(wl_demo::data_dir).join(format!("wolflite-private-{window}"))
}

/// `wolf-shell --forget WINDOW`: started when a private window closes, to delete that folder
/// as soon as the engine has let go of it. Another private window may still be using it, and
/// then deletes it later.
fn forget(window: u32) {
    let dir = private_dir(window);
    let in_use = || dir.join("EBWebView").join("lockfile").exists();
    for _ in 0..40 {
        std::thread::sleep(std::time::Duration::from_millis(250));
        if !in_use() && std::fs::remove_dir_all(&dir).is_ok() || !dir.exists() {
            return;
        }
    }
}

#[cfg(windows)]
fn engine(builder: WebViewBuilder<'_>) -> WebViewBuilder<'_> {
    use wry::WebViewBuilderExtWindows;
    let mut args = format!("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --autoplay-policy=no-user-gesture-required --apps-gallery-url=http://127.0.0.1:{PORT}/");
    // A test copy can be looked into with developer tools from outside.
    let private = wl_demo::is_private();
    if private {
        // (a local address, or the real one behind a VPN, is what WebRTC tells sites)
        args.push_str(" --force-webrtc-ip-handling-policy=default_public_interface_only");
    }
    if let Some(port) = std::env::var("WOLFLITE_DEVTOOLS_PORT").ok().and_then(|p| p.parse::<u16>().ok()).filter(|_| is_test_copy()) {
        let port = port + private as u16;
        args.push_str(&format!(" --remote-debugging-port={port}"));
    }
    if is_hidden() {
        args.push_str(" --mute-audio");
    }
    // ... and be given other switches, to see what they do.
    if let (true, Ok(more)) = (is_test_copy(), std::env::var("WOLFLITE_ENGINE_ARGS")) {
        args = format!("{args} {more}");
    }
    builder.with_browser_extensions_enabled(!private).with_incognito(private).with_additional_browser_args(args)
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
}

fn js_str(s: &str) -> String {
    // JSON string literals are valid JS string literals.
    json!(s).to_string()
}

/// Percent-encodes everything but unreserved characters, for one query value.
fn encode_component(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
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
    proxy: tao::event_loop::EventLoopProxy<wl_demo::ShellCommand>,
) -> impl Fn(wry::PageLoadEvent, String) + 'static {
    move |ev: wry::PageLoadEvent, url: String| {
        let now = DIM_NOW.load(std::sync::atomic::Ordering::Relaxed);
        let finished = matches!(ev, wry::PageLoadEvent::Finished);
        if finished || now != created_with {
            let (level, media) = (now & 0xFF, now >> 8 != 0);
            let set = format!("window.WL_DIM={level};window.WL_DIM_MEDIA={media};window.__wlDim&&window.__wlDim({level},{media})");
            let js = if finished { format!("if(window.WL_DIM!=={level}||window.WL_DIM_MEDIA!=={media}){{{set}}}") } else { set };
            let _ = proxy.send_event(wl_demo::ShellCommand::EvalScript { tab_id, js });
        }
        report_load(tab_id, ev, &url);
    }
}

/// Tells the server a tab started or finished loading `url`. This runs on the UI
/// thread before the title event for the new page is handled, so the server
/// already knows the new address when that page's title arrives.
fn report_load(tab_id: u64, ev: wry::PageLoadEvent, url: &str) {
    let path = report_load_path(tab_id, matches!(ev, wry::PageLoadEvent::Finished), url);
    let _ = ureq::get(&format!("http://127.0.0.1:{PORT}{path}"))
        .timeout(std::time::Duration::from_secs(3))
        .call();
}

/// The whole address is encoded, so its own '&', '#' and '+' arrive as part of it.
/// They used to be sent as they were, which cut addresses short at the first '&'
/// (YouTube's &t= and &list=) and dropped any #section.
fn report_load_path(tab_id: u64, finished: bool, url: &str) -> String {
    let phase = if finished { "" } else { "&phase=start" };
    format!("/api/report-load?tab_id={tab_id}&url={}{phase}", encode_component(url))
}

/// Reports a tab's new address when the page changed it itself (YouTube going to the
/// next video): as a visit, or with `visit` false (a jump within the page) only as
/// the tab's address.
#[cfg(windows)]
fn address_reporter(tab_id: u64) -> impl Fn(&str, bool) + 'static {
    move |url: &str, visit: bool| {
        let ev = if visit { wry::PageLoadEvent::Finished } else { wry::PageLoadEvent::Started };
        report_load(tab_id, ev, url);
    }
}

/// Reports a tab's page title to the server from the shell itself. The page script
/// reports it too, but a site's own security policy (CSP connect-src, e.g. Wikipedia)
/// can block that request, which left the tab showing the previous title.
fn title_reporter(tab_id: u64, token: String) -> impl Fn(String) + 'static {
    move |title: String| {
        let url = format!(
            "http://127.0.0.1:{PORT}/api/report-title?tab_id={tab_id}&tok={}&title={}",
            encode_component(&token),
            encode_component(&title)
        );
        std::thread::spawn(move || {
            let _ = ureq::get(&url).timeout(std::time::Duration::from_secs(3)).call();
        });
    }
}

/// Opens `url` in a new tab, as the toolbar does (used for links that open a new window).
#[cfg(windows)]
fn open_in_new_tab(url: String) {
    std::thread::spawn(move || {
        let _ = ureq::get(&format!("http://127.0.0.1:{PORT}/api/tabs/new?url={}", encode_component(&url)))
            .timeout(std::time::Duration::from_secs(3))
            .call();
    });
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--forget") {
        return forget(args.get(i + 1).and_then(|w| w.parse().ok()).unwrap_or(0));
    }
    // `--private PORT [URL]`: opened from the WolfLite on PORT.
    let private = args.iter().position(|a| a == "--private");
    if let Some(i) = private {
        wl_demo::go_private(args.get(i + 1).and_then(|p| p.parse().ok()).unwrap_or(8090));
    }
    // Tidy up after a previous update, and if we were just relaunched by one,
    // wait for the old instance to release the port before starting our server.
    if let (Ok(exe), None) = (wl_update::running_binary(), private) {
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
    let after_update = args.iter().any(|a| a == "--after-update");
    if after_update {
        // The old WolfLite is still closing. Its port comes free when it has ended, its web
        // engine a moment later: until then the engine refuses to start in the same data
        // folder if the new version starts it any differently.
        let engine = wl_demo::data_dir().join("webview").join("EBWebView").join("lockfile");
        for _ in 0..60 {
            if std::net::TcpListener::bind(("127.0.0.1", PORT.get())).is_ok() && !engine.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    }
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<wl_demo::ShellCommand>();
    let mut server = wl_demo::spawn_with_commands(PORT.get(), Some(cmd_tx), after_update)
        .expect("component server failed to start");
    println!("WolfLite shell: component server on 127.0.0.1:{}", server.port);
    if private.is_none() {
        sync_start_menu(wl_demo::Settings::load().start_menu);
    } else {
        prepare_private();
        if let Some(url) = private.and_then(|i| args.get(i + 2)) {
            server.open_first(url);
        }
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

    let builder = WindowBuilder::new()
        .with_title(if private.is_some() { "WolfLite (private)" } else { "WolfLite" })
        .with_inner_size(LogicalSize::new(1280.0, 840.0))
        .with_decorations(false) // we draw the chrome: tabs + window controls
        .with_visible(!is_hidden())
        .with_window_icon(app_icon(false));
    #[cfg(windows)]
    let builder = {
        use tao::platform::windows::WindowBuilderExtWindows;
        builder.with_taskbar_icon(app_icon(true))
    };
    let window = builder.build(&event_loop).expect("window");

    // Page-dim level (0 = off) and media flag from saved settings, so new pages dim
    // from first paint.
    let dim_state = ureq::get(&format!("http://127.0.0.1:{PORT}/api/dim"))
        .timeout(std::time::Duration::from_secs(2))
        .call()
        .ok()
        .and_then(|r| r.into_string().ok())
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .unwrap_or_default();
    let dim0 = dim_state["level"].as_u64().unwrap_or(0) as u8;
    let dim_media0 = dim_state["media"].as_bool().unwrap_or(false);
    DIM_NOW.store(dim_key(dim0, dim_media0), std::sync::atomic::Ordering::Relaxed);

    let container = make_container(&window);
    // The web engine's profile (cookies, site storage) lives in WolfLite's data
    // folder, not next to the executable (which may be read-only, e.g. /usr/bin).
    let mut web_context = wry::WebContext::new(Some(engine_dir(private.is_some())));
    let chrome = attach(
        engine(WebViewBuilder::with_web_context(&mut web_context))
            .with_url(format!("http://127.0.0.1:{PORT}/chrome"))
            .with_initialization_script(&format!("window.WL_PORT={PORT};window.WL_BAR={};window.WL_PRIVATE={};", server.marks_bar(), private.is_some())),
        &window,
        &container,
    )
    .expect("chrome webview");
    set_theme(wl_demo::Settings::load().theme, &window, &chrome);
    #[cfg(windows)]
    if private.is_some() {
        addons::protect(&chrome);
    }
    #[cfg(target_os = "linux")]
    {
        use tao::platform::unix::WindowExtUnix;
        shortcuts::install(window.gtk_window(), event_loop.create_proxy());
    }

    // The first tab: the start page, or the tab that was in front last time.
    let (first, first_url, first_token) = server.first_tab();
    let mut tabs: HashMap<u64, TabEntry> = HashMap::new();
    #[cfg(target_os = "linux")]
    blocking_linux::set(&engine_dir(private.is_some()), wl_demo::blocking::webkit_rules(&server.unblocked_sites()));
    let mut state = ShellState {
        server: server.clone(),
        split_right: None,
        active: first,
        chrome_h: CHROME_HEIGHT + if server.marks_bar() { MARKS_HEIGHT } else { 0 },
        dim: dim0,
        dim_media: dim_media0,
        container,
        proxy: event_loop.create_proxy(),
        web_context,
        fullscreen: None,
        fullscreen_from_maximized: false,
        overlay: None,
        overlay_h: 0,
        #[cfg(windows)]
        addon: None,
        #[cfg(windows)]
        addon_closed: None,
    };
    let webview = open_tab(first, &first_url, &first_token, &window, &mut state).expect("content webview");
    tabs.insert(first, TabEntry { id: first, webview });

    #[cfg(windows)]
    {
        use tao::platform::windows::WindowExtWindows;
        resize_edges::install(window.hwnd());
    }
    let initial = layout_size(&window);
    apply_layout(&chrome, &tabs, &state, initial, window.scale_factor());

    let mut toolbar = toolbar::Watch::new(event_loop.create_proxy());
    #[cfg(windows)]
    let mut addons_due = true;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::UserEvent(wl_demo::ShellCommand::ToolbarCheck) => {
                let there = toolbar.check(&chrome);
                // Not before the toolbar is up: giving the engine an add-on while the first
                // pages load is asking for trouble.
                #[cfg(windows)]
                if there && std::mem::take(&mut addons_due) {
                    addons::sync(&chrome, server.addons(), server.addon_renamer());
                }
                let _ = there;
            }
            Event::UserEvent(cmd) => {
                handle_command(cmd, &window, &chrome, &mut tabs, &mut state, control_flow);
            }
            Event::NewEvents(StartCause::Init) => {}
            Event::WindowEvent {
                event: WindowEvent::Resized(size),
                ..
            } => apply_layout(&chrome, &tabs, &state, size, window.scale_factor()),
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => *control_flow = ControlFlow::Exit,
            Event::LoopDestroyed => {
                server.closing();
                if let (true, Ok(exe)) = (wl_demo::is_private(), wl_update::running_binary()) {
                    let _ = wl_update::spawn_detached(&exe, &["--forget", &std::process::id().to_string()]);
                }
            }
            _ => {}
        }
    });
}

/// The script for every page, knowing the sites on which nothing is blocked.
fn page_script(unblocked: &[String]) -> String {
    let sites: Vec<String> = unblocked.iter().map(|s| js_str(s.trim().trim_start_matches("www.")).replace("*/", "")).collect();
    include_str!("../assets/defense.js").replace("/*OFF*/", &sites.join(","))
}

/// Makes a tab's webview: the page at `url`, with WolfLite's page scripts.
fn open_tab(id: u64, url: &str, token: &str, window: &tao::window::Window, state: &mut ShellState) -> wry::Result<wry::WebView> {
    let init = format!(
        "window.WL_PORT={PORT};window.WL_TAB_ID={id};window.WL_TOKEN={};window.WL_DIM=window.WL_DIM??{};window.WL_DIM_MEDIA=window.WL_DIM_MEDIA??{};{}",
        js_str(token), state.dim, state.dim_media, ipc_flag()
    );
    let webview = attach(
        with_bridge(engine(WebViewBuilder::with_web_context(&mut state.web_context)), id, state.proxy.clone())
            .with_url(url)
            .with_initialization_script(&init)
            .with_initialization_script(&page_script(&state.server.unblocked_sites()))
            .with_initialization_script(include_str!("../assets/dim.js"))
            .with_initialization_script(include_str!("../assets/youtube.js"))
            .with_initialization_script(if cfg!(windows) { include_str!("../assets/stores.js") } else { "" })
            .with_document_title_changed_handler(title_reporter(id, token.to_string()))
            .with_on_page_load_handler(on_page_load(id, dim_key(state.dim, state.dim_media), state.proxy.clone())),
        window,
        &state.container,
    )?;
    #[cfg(windows)]
    {
        tab_events::install(&webview, id, state.proxy.clone(), open_in_new_tab, address_reporter(id));
        blocking::install(&webview, state.server.blocker());
    }
    #[cfg(target_os = "linux")]
    blocking_linux::install(&webview);
    Ok(webview)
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

/// Before a private window's engine starts: what one that crashed left behind goes, and
/// site names are to be looked up over an encrypted connection only.
fn prepare_private() {
    let dir = engine_dir(true);
    #[cfg(windows)]
    {
        let engine = dir.join("EBWebView");
        if engine.join("lockfile").exists() {
            return; // another private window is open: this one shares its cookies
        }
        let _ = std::fs::remove_dir_all(&dir);
        let dns = json!({ "dns_over_https": { "mode": "secure", "templates": "https://cloudflare-dns.com/dns-query https://dns.quad9.net/dns-query" } });
        let _ = std::fs::create_dir_all(&engine).and_then(|()| std::fs::write(engine.join("Local State"), dns.to_string()));
    }
    #[cfg(not(windows))]
    let _ = std::fs::remove_dir_all(&dir);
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
    });
    #[cfg(not(windows))]
    let _ = on; // Linux: the .desktop file from the package or install.sh does this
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
    proxy: tao::event_loop::EventLoopProxy<wl_demo::ShellCommand>,
    /// Shared engine profile for every webview.
    web_context: wry::WebContext,
    /// The tab whose page is fullscreen, if any: it covers the screen, with no toolbar.
    fullscreen: Option<u64>,
    /// Whether the window was maximized when the page went fullscreen.
    fullscreen_from_maximized: bool,
    /// The address bar's suggestions panel (x, y, w, h in logical px), while open.
    overlay: Option<[u32; 4]>,
    /// How tall the toolbar's webview has grown for the panel since it opened (logical
    /// px). It only grows while the panel is open, so typing doesn't resize it each time.
    overlay_h: u32,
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
    control_flow: &mut ControlFlow,
) {
    use wl_demo::ShellCommand as C;
    // Another tab in front, or a tab gone: an add-on's window is about the page it was opened on.
    if matches!(cmd, C::NewTab { .. } | C::ActivateTab { .. } | C::CloseTab { .. } | C::SplitLayout { .. } | C::NavigateTab { .. } | C::Fullscreen { on: true, .. }) {
        close_addon(state);
    }
    match cmd {
        wl_demo::ShellCommand::NewTab { tab_id, url, token } => {
            let webview = match open_tab(tab_id, &url, &token, window, state) {
                Ok(w) => w,
                Err(e) => {
                    // The engine refused this tab: drop it and keep the browser running.
                    eprintln!("WolfLite: could not open tab {tab_id}: {e}");
                    std::thread::spawn(move || {
                        let _ = ureq::get(&format!("http://127.0.0.1:{PORT}/api/tabs/close?id={tab_id}"))
                            .timeout(std::time::Duration::from_secs(3))
                            .call();
                    });
                    return;
                }
            };
            leave_fullscreen(window, chrome, tabs, state);
            // hide every other tab, show the new one — then, if split view is
            // active, the server's follow-up SplitLayout re-asserts the panes
            for e in tabs.values() {
                let _ = e.webview.set_visible(false);
            }
            let _ = webview.set_visible(true);
            // Typing goes to the new tab: the start page's search box, or the page a link opened.
            let _ = webview.focus();
            tabs.insert(tab_id, TabEntry { id: tab_id, webview });
            state.active = tab_id;
            apply_layout(chrome, tabs, state, layout_size(window), window.scale_factor());
        }

        wl_demo::ShellCommand::ActivateTab { tab_id } => {
            if state.fullscreen != Some(tab_id) {
                leave_fullscreen(window, chrome, tabs, state);
            }
            state.active = tab_id;
            for e in tabs.values() {
                let visible = e.id == tab_id || state.split_right == Some(e.id);
                let _ = e.webview.set_visible(visible);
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
                for e in tabs.values() {
                    let _ = e.webview.set_visible(e.id == tab_id);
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
                apply_layout(chrome, tabs, state, layout_size(window), window.scale_factor());
            } else if !on && state.fullscreen == Some(tab_id) {
                leave_fullscreen(window, chrome, tabs, state);
                for e in tabs.values() {
                    let _ = e.webview.set_visible(e.id == state.active || state.split_right == Some(e.id));
                }
                apply_layout(chrome, tabs, state, layout_size(window), window.scale_factor());
            }
        }

        wl_demo::ShellCommand::ChromeOverlay { rect } => {
            state.overlay = rect;
            state.overlay_h = match rect {
                Some([_, y, _, h]) => state.overlay_h.max(y + h + 2),
                None => 0,
            };
            apply_layout(chrome, tabs, state, layout_size(window), window.scale_factor());
            #[cfg(windows)]
            if rect.is_none() {
                // Closed: back to the toolbar's own height, no clip.
                overlay::clip(chrome, None);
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
            apply_layout(chrome, tabs, state, layout_size(window), window.scale_factor());
        }

        wl_demo::ShellCommand::NavigateTab { tab_id, url } => {
            if let Some(entry) = tabs.get(&tab_id) {
                let js = format!("location.href = {};", js_str(&url));
                let _ = entry.webview.evaluate_script(&js);
            }
        }

        wl_demo::ShellCommand::SplitLayout { left, right } => {
            leave_fullscreen(window, chrome, tabs, state);
            state.split_right = right;
            state.active = left;
            for e in tabs.values() {
                let visible = Some(e.id) == right || e.id == left;
                let _ = e.webview.set_visible(visible);
            }
            apply_layout(chrome, tabs, state, layout_size(window), window.scale_factor());
        }

        wl_demo::ShellCommand::Dim { level, media } => {
            state.dim = level;
            state.dim_media = media;
            DIM_NOW.store(dim_key(level, media), std::sync::atomic::Ordering::Relaxed);
            for e in tabs.values() {
                let _ = e.webview.evaluate_script(&format!("window.__wlDim&&window.__wlDim({level},{media})"));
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
                let _ = entry.webview.evaluate_script(js);
            }
        }

        wl_demo::ShellCommand::YouTube { json } => {
            // serde_json output is a valid JavaScript object literal.
            for e in tabs.values() {
                let _ = e.webview.evaluate_script(&format!("window.__wlYT&&window.__wlYT({json})"));
            }
        }

        wl_demo::ShellCommand::StartMenu { on } => sync_start_menu(on),
        wl_demo::ShellCommand::Theme { theme } => set_theme(theme, window, chrome),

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
            let builder = engine(WebViewBuilder::with_web_context(&mut state.web_context))
                .with_url(&url)
                .with_initialization_script(addons::WINDOW)
                .with_focused(false) // not before it is shown
                .with_ipc_handler(move |m: wry::http::Request<String>| {
                    if let Some((width, height)) = addons::size(m.body()) {
                        let _ = proxy.send_event(C::AddonWindowSize { width, height });
                    }
                });
            match attach(builder, window, &state.container) {
                Ok(webview) => {
                    addons::close_when_left(&webview, state.proxy.clone());
                    tab_events::install(&webview, 0, state.proxy.clone(), open_in_new_tab, |_, _| {});
                    state.addon = Some(AddonView { webview, url, right, size: None });
                    apply_layout(chrome, tabs, state, layout_size(window), window.scale_factor());
                }
                Err(e) => eprintln!("WolfLite: could not open an add-on's window: {e}"),
            }
        }
        #[cfg(windows)]
        C::AddonWindowSize { width, height } => {
            let Some(a) = &mut state.addon else { return };
            let first = a.size.replace((width, height)).is_none();
            apply_layout(chrome, tabs, state, layout_size(window), window.scale_factor());
            if let (true, Some(a)) = (first, &state.addon) {
                let _ = a.webview.focus();
            }
        }
        #[cfg(not(windows))]
        C::Engine { reply, .. } => drop(reply.send(Err("add-ons only work in WolfLite for Windows so far".into()))),
        #[cfg(not(windows))]
        C::AddonWindow { .. } | C::AddonWindowSize { .. } => {}
        C::ToolbarCheck => {} // (the event loop's own)

        wl_demo::ShellCommand::EvalScript { tab_id, js } => {
            if let Some(entry) = tabs.get(&tab_id) {
                let _ = entry.webview.evaluate_script(&js);
            }
        }

        C::Unblocked => {
            // (Windows asks for each request anyway.)
            #[cfg(target_os = "linux")]
            blocking_linux::set(&engine_dir(wl_demo::is_private()), wl_demo::blocking::webkit_rules(&state.server.unblocked_sites()));
        }

        C::PrivateWindow { url } => {
            let port = PORT.to_string();
            if let Err(e) = wl_update::running_binary().and_then(|exe| wl_update::spawn_detached(&exe, &["--private", &port, &url])) {
                eprintln!("WolfLite: could not open a private window: {e}");
            }
        }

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

        wl_demo::ShellCommand::WindowClose => {
            *control_flow = ControlFlow::Exit;
        }

        wl_demo::ShellCommand::WindowDrag => {
            let _ = window.drag_window();
        }

        wl_demo::ShellCommand::ChromeHeight { height } => {
            state.chrome_h = height;
            apply_layout(chrome, tabs, state, layout_size(window), window.scale_factor());
        }
    }
}

/// The size to lay the views out in: the same size the window's Resized events carry.
/// On Windows tao gives this window (no title bar) a 1 px border on the top and left
/// for its drop shadow, and its inside area runs 1 px past the right and bottom edges.
/// tao's inner_size() takes 1 px off every side, so tabs laid out with it, like a
/// newly opened tab, were 2 px short until the next resize.
fn layout_size(window: &tao::window::Window) -> tao::dpi::PhysicalSize<u32> {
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

fn apply_layout(
    chrome: &wry::WebView,
    tabs: &HashMap<u64, TabEntry>,
    state: &ShellState,
    size: tao::dpi::PhysicalSize<u32>,
    scale: f64,
) {
    wl_demo::WINDOW_HEIGHT.store((size.height as f64 / scale) as u32, std::sync::atomic::Ordering::Relaxed);
    // A fullscreen page covers the whole window, which then covers the screen.
    if let Some(e) = state.fullscreen.and_then(|f| tabs.get(&f)) {
        place(&state.container, &e.webview, 0, 0, size.width, size.height, scale);
        #[cfg(windows)]
        resize_edges::update(true);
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
    resize_edges::update(false);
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
    #[test]
    fn a_reported_address_keeps_its_own_query_and_section() {
        let path = super::report_load_path(1, true, "https://www.youtube.com/watch?v=a&list=WL&t=1+2#c");
        let (_, url) = path.split_once("&url=").unwrap();
        assert!(!url.contains(['&', '#', '+', '?', '=']), "{url}");
        assert_eq!(super::report_load_path(1, false, "https://x.org/").rsplit('&').next(), Some("phase=start"));
    }
}
