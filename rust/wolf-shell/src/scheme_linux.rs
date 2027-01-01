//! Linux: WolfLite's own pages, and what they ask for, are answered here, in this process,
//! under `wolf://localhost` (see wl_demo::own). There is no port that could be reached.
//!
//! The web engine is told that the scheme is `display-isolated`: only a page from there may
//! link to it, show it in a frame or load something of it. What is checked here doesn't rely
//! on that: a tab goes to one of these pages only from another one, or because WolfLite sends
//! it there ([`may_go`]), and only a tab or toolbar that shows one gets anything done.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gio, glib};
use glib::translate::IntoGlib;
use webkit2gtk::{SecurityManagerExt, URISchemeRequest, URISchemeRequestExt, URISchemeResponse, URISchemeResponseExt, WebContextExt, WebView, WebViewExt};
use wl_demo::{own, Request, Response, ServerHandle};
use wry::WebViewExtUnix;

use crate::shown_linux::{self, News, Shown};

/// A tab or toolbar.
struct View {
    /// The address of the page that is there.
    shows: Shown,
    /// It is on the way to this one of WolfLite's own pages, and may be.
    sent_to: Option<url::Url>,
    /// WolfLite sent it here last, and the page's process, which may be busy, hasn't got to that
    /// yet. What it says until then is about the way it was on before.
    waits: Option<(u64, String)>,
    /// That way has ended. WebKit then takes the new one for ended too, until it sets out.
    ended: bool,
    /// Another number each time it is sent somewhere, and each time it sets out.
    step: u64,
    news: Rc<dyn Fn(News)>,
}

/// How long it takes until a webview sets out for where it was sent, unless its page is busy.
const SETS_OUT: Duration = Duration::from_secs(3);

thread_local! {
    /// By the name of the webview. (A window that a website opened isn't in here: see
    /// `script_window` in tab_events_linux.rs.)
    static VIEWS: RefCell<HashMap<usize, View>> = RefCell::default();
    /// Requests that are being answered. (They have to stay on this thread.)
    static ASKED: RefCell<HashMap<u64, URISchemeRequest>> = RefCell::default();
    static REGISTERED: Cell<bool> = const { Cell::new(false) };
    static STEPS: Cell<u64> = const { Cell::new(0) };
}

fn name_of(page: &WebView) -> usize {
    page.as_ptr() as usize
}

