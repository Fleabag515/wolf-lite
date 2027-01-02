//! Linux: how passwords.rs gets at the pages (WebKitGTK), the clipboard and the screen lock.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use glib::gobject_ffi;
use glib::translate::{from_glib_none, ToGlibPtr};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use javascriptcore::ValueExt;
use webkit2gtk::{UserContentManagerExt, WebViewExt};
use webkit2gtk_sys as ffi;
use wl_vault::Secret;
use wry::WebViewExtUnix;
use zeroize::{Zeroize, Zeroizing};

use crate::passwords::{self, Choose, To};
use crate::tab_events_linux::ICON_WORLD as WORLD;
use crate::{scheme_linux, TabEntry, Win};

thread_local! {
    /// Who waits for an answer: a promise of the script that asked, and of nothing else.
    static REPLIES: RefCell<HashMap<To, (*mut ffi::WebKitScriptMessageReply, javascriptcore::Context)>> = RefCell::default();
    static COPIED: RefCell<Option<Rc<Zeroizing<String>>>> = RefCell::default();
    static DIALOG: RefCell<Option<gtk::FileChooserNative>> = RefCell::default();
}

struct Listener {
    win: u64,
    toolbar: bool,
    page: glib::WeakRef<webkit2gtk::WebView>,
}

/// Lets LiteWolf's own pages in this webview ask (wlVault in api.js). Any page in it can send a
/// message, so what counts is the address of the page that is there, and the key that is only in
/// LiteWolf's own pages: a small window that a website opened shares this with its tab.
pub fn listen(webview: &wry::WebView, win: u64, toolbar: bool) {
    let page = webview.webview();
    let Some(manager) = page.user_content_manager() else { return };
    let data = Box::into_raw(Box::new(Listener { win, toolbar, page: page.downgrade() }));
    unsafe extern "C" fn drop_it(data: glib::ffi::gpointer, _: *mut gobject_ffi::GClosure) {
        drop(Box::from_raw(data as *mut Listener));
    }
    // (webkit2gtk-rs leaves this signal out.)
    unsafe {
        gobject_ffi::g_signal_connect_data(
            manager.as_ptr().cast(),
            c"script-message-with-reply-received::wlVault".as_ptr(),
            Some(std::mem::transmute::<*const (), unsafe extern "C" fn()>(asked as *const ())),
            data.cast(),
            Some(drop_it),
            0,
        );
        ffi::webkit_user_content_manager_register_script_message_handler_with_reply(manager.to_glib_none().0, c"wlVault".as_ptr(), std::ptr::null());
    }
}

/// Before it closes: what its page still says by then isn't for anybody.
pub fn hear_no_more(webview: &wry::WebView) {
    if let Some(m) = webview.webview().user_content_manager() {
        m.unregister_script_message_handler("wlVault");
    }
}

unsafe extern "C" fn asked(
    _: *mut ffi::WebKitUserContentManager,
    message: *mut javascriptcore_rs_sys::JSCValue,
    reply: *mut ffi::WebKitScriptMessageReply,
    data: glib::ffi::gpointer,
) -> glib::ffi::gboolean {
    thread_local!(static LAST: std::cell::Cell<u64> = const { std::cell::Cell::new(0) });
    let listener = &*(data as *const Listener);
    let message: javascriptcore::Value = from_glib_none(message);
    let Some(context) = message.context() else { return glib::ffi::GFALSE };
    let to = LAST.with(|l| l.replace(l.get() + 1)) + 1;
    REPLIES.with(|r| r.borrow_mut().insert(to, (ffi::webkit_script_message_reply_ref(reply), context)));
    let text = if message.is_string() { message.to_string() } else { String::new() };
    let shown = listener.page.upgrade().map(|p| scheme_linux::shown(&p)).unwrap_or_default();
    let has_key = text.len() < passwords::LONGEST && serde_json::from_str::<HasKey>(&text).is_ok_and(|k| wl_demo::own::is_key(&k.key));
    let who = passwords::asker(listener.toolbar, wl_demo::own::path(&shown)).filter(|_| has_key);
    passwords::heard(listener.win, who, text, to);
    glib::ffi::GTRUE
}

#[derive(serde::Deserialize)]
struct HasKey {
    #[serde(rename = "pageKey")]
    key: String,
}

pub fn reply(to: To, text: Zeroizing<String>) {
    let Some((reply, context)) = REPLIES.with(|r| r.borrow_mut().remove(&to)) else { return };
    let value = javascriptcore::Value::new_string(&context, Some(&text));
    unsafe {
        ffi::webkit_script_message_reply_return_value(reply, value.to_glib_none().0);
        ffi::webkit_script_message_reply_unref(reply);
    }
}

/// How login.js hands over what it noticed: only its own script world has this.
pub const SEND: &str = "(t)=>window.webkit.messageHandlers.wlLogin.postMessage(t)";

pub fn hear_logins(webview: &wry::WebView, tab: u64) {
    let Some(m) = webview.webview().user_content_manager() else { return };
    m.connect_script_message_received(Some("wlLogin"), move |_, said| {
        if let Some(said) = said.js_value().filter(ValueExt::is_string) {
            passwords::said(tab, said.to_string());
        }
    });
    m.register_script_message_handler_in_world("wlLogin", WORLD);
}

pub fn shown(w: &Win, tab: u64) -> String {
    w.tabs.get(&tab).map(|e| scheme_linux::shown(&e.webview.webview())).unwrap_or_default()
}

