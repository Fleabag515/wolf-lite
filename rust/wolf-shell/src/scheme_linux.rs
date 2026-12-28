//! EXPERIMENT (no-port stage 4, not for merging): WolfLite's own pages from wolf://localhost,
//! answered in this process. Only with WOLFLITE_SCHEME (see wl_demo::scheme_mode).
//!
//! For trying things out:
//!   WOLFLITE_SCHEME_REG   what WebKit is told about the scheme, e.g. "secure,isolated"
//!   WOLFLITE_SCHEME_GATE  "off" answers everything (to see what gets here at all);
//!                         "key" / "own" checks only that half
//!   WOLFLITE_SCHEME_LOG   a file that gets a line of JSON for every request

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::Write;
use std::time::Instant;

use gtk::prelude::*;
use gtk::{gio, glib};
use webkit2gtk::{LoadEvent, SecurityManagerExt, URISchemeRequest, URISchemeRequestExt, URISchemeResponse, URISchemeResponseExt, WebContext, WebContextExt, WebView, WebViewExt};
use wl_demo::{scheme_mode, Request, Response, ServerHandle, KEY_HEADER, SCHEME};
use wry::{WebViewBuilder, WebViewExtUnix};

thread_local! {
    /// The page that is there in each webview of WolfLite's. A window that a website opened
    /// (tab_events_linux.rs) isn't in here, and so is never taken for one of them.
    static SHOWN: RefCell<HashMap<usize, String>> = RefCell::default();
    static REGISTERED: Cell<bool> = const { Cell::new(false) };
}

pub fn by_hand() -> bool {
    scheme_mode() == Some("direct")
}

fn name_of(page: &WebView) -> usize {
    page.as_ptr() as usize // (what wry names it, too)
}

/// For every webview, before it loads anything from the scheme.
pub fn install(webview: &wry::WebView, server: &ServerHandle) {
    if scheme_mode().is_none() {
        return;
    }
    let page = webview.webview();
    SHOWN.with(|s| s.borrow_mut().insert(name_of(&page), String::new()));
    page.connect_load_changed(|page, event| {
        if event == LoadEvent::Committed {
            SHOWN.with(|s| s.borrow_mut().insert(name_of(page), page.uri().unwrap_or_default().to_string()));
        }
    });
    page.connect_destroy(|page| drop(SHOWN.with(|s| s.borrow_mut().remove(&name_of(page)))));
    // All webviews share the context, which takes a scheme only once.
    if REGISTERED.replace(true) {
        return;
    }
    let context = WebViewExt::context(&page).expect("a webview without a context");
    say_what_it_is(&context);
    if by_hand() {
        let server = server.clone();
        context.register_uri_scheme(SCHEME, move |request| {
            let headers = request.http_headers();
            let mut all = Vec::new();
            if let Some(h) = &headers {
                h.foreach(|k, v| all.push((k.to_ascii_lowercase(), v.to_string())));
            }
            let mut body = Vec::new();
            if let Some(stream) = request.http_body() {
                let mut part = [0u8; 16 * 1024];
                while let Ok(n @ 1..) = stream.read(&mut part[..], gio::Cancellable::NONE) {
                    body.extend_from_slice(&part[..n]);
                    if body.len() > 1024 * 1024 {
                        break; // (the gate says no to that much)
                    }
                }
            }
            let from = request.web_view();
            let asked = Asked {
                view: from.as_ref().map(name_of),
                uri: request.uri().unwrap_or_default().to_string(),
                method: request.http_method().unwrap_or_default().to_string(),
                headers: all,
                body,
                now: from.and_then(|w| w.uri()).unwrap_or_default().to_string(),
            };
            let request = OnMain(request.clone());
            answer(&server, asked, move |r| {
                // (what comes after the answer happens when `r` is dropped)
                glib::MainContext::default().invoke(move || request.finish(r));
            });
        });
    }
}

fn say_what_it_is(context: &WebContext) {
    let Some(m) = context.security_manager() else { return };
    let what = std::env::var("WOLFLITE_SCHEME_REG").unwrap_or_else(|_| "secure,isolated".into());
    for w in what.split(',') {
        match w {
            "secure" => m.register_uri_scheme_as_secure(SCHEME),
            "isolated" => m.register_uri_scheme_as_display_isolated(SCHEME),
            "local" => m.register_uri_scheme_as_local(SCHEME),
            "cors" => m.register_uri_scheme_as_cors_enabled(SCHEME),
            "noaccess" => m.register_uri_scheme_as_no_access(SCHEME),
            _ => {}
        }
    }
}

