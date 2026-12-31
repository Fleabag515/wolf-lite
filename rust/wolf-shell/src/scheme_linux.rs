//! Linux: WolfLite's own pages, and what they ask for, are answered here, in this process,
//! under `wolf://localhost` (see wl_demo::own). There is no port that could be reached.
//!
//! The web engine is told that the scheme is `display-isolated`: only a page from there may
//! link to it, show it in a frame or load something of it. What is checked here doesn't rely
//! on that: a tab goes to one of these pages only from another one, or because WolfLite sends
//! it there ([`may_go`]), and only a tab or toolbar that shows one gets anything done.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use gtk::prelude::*;
use gtk::{gio, glib};
use webkit2gtk::{LoadEvent, SecurityManagerExt, URISchemeRequest, URISchemeRequestExt, URISchemeResponse, URISchemeResponseExt, WebContextExt, WebView, WebViewExt};
use wl_demo::{own, Request, Response, ServerHandle};
use wry::WebViewExtUnix;

/// A tab or toolbar.
struct View {
    /// The address of the page that is there.
    shows: String,
    /// It is on the way to this one of WolfLite's own pages, and may be.
    sent_to: Option<url::Url>,
}

thread_local! {
    /// By the name of the webview. (A window that a website opened isn't in here: see
    /// `script_window` in tab_events_linux.rs.)
    static VIEWS: RefCell<HashMap<usize, View>> = RefCell::default();
    /// Requests that are being answered. (They have to stay on this thread.)
    static ASKED: RefCell<HashMap<u64, URISchemeRequest>> = RefCell::default();
    static REGISTERED: Cell<bool> = const { Cell::new(false) };
}

fn name_of(page: &WebView) -> usize {
    page.as_ptr() as usize
}

/// For every tab and toolbar, before it loads anything from the scheme. `first`: the address it
/// is opened with.
pub fn install(webview: &wry::WebView, first: &str, server: &ServerHandle) {
    let page = webview.webview();
    VIEWS.with(|v| v.borrow_mut().insert(name_of(&page), View { shows: String::new(), sent_to: own::path(first).and_then(|_| parsed(first)) }));
    page.connect_load_changed(|page, event| {
        if event == LoadEvent::Committed {
            let shows = page.uri().unwrap_or_default().to_string();
            VIEWS.with(|v| v.borrow_mut().insert(name_of(page), View { shows, sent_to: None }));
        }
    });
    page.connect_destroy(|page| drop(VIEWS.with(|v| v.borrow_mut().remove(&name_of(page)))));
    // All of them share a context, and WebKit takes a scheme only once for that.
    if REGISTERED.replace(true) {
        return;
    }
    let context = WebViewExt::context(&page).expect("a webview has a context");
    if let Some(m) = context.security_manager() {
        m.register_uri_scheme_as_secure(own::SCHEME);
        m.register_uri_scheme_as_display_isolated(own::SCHEME);
    }
    let server = server.clone();
    context.register_uri_scheme(own::SCHEME, move |request| answer(request, &server));
}

/// Is this address one of the scheme, whether there is such a page or not?
pub fn is_scheme(url: &str) -> bool {
    url.split_once(':').is_some_and(|(s, _)| s.eq_ignore_ascii_case(own::SCHEME))
}

/// The engine writes some characters of an address in another way than it was given them ("a b"
/// becomes "a%20b"), so two of them are only compared after this.
fn parsed(url: &str) -> Option<url::Url> {
    url::Url::parse(url).ok()
}

/// Does it show one of WolfLite's own pages?
pub fn shows_own(page: &WebView) -> bool {
    VIEWS.with(|v| v.borrow().get(&name_of(page)).is_some_and(|v| own::path(&v.shows).is_some()))
}

/// Shows one of WolfLite's own pages in a tab.
pub fn send_to(webview: &wry::WebView, url: &str) {
    VIEWS.with(|v| {
        if let Some(v) = v.borrow_mut().get_mut(&name_of(&webview.webview())) {
            v.sent_to = parsed(url);
        }
    });
    let _ = webview.load_url(url);
}

/// The page, or a frame in it, is about to go to an address of the scheme. May it? `again`: you
/// went back or forward, or reloaded.
pub fn may_go(page: &WebView, url: &str, again: bool) -> bool {
    VIEWS.with(|v| {
        let mut v = v.borrow_mut();
        let Some(v) = v.get_mut(&name_of(page)).filter(|_| own::path(url).is_some()) else { return false };
        let to = parsed(url);
        let may = own::path(&v.shows).is_some() || again || to.is_some() && v.sent_to == to;
        if may {
            v.sent_to = to; // (it is asked once more when the answer is there)
        }
        may
    })
}

fn answer(request: &URISchemeRequest, server: &ServerHandle) {
    let known = request.web_view().is_some_and(|w| VIEWS.with(|v| v.borrow().contains_key(&name_of(&w))));
    let url = request.uri().unwrap_or_default().to_string();
    // (Unlike over a connection, the address comes with what is after its '#'.)
    let path = url.strip_prefix(own::BASE).and_then(|p| p.split('#').next()).filter(|p| p.starts_with('/'));
    let (Some(path), true) = (path, known) else {
        request.finish_error(&mut glib::Error::new(gio::IOErrorEnum::PermissionDenied, "only for WolfLite"));
        return;
    };
    let key = request.http_headers().and_then(|h| h.one(own::KEY_HEADER));
    let own = request.web_view().is_some_and(|w| shows_own(&w));
    let asked = Request::from_scheme(path, own, key.as_deref(), body(request));

    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    ASKED.with(|a| a.borrow_mut().insert(n, request.clone()));
    server.answer_later(asked, move |r| {
        // (what is to happen after the answer does so when `r` is dropped)
        glib::MainContext::default().invoke(move || {
            if let Some(request) = ASKED.with(|a| a.borrow_mut().remove(&n)) {
                finish(&request, &r);
            }
        });
    });
}

fn body(request: &URISchemeRequest) -> String {
    let mut body = Vec::new();
    if let Some(stream) = request.http_body() {
        let mut part = [0u8; 16 * 1024];
        while let Ok(n @ 1..) = stream.read(&mut part[..], gio::Cancellable::NONE) {
            body.extend_from_slice(&part[..n]);
            if body.len() > 1024 * 1024 {
                break; // (that much is refused)
            }
        }
    }
    String::from_utf8_lossy(&body).into_owned()
}

fn finish(request: &URISchemeRequest, r: &Response) {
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
    request.finish_with_response(&answer);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_the_same_however_the_engine_writes_it() {
        let same = |a: &str, b: &str| parsed(a).is_some() && parsed(a) == parsed(b);
        for (given, written) in [
            ("wolf://localhost/start?q=a b", "wolf://localhost/start?q=a%20b"),
            ("wolf://localhost/start?q=w\u{f6}lfe", "wolf://localhost/start?q=w%C3%B6lfe"),
            ("wolf://localhost/start?q=\"x\"", "wolf://localhost/start?q=%22x%22"),
            ("wolf://localhost/settings#a", "wolf://localhost/settings#a"),
        ] {
            assert!(same(given, written), "{given}");
        }
        for other in ["wolf://localhost/start?q=a", "wolf://localhost/start?q=a%20b&c", "wolf://localhost/settings?q=a%20b", "wolf://localhost/start", "wolf://localhost.evil.test/start?q=a%20b"] {
            assert!(!same("wolf://localhost/start?q=a b", other), "{other}");
        }
    }
}
