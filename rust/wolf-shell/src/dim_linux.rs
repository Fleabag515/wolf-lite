//! Linux: the page dimmer (assets/dim.js) runs in every frame, in a script world of its own.
//! A page sees nothing of it, and can't tell it what to do. WolfLite gives each frame the
//! setting itself: the script asks with the setting it has, and is answered once that is not
//! (or no longer) the one the user chose. So a frame in a frame, one that another site made
//! and one inside a web component all hear of a change at once. A question that waits keeps the
//! whole frame in memory, so none may wait for a frame that is gone: see `Tab::add`.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use gtk::glib::{self, gobject_ffi, prelude::*, translate::*};
use javascriptcore::{Value, ValueExt};
use webkit2gtk::{LoadEvent, UserContentInjectedFrames, UserContentManager, UserContentManagerExt, UserScript, UserScriptInjectionTime, WebViewExt};
use webkit2gtk_sys as webkit;
use wry::WebViewExtUnix;

const WORLD: &str = "wolflite-dim";
const NAME: &str = "wlDim";

/// The setting, as the script writes it: percent and whether pictures are dimmed too.
type Setting = (u8, bool);

/// A question of a frame that has no answer yet. (WebKit lets go of what asked if this is dropped.)
struct Question(*mut webkit::WebKitScriptMessageReply, Value, /* which frame */ String);
impl Question {
    fn answer(&self, (level, media): Setting) {
        let Some(context) = self.1.context() else { return };
        let value = Value::new_string(&context, Some(&format!("{level},{}", media as u8)));
        unsafe { webkit::webkit_script_message_reply_return_value(self.0, value.to_glib_none().0) };
    }
}
impl Drop for Question {
    fn drop(&mut self) {
        unsafe { webkit::webkit_script_message_reply_unref(self.0) };
    }
}

struct Tab {
    manager: glib::WeakRef<UserContentManager>,
    script: UserScript,
    asked: Vec<Question>,
    most: usize,
}

/// So many may wait before those of frames that are gone are looked for.
const MANY: usize = 20;

impl Tab {
    /// A frame says when it goes, but one that may run no script of its own can't. So when there are
    /// twice as many as there were, all are to be answered: those that are still there ask again.
    fn add(&mut self, question: Question) -> Vec<Question> {
        self.asked.push(question);
        if self.asked.len() <= self.most {
            return Vec::new();
        }
        self.most = usize::MAX; // (until they have asked again)
        let manager = self.manager.clone();
        glib::timeout_add_local_once(Duration::from_millis(300), move || {
            if let Some(m) = manager.upgrade() {
                of(&m, |t| t.most = MANY.max(2 * t.asked.len()));
            }
        });
        std::mem::take(&mut self.asked)
    }
}

thread_local! {
    static NOW: Cell<Setting> = const { Cell::new((0, false)) };
    /// Those that are open.
    static TABS: RefCell<Vec<Tab>> = const { RefCell::new(Vec::new()) };
}

fn of<T>(manager: &UserContentManager, does: impl FnOnce(&mut Tab) -> T) -> Option<T> {
    TABS.with_borrow_mut(|tabs| tabs.iter_mut().find(|t| t.manager.upgrade().as_ref() == Some(manager)).map(does))
}

/// (A new page or frame starts with the setting, so that it is dimmed from the beginning.)
fn script((level, media): Setting) -> UserScript {
    let source = format!("window.WL_DIM={level};window.WL_DIM_MEDIA={media};{}", crate::packed!("dim.js").text());
    UserScript::for_world(&source, UserContentInjectedFrames::AllFrames, UserScriptInjectionTime::Start, WORLD, &[], &[])
}

/// Runs the dimmer in a new tab.
pub fn install(webview: &wry::WebView, level: u8, media: bool) {
    let page = webview.webview();
    let Some(manager) = page.user_content_manager() else { return };
    NOW.set((level, media));
    let script = script((level, media));
    manager.add_script(&script);
    let me = manager.downgrade();
    manager.connect_local(&format!("script-message-with-reply-received::{NAME}"), false, move |v| {
        let said = v[1].get::<Value>().ok()?;
        let reply = unsafe { gobject_ffi::g_value_dup_boxed(v[2].to_glib_none().0) } as *mut webkit::WebKitScriptMessageReply;
        let now = NOW.get();
        // "level,media,frame", or "bye,frame".
        let text = said.to_str().to_string();
        let (what, frame) = text.rsplit_once(',').unwrap_or((&text, ""));
        let question = Question(reply, said, frame.to_string());
        // (answered outside of of(): it may come back here)
        let done = if what != format!("{},{}", now.0, now.1 as u8) {
            question.answer(now);
            me.upgrade().and_then(|m| of(&m, |t| if what == "bye" { t.asked.extract_if(.., |q| q.2 == frame).collect() } else { Vec::new() }))
        } else {
            me.upgrade().and_then(|m| of(&m, |t| t.add(question)))
        };
        done.iter().flatten().for_each(|q| q.answer(now));
        Some(true.to_value())
    });
    manager.register_script_message_handler_with_reply(NAME, WORLD);
    // The frames of the page before are gone, and won't need an answer.
    let me = manager.downgrade();
    page.connect_load_changed(move |_, event| {
        if event == LoadEvent::Committed {
            if let Some(me) = me.upgrade() {
                of(&me, |t| std::mem::take(&mut t.asked));
            }
        }
    });
    TABS.with_borrow_mut(|tabs| {
        tabs.retain(|t| t.manager.upgrade().is_some());
        tabs.push(Tab { manager: manager.downgrade(), script, asked: Vec::new(), most: MANY });
    });
}

/// The user changed the setting: tells every page and frame, and those that come later start with it.
pub fn set(level: u8, media: bool) {
    let now = (level, media);
    NOW.set(now);
    let asked: Vec<_> = TABS.with_borrow_mut(|tabs| {
        tabs.retain(|t| t.manager.upgrade().is_some());
        tabs.iter_mut()
            .flat_map(|t| {
                if let Some(m) = t.manager.upgrade() {
                    m.remove_script(&t.script);
                    t.script = script(now);
                    m.add_script(&t.script);
                }
                std::mem::take(&mut t.asked)
            })
            .collect()
    });
    asked.iter().for_each(|q| q.answer(now));
}
