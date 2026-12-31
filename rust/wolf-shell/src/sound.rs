//! Which tabs play sound, and muting them. The engine knows both, on Linux with some help from
//! the page (assets/sound.js and sound-page.js).

use wl_demo::ServerHandle;

/// One for each tab.
#[cfg_attr(not(any(target_os = "linux", windows)), allow(dead_code))]
pub struct Sound {
    tab_id: u64,
    server: ServerHandle,
    #[cfg(target_os = "linux")]
    page: linux::Page,
}

impl Sound {
    pub fn new(tab_id: u64, server: ServerHandle) -> Self {
        Sound {
            tab_id,
            server,
            #[cfg(target_os = "linux")]
            page: linux::Page::new(),
        }
    }
}

/// What the engine says, set right by what the page script saw (see assets/sound.js).
#[cfg(any(target_os = "linux", test))]
fn plays(engine: bool, said: impl Iterator<Item = char>) -> bool {
    let (mut loud, mut silent, mut doubt) = (false, false, false);
    for s in said {
        match s {
            'L' => loud = true,
            'S' => silent = true,
            '-' => {}
            _ => doubt = true,
        }
    }
    loud || engine && (doubt || !silent)
}

#[cfg(target_os = "linux")]
pub use linux::mute;
#[cfg(target_os = "linux")]
mod linux {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::rc::Rc;
    use std::time::Duration;

    use gtk::glib::WeakRef;
    use gtk::prelude::*;
    use webkit2gtk::{LoadEvent, UserContentInjectedFrames, UserContentManagerExt, UserScript, UserScriptInjectionTime, WebView, WebViewExt};
    use wry::WebViewExtUnix;

    use super::{plays, Sound};

    /// What is known about the page that is there.
    pub struct Page {
        /// The tab's webview and those of the small windows that its page opened: they share
        /// its scripts, and the way their messages take (tab_events_linux.rs).
        views: RefCell<Vec<WeakRef<WebView>>>,
        /// What the script said last in each page and frame, by the names they gave themselves,
        /// with a number that is higher for those heard of later, and the next such number.
        said: RefCell<HashMap<String, (u64, char)>>,
        next: Cell<u64>,
        /// The toolbar is told in a moment.
        waits: Cell<bool>,
    }

    impl Page {
        pub fn new() -> Self {
            Page { views: RefCell::default(), said: RefCell::default(), next: Cell::new(0), waits: Cell::new(false) }
        }
    }

    impl Sound {
        /// What sound.js says. (No page can: see `install`.)
        fn heard(self: &Rc<Self>, message: &str) {
            let (Some((who, s)), mut said) = (message.split_once(':'), self.page.said.borrow_mut()) else { return };
            match s.chars().next() {
                Some('x') => drop(said.remove(who)),
                Some(s) => said.entry(who.to_string()).or_insert_with(|| (self.page.next.replace(self.page.next.get() + 1), s)).1 = s,
                None => return,
            }
            drop(said);
            self.settle();
        }

        /// The engine speaks up a few milliseconds before the script does: without waiting, each
        /// video that starts muted would flash a speaker. It also keeps a page that goes on
        /// and off all the time from redrawing the toolbar as often.
        fn settle(self: &Rc<Self>) {
            if self.page.waits.replace(true) {
                return;
            }
            let me = self.clone();
            gtk::glib::timeout_add_local_once(Duration::from_millis(200), move || {
                let p = &me.page;
                p.waits.set(false);
                p.views.borrow_mut().retain(|v| v.upgrade().is_some());
                let engine = p.views.borrow().iter().filter_map(WeakRef::upgrade).any(|v| v.is_playing_audio());
                me.server.tab_plays(me.tab_id, plays(engine, p.said.borrow().values().map(|s| s.1)));
            });
        }

        /// Hooks it up. False: this engine can't mute a tab.
        pub fn install(self: &Rc<Self>, webview: &wry::WebView) -> bool {
            let page = webview.webview();
            // sound.js runs, and is heard, in a script world that the page's own scripts can't get
            // into. (In frames too, which wry's own way of adding a script leaves out.)
            if let Some(m) = page.user_content_manager() {
                const WORLD: &str = "wolflite";
                let (key, all, start) = (wl_demo::random_name(), UserContentInjectedFrames::AllFrames, UserScriptInjectionTime::Start);
                let me = self.clone();
                m.connect_script_message_received(Some("wlsound"), move |_, r| {
                    if let Some(s) = r.js_value() {
                        me.heard(&s.to_string());
                    }
                });
                m.register_script_message_handler_in_world("wlsound", WORLD);
                m.add_script(&UserScript::for_world(&wl_demo::packed!("sound.js").text().replace("/*KEY*/", &key), all, start, WORLD, &[], &[]));
                m.add_script(&UserScript::new(&wl_demo::packed!("sound-page.js").text().replace("/*KEY*/", &key), all, start, &[], &[]));
            }
            self.watch(&page, 0);
            true
        }

