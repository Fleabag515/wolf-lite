//! Linux: what wry leaves out about the page in a tab (on Windows in tab_events.rs).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use gtk::gdk::{ModifierType, ScrollDirection};
use gtk::glib::Propagation;
use gtk::{gio, glib, prelude::*};
use webkit2gtk::{LoadEvent, NavigationAction, NavigationPolicyDecision, NavigationPolicyDecisionExt, NavigationType, NetworkError, PolicyDecisionExt, PolicyDecisionType, PolicyError, ResponsePolicyDecision, ResponsePolicyDecisionExt, ScriptDialogType, SettingsExt, URIRequest, URIRequestExt, URIResponseExt, UserContentInjectedFrames, UserContentManagerExt, UserScript, UserScriptInjectionTime, WebView, WebViewExt, WindowPropertiesExt};
use wry::WebViewExtUnix;

use wl_demo::https_first::{same, secure_version, Why};
use wl_demo::zoom::Wheel;

use crate::secure_first::Attempts;
use crate::sound::Sound;
use crate::{blocking_linux, scheme_linux};

/// Where the page, or a frame in it, is about to go. (WebKit doesn't say which of them.)
struct Next {
    url: String,
    /// Back, forward or again.
    again: bool,
    /// An http address, to be tried with https first.
    insecure: bool,
}

/// What is known of the way the page itself is on.
#[derive(Default)]
struct Way {
    /// What was said since a page came, or the last way began.
    next: RefCell<Vec<Next>>,
    /// It has begun, and nobody has asked yet where to.
    begun: Cell<bool>,
    /// The status of the answer.
    status: Cell<u32>,
    /// WolfLite itself ended it.
    stopped: Cell<bool>,
}

