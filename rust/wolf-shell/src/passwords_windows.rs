//! Windows: how passwords.rs gets at the pages (WebView2), the clipboard and the screen lock.
//!
//! What runs in a website does so in a script world of its own, which only the engine's developer
//! tools protocol offers: the page's scripts see nothing of it. Each step names the world it is
//! for by a number, and that is gone once the page is: nothing reaches the one after it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{json, Value};
use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2, ICoreWebView2_2};
use webview2_com::{take_pwstr, CallDevToolsProtocolMethodCompletedHandler, DOMContentLoadedEventHandler, DevToolsProtocolEventReceivedEventHandler, WebMessageReceivedEventHandler};
use windows::core::{w, Interface, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::WinRT::EventRegistrationToken;
use wl_vault::Secret;
use wry::WebViewExtWindows;
use zeroize::{Zeroize, Zeroizing};

use crate::passwords::{self, To};
use crate::{own_page, TabEntry, Win};

/// How a message to the vault begins (wlVault in api.js).
const ASKS: &str = "wlvault";
/// The script world, and the function in it that only it has.
const WORLD: &str = "wolflite";
const SEND: &str = "wlLoginSaid";

thread_local! {
    static REPLIES: RefCell<HashMap<To, (ICoreWebView2, u64)>> = RefCell::default();
}

fn core(webview: &wry::WebView) -> Option<ICoreWebView2> {
    unsafe { webview.controller().CoreWebView2() }.ok()
}

fn source(core: &ICoreWebView2) -> String {
    let mut page = PWSTR::null();
    unsafe { core.Source(&mut page) }.map(|()| take_pwstr(page)).unwrap_or_default()
}

// ---- who asks

/// For the toolbar.
pub fn listen(webview: &wry::WebView, win: u64) {
    hear(webview, win, true);
}

fn hear(webview: &wry::WebView, win: u64, toolbar: bool) {
    let Some(core) = core(webview) else { return };
    let heard = WebMessageReceivedEventHandler::create(Box::new(move |core, args| {
        let (Some(core), Some(args)) = (core, args) else { return Ok(()) };
        let (mut text, mut from) = (PWSTR::null(), PWSTR::null());
        // (only the page itself is heard here, and never a frame in it)
        if unsafe { args.TryGetWebMessageAsString(&mut text) }.is_err() {
            return Ok(());
        }
        let text = Zeroizing::new(take_pwstr(text));
        let Some(asked) = text.strip_prefix(ASKS).filter(|t| t.len() < 1024 * 1024) else { return Ok(()) };
        unsafe { args.Source(&mut from)? };
        let from = take_pwstr(from);
        let Some(who) = passwords::asker(toolbar, own_page(&from)) else { return Ok(()) };
        let Some(i) = serde_json::from_str::<Numbered>(asked).ok().map(|n| n.i) else { return Ok(()) };
        thread_local!(static LAST: std::cell::Cell<u64> = const { std::cell::Cell::new(0) });
        let to = LAST.with(|l| l.replace(l.get() + 1)) + 1;
        REPLIES.with(|r| r.borrow_mut().insert(to, (core, i)));
        passwords::heard(win, Some(who), asked.to_owned(), to);
        Ok(())
    }));
    if let Err(e) = unsafe { core.add_WebMessageReceived(&heard, &mut EventRegistrationToken::default()) } {
        eprintln!("WolfLite: passwords: {e}");
    }
}

#[derive(serde::Deserialize)]
struct Numbered {
    i: u64,
}

pub fn reply(to: To, text: Zeroizing<String>) {
    let Some((core, i)) = REPLIES.with(|r| r.borrow_mut().remove(&to)) else { return };
    // (If another page is there by now, it gets nothing: it may not ask, or has another origin.)
    if own_page(&source(&core)).is_none() {
        return;
    }
    let own = json!(crate::port::own_base());
    let js = Zeroizing::new(format!("if(location.origin==={own})window.postMessage({{wlVault:{i},text:{}}},{own})", json!(&*text)));
    in_world(&core, js, |_| {});
}

// ---- in a page

type Done = Box<dyn FnOnce(Option<Value>)>;

fn ask_engine(core: &ICoreWebView2, method: &str, mut what: Value, done: Done) {
    let mut text = what.to_string();
    if let Some(Value::String(js)) = what.get_mut("expression") {
        js.zeroize();
    }
    let wide = HSTRING::from(&text);
    text.zeroize();
    let done = std::rc::Rc::new(RefCell::new(Some(done)));
    let d = done.clone();
    let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, answer| {
        if let Some(done) = d.take() {
            done(result.ok().and_then(|()| serde_json::from_str(&answer).ok()));
        }
        Ok(())
    }));
    if unsafe { core.CallDevToolsProtocolMethod(&HSTRING::from(method), &wide, &handler) }.is_err() {
        if let Some(done) = done.take() {
            done(None);
        }
    }
}

