//! Linux: what wry leaves out about the page in a tab (on Windows in tab_events.rs).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::{gio, prelude::*};
use javascriptcore::ValueExt;
use webkit2gtk::{ContextMenuAction, ContextMenuExt, ContextMenuItemExt, HitTestResultExt, LoadEvent, NavigationPolicyDecision, NavigationPolicyDecisionExt, NavigationType, NetworkError, PolicyDecisionExt, PolicyDecisionType, PolicyError, ResponsePolicyDecision, ResponsePolicyDecisionExt, SettingsExt, URIRequestExt, UserContentInjectedFrames, UserContentManagerExt, UserScript, UserScriptInjectionTime, WebView, WebViewExt, WindowPropertiesExt};
use wl_demo::packed;
use wry::WebViewExtUnix;

use crate::popup_guard::Guard;
use crate::scheme_linux;
use crate::shown_linux::Shown;

/// Where icon.js runs: the page's own scripts can't reach it.
pub const ICON_WORLD: &str = "wolflite";

/// `shown`: the address of the page that is there. `open_tab` opens a new tab at the given
/// address. `icon`: icon.js in the page said this.
/// `watcher`: another script to run there in the page with this address, if any.
pub fn install(webview: &wry::WebView, guard: Rc<Guard>, shown: Shown, open_tab: impl Fn(String) + Clone + 'static, icon: impl Fn(&str) + 'static, watcher: impl Fn(&str) -> Option<String> + 'static) {
    let page = webview.webview();
    // (Neither the page nor a frame in it can see this handler.)
    if let Some(m) = page.user_content_manager() {
        m.connect_script_message_received(Some("wlIcon"), move |_, said| {
            if let Some(said) = said.js_value().filter(ValueExt::is_string) {
                icon(&said.to_string());
            }
        });
        m.register_script_message_handler_in_world("wlIcon", ICON_WORLD);
    }
    let icon_script = packed!("icon.js").text();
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
    let (said, now, g) = (next.clone(), shown.clone(), guard.clone());
    page.connect_decide_policy(move |page, decision, kind| {
        // An answer came. Here it is known whether it is for the page itself.
        if let Some(d) = decision.dynamic_cast_ref::<ResponsePolicyDecision>().filter(|d| d.is_main_frame_main_resource()) {
            let to = d.request().and_then(|r| r.uri()).unwrap_or_default();
            // (a website's address may lead on to anywhere)
            let not_there = scheme_linux::is_scheme(&to) && !scheme_linux::may_go(page, &to, false);
            if !not_there && g.may_leave(&now.borrow(), &to, 0, true, false) {
                return false;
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
        } else {
            if again && crate::addons_linux::is_scheme(&url) {
                crate::addons_linux::again(page, &url);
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
    let (g, now) = (guard.clone(), shown.clone());
    page.connect_load_changed(move |page, event| {
        let to = page.uri().unwrap_or_default().to_string();
        match event {
            LoadEvent::Started => {
                let (from, mut asked) = (now.borrow().clone(), next.take());
                asked.retain(|(t, ..)| t.elapsed() < Duration::from_secs(1));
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
                    page.stop_loading();
                }
            }
            LoadEvent::Redirected => {
                if !g.may_leave(&now.borrow(), &to, 0, true, false) {
                    page.stop_loading();
                }
            }
            LoadEvent::Committed => {
                // (Not given to the user content manager: windows that the page opens share that,
                // and would speak for the tab.)
                if now.borrow().starts_with("http") {
                    g.ran();
                    page.evaluate_javascript(&icon_script, Some(ICON_WORLD), None, gio::Cancellable::NONE, |_| {});
                    if let Some(script) = watcher(&now.borrow()) {
                        g.ran();
                        page.evaluate_javascript(&script, Some(ICON_WORLD), None, gio::Cancellable::NONE, |_| {});
                    }
                }
            }
            _ => {}
        }
    });
    let g = guard.clone();
    encrypted_only(&page, move || g.encrypted_instead());
    // One of LiteWolf's own pages can't be downloaded, so the menu of a link to it doesn't offer it.
    page.connect_context_menu(|_, menu, _, on| {
        if on.link_uri().is_some_and(|u| scheme_linux::is_scheme(&u)) {
            for item in menu.items().iter().filter(|i| i.stock_action() == ContextMenuAction::DownloadLinkToDisk) {
                menu.remove(item);
            }
        }
        false
    });
    // A window nobody clicked for isn't opened, and a link's new window is a tab.
    page.connect_create(move |page, action| {
        let url = action.request().and_then(|r| r.uri()).unwrap_or_default().to_string();
        let (from, clicked, link) = (shown.borrow().clone(), action.is_user_gesture() && (action.mouse_button() != 0 || !guard.only_ours()), action.navigation_type() == NavigationType::LinkClicked);
        // No website opens one of LiteWolf's own pages. (WebKit doesn't let it get this far.)
        // From one of them to another it is a tab, also by "Open Link in New Window" in the menu:
        // the small window below isn't one that they are shown in.
        if scheme_linux::is_scheme(&url) {
            if scheme_linux::shows_own(page) {
                open_tab(url);
            }
            return None;
        }
        // (whether a script's window is a small one isn't known yet)
        if link || guard.never(&from, &url, clicked) {
            if guard.may_open(&from, &url, clicked, !link) {
                open_tab(url);
            }
            return None;
        }
        Some(script_window(page, from, url, guard.clone(), open_tab.clone()).upcast())
    });
}

/// To be called when the page goes fullscreen or leaves it. WebKitGTK (seen with 2.52.6, also in
/// its own MiniBrowser) then often lets a playing video stand still, without a word, until it is
/// paused and played, and a paused one is black until it has another frame. So the first is
/// done with one that says it plays, has what it needs, and doesn't get on, and a paused one is
/// sent a thousandth of a second back (to where it is already, that helps only once).
pub fn keep_videos(page: &WebView) {
    const SCRIPT: &str = "setTimeout(() => { for (const v of document.querySelectorAll('video')) {
        const ready = () => !v.ended && !v.seeking && v.readyState > 1 && v.offsetWidth, at = v.currentTime;
        if (!ready()) continue;
        if (v.paused) v.currentTime = Math.max(0, at - 0.001);
        else setTimeout(() => { if (ready() && !v.paused && v.currentTime === at) { v.pause(); v.play().catch(() => {}); } }, 400);
    } }, 400)";
    page.evaluate_javascript(SCRIPT, Some(ICON_WORLD), None, gio::Cancellable::NONE, |_| {});
}

/// Behind Tor, whoever runs the last computer on the way could read and change what is not
/// encrypted, so nothing of that gets out of this window (see wl_demo::tor, door.rs). If it was
/// the page itself, its encrypted address is opened instead, in the same place. Not so a frame:
/// that stays empty. (Only of the page itself is it said that it failed; before that, the two
/// can't be told apart.) `goes`: called before.
fn encrypted_only(page: &WebView, goes: impl Fn() + 'static) {
    if wl_demo::tor::port().is_none() {
        return;
    }
    let last = RefCell::new(None::<(String, Instant)>);
    page.connect_load_failed(move |page, _, url, error| {
        // (you, or the pop-up guard, stopped it, or it is on the way to another page already)
        if error.matches(NetworkError::Cancelled) || error.is::<PolicyError>() {
            return false;
        }
        let Some(instead) = wl_demo::tor::encrypted(url) else { return false };
        // (a site that sends its visitors back to the other address gets one try)
        if last.borrow().as_ref().is_some_and(|(u, t)| u == url && t.elapsed() < Duration::from_secs(10)) {
            return false;
        }
        *last.borrow_mut() = Some((url.to_string(), Instant::now()));
        goes();
        page.load_uri(&instead);
        true
    });
}

/// One that a script opens: with a size it is a small window of its own, such as those for
/// signing in, which talk to the page they came from. Without, it is a tab as well.
fn script_window(from: &WebView, opener: String, url: String, guard: Rc<Guard>, open_tab: impl Fn(String) + 'static) -> WebView {
    let page = WebView::with_related_view(from);
    encrypted_only(&page, || ());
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
