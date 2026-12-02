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

use std::collections::HashMap;

#[cfg(windows)]
mod start_menu;

use serde_json::json;
use tao::dpi::LogicalSize;
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use wry::WebViewBuilder;

const PORT: u16 = 8090;
/// Default chrome webview height in logical px: tab strip (40) + toolbar (44).
/// Must match --strip-h + --bar-h in assets/chrome.html. Scaled by the
/// window DPI factor in apply_layout; the extensions shelf can grow it at
/// runtime via /api/window/chrome?h=N.
const CHROME_HEIGHT: u32 = 84;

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
    vbox.pack_start(&layout, true, true, 0);
    layout.show_all();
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

fn percent_encode_url(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for b in url.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/'
            | b'?' | b'=' | b'&' | b':' | b'%' | b'#' | b'@' | b'+' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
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

fn main() {
    // Tidy up after a previous update, and if we were just relaunched by one,
    // wait for the old instance to release the port before starting our server.
    if let Ok(exe) = wl_update::running_binary() {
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
    if std::env::args().any(|a| a == "--after-update") {
        for _ in 0..60 {
            if std::net::TcpListener::bind(("127.0.0.1", PORT)).is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    }
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<wl_demo::ShellCommand>();
    let server = wl_demo::spawn_with_commands(PORT, Some(cmd_tx))
        .expect("component server failed to start");
    println!("WolfLite shell: component server on 127.0.0.1:{}", server.port);
    sync_start_menu(wl_demo::Settings::load().start_menu);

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
        .with_title("WolfLite")
        .with_inner_size(LogicalSize::new(1280.0, 840.0))
        .with_decorations(false) // we draw the chrome: tabs + window controls
        .with_window_icon(app_icon(false));
    #[cfg(windows)]
    let builder = {
        use tao::platform::windows::WindowBuilderExtWindows;
        builder.with_taskbar_icon(app_icon(true))
    };
    let window = builder.build(&event_loop).expect("window");

    let start_url = format!("http://127.0.0.1:{PORT}/start");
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

    let container = make_container(&window);
    // The web engine's profile (cookies, site storage) lives in WolfLite's data
    // folder, not next to the executable (which may be read-only, e.g. /usr/bin).
    let mut web_context = wry::WebContext::new(Some(wl_demo::data_dir().join("webview")));
    // Each tab's page scripts get that tab's own secret (see /api/tab-token).
    let tab1_token = ureq::get(&format!("http://127.0.0.1:{PORT}/api/tab-token?id=1"))
        .timeout(std::time::Duration::from_secs(2))
        .call()
        .ok()
        .and_then(|r| r.into_string().ok())
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v["token"].as_str().map(str::to_owned))
        .unwrap_or_default();
    let chrome = attach(
        WebViewBuilder::with_web_context(&mut web_context)
            .with_url(format!("http://127.0.0.1:{PORT}/chrome"))
            .with_initialization_script(&format!("window.WL_PORT={PORT};")),
        &window,
        &container,
    )
    .expect("chrome webview");

    // Tab 1 — seeded by the server's tab state.
    let content = attach(
        with_bridge(WebViewBuilder::with_web_context(&mut web_context), 1, event_loop.create_proxy())
        .with_url(&start_url)
        .with_initialization_script(&format!("window.WL_PORT={PORT};window.WL_TAB_ID=1;window.WL_TOKEN={};window.WL_DIM={dim0};window.WL_DIM_MEDIA={dim_media0};{}", js_str(&tab1_token), ipc_flag()))
        .with_initialization_script(include_str!("../assets/defense.js"))
        .with_initialization_script(include_str!("../assets/dim.js"))
        .with_initialization_script(include_str!("../assets/youtube.js"))
        .with_document_title_changed_handler(title_reporter(1, tab1_token.clone()))
        .with_on_page_load_handler(move |ev: wry::PageLoadEvent, url: String| {
            if matches!(ev, wry::PageLoadEvent::Finished) {
                let _ = ureq::get(&format!(
                    "http://127.0.0.1:{PORT}/api/report-load?tab_id=1&url={}",
                    percent_encode_url(&url)
                ))
                .timeout(std::time::Duration::from_secs(3))
                .call();
            }
        })
        , &window, &container)
        .expect("content webview");

    let mut tabs: HashMap<u64, TabEntry> = HashMap::new();
    tabs.insert(1, TabEntry { id: 1, webview: content });

    let mut state = ShellState {
        split_right: None,
        active: 1,
        chrome_h: CHROME_HEIGHT,
        dim: dim0,
        dim_media: dim_media0,
        container,
        proxy: event_loop.create_proxy(),
        web_context,
    };

    let initial = window.inner_size();
    apply_layout(&chrome, &tabs, &state, initial, window.scale_factor());

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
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
            _ => {}
        }
    });
}

