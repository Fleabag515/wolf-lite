//! Which tabs play sound, and muting them. The engine knows both, on Linux with some help from
//! the page (assets/sound.js).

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
fn plays(engine: bool, said: char, frames: bool) -> bool {
    said == 'L' || engine && (frames || said != 'S')
}

#[cfg(target_os = "linux")]
pub use linux::mute;
#[cfg(target_os = "linux")]
mod linux {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    use webkit2gtk::{UserContentInjectedFrames, UserContentManagerExt, UserScript, UserScriptInjectionTime, WebViewExt};
    use wry::WebViewExtUnix;

    use super::{plays, Sound};

    /// What is known about the page that is there.
    pub struct Page {
        /// Something no page can know.
        key: String,
        /// The engine says that it plays something.
        engine: Cell<bool>,
        /// What the script in it said last, and whether something can be heard in a frame.
        said: Cell<char>,
        frames: Cell<bool>,
        /// The toolbar is told in a moment.
        waits: Cell<bool>,
    }

    impl Page {
        pub fn new() -> Self {
            Page { key: wl_demo::random_name(), engine: Cell::new(false), said: Cell::new('?'), frames: Cell::new(false), waits: Cell::new(false) }
        }
        fn another(&self) {
            self.said.set('?');
            self.frames.set(false);
        }
    }

    impl Sound {
        /// A message from a page. Is it one of sound.js?
        pub fn heard(self: &Rc<Self>, message: &str) -> bool {
            let Some(rest) = message.strip_prefix("wlsound") else { return false };
            let Some(m) = rest.strip_prefix(self.page.key.as_str()) else { return true }; // (a page that tries)
            match m {
                "N" => self.page.another(),
                "F" => self.page.frames.set(true),
                "L" | "S" | "?" => self.page.said.set(m.chars().next().unwrap_or('?')),
                _ => return true,
            }
            self.settle();
            true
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
                me.server.tab_plays(me.tab_id, plays(p.engine.get(), p.said.get(), p.frames.get()));
            });
        }

        /// Hooks it up. False: this engine can't mute a tab.
        pub fn install(self: &Rc<Self>, webview: &wry::WebView) -> bool {
            let page = webview.webview();
            // (in frames too, which wry's own way of adding a script leaves out)
            if let Some(m) = page.user_content_manager() {
                let script = wl_demo::packed!("sound.js").text().replace("/*KEY*/", &self.page.key);
                m.add_script(&UserScript::new(&script, UserContentInjectedFrames::AllFrames, UserScriptInjectionTime::Start, &[], &[]));
            }
            let me = self.clone();
            page.connect_is_playing_audio_notify(move |p| {
                me.page.engine.set(p.is_playing_audio());
                me.settle();
            });
            let me = self.clone();
            page.connect_web_process_terminated(move |_, _| {
                me.page.engine.set(false);
                me.page.another();
                me.settle();
            });
            true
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
        for frames in [false, true] {
            assert!(plays(false, 'L', frames), "the engine is one change behind");
            assert!(plays(true, 'L', frames));
            assert!(plays(true, '?', frames), "in doubt a speaker");
            assert!(!plays(false, 'S', frames) && !plays(false, '?', frames), "nothing plays");
        }
        assert!(!plays(true, 'S', false), "all that plays was muted by the page");
        assert!(plays(true, 'S', true), "but not what is in a frame");
    }
}