/// For every tab and toolbar, before it loads anything from the scheme. `first`: the address it
/// is opened with. `shows` is kept at the address of the page that is there, and `news` hears of
/// what happens to it.
pub fn install(webview: &wry::WebView, first: &str, server: &ServerHandle, shows: Shown, news: impl Fn(News) + 'static) {
    let page = webview.webview();
    let news: Rc<dyn Fn(News)> = Rc::new(news);
    let view = View { shows: shows.clone(), sent_to: own::path(first).and_then(|_| parsed(first)), waits: None, ended: false, step: 0, news: news.clone() };
    VIEWS.with(|v| v.borrow_mut().insert(name_of(&page), view));
    let name = name_of(&page);
    shown_linux::follow(&page, shows, move |what| {
        let (counts, still_to) = with(name, |v| {
            if let News::Page(now) | News::Moved { now, .. } = what {
                v.waits.take_if(|(_, to)| to == now); // (it is there already)
            }
            match what {
                News::SetsOut => {
                    v.step = next_step();
                    v.ended = false;
                    (true, None)
                }
                News::Settled if v.waits.is_some() || v.ended => {
                    v.ended = true;
                    (false, None)
                }
                // It got where it was sent to, or it won't: a website that stayed may not go there now.
                News::Page(_) | News::Settled if v.waits.is_none() => {
                    v.sent_to = None;
                    v.ended = false;
                    (true, None)
                }
                News::Page(_) | News::Moved { .. } => (true, v.waits.as_ref().map(|(_, to)| to.clone())),
                _ => (true, None),
            }
        }).unwrap_or((true, None));
        if counts {
            news(what);
        }
        if let Some(to) = still_to {
            news(News::StillTo(&to));
        }
    });
    // (Where it was sent went with the process.)
    page.connect_web_process_terminated(move |_, _| give_up(name));
    page.connect_destroy(|page| {
        VIEWS.with(|v| v.borrow_mut().remove(&name_of(page)));
        let_go(page);
    });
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

fn with<R>(name: usize, f: impl FnOnce(&mut View) -> R) -> Option<R> {
    VIEWS.with(|v| v.borrow_mut().get_mut(&name).map(f))
}

fn next_step() -> u64 {
    STEPS.with(|s| s.replace(s.get() + 1)) + 1
}

/// It won't get to where it was sent.
fn give_up(name: usize) {
    let news = with(name, |v| {
        (v.sent_to, v.waits, v.ended) = (None, None, false);
        v.news.clone()
    });
    if let Some(news) = news {
        news(News::Settled);
    }
}

/// Has the page's process answer something that does nothing in the page. It does so in turn:
/// by then it has got to all it was told before.
fn once_there(page: &WebView, then: impl FnOnce(&WebView) + 'static) {
    let p = page.downgrade();
    page.can_execute_editing_command("Copy", gio::Cancellable::NONE, move |_| if let Some(page) = p.upgrade() { then(&page) });
}

/// A webview that is closed is to be freed. What wry does with the messages of its page holds on
/// to the webview, and is itself held by it: each closed tab would stay in memory for good, with
/// a file open. (No message can come any more.)
fn let_go(page: &WebView) {
    use glib::gobject_ffi::{g_signal_handler_disconnect, g_signal_handler_find, g_signal_lookup, G_SIGNAL_MATCH_ID};
    use std::ptr::null_mut;
    let Some(manager) = page.user_content_manager() else { return };
    let from = manager.as_ptr().cast();
    unsafe {
        let signal = g_signal_lookup(c"script-message-received".as_ptr(), manager.type_().into_glib());
        // (One by one: the older GLib of Ubuntu 22.04 disconnects none if only the signal is given.)
        loop {
            match g_signal_handler_find(from, G_SIGNAL_MATCH_ID, signal, 0, null_mut(), null_mut(), null_mut()) {
                0 => break,
                handler => g_signal_handler_disconnect(from, handler),
            }
        }
    }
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
    VIEWS.with(|v| v.borrow().get(&name_of(page)).is_some_and(|v| own::path(&v.shows.borrow()).is_some()))
}

/// The address of the page that is there.
pub fn shown(page: &WebView) -> String {
    VIEWS.with(|v| v.borrow().get(&name_of(page)).map(|v| v.shows.borrow().clone())).unwrap_or_default()
}

/// Sends a tab to an address, which may be one of WolfLite's own pages.
pub fn send_to(webview: &wry::WebView, url: &str) -> wry::Result<()> {
    let page = webview.webview();
    let (name, step) = (name_of(&page), next_step());
    with(name, |v| v.sent_to = own::path(url).and_then(|_| parsed(url)));
    webview.load_url(url)?;
    let Some(to) = page.uri().filter(|_| page.is_loading()) else { return Ok(()) };
    with(name, |v| v.waits = Some((step, to.into())));
    once_there(&page, move |page| {
        if with(name, |v| v.waits.take_if(|(s, _)| *s == step).map(|_| v.step = step)).flatten().is_none() {
            return; // (it was sent elsewhere since)
        }
        // The way before is over: what comes now is about this one. But if the page stops it at
        // once, WebKit says nothing, and goes on calling it loading. (Or the page is only busy.)
        let still = move || with(name, |v| v.step == step) == Some(true);
        let page = page.downgrade();
        glib::timeout_add_local_once(SETS_OUT, move || {
            if let Some(page) = page.upgrade().filter(|_| still()) {
                once_there(&page, move |_| if still() { give_up(name) });
            }
        });
    });
    Ok(())
}

/// The page, or a frame in it, is about to go to an address of the scheme. May it? `again`: you
/// went back or forward, or reloaded.
pub fn may_go(page: &WebView, url: &str, again: bool) -> bool {
    VIEWS.with(|v| {
        let mut v = v.borrow_mut();
        let Some(v) = v.get_mut(&name_of(page)).filter(|_| own::path(url).is_some()) else { return false };
        let to = parsed(url);
        let may = own::path(&v.shows.borrow()).is_some() || again || to.is_some() && v.sent_to == to;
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
