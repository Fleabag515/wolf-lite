//! Linux: what wry leaves out about the page in a tab (on Windows in tab_events.rs).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::{gio, glib, prelude::*};
use webkit2gtk::{LoadEvent, NavigationAction, NavigationPolicyDecision, NavigationPolicyDecisionExt, NavigationType, NetworkError, PolicyDecisionExt, PolicyDecisionType, PolicyError, ResponsePolicyDecision, ResponsePolicyDecisionExt, SettingsExt, URIRequest, URIRequestExt, URIResponseExt, UserContentInjectedFrames, UserContentManagerExt, UserScript, UserScriptInjectionTime, WebView, WebViewExt, WindowPropertiesExt};
use wry::WebViewExtUnix;

use wl_demo::https_first::{same, secure_version, Why};

use crate::secure_first::Attempts;
use crate::{blocking_linux, scheme_linux};

/// Where the page, or a frame in it, is about to go. (WebKit doesn't say which of them.)
struct Next {
    said: Instant,
    url: String,
    /// Back, forward or again.
    again: bool,
    /// An http address, to be tried with https first.
    insecure: bool,
}

/// What is known of the way the page itself is on.
#[derive(Default)]
struct Way {
    next: RefCell<Vec<Next>>,
    /// Http addresses of which one may be where it goes, if it can't be told from the frames'.
    maybe: RefCell<Vec<String>>,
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
    /// The page, or a frame in it, is about to go somewhere. Has WebKit take https instead of
    /// http, if it is the page and `insecure` says so. If this is where the page itself was led
    /// to: the address, and whether that is so.
    fn goes(&self, page: &WebView, action: &mut NavigationAction, insecure: impl Fn(&str) -> bool) -> Option<(String, bool)> {
        let request = action.request();
        let url = request.as_ref().and_then(|r| r.uri()).unwrap_or_default().to_string();
        let on = is_get(&request) && insecure(&url);
        if url.starts_with("http://") {
            blocking_linux::upgrade(page, on);
        }
        let again = matches!(action.navigation_type(), NavigationType::BackForward | NavigationType::Reload);
        // (only of the page itself does WebKit give the new address already)
        let led = action.is_redirect() && page.uri().is_some_and(|u| u == url);
        let mut next = self.next.borrow_mut();
        next.retain(|n| n.said.elapsed() < Duration::from_secs(1));
        next.push(Next { said: Instant::now(), url: url.clone(), again, insecure: on });
        led.then_some((url, on))
    }

    /// The page itself is on its way now: to one of these. If it surely is to an http address
    /// that is to be tried with https first, returns that too.
    fn begins(&self) -> (Vec<Next>, Option<String>) {
        self.status.set(0);
        self.stopped.set(false);
        let mut next = self.next.take();
        next.retain(|n| n.said.elapsed() < Duration::from_secs(1));
        let mut http: Vec<String> = next.iter().filter(|n| n.insecure).map(|n| n.url.clone()).collect();
        let sure = if next.len() == 1 { http.pop() } else { None };
        *self.maybe.borrow_mut() = http;
        (next, sure)
    }

    /// It came to this https address, or failed there. Is it one of those it may have gone to?
    fn was(&self, secure: &str) -> Option<String> {
        self.maybe.take().into_iter().find(|u| secure_version(u).is_some_and(|s| same(&s, secure)))
    }