/// Runs this in WolfLite's own script world of the page (its main frame) that is there now.
fn in_world(core: &ICoreWebView2, js: Zeroizing<String>, done: impl FnOnce(Option<String>) + 'static) {
    let (one, two) = (core.clone(), core.clone());
    ask_engine(core, "Page.getFrameTree", json!({}), Box::new(move |tree| {
        let Some(frame) = tree.as_ref().and_then(|t| t["frameTree"]["frame"]["id"].as_str()) else { return done(None) };
        ask_engine(&one, "Page.createIsolatedWorld", json!({ "frameId": frame, "worldName": WORLD }), Box::new(move |world| {
            let Some(id) = world.as_ref().and_then(|w| w["executionContextId"].as_i64()) else { return done(None) };
            ask_engine(&two, "Runtime.evaluate", json!({ "expression": &*js, "contextId": id, "returnByValue": true, "userGesture": false }), Box::new(move |r| {
                done(r.as_ref().and_then(|r| r["result"]["value"].as_str()).map(str::to_owned));
            }));
        }));
    }));
}

pub fn in_page(tab: &TabEntry, js: &str, done: impl FnOnce(Option<String>) + 'static) {
    match core(&tab.webview) {
        Some(core) => in_world(&core, Zeroizing::new(js.to_owned()), done),
        None => done(None),
    }
}

pub fn shown(w: &Win, tab: u64) -> String {
    w.tabs.get(&tab).and_then(|e| core(&e.webview)).map(|c| source(&c)).unwrap_or_default()
}

/// For a tab: what its own pages ask, and what login.js notices in websites.
pub fn hear_logins(webview: &wry::WebView, win: u64, tab: u64) {
    hear(webview, win, false);
    let Some(core) = core(webview).filter(|_| !wl_demo::is_private()) else { return };
    ask_engine(&core, "Runtime.addBinding", json!({ "name": SEND, "executionContextName": WORLD }), Box::new(|_| {}));
    let heard = DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        let mut text = PWSTR::null();
        unsafe { args.ParameterObjectAsJson(&mut text)? };
        let text = Zeroizing::new(take_pwstr(text));
        let Ok(mut said) = serde_json::from_str::<Value>(&text) else { return Ok(()) };
        if said["name"] == SEND {
            if let Value::String(s) = said["payload"].take() {
                passwords::said(tab, s);
            }
        }
        Ok(())
    }));
    let come = DOMContentLoadedEventHandler::create(Box::new(move |core, _| {
        let Some(core) = core else { return Ok(()) };
        if let Some(js) = passwords::watcher(&source(&core), &format!("(t)=>{SEND}(t)")) {
            in_world(&core, Zeroizing::new(js), |_| {});
        }
        Ok(())
    }));
    let mut token = EventRegistrationToken::default();
    let done = unsafe {
        core.GetDevToolsProtocolEventReceiver(w!("Runtime.bindingCalled")).and_then(|r| r.add_DevToolsProtocolEventReceived(&heard, &mut token))
            .and_then(|()| core.cast::<ICoreWebView2_2>()).and_then(|c| c.add_DOMContentLoaded(&come, &mut token))
    };
    if let Err(e) = done {
        eprintln!("WolfLite: no offers to save passwords: {e}");
    }
}

// ---- the clipboard

