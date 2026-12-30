//! Linux: what wry leaves out about the page in a tab (on Windows in tab_events.rs).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::glib::translate::ToGlibPtr;
use gtk::{gio, glib, prelude::*};
use webkit2gtk::{LoadEvent, NavigationPolicyDecision, NavigationPolicyDecisionExt, NavigationType, NetworkError, PolicyDecision, PolicyDecisionExt, PolicyDecisionType, PolicyError, ResponsePolicyDecision, ResponsePolicyDecisionExt, SettingsExt, URIRequest, URIRequestExt, URIResponseExt, UserContentInjectedFrames, UserContentManagerExt, UserScript, UserScriptInjectionTime, WebView, WebViewExt, WindowPropertiesExt};
use wry::WebViewExtUnix;

use wl_demo::https_first::Why;
use wl_demo::ServerHandle;

use crate::secure_first::Attempts;
use crate::{blocking_linux, scheme_linux};

/// For HTTPS first: what is known of the way the page itself is on.
#[derive(Default)]
struct Way {
    /// It was led to this http address, which is to be tried securely first.
    led: RefCell<Option<String>>,
    /// The status of the answer.
    status: Cell<u32>,
    /// WolfLite itself ended it.
    stopped: Cell<bool>,
}

fn is_get(request: &Option<URIRequest>) -> bool {
    // (a form that is sent goes out as it is: to try again would lose or repeat it)
    request.as_ref().and_then(|r| r.http_method()).is_none_or(|m| m == "GET")
}

impl Way {
    /// The page, or a frame in it, is about to go somewhere. Has WebKit stop the page itself
    /// before http. Returns whether the page itself was led to an address that is opened as it is.
    fn goes(&self, page: &WebView, decision: &PolicyDecision, server: &ServerHandle) -> bool {
        let Some(mut action) = decision.dynamic_cast_ref::<NavigationPolicyDecision>().and_then(|d| d.navigation_action()) else { return false };
        let request = action.request();
        let url = request.as_ref().and_then(|r| r.uri()).unwrap_or_default();
        let on = is_get(&request) && server.secure_must(&url);
        if url.starts_with("http://") {
            blocking_linux::stop_http(page, on);
        }
        // (only of the page itself does WebKit give the new address already)
        let led = action.is_redirect() && page.uri().is_some_and(|u| u == url);
        if led && on {
            *self.led.borrow_mut() = Some(url.to_string());
        }
        led && !on
    }

    /// An answer for the page itself. If it came over http and shouldn't have, because a frame
    /// had switched off the filter: the address, and whether the page was led there.
    fn answer(&self, d: &ResponsePolicyDecision, server: &ServerHandle) -> Option<(String, bool)> {
        self.status.set(d.response().map_or(0, |r| r.status_code()));
        let request = d.request();
        let url = request.as_ref().and_then(|r| r.uri()).unwrap_or_default();
        if !is_get(&request) || !server.secure_must(&url) {
            return None;
        }
        self.stopped.set(true);
        Some((url.into(), self.led.take().is_some()))
    }

    /// Was it the filter that stopped the page? Then the same, for this error and address.
    fn filtered(&self, error: &glib::Error, url: &str, server: &ServerHandle) -> Option<(String, bool)> {
        if !by_filter(error) {
            return None;
        }
        // (after a redirect the error is about the address before that)
        self.led.take().map(|u| (u, true)).or_else(|| server.secure_must(url).then(|| (url.to_string(), false)))
    }
}

/// 104 is what WebKit says when a content filter blocked the page itself
/// (WebKitPolicyError; not in its public list, which is why `kind` takes it for another one).
fn by_filter(error: &glib::Error) -> bool {
    let raw: *const glib::ffi::GError = error.to_glib_none().0;
    error.is::<PolicyError>() && unsafe { (*raw).code } == 104
}

