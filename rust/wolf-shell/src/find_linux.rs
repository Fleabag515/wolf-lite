//! Linux: the bar for searching in a page (Ctrl+F). WebKitGTK searches, but brings no bar.

use gtk::glib::Propagation;
use gtk::prelude::*;
use webkit2gtk::{FindController, FindControllerExt, FindOptions, WebView, WebViewExt};
use wry::WebViewExtUnix;

pub struct Bar {
    all: gtk::Box,
    text: gtk::Entry,
}

/// Which page the bar searches, asked anew each time: you may have changed tabs.
type Page = std::rc::Rc<std::cell::RefCell<Option<WebView>>>;

fn finder(page: &Page) -> Option<FindController> {
    page.borrow().as_ref()?.find_controller()
}

impl Bar {
    /// Over `pages`, at the top right of the page in `webview`, below the toolbar.
    pub fn open(pages: &gtk::Layout, webview: &wry::WebView, below: i32) -> Option<Bar> {
        let overlay = pages.parent()?.downcast::<gtk::Overlay>().ok()?;
        let page: Page = std::rc::Rc::new(std::cell::RefCell::new(Some(webview.webview())));
        let all = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        all.set_halign(gtk::Align::End);
        all.set_valign(gtk::Align::Start);
        all.set_margin_top(below + 8);
        all.set_margin_end(24);
        all.style_context().add_class("background");
        all.style_context().add_class("frame");
        let text = gtk::Entry::new();
        text.set_placeholder_text(Some("Find in this page"));
        text.set_width_chars(26);
        let count = gtk::Label::new(None);
        count.set_width_chars(9);
        let button = |icon: &str, tip: &str| {
            let b = gtk::Button::from_icon_name(Some(icon), gtk::IconSize::Menu);
            b.set_relief(gtk::ReliefStyle::None);
            b.set_focus_on_click(false);
            b.set_tooltip_text(Some(tip));
            b
        };
        let (up, down, close) = (button("go-up-symbolic", "Previous (Shift+Enter)"), button("go-down-symbolic", "Next (Enter)"), button("window-close-symbolic", "Close (Esc)"));
        all.pack_start(&text, false, false, 4);
        all.pack_start(&count, false, false, 0);
        for b in [&up, &down, &close] {
            all.pack_start(b, false, false, 0);
        }
        if let Some(f) = finder(&page) {
            let c = count.clone();
            f.connect_counted_matches(move |_, n| c.set_text(&match n { 0 => "None".to_string(), 1 => "1 match".into(), n if n > 9999 => "Many".into(), n => format!("{n} matches") }));
        }
        let (p, c) = (page.clone(), count.clone());
        text.connect_changed(move |t| {
            let Some(f) = finder(&p) else { return };
            let words = t.text();
            if words.is_empty() {
                c.set_text("");
                return f.search_finish();
            }
            let how = (FindOptions::CASE_INSENSITIVE | FindOptions::WRAP_AROUND).bits();
            f.search(&words, how, 10_000);
            f.count_matches(&words, how, 10_000);
        });
        let p = page.clone();
        down.connect_clicked(move |_| finder(&p).into_iter().for_each(|f| f.search_next()));
        let p = page.clone();
        up.connect_clicked(move |_| finder(&p).into_iter().for_each(|f| f.search_previous()));
        let (p, a) = (page.clone(), all.clone());
        let shut = std::rc::Rc::new(move || {
            if let Some(f) = finder(&p) {
                f.search_finish();
            }
            a.hide();
            if let Some(w) = p.borrow().as_ref() {
                w.grab_focus();
            }
        });
        let s = shut.clone();
        close.connect_clicked(move |_| s());
        text.connect_key_press_event(move |_, e| {
            use gtk::gdk::{keys::constants as key, ModifierType};
            match e.keyval() {
                key::Escape => shut(),
                key::Return | key::KP_Enter => {
                    if let Some(f) = finder(&page) {
                        if e.state().contains(ModifierType::SHIFT_MASK) { f.search_previous() } else { f.search_next() }
                    }
                }
                _ => return Propagation::Proceed,
            }
            Propagation::Stop
        });
        overlay.add_overlay(&all);
        all.show_all();
        text.grab_focus();
        Some(Bar { all, text })
    }

    pub fn is_open(&self) -> bool {
        self.all.is_visible()
    }
    pub fn select(&self) {
        self.text.grab_focus();
    }
}

impl Drop for Bar {
    fn drop(&mut self) {
        unsafe { self.all.destroy() };
    }
}