struct Clipboard;
impl Clipboard {
    fn open() -> Option<Self> {
        // (another program may have it open for a moment)
        (0..10).find_map(|_| {
            let it = unsafe { OpenClipboard(HWND::default()) }.ok().map(|()| Clipboard);
            if it.is_none() {
                std::thread::sleep(Duration::from_millis(20));
            }
            it
        })
    }
    fn put(&self, format: u32, bytes: &[u8]) -> Option<()> {
        unsafe {
            let m = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).ok()?;
            let to = GlobalLock(m);
            if to.is_null() {
                let _ = GlobalFree(m);
                return None;
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), to.cast(), bytes.len());
            let _ = GlobalUnlock(m);
            if SetClipboardData(format, HANDLE(m.0)).is_err() {
                let _ = GlobalFree(m);
                return None;
            }
        }
        Some(())
    }
}
impl Drop for Clipboard {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

/// Puts it on the clipboard, kept out of its history and of other computers, and takes it off
/// again if it is still there.
pub fn copy(text: Secret, keep: Duration) {
    const UNICODE_TEXT: u32 = 13;
    let mut bytes = Zeroizing::new(Vec::with_capacity(text.expose().len() * 2 + 2));
    for u in text.expose().encode_utf16().chain([0]) {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    {
        let Some(c) = Clipboard::open() else { return };
        let _ = unsafe { EmptyClipboard() };
        let mark = |name: PCWSTR, c: &Clipboard| c.put(unsafe { RegisterClipboardFormatW(name) }, &0u32.to_le_bytes());
        mark(w!("ExcludeClipboardContentFromMonitorProcessing"), &c);
        mark(w!("CanIncludeInClipboardHistory"), &c);
        mark(w!("CanUploadToCloudClipboard"), &c);
        c.put(UNICODE_TEXT, &bytes);
    }
    let now = unsafe { GetClipboardSequenceNumber() };
    std::thread::spawn(move || {
        std::thread::sleep(keep);
        if unsafe { GetClipboardSequenceNumber() } == now {
            if let Some(_c) = Clipboard::open() {
                let _ = unsafe { EmptyClipboard() };
            }
        }
    });
}

// ---- files, and the screen

pub fn choose_file(w: &Win, done: impl FnOnce(Option<PathBuf>) + Send + 'static) {
    use tao::platform::windows::WindowExtWindows;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{Common::COMDLG_FILTERSPEC, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH};
    let owner = w.window.hwnd();
    std::thread::spawn(move || {
        let file = unsafe {
            let here = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let chosen = (|| {
                let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
                d.SetTitle(w!("The file with your passwords"))?;
                d.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: w!("Exported passwords"), pszSpec: w!("*.csv;*.json;*.zip") }, COMDLG_FILTERSPEC { pszName: w!("All files"), pszSpec: w!("*.*") }])?;
                d.Show(HWND(owner as _))?;
                let name = d.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
                let text = name.to_string();
                CoTaskMemFree(Some(name.0 as _));
                windows::core::Result::Ok(text.unwrap_or_default())
            })();
            if here {
                CoUninitialize();
            }
            chosen
        };
        done(file.ok().filter(|f| !f.is_empty()).map(PathBuf::from));
    });
}

pub fn downloads() -> PathBuf {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    let known = unsafe {
        SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None).ok().and_then(|p| {
            let text = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as _));
            text
        })
    };
    known.map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join("Downloads"))
}

/// (It is asked for now and then: see below.)
pub fn lock_with_the_screen() {}

pub fn screen_is_locked() -> bool {
    use windows::Win32::System::RemoteDesktop::*;
    let (mut info, mut len) = (PWSTR::null(), 0u32);
    unsafe {
        if WTSQuerySessionInformationW(WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut info, &mut len).is_err() || info.is_null() {
            return false;
        }
        let it = &*(info.0 as *const WTSINFOEXW);
        let locked = it.Level == 1 && it.Data.WTSInfoExLevel1.SessionFlags == WTS_SESSIONSTATE_LOCK as i32;
        WTSFreeMemory(info.0 as _);
        locked
    }
}