/// Windows: add or remove the Start menu shortcut, off the UI thread (COM, disk).
fn sync_start_menu(on: bool) {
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
}

fn handle_command(
    cmd: wl_demo::ShellCommand,
    window: &tao::window::Window,
    chrome: &wry::WebView,
    tabs: &mut HashMap<u64, TabEntry>,
    state: &mut ShellState,
    control_flow: &mut ControlFlow,
) {
    match cmd {
        wl_demo::ShellCommand::NewTab { tab_id, url, token } => {
            let init = format!("window.WL_PORT={PORT};window.WL_TAB_ID={tab_id};window.WL_TOKEN={};window.WL_DIM={};window.WL_DIM_MEDIA={};{}", js_str(&token), state.dim, state.dim_media, ipc_flag());
            let webview = attach(
                with_bridge(WebViewBuilder::with_web_context(&mut state.web_context), tab_id, state.proxy.clone())
                .with_url(&url)
                .with_initialization_script(&init)
                .with_initialization_script(include_str!("../assets/defense.js"))
                .with_initialization_script(include_str!("../assets/dim.js"))
                .with_initialization_script(include_str!("../assets/youtube.js"))
                .with_document_title_changed_handler(title_reporter(tab_id, token.clone()))
                .with_on_page_load_handler(move |ev: wry::PageLoadEvent, url: String| {
                    if matches!(ev, wry::PageLoadEvent::Finished) {
                        let _ = ureq::get(&format!(
                            "http://127.0.0.1:{PORT}/api/report-load?tab_id={tab_id}&url={}",
                            percent_encode_url(&url)
                        ))
                        .timeout(std::time::Duration::from_secs(3))
                        .call();
                    }
                })
                , window, &state.container);
            let webview = match webview {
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
            // hide every other tab, show the new one — then, if split view is
            // active, the server's follow-up SplitLayout re-asserts the panes
            for e in tabs.values() {
                let _ = e.webview.set_visible(false);
            }
            let _ = webview.set_visible(true);
            tabs.insert(tab_id, TabEntry { id: tab_id, webview });
            state.active = tab_id;
            apply_layout(chrome, tabs, state, window.inner_size(), window.scale_factor());
        }

        wl_demo::ShellCommand::ActivateTab { tab_id } => {
            state.active = tab_id;
            for e in tabs.values() {
                let visible = e.id == tab_id || state.split_right == Some(e.id);
                let _ = e.webview.set_visible(visible);
            }
        }

        wl_demo::ShellCommand::CloseTab { tab_id } => {
            if let Some(entry) = tabs.remove(&tab_id) {
                let _ = entry.webview.set_visible(false);
                // dropping the WebView destroys the child view
                drop(entry.webview);
            }
            // If the split pane itself closed, the server follows up with a
            // SplitLayout{right: None}; geometry otherwise unchanged.
            apply_layout(chrome, tabs, state, window.inner_size(), window.scale_factor());
        }

        wl_demo::ShellCommand::NavigateTab { tab_id, url } => {
            if let Some(entry) = tabs.get(&tab_id) {
                let js = format!("location.href = {};", js_str(&url));
                let _ = entry.webview.evaluate_script(&js);
            }
        }

        wl_demo::ShellCommand::SplitLayout { left, right } => {
            state.split_right = right;
            state.active = left;
            for e in tabs.values() {
                let visible = Some(e.id) == right || e.id == left;
                let _ = e.webview.set_visible(visible);
            }
            apply_layout(chrome, tabs, state, window.inner_size(), window.scale_factor());
        }

        wl_demo::ShellCommand::Dim { level, media } => {
            state.dim = level;
            state.dim_media = media;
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

        wl_demo::ShellCommand::EvalScript { tab_id, js } => {
            if let Some(entry) = tabs.get(&tab_id) {
                let _ = entry.webview.evaluate_script(&js);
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
            apply_layout(chrome, tabs, state, window.inner_size(), window.scale_factor());
        }
    }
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
    let chrome_px = (state.chrome_h as f64 * scale).round() as u32;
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
}