/// `open_tab` opens a new tab at the given address. `moved(url, visit)` is called when the
/// page changes its own address (`visit` as in [`crate::address_change`]).
/// `allowed(url)`: may the page go there?
pub fn install(webview: &wry::WebView, secure: Rc<Attempts>, open_tab: impl Fn(String) + Clone + 'static, moved: impl Fn(&str, bool) + 'static, allowed: impl Fn(String) -> bool + 'static) {
    let page = webview.webview();
    let guard = secure.guard.clone();
    // (Else WebKit itself stops a window nobody clicked for, without a word. `create` below does.)
    if let Some(s) = WebViewExt::settings(&page) {
        s.set_javascript_can_open_windows_automatically(true);
    }
    // clicks.js, in frames too: a sign-in button is often in one. (wry's own way of adding a
    // script leaves them out here.)
    if let Some(m) = page.user_content_manager() {
        m.add_script(&UserScript::new(&guard.script(), UserContentInjectedFrames::AllFrames, UserScriptInjectionTime::Start, &[], &[]));
    }
    // Ctrl+click and the middle button open a link in a new tab.
    let open = open_tab.clone();
    // Where the page, or a frame in it, was about to go (it isn't said which of them), and
    // whether that is back, forward or again.
    let next = Rc::new(RefCell::new(Vec::<(Instant, String, bool)>::new()));
    // The address of the page that is there.
    let shown = Rc::new(RefCell::new(String::new()));
    let way = Rc::new(Way::default());
    let (said, now, g, w, s) = (next.clone(), shown.clone(), guard.clone(), way.clone(), secure.clone());
    page.connect_decide_policy(move |page, decision, kind| {
        // An answer came. Here it is known whether it is for the page itself.
        if let Some(d) = decision.dynamic_cast_ref::<ResponsePolicyDecision>().filter(|d| d.is_main_frame_main_resource()) {
            let to = d.request().and_then(|r| r.uri()).unwrap_or_default();
            // (a website's address may lead on to anywhere)
            let not_there = scheme_linux::is_scheme(&to) && !scheme_linux::may_go(page, &to, false);
            if !not_there && g.may_leave(&now.borrow(), &to, 0, true, false) {
                s.answered(false);
                let Some((to, led)) = w.answer(d, &s.server) else { return false };
                decision.ignore();
                s.stopped_at(&to, led);
                return true;
            }
            decision.ignore();
            return true;
        }
        let action = decision.dynamic_cast_ref::<NavigationPolicyDecision>().filter(|_| kind == PolicyDecisionType::NavigationAction).and_then(|d| d.navigation_action());
        let (Some(action), true) = (action, kind == PolicyDecisionType::NavigationAction) else { return false };
        let url = action.request().and_then(|r| r.uri()).unwrap_or_default().to_string();
        let again = matches!(action.navigation_type(), NavigationType::BackForward | NavigationType::Reload);
        let aside = action.mouse_button() == 2 || action.modifiers() & gtk::gdk::ModifierType::CONTROL_MASK.bits() != 0;
        if action.navigation_type() == NavigationType::LinkClicked && aside && (url.starts_with("http") || scheme_linux::shows_own(page) && wl_demo::own::path(&url).is_some()) {
            open(url);
        } else if scheme_linux::is_scheme(&url) && !scheme_linux::may_go(page, &url, again) {
            // (refused below)
        } else if allowed(url.clone()) {
            if w.goes(page, decision, &s.server) {
                s.answered(true);
            }
            let mut said = said.borrow_mut();
            said.retain(|(t, ..)| t.elapsed() < Duration::from_secs(1));
            said.push((Instant::now(), url, again));
            return false;
        }
        decision.ignore();
        true
    });
    // Going to an ad without being asked is stopped here. (Not above, where a frame that goes
    // to one can't be told from the page itself.) By now the ad's site may have been asked for
    // the page, but nothing of it is shown or run.
    let (g, w, s, now) = (guard.clone(), way.clone(), secure.clone(), shown.clone());
    page.connect_load_changed(move |page, event| {
        let to = page.uri().unwrap_or_default().to_string();
        match event {
            LoadEvent::Started => {
                let (from, mut asked) = (shown.borrow().clone(), next.take());
                asked.retain(|(t, ..)| t.elapsed() < Duration::from_secs(1));
                w.led.take();
                w.status.set(0);
                w.stopped.set(false);
                s.began(&asked.iter().map(|(_, url, _)| url.as_str()).collect::<Vec<_>>());
                let again = asked.iter().any(|(.., again)| *again);
                // (For the first page of a tab, the address is there.) If the page itself goes
                // somewhere, WebKit still gives the one it had: what was said above counts. If a
                // frame did at the same time, the way begins without an address, and what
                // comes of it is looked at when the answer is there.
                let to = match &asked[..] {
                    _ if from.is_empty() => to,
                    [(_, only, _)] => only.clone(),
                    _ => from.clone(),
                };
                if !g.may_leave(&from, &to, 0, false, again) {
                    w.stopped.set(true);
                    page.stop_loading();
                }
            }
            LoadEvent::Redirected => {
                if !g.may_leave(&shown.borrow(), &to, 0, true, false) {
                    page.stop_loading();
                }
            }
            LoadEvent::Committed => {
                s.server.secure_arrived(s.tab_id, &to);
                *shown.borrow_mut() = to;
            }
            _ => {}
        }
    });
    // (A site that asks for a password has answered. The time must not run out while you type.)
    let s = secure.clone();
    page.connect_authenticate(move |_, _| {
        s.answered(false);
        false
    });
    let s = secure.clone();
    page.connect_load_failed_with_tls_errors(move |_, _, _, _| s.failed(Why::Certificate));
    let (g, w, s) = (guard.clone(), way, secure.clone());
    // (`true`: WebKit shows no error page)
    page.connect_load_failed(move |_, _, url, error| {
        if w.stopped.get() {
            s.over();
            return by_filter(error);
        }
        if by_filter(error) {
            let Some((to, led)) = w.filtered(error, url, &s.server) else { return false };
            if led && !g.may_leave(&now.borrow(), &to, 0, true, false) {
                s.over();
            } else {
                s.stopped_at(&to, led);
            }
            return true;
        }
        let interrupted = error.matches(PolicyError::FrameLoadInterruptedByPolicyChange);
        // You stopped it, it is a download, there is no such name, or you are offline: then
        // WebKit's own message is the truth. (A company's proxy that refuses answers with an
        // error and then interrupts, too.)
        let no_fault = error.matches(NetworkError::Cancelled)
            || interrupted && w.status.get() < 400
            || error.kind::<gio::ResolverError>().is_some()
            || error.matches(gio::IOErrorEnum::HostNotFound)
            || error.matches(gio::IOErrorEnum::NetworkUnreachable);
        if no_fault {
            s.over();
            return false;
        }
        s.failed(Why::Refused)
    });
    let last = RefCell::new(String::new());
    page.connect_uri_notify(move |page| {
        let now = page.uri().unwrap_or_default().to_string();
        let before = last.replace(now.clone());
        // (a new page that loads is reported by the page-load handler)
        if let (false, Some(visit)) = (page.is_loading(), crate::address_change(&before, &now)) {
            moved(&now, visit);
        }
    });
    // A window nobody clicked for isn't opened, and a link's new window is a tab.
    page.connect_create(move |page, action| {
        let url = action.request().and_then(|r| r.uri()).unwrap_or_default().to_string();
        let (from, clicked, link) = (page.uri().unwrap_or_default(), action.is_user_gesture() && (action.mouse_button() != 0 || !guard.only_ours()), action.navigation_type() == NavigationType::LinkClicked);
        // No website opens one of WolfLite's own pages. (WebKit doesn't let it get this far.)
        if scheme_linux::is_scheme(&url) && !scheme_linux::shows_own(page) {
            return None;
        }
        // (whether a script's window is a small one isn't known yet)
        let link = link || is_get(&action.request()) && secure.server.secure_must(&url); // (as a tab, it is tried securely)
        if link || guard.never(&from, &url, clicked) {
            if guard.may_open(&from, &url, clicked, !link) {
                open_tab(url);
            }
            return None;
        }
        Some(script_window(page, url, &secure, open_tab.clone()).upcast())
    });
}

