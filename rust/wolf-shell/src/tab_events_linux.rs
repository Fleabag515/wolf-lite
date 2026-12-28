//! Linux: what wry leaves out about the page in a tab (on Windows in tab_events.rs).

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use webkit2gtk::{LoadEvent, NavigationPolicyDecision, NavigationPolicyDecisionExt, NavigationType, PolicyDecisionExt, PolicyDecisionType, URIRequestExt, WebView, WebViewExt, WindowPropertiesExt};
use wry::WebViewExtUnix;

use crate::popup_guard::Guard;

/// `open_tab` opens a new tab at the given address. `moved(url, visit)` is called when the
/// page changes its own address (`visit` as in [`crate::address_change`]).
/// `allowed(url)`: may the page go there?
pub fn install(webview: &wry::WebView, guard: Rc<Guard>, open_tab: impl Fn(String) + Clone + 'static, moved: impl Fn(&str, bool) + 'static, allowed: impl Fn(String) -> bool + 'static) {
    let page = webview.webview();
    // Ctrl+click and the middle button open a link in a new tab.
    let open = open_tab.clone();
    // Where the page (or a frame in it) goes next, and whether that is back, forward or again.
    let next = Rc::new(RefCell::new((String::new(), false)));
    let said = next.clone();
    page.connect_decide_policy(move |_, decision, kind| {
        let action = decision.dynamic_cast_ref::<NavigationPolicyDecision>().filter(|_| kind == PolicyDecisionType::NavigationAction).and_then(|d| d.navigation_action());
        let (Some(action), true) = (action, kind == PolicyDecisionType::NavigationAction) else { return false };
        let url = action.request().and_then(|r| r.uri()).unwrap_or_default().to_string();
        *said.borrow_mut() = (url.clone(), matches!(action.navigation_type(), NavigationType::BackForward | NavigationType::Reload));
        let aside = action.mouse_button() == 2 || action.modifiers() & gtk::gdk::ModifierType::CONTROL_MASK.bits() != 0;
        if action.navigation_type() == NavigationType::LinkClicked && aside && url.starts_with("http") {
            open(url);
        } else if allowed(url) {
            return false;
        }
        decision.ignore();
        true
    });
    // Going to an ad without being asked is stopped here and not above, where a frame that
    // goes to one can't be told from the page itself.
    let (shown, g) = (RefCell::new(String::new()), guard.clone());
    page.connect_load_changed(move |page, event| {
        let to = page.uri().unwrap_or_default().to_string();
        match event {
            LoadEvent::Started | LoadEvent::Redirected => {
                let again = *next.borrow() == (to.clone(), true);
                if !g.may_leave(&shown.borrow(), &to, 0, event == LoadEvent::Redirected, again) {
                    page.stop_loading();
                }
            }
            LoadEvent::Committed => *shown.borrow_mut() = to,
            _ => {}
        }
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
        // (whether a script's window is a small one isn't known yet)
        if link || guard.never(&from, &url, clicked) {
            if guard.may_open(&from, &url, clicked, !link) {
                open_tab(url);
            }
            return None;
        }
        Some(script_window(page, url, guard.clone(), open_tab.clone()).upcast())
    });
}

/// One that a script opens: with a size it is a small window of its own, such as those for
/// signing in, which talk to the page they came from. Without, it is a tab as well.
fn script_window(from: &WebView, url: String, guard: Rc<Guard>, open_tab: impl Fn(String) + 'static) -> WebView {
    let opener = from.uri().unwrap_or_default();
    let page = WebView::with_related_view(from);
    let same = from.toplevel().and_then(|w| w.downcast::<gtk::Window>().ok()).map(|w| w.size());
    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.add(&page);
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