fn uri(page: &WebView) -> String {
    page.uri().unwrap_or_default().to_string()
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
        // (Addresses that open as they are WebKit leaves alone by itself. To switch it off for
        // one in a frame would let the page itself slip by, should it go somewhere as well.)
        if on || secure_version(&url).is_some() {
            blocking_linux::upgrade(page, on);
        }
        if action.is_redirect() {
            // (only of the page itself does WebKit give the new address already)
            return page.uri().is_some_and(|u| u == url).then_some((url, on));
        }
        let mut next = self.next.borrow_mut();
        if next.len() >= 1000 {
            next.remove(0); // (a page can have any number of frames)
        }
        next.push(Next { url, again: matches!(action.navigation_type(), NavigationType::BackForward | NavigationType::Reload), insecure: on });
        None
    }

    fn begins(&self) {
        self.status.set(0);
        self.stopped.set(false);
        self.begun.set(true);
    }

    /// The page itself is on its way. Where to? (Told once.) WebKit gives the address, maybe with
    /// https already, a moment after it began and before anything comes of it. `sure`: that is so
    /// now. Else it may still give the one of the page that is there, which it does for good if
    /// the way leads to the same again. `Some(None)`: nothing was said of it, as of WebKit's own
    /// error page.
    fn where_to(&self, to: &str, sure: bool) -> Option<Option<Next>> {
        if !self.begun.get() {
            return None;
        }
        let mut next = self.next.borrow_mut();
        let fits = |n: &Next| n.url == to || secure_version(&n.url).is_some_and(|s| same(&s, to));
        let at = next.iter().rposition(|n| n.insecure && fits(n)).or_else(|| next.iter().rposition(fits));
        if at.is_none() && !sure {
            return None;
        }
        self.begun.set(false);
        let found = at.map(|i| next.swap_remove(i));
        next.clear();
        Some(found)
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

/// When the address should be there that WebKit gives for a way that began.
const SOON: std::time::Duration = std::time::Duration::from_millis(300);

/// `open_tab` opens a new tab at the given address. `moved(url, visit)` is called when the
/// page changes its own address (`visit` as in [`crate::address_change`]).
/// `allowed(url)`: may the page go there?
pub fn install(webview: &wry::WebView, secure: Rc<Attempts>, sound: Rc<Sound>, open_tab: impl Fn(String) + Clone + 'static, moved: impl Fn(&str, bool) + 'static, allowed: impl Fn(String) -> bool + 'static) {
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
    // Ctrl and the wheel zoom. (This is asked before the page is, and the page doesn't scroll.)
    let (s, wheel) = (secure.server.clone(), RefCell::new(Wheel::default()));
    page.connect_scroll_event(move |page, e| {
        if !e.state().contains(ModifierType::CONTROL_MASK) || e.state().contains(ModifierType::MOD1_MASK) {
            return Propagation::Proceed;
        }
        let by = match e.direction() {
            ScrollDirection::Up => 1,
            ScrollDirection::Down => -1,
            ScrollDirection::Smooth if e.is_stop() => {
                wheel.take();
                0
            }
            ScrollDirection::Smooth => wheel.borrow_mut().turn(e.delta().1, Instant::now()),
            _ => 0,
        };
        if by != 0 {
            s.zoom_step(&page.uri().unwrap_or_default(), by);
        }
        Propagation::Stop
    });
    // Ctrl+click and the middle button open a link in a new tab.
    let open = open_tab.clone();
    // The address of the page that is there.
    let shown = Rc::new(RefCell::new(String::new()));
    let way = Rc::new(Way::default());
    // The page itself is on its way: may it go there? That includes ads nobody asked for. (If
    // it is not known where to, that is looked at when the answer is there.)
    let (from, g, w, s) = (shown.clone(), guard.clone(), way.clone(), secure.clone());
    let look = Rc::new(move |page: &WebView, to: &str, sure: bool| {
        let Some(next) = w.where_to(to, sure) else { return };
        let from = from.borrow().clone();
        let to = next.as_ref().map_or(from.clone(), |n| n.url.clone());
        let mut fine = g.may_leave(&from, &to, 0, false, next.as_ref().is_some_and(|n| n.again));
        match next {
            Some(n) if fine && n.insecure => fine = s.upgraded(&n.url, false),
            Some(n) => drop(s.began(&[&n.url])),
            None => {}
        }
        if !fine {
            w.stopped.set(true);
            page.stop_loading();
        }
    });
    let (now, g, w, s, l) = (shown.clone(), guard.clone(), way.clone(), secure.clone(), look.clone());
    page.connect_decide_policy(move |page, decision, kind| {
        // An answer came. Here it is known whether it is for the page itself.
        if let Some(d) = decision.dynamic_cast_ref::<ResponsePolicyDecision>().filter(|d| d.is_main_frame_main_resource()) {
            l(page, &uri(page), true);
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
        let aside = action.mouse_button() == 2 || action.modifiers() & ModifierType::CONTROL_MASK.bits() != 0;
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
    // (`stopped` keeps what comes of a way that was refused from being taken for the site's
    // fault. By now an ad's site may have been asked for the page, but nothing of it is shown.)
    let (g, w, s, l) = (guard.clone(), way.clone(), secure.clone(), look.clone());
    let came = Cell::new(false);
    page.connect_load_changed(move |page, event| {
        if event != LoadEvent::Started {
            l(page, &uri(page), true);
        }
        let to = uri(page);
        match event {
            LoadEvent::Started => {
                w.begins();
                // (WebKit has the address of what it was told to load already.)
                if to != *shown.borrow() {
                    l(page, &to, false);
                }
                let (l, page) = (l.clone(), page.downgrade());
                glib::timeout_add_local_once(SOON, move || page.upgrade().iter().for_each(|p| l(p, &uri(p), false)));
            }
            LoadEvent::Redirected => {
                if !g.may_leave(&shown.borrow(), &to, 0, true, false) {
                    page.stop_loading();
                }
            }
            LoadEvent::Committed => {
                w.next.take(); // (what the page before it was about to do is over)
                came.set(true);
                s.server.secure_arrived(s.tab_id, &to);
                // (the level of the page before stays otherwise)
                if !to.is_empty() {
                    page.set_zoom_level(s.server.zoom_for(&to) as f64 / 100.0);
                }
                *shown.borrow_mut() = to;
            }
            LoadEvent::Finished if !came.replace(false) => {
                // It led nowhere. (WebKit may give an address that it was only told to load.)
                let there = scheme_linux::address(page);
                if there != to {
                    s.server.page_loads(s.tab_id, &there, true);
                }
            }
            _ => {}
        }
    });
    // You agreed to leave the page when it went to where there is no secure connection. Don't
    // ask again for the warning, which takes the place of that.
    page.connect_script_dialog(|page, dialog| {
        let ours = dialog.dialog_type() == ScriptDialogType::BeforeUnloadConfirm && scheme_linux::agreed(page);
        if ours {
            dialog.confirm_set_confirmed(true);
        }
        ours
    });
    // (A site that asks for a password has answered. The time must not run out while you type.)
    let (s, l) = (secure.clone(), look.clone());
    page.connect_authenticate(move |page, _| {
        l(page, &uri(page), true);
        s.answered(false);
        false
    });
    let (w, s, l) = (way.clone(), secure.clone(), look.clone());
    page.connect_load_failed_with_tls_errors(move |page, url, _, _| {
        l(page, url, true);
        w.stopped.get() || s.failed(Why::Certificate)
    });
    let (w, s, l) = (way, secure.clone(), look.clone());
    // (`true`: WebKit shows no error page)
    page.connect_load_failed(move |page, _, url, error| {
        l(page, url, true); // (of a tab that has no page yet, WebKit gives no address by now)
        if w.stopped.get() {
            s.over();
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
        let now = uri(page);
        let before = last.replace(now.clone());
        look(page, &now, page.is_loading() && now != before); // (else a way failed at once)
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
        Some(script_window(page, url, &secure, sound.clone(), open_tab.clone()).upcast())
    });
}

thread_local! {
    /// Those windows, as long as they are there.
    static SCRIPT_WINDOWS: RefCell<Vec<glib::WeakRef<gtk::Window>>> = const { RefCell::new(Vec::new()) };
}

/// Closes them all, at once: what they have stored is about to be cleared.
pub fn close_script_windows() {
    for window in SCRIPT_WINDOWS.take().iter().filter_map(|w| w.upgrade()) {
        unsafe { window.destroy() };
    }
}

/// One that a script opens: with a size it is a small window of its own, such as those for
/// signing in, which talk to the page they came from. Without, it is a tab as well.
fn script_window(from: &WebView, url: String, secure: &Attempts, sound: Rc<Sound>, open_tab: impl Fn(String) + Clone + 'static) -> WebView {
    let guard = secure.guard.clone();
    let opener = from.uri().unwrap_or_default();
    let page = WebView::with_related_view(from);
    sound.small_window(from, &page);
    let same = from.toplevel().and_then(|w| w.downcast::<gtk::Window>().ok()).map(|w| w.size());
    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.add(&page);
    SCRIPT_WINDOWS.with_borrow_mut(|all| {
        all.retain(|w| w.upgrade().is_some());
        all.push(window.downgrade());
    });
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
    let way_of_it = way.clone();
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
    // (as in `install`)
    let look = move |page: &WebView, to: &str, sure: bool| {
        if let Some(Some(n)) = way.where_to(to, sure).filter(|n| n.as_ref().is_some_and(|n| n.insecure)) {
            page.stop_loading();
            instead(n.url);
        }
    };
    let (w, look) = (way_of_it, Rc::new(look));
    let l = look.clone();
    page.connect_load_changed(move |page, event| match event {
        LoadEvent::Started => {
            w.begins();
            let (l, page) = (l.clone(), page.downgrade());
            glib::timeout_add_local_once(SOON, move || page.upgrade().iter().for_each(|p| l(p, &uri(p), false)));
        }
        event => {
            l(page, &uri(page), true);
            if event == LoadEvent::Committed {
                w.next.take();
            }
        }
    });
    let l = look.clone();
    page.connect_uri_notify(move |page| l(page, &uri(page), page.is_loading()));
    let l = look.clone();
    page.connect_load_failed_with_tls_errors(move |page, url, _, _| {
        l(page, url, true);
        false
    });
    page.connect_load_failed(move |page, _, url, _| {
        look(page, url, true);
        false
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_the_page_itself_goes_is_told_from_its_frames() {
        let way = Way::default();
        let said = |all: &[&str]| all.iter().for_each(|u| way.next.borrow_mut().push(Next { url: u.to_string(), again: false, insecure: u.starts_with("http:") }));
        let ask = |to, sure| way.where_to(to, sure).map(|n| n.map(|n| n.url));
        said(&["https://ads.example/frame", "http://bank.example/a", "https://ads.example/2"]);
        assert_eq!(ask("https://bank.example/a", true), None, "nothing has begun");
        way.begins();
        assert_eq!(ask("https://shop.example/", false), None, "WebKit still gives the page that is there");
        assert_eq!(ask("https://bank.example/a", true), Some(Some("http://bank.example/a".into())), "it has taken https already");
        assert_eq!(ask("https://bank.example/a", true), None, "told once");
        way.begins();
        assert_eq!(ask("https://bank.example/a", true), Some(None), "WebKit's own error page");
    }
}