struct Asked {
    view: Option<usize>,
    uri: String,
    method: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    /// The address WebKit gives for the webview now.
    now: String,
}

fn answer(server: &ServerHandle, a: Asked, reply: impl FnOnce(Response) + Send + 'static) {
    let at = Instant::now();
    // What follows the host. (Unlike over the port, an address comes with what is after its '#'.)
    let path = a.uri.split('#').next().unwrap_or("").split_once("://").and_then(|(_, r)| r.find('/').map(|i| r[i..].to_string())).unwrap_or_else(|| "/".into());
    let shown = a.view.and_then(|v| SHOWN.with(|s| s.borrow().get(&v).cloned()));
    let own = shown.as_deref().is_some_and(|u| wl_demo::scheme_page(u).is_some());
    let key = a.headers.iter().find(|(k, _)| k == KEY_HEADER).map(|(_, v)| v.as_str());
    let gate = std::env::var("WOLFLITE_SCHEME_GATE").unwrap_or_default();
    let (own, key) = match gate.as_str() {
        "off" => (true, Some(wl_demo::page_key())),
        "key" => (true, key),
        "own" => (own, Some(wl_demo::page_key())),
        _ => (own, key),
    };
    let req = Request::from_scheme(path, own, key, String::from_utf8_lossy(&a.body).into_owned());
    let line = std::env::var_os("WOLFLITE_SCHEME_LOG").map(|file| {
        let headers: serde_json::Map<_, _> = a.headers.iter().map(|(k, v)| (k.clone(), if k == KEY_HEADER { "(sent)".into() } else { v.clone().into() })).collect();
        let body = String::from_utf8_lossy(&a.body).chars().take(80).collect::<String>();
        (file, serde_json::json!({ "view": a.view, "shown": shown, "now": a.now, "method": a.method, "uri": a.uri, "headers": headers, "body_len": a.body.len(), "body": body }))
    });
    let done = move |r: Response| {
        if let Some((file, mut line)) = line {
            line["status"] = r.status.into();
            line["ms"] = (at.elapsed().as_micros() as f64 / 1000.0).into();
            if let Ok(mut f) = std::fs::OpenOptions::new().append(true).create(true).open(file) {
                let _ = f.write_all(format!("{line}\n").as_bytes());
            }
        }
        reply(r);
    };
    server.answer_later(req, done);
}

/// WebKit's objects stay on the main thread; this only travels through another one.
struct OnMain(URISchemeRequest);
unsafe impl Send for OnMain {}
impl OnMain {
    fn finish(self, r: Response) {
        let answer = URISchemeResponse::new(&gio::MemoryInputStream::from_bytes(&glib::Bytes::from(&r.body)), r.body.len() as i64);
        answer.set_status(r.status as u32, None);
        let headers = soup::MessageHeaders::new(soup::MessageHeadersType::Response);
        for (name, value) in &r.headers {
            headers.append(name, value);
            if *name == "Content-Type" {
                answer.set_content_type(value);
            }
        }
        answer.set_http_headers(headers);
        self.0.finish_with_response(&answer);
    }
}

/// The same by way of wry, which wants it with every webview.
pub fn the_wry_way<'a>(builder: WebViewBuilder<'a>, server: &ServerHandle) -> WebViewBuilder<'a> {
    if scheme_mode() != Some("wry") {
        return builder;
    }
    let server = server.clone();
    builder.with_asynchronous_custom_protocol(SCHEME.into(), move |id, request, responder| {
        let asked = Asked {
            view: id.parse().ok(),
            uri: request.uri().to_string(),
            method: request.method().to_string(),
            headers: request.headers().iter().map(|(k, v)| (k.to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned())).collect(),
            body: request.body().clone(),
            now: String::new(), // (wry doesn't say)
        };
        answer(&server, asked, move |r| {
            let mut b = wry::http::Response::builder().status(r.status);
            for (k, v) in &r.headers {
                b = b.header(*k, *v);
            }
            responder.respond(b.body(r.body.clone()).expect("an answer"));
        });
    })
}