/// Runs this in the page, in a script world of its own.
pub fn in_page(tab: &TabEntry, js: &str, done: impl FnOnce(Option<String>) + 'static) {
    tab.guard.ran();
    tab.webview.webview().evaluate_javascript(js, Some(WORLD), None, gio::Cancellable::NONE, move |r| {
        done(r.ok().filter(ValueExt::is_string).map(|v| v.to_string()));
    });
}

/// Puts it on the clipboard, marked as a secret for the programs that keep a list of what was
/// copied, and takes it off again.
pub fn copy(text: Secret, keep: Duration) {
    let Some(clipboard) = gdk::Display::default().and_then(|d| gtk::Clipboard::default(&d)) else { return };
    let it = Rc::new(Zeroizing::new(text.expose().to_owned()));
    let targets: Vec<gtk::TargetEntry> = ["UTF8_STRING", "text/plain;charset=utf-8", "STRING", "TEXT", "text/plain"].iter().map(|t| gtk::TargetEntry::new(t, gtk::TargetFlags::empty(), 0)).chain([gtk::TargetEntry::new("x-kde-passwordManagerHint", gtk::TargetFlags::empty(), 1)]).collect();
    let weak = Rc::downgrade(&it);
    let set = clipboard.set_with_data(&targets, move |_, out, what| {
        if what == 1 {
            out.set(&out.target(), 8, b"secret");
        } else if let Some(text) = weak.upgrade() {
            out.set_text(&text);
        }
    });
    if !set {
        return;
    }
    COPIED.with(|c| c.replace(Some(it.clone())));
    glib::timeout_add_local_once(keep, move || {
        // (not if something else was copied since, here or in another program)
        let last = COPIED.with(|c| c.borrow().as_ref().is_some_and(|c| Rc::ptr_eq(c, &it)));
        if last {
            let mut now = clipboard.wait_for_text().map(String::from).unwrap_or_default();
            if now == **it {
                clipboard.clear();
            }
            now.zeroize();
            COPIED.with(|c| c.replace(None));
        }
    });
}

pub fn choose_file(w: &Win, what: Choose, done: impl FnOnce(Option<PathBuf>) + Send + 'static) {
    use tao::platform::unix::WindowExtUnix;
    // FOR TESTS ONLY: the file that is chosen, and the file with the name of the folder in it.
    let for_a_test = |name: &str| std::env::var_os(name).filter(|_| crate::port::is_tested()).map(PathBuf::from);
    if what == Choose::Folder {
        if let Some(file) = for_a_test("WOLFLITE_TEST_FOLDER") {
            return done(std::fs::read_to_string(file).ok().filter(|f| !f.is_empty()).map(PathBuf::from));
        }
    } else if let Some(file) = for_a_test("WOLFLITE_TEST_FILE") {
        return done(Some(file));
    }
    if DIALOG.with(|d| d.borrow().is_some()) {
        return done(None); // (one is open already)
    }
    let (title, action, open) = match what {
        Choose::Copy => ("Your encrypted copy", gtk::FileChooserAction::Open, "Open"),
        Choose::Passwords => ("The file with your passwords", gtk::FileChooserAction::Open, "Open"),
        Choose::Folder => ("A folder for your backups", gtk::FileChooserAction::SelectFolder, "Choose"),
    };
    let d = gtk::FileChooserNative::new(Some(title), Some(w.window.gtk_window()), action, Some(open), Some("Cancel"));
    let kinds: &[(&str, &[&str])] = match what {
        Choose::Copy => &[("Encrypted copies", &["*.wolfvault"]), ("All files", &["*"])],
        Choose::Passwords => &[("Exported passwords", &["*.csv", "*.json", "*.zip", "*.txt", "*.CSV", "*.TXT"]), ("All files", &["*"])],
        Choose::Folder => &[],
    };
    for (name, patterns) in kinds {
        let f = gtk::FileFilter::new();
        f.set_name(Some(*name));
        patterns.iter().for_each(|p| f.add_pattern(p));
        d.add_filter(f);
    }
    let done = RefCell::new(Some(done));
    d.connect_response(move |d, r| {
        if let Some(done) = done.take() {
            done(d.filename().filter(|_| r == gtk::ResponseType::Accept));
        }
        // (not while it is telling us)
        glib::idle_add_local_once(|| drop(DIALOG.take()));
    });
    d.show();
    DIALOG.replace(Some(d));
}

pub fn downloads() -> PathBuf {
    glib::user_special_dir(glib::UserDirectory::Downloads).unwrap_or_else(|| glib::home_dir().join("Downloads"))
}

/// Has the vault locked when the screen is, or when the computer goes to sleep.
pub fn lock_with_the_screen() {
    let hear = |bus: gio::BusType, interface: &'static str, member: &'static str| {
        gio::bus_get(bus, gio::Cancellable::NONE, move |bus| {
            let Ok(bus) = bus else { return };
            bus.signal_subscribe(None, Some(interface), Some(member), None, None, gio::DBusSignalFlags::NONE, |_, _, _, _, _, more| {
                if more.try_child_value(0).is_none_or(|v| v.get::<bool>() == Some(true)) {
                    passwords::lock();
                }
            });
            std::mem::forget(bus); // (it ends with the program)
        });
    };
    for name in ["org.freedesktop.ScreenSaver", "org.cinnamon.ScreenSaver", "org.gnome.ScreenSaver", "org.mate.ScreenSaver", "org.xfce.ScreenSaver"] {
        hear(gio::BusType::Session, name, "ActiveChanged");
    }
    hear(gio::BusType::System, "org.freedesktop.login1.Manager", "PrepareForSleep");
    hear(gio::BusType::System, "org.freedesktop.login1.Session", "Lock");
}

/// (It says so itself: see above.)
pub fn screen_is_locked() -> bool {
    false
}