    /// An answer for the page itself. The address, if it came over http and shouldn't have,
    /// because a frame had switched off the filter.
    fn answer(&self, d: &ResponsePolicyDecision, insecure: impl Fn(&str) -> bool) -> Option<String> {
        self.status.set(d.response().map_or(0, |r| r.status_code()));
        let request = d.request();
        let url = request.as_ref().and_then(|r| r.uri()).unwrap_or_default().to_string();
        let bad = is_get(&request) && insecure(&url);
        if bad {
            self.stopped.set(true);
        }
        bad.then_some(url)
    }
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
    // The address of the page that is there.
    let shown = Rc::new(RefCell::new(String::new()));
    let way = Rc::new(Way::default());
    let (now, g, w, s) = (shown.clone(), guard.clone(), way.clone(), secure.clone());
    page.connect_decide_policy(move |page, decision, kind| {
        // An answer came. Here it is known whether it is for the page itself.
        if let Some(d) = decision.dynamic_cast_ref::<ResponsePolicyDecision>().filter(|d| d.is_main_frame_main_resource()) {
            let to = d.request().and_then(|r| r.uri()).unwrap_or_default();
            // (a website's address may lead on to anywhere)
            let not_there = scheme_linux::is_scheme(&to) && !scheme_linux::may_go(page, &to, false);
            if !not_there && g.may_leave(&now.borrow(), &to, 0, true, false) {
                s.answered(false);
                let Some(to) = w.answer(d, |u| s.server.secure_must(u)) else { return false };
                decision.ignore();
                s.came_over_http(&to);
                return true;
            }
            decision.ignore();
            return true;
        }
        let action = decision.dynamic_cast_ref::<NavigationPolicyDecision>().filter(|_| kind == PolicyDecisionType::NavigationAction).and_then(|d| d.navigation_action());
        let (Some(mut action), true) = (action, kind == PolicyDecisionType::NavigationAction) else { return false };
        let url = action.request().and_then(|r| r.uri()).unwrap_or_default().to_string();
        let again = matches!(action.navigation_type(), NavigationType::BackForward | NavigationType::Reload);
        let aside = action.mouse_button() == 2 || action.modifiers() & gtk::gdk::ModifierType::CONTROL_MASK.bits() != 0;
        if action.navigation_type() == NavigationType::LinkClicked && aside && (url.starts_with("http") || scheme_linux::shows_own(page) && wl_demo::own::path(&url).is_some()) {
            open(url);
        } else if scheme_linux::is_scheme(&url) && !scheme_linux::may_go(page, &url, again) {
            // (refused below)
        } else if allowed(url.clone()) {
            match w.goes(page, &mut action, |u| s.server.secure_must(u)) {
                Some((url, true)) if !s.upgraded(&url, true) => {
                    // (it sends you back: refused below, and there is a warning)
                    w.stopped.set(true);
                }
                led => {
                    if led.is_some_and(|(_, insecure)| !insecure) {
                        s.answered(true);
                    }
                    return false;
                }
            }
        }
        decision.ignore();
        true
    });
    // Going to an ad without being asked is stopped here. (Not above, where a frame that goes
    // to one can't be told from the page itself.) By now the ad's site may have been asked for
    // the page, but nothing of it is shown or run.
    let (g, w, s) = (guard.clone(), way.clone(), secure.clone());
    page.connect_load_changed(move |page, event| {
        let to = page.uri().unwrap_or_default().to_string();
        match event {
            LoadEvent::Started => {
                let from = shown.borrow().clone();
                let (asked, http) = w.begins();
                let fine = match &http {
                    Some(url) => s.upgraded(url, false),
                    None => {
                        s.began(&asked.iter().map(|n| n.url.as_str()).collect::<Vec<_>>());
                        true
                    }
                };
                let again = asked.iter().any(|n| n.again);
                // (For the first page of a tab, the address is there.) If the page itself goes
                // somewhere, WebKit still gives the one it had: what was said above counts. If a
                // frame did at the same time, the way begins without an address, and what
                // comes of it is looked at when the answer is there.
                let to = match &asked[..] {
                    _ if from.is_empty() => to,
                    [only] => only.url.clone(),
                    _ => from.clone(),
                };
                if !g.may_leave(&from, &to, 0, false, again) || !fine {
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
                if w.was(&to).is_none_or(|url| s.upgraded(&url, false)) {
                    s.server.secure_arrived(s.tab_id, &to);
                }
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
    let (w, s) = (way.clone(), secure.clone());
    page.connect_load_failed_with_tls_errors(move |_, url, _, _| {
        w.was(url).is_some_and(|u| !s.upgraded(&u, false)) || s.failed(Why::Certificate)
    });
    let (w, s) = (way, secure.clone());
    // (`true`: WebKit shows no error page)
    page.connect_load_failed(move |_, _, url, error| {
        if w.stopped.get() {
            s.over();
            return false;
        }
        if w.was(url).is_some_and(|u| !s.upgraded(&u, false)) {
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
        let link = link || is_get(&action.request()) && secure.server.secure_could(&url); // (as a tab, it is tried securely)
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
    // If it wants to go to an http address that could be tried with https first, that is done in
    // a tab, and the window closes, once and for all. That is so too if you have continued to
    // that host: the website, which has hold of this window, must not find out.
    let instead = {
        let (guard, opener, open_tab, window) = (guard.clone(), opener.clone(), open_tab.clone(), window.clone());
        let done = Cell::new(false);
        Rc::new(move |to: String| {
            if done.replace(true) {
                return;
            }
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
        let insecure = |u: &str| server.secure_could(u);
        let to = if let Some(d) = decision.dynamic_cast_ref::<ResponsePolicyDecision>().filter(|d| d.is_main_frame_main_resource()) {
            w.answer(d, insecure)
        } else if kind == PolicyDecisionType::NavigationAction {
            let action = decision.dynamic_cast_ref::<NavigationPolicyDecision>().and_then(|d| d.navigation_action());
            action.and_then(|mut a| w.goes(page, &mut a, insecure)).filter(|(_, insecure)| *insecure).map(|(url, _)| url)
        } else {
            None
        };
        let Some(to) = to else { return false };
        decision.ignore();
        i(to);
        true
    });
    let (w, i) = (way.clone(), instead.clone());
    page.connect_load_changed(move |page, event| {
        if event == LoadEvent::Started {
            if let Some(to) = w.begins().1 {
                page.stop_loading();
                i(to);
            }
        }
    });
    let failed = Rc::new(move |url: &str| way.was(url).map(|to| instead(to)).is_some());
    let f = failed.clone();
    page.connect_load_failed_with_tls_errors(move |_, url, _, _| f(url));
    page.connect_load_failed(move |_, _, url, _| failed(url));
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