        /// `since`: the number of the first page in it that may be heard of.
        fn watch(self: &Rc<Self>, view: &WebView, since: u64) {
            self.page.views.borrow_mut().push(view.downgrade());
            let me = self.clone();
            view.connect_is_playing_audio_notify(move |_| me.settle());
            // Another page is there. (The one before says that it goes, but if it had a process
            // of its own that may come too late, or never.)
            let me = self.clone();
            view.connect_load_changed(move |_, e| {
                if e == LoadEvent::Committed {
                    me.forget(since);
                }
            });
            let me = self.clone();
            view.connect_web_process_terminated(move |_, _| me.forget(since));
        }

        /// The tab's page opens a small window: it counts as the tab's, also when that is muted.
        pub fn small_window(self: &Rc<Self>, tab: &WebView, view: &WebView) {
            let since = self.page.next.get();
            self.watch(view, since);
            tab.bind_property("is-muted", view, "is-muted").sync_create().build();
            // If the tab closes first, nothing is left to unmute it with.
            let small = view.downgrade();
            tab.connect_destroy(move |_| {
                if let Some(v) = small.upgrade() {
                    v.set_is_muted(false);
                }
            });
            let me = self.clone();
            view.connect_destroy(move |view| {
                me.page.views.borrow_mut().retain(|v| v.upgrade().is_some_and(|v| v != *view));
                me.forget(since);
            });
        }

        /// Which window a page is in it can't say, only whether it was there before that window.
        /// For one that is forgotten wrongly the engine's word counts, until it speaks up again.
        fn forget(self: &Rc<Self>, since: u64) {
            self.page.said.borrow_mut().retain(|_, (n, _)| *n < since);
            self.settle();
        }
    }

    pub fn mute(webview: &wry::WebView, on: bool) {
        webview.webview().set_is_muted(on);
    }
}

#[cfg(windows)]
pub use win::mute;
#[cfg(windows)]
mod win {
    use std::rc::Rc;

    use webview2_com::IsDocumentPlayingAudioChangedEventHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_8;
    use windows::core::Interface;
    use windows::Win32::Foundation::BOOL;
    use windows::Win32::System::WinRT::EventRegistrationToken;
    use wry::WebViewExtWindows;

    use super::Sound;

    /// (WebView2 has it since version 97.)
    fn engine(webview: &wry::WebView) -> windows::core::Result<ICoreWebView2_8> {
        unsafe { webview.controller().CoreWebView2() }?.cast()
    }

    impl Sound {
        /// Hooks it up. False: this engine can't mute a tab.
        pub fn install(self: &Rc<Self>, webview: &wry::WebView) -> bool {
            let Ok(core) = engine(webview) else {
                static ONCE: std::sync::Once = std::sync::Once::new();
                ONCE.call_once(|| eprintln!("WolfLite: this version of WebView2 can't mute tabs"));
                return false;
            };
            let me = self.clone();
            // (It says that a page plays also while it is muted here.)
            let changed = IsDocumentPlayingAudioChangedEventHandler::create(Box::new(move |core, _| {
                let Some(core) = core else { return Ok(()) };
                let mut on = BOOL(0);
                unsafe { core.cast::<ICoreWebView2_8>()?.IsDocumentPlayingAudio(&mut on) }?;
                me.server.tab_plays(me.tab_id, on.as_bool());
                Ok(())
            }));
            // Without it the menu and Ctrl+M still work.
            if let Err(e) = unsafe { core.add_IsDocumentPlayingAudioChanged(&changed, &mut EventRegistrationToken::default()) } {
                eprintln!("WolfLite: sound: {e}");
            }
            true
        }
    }

    pub fn mute(webview: &wry::WebView, on: bool) {
        if let Err(e) = engine(webview).and_then(|core| unsafe { core.SetIsMuted(BOOL::from(on)) }) {
            eprintln!("WolfLite: sound: {e}");
        }
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
impl Sound {
    /// Not here: the toolbar then doesn't offer it.
    pub fn install(self: &std::rc::Rc<Self>, _webview: &wry::WebView) -> bool {
        false
    }
}
#[cfg(not(any(target_os = "linux", windows)))]
pub fn mute(_webview: &wry::WebView, _on: bool) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_engine_is_set_right_by_the_page() {
        let plays = |engine, said: &str| plays(engine, said.chars());
        for more in ["", "S", "?", "L"] {
            assert!(plays(false, &format!("L{more}")), "the engine is one change behind");
            assert!(plays(true, &format!("L{more}")) && plays(true, &format!("{more}L")));
            assert!(plays(true, &format!("?{more}")) && plays(true, &format!("{more}?")), "in doubt a speaker");
        }
        assert!(plays(true, "") && plays(true, "--"), "nothing the script knows of");
        assert!(!plays(false, "") && !plays(false, "S") && !plays(false, "S?"), "nothing plays");
        assert!(!plays(true, "S") && !plays(true, "-S-S"), "all that plays was muted, in the page and in its frames");
    }
}