/// One that a script opens: with a size it is a small window of its own, such as those for
/// signing in, which talk to the page they came from. Without, it is a tab as well.
fn script_window(from: &WebView, url: String, secure: &Attempts, open_tab: impl Fn(String) + Clone + 'static) -> WebView {
    let guard = secure.guard.clone();
    let opener = from.uri().unwrap_or_default();
    let page = WebView::with_related_view(from);
    let same = from.toplevel().and_then(|w| w.downcast::<gtk::Window>().ok()).map(|w| w.size());
    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.add(&page);
    // If it wants to go to an http address that is to be tried securely first, that is done in a
    // tab, and the window closes. (It has the filters of the tab it came from.)
    let instead = {
        let (guard, opener, open_tab, window) = (guard.clone(), opener.clone(), open_tab.clone(), window.clone());
        Rc::new(move |to: String| {
            if guard.may_open(&opener, &to, true, true) { // (the window it had was allowed)
                open_tab(to);
            }
            let window = window.clone();
            glib::idle_add_local_once(move || unsafe { window.destroy() }); // (not while WebKit is at it)
        })
    };
    let way = Rc::new(Way::default());
    let (w, server, i) = (way.clone(), secure.server.clone(), instead.clone());
    page.connect_decide_policy(move |page, decision, kind| {
        if let Some(d) = decision.dynamic_cast_ref::<ResponsePolicyDecision>().filter(|d| d.is_main_frame_main_resource()) {
            let Some((to, _)) = w.answer(d, &server) else { return false };
            decision.ignore();
            i(to);
            return true;
        }
        if kind == PolicyDecisionType::NavigationAction {
            w.goes(page, decision, &server);
        }
        false
    });
    let server = secure.server.clone();
    page.connect_load_failed(move |_, _, url, error| {
        let Some((to, _)) = way.filtered(error, url, &server) else { return false };
        instead(to);
        true
    });
    let w = window.clone();
    page.connect_ready_to_show(move |page| {
        // (without a size of its own, WebKit says that of the window it comes from; whether it
        // is to have a toolbar and so on is not to be relied on)
        match page.window_properties().map(|p| p.geometry()).filter(|g| Some((g.width(), g.height())) != same) {
            Some(g) => {
                guard.may_open(&opener, &url, true, true); // (it may: `never` said so)
                w.set_default_size(g.width().max(200), g.height().max(200));
                w.show_all();
            }
            None => {
                let now = page.uri().map(|u| u.to_string()).filter(|u| u.starts_with("http"));
                let to = now.unwrap_or_else(|| url.clone());
                if guard.may_open(&opener, &to, true, false) {
                    open_tab(to);
                }
                w.close();
            }
        }
    });
    let w = window.clone();
    page.connect_title_notify(move |page| w.set_title(&page.title().unwrap_or_default()));
    page.connect_close(move |_| window.close());
    page
}
