//! WolfLite windowed shell.
//!
//! A native browser-style window: chrome bar (back/reload/start + address
//! box) over a content view, both webviews talking to the local component
//! server. Real behavior from the real components:
//! - start page = unified local search (wl-search), fed live by history
//! - in-page defense: engine-computed cosmetic selectors + fetch/XHR/element
//!   source filtering (app layer — network-layer blocking is etp_engine's
//!   job in the Firefox-based product)
//! - SponsorBlock segment skipping on YouTube (wl-sponsorblock)
//!
//! Honest framing: the embedded engine here is the OS WebView2 (Chromium)
//! as the demo vehicle; the WolfLite product is the Firefox-based build.

use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::window::WindowBuilder;
use wry::WebViewBuilder;

const PORT: u16 = 8090;
const BAR_HEIGHT: u32 = 48;

fn percent_encode_url(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for b in url.bytes() {
        match b {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'.'
            | b'_'
            | b'~'
            | b'/'
            | b'?'
            | b'='
            | b'&'
            | b':'
            | b'%'
            | b'#'
            | b'@'
            | b'+' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn main() {
    let server = wl_demo::spawn(PORT).expect("component server failed to start");
    println!(
        "WolfLite shell: component server on 127.0.0.1:{}",
        server.port
    );

    let chrome_init = format!("window.WL_PORT={PORT};");
    let defense = format!(
        "window.WL_PORT={PORT};\n{}",
        include_str!("../assets/defense.js")
    );

    let event_loop = EventLoop::new();
    let window = WindowBuilder::new()
        .with_title("WolfLite shell — component demo")
        .with_inner_size(LogicalSize::new(1280.0, 840.0))
        .build(&event_loop)
        .expect("window");

    let chrome = WebViewBuilder::new()
        .with_url(format!("http://127.0.0.1:{PORT}/chrome"))
        .with_initialization_script(&chrome_init)
        .build_as_child(&window)
        .expect("chrome webview");

    let content = WebViewBuilder::new()
        .with_url(format!("http://127.0.0.1:{PORT}/start"))
        .with_initialization_script(&defense)
        .with_on_page_load_handler(move |ev: wry::PageLoadEvent, url: String| {
            if matches!(ev, wry::PageLoadEvent::Finished) {
                std::thread::spawn(move || {
                    let _ = ureq::get(&format!(
                        "http://127.0.0.1:{PORT}/api/report-load?url={}",
                        percent_encode_url(&url)
                    ))
                    .timeout(std::time::Duration::from_secs(3))
                    .call();
                });
            }
        })
        .build_as_child(&window)
        .expect("content webview");

    fn layout(chrome: &wry::WebView, content: &wry::WebView, size: tao::dpi::PhysicalSize<u32>) {
        let _ = chrome.set_bounds(wry::Rect {
            position: wry::dpi::Position::Physical(tao::dpi::PhysicalPosition::new(0, 0)),
            size: wry::dpi::Size::Physical(tao::dpi::PhysicalSize::new(size.width, BAR_HEIGHT)),
        });
        let _ = content.set_bounds(wry::Rect {
            position: wry::dpi::Position::Physical(tao::dpi::PhysicalPosition::new(
                0,
                BAR_HEIGHT as i32,
            )),
            size: wry::dpi::Size::Physical(tao::dpi::PhysicalSize::new(
                size.width,
                size.height.saturating_sub(BAR_HEIGHT),
            )),
        });
    }

    let initial = window.inner_size();
    layout(&chrome, &content, initial);

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        if let Event::WindowEvent { event, .. } = event {
            match event {
                WindowEvent::CloseRequested => *control_flow = ControlFlow::Exit,
                WindowEvent::Resized(size) => layout(&chrome, &content, size),
                _ => {}
            }
        }
    });
}
