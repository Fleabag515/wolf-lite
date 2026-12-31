//! Linux: the address of the page that is in a webview.
//!
//! WebKit's own `uri()` isn't that. As soon as WolfLite asks for another page, it gives the
//! address of that one, and goes on doing so if the page that is there cancels it. So a website
//! could stay under the address you typed, or pass for one of WolfLite's own pages. The entry of
//! the back/forward list is written by the page's process when a page takes the place of the
//! one before it, whatever was asked for since.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use webkit2gtk::{BackForwardListExt, BackForwardListItemExt, LoadEvent, WebView, WebViewExt};

/// Empty until there is a page.
pub type Shown = Rc<RefCell<String>>;

pub enum News<'a> {
    /// Another page is there.
    Page(&'a str),
    /// It has finished loading.
    Loaded(&'a str),
    /// The page is the same, but its address isn't: a jump within it, or a script changed it.
    /// `loaded`: that was said already.
    Moved { before: &'a str, now: &'a str, loaded: bool },
    /// The webview isn't on the way to anywhere (any more).
    Settled,
    /// It was sent somewhere and hasn't even set out. (If a page stops that early enough, WebKit
    /// says nothing of it, and goes on calling it loading.)
    Stuck,
}

/// How long it takes at most until a webview sets out for where it was sent.
const SETS_OUT: Duration = Duration::from_secs(3);

/// Keeps `shown` up to date, and tells what happens.
pub fn follow(page: &WebView, shown: Shown, news: impl Fn(News) + 'static) {
    let news = Rc::new(news);
    let (s, n, fresh, late) = (shown.clone(), news.clone(), Rc::new(Cell::new(false)), news.clone());
    let new = fresh.clone();
    // (one more each time it is sent somewhere, and each time it sets out)
    let step = Rc::new(Cell::new(0u32));
    let steps = step.clone();
    page.connect_load_changed(move |page, event| match event {
        LoadEvent::Started => steps.set(steps.get() + 1),
        LoadEvent::Committed => {
            // (without an entry, a page is never taken for one of WolfLite's own)
            let now = entry(page).unwrap_or_else(|| page.uri().map(String::from).filter(|u| !crate::scheme_linux::is_scheme(u)).unwrap_or_default());
            s.replace(now.clone());
            fresh.set(true);
            n(News::Page(&now));
        }
        // (It says so as well when a load is cancelled, and the page before it stays.)
        LoadEvent::Finished if fresh.take() => {
            let now = s.borrow().clone();
            n(News::Loaded(&now));
        }
        _ => {}
    });
    let look = Rc::new(move |page: &WebView| {
        let (before, uri, settled) = (shown.borrow().clone(), page.uri().map(String::from).unwrap_or_default(), !page.is_loading());
        let now = if settled {
            uri // (nothing else was asked for)
        } else {
            // The page may change its address while another one was asked for. If the entry is
            // that other one, you are on the way back or forward to it, and not there yet.
            entry(page).filter(|e| uri != before && *e != uri && site(e) == site(&before)).unwrap_or_default()
        };
        if !now.is_empty() && !before.is_empty() && now != before {
            shown.replace(now.clone());
            news(News::Moved { before: &before, now: &now, loaded: !new.get() });
        }
        if settled {
            news(News::Settled);
        }
    });
    let l = look.clone();
    page.connect_uri_notify(move |page| {
        l(page);
        if page.is_loading() {
            step.set(step.get() + 1);
            let (now, step, late) = (step.get(), step.clone(), late.clone());
            gtk::glib::timeout_add_local_once(SETS_OUT, move || if step.get() == now { late(News::Stuck) });
        }
    });
    // (Going back within a page: the address is that of the entry all the while, and only this
    // says that it got there.)
    let l = look.clone();
    page.connect_is_loading_notify(move |page| l(page));
    if let Some(list) = page.back_forward_list() {
        let page = page.downgrade();
        list.connect_local("changed", false, move |_| {
            if let Some(page) = page.upgrade() {
                look(&page);
            }
            None
        });
    }
}

fn entry(page: &WebView) -> Option<String> {
    page.back_forward_list()?.current_item()?.uri().map(String::from).filter(|u| !u.is_empty())
}

/// What a page can't change of its address.
fn site(url: &str) -> Option<&str> {
    let rest = url.find("://")? + 3;
    Some(url[rest..].find(['/', '?', '#']).map_or(url, |end| &url[..rest + end]))
}
