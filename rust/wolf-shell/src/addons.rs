//! Windows: add-ons in the engine (WebView2), and their little windows.
//!
//! WebView2 can load browser extensions but shows nothing of them: no toolbar buttons, no
//! windows of their own. WolfLite's toolbar lists them (chrome.html), and a click opens an
//! add-on's page here, in a webview laid over the top right of the page, as big as what is
//! in it, until you click anywhere else.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

use tao::event_loop::EventLoopProxy;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2BrowserExtension, ICoreWebView2Profile7, ICoreWebView2_13, COREWEBVIEW2_KEY_EVENT_KIND,
    COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN,
};
use webview2_com::{
    take_pwstr, AcceleratorKeyPressedEventHandler, BrowserExtensionEnableCompletedHandler, BrowserExtensionRemoveCompletedHandler,
    FocusChangedEventHandler, ProfileAddBrowserExtensionCompletedHandler, ProfileGetBrowserExtensionsCompletedHandler,
    WindowCloseRequestedEventHandler,
};
use windows::core::{Interface, HSTRING, PWSTR};
use windows::Win32::Foundation::BOOL;
use windows::Win32::System::WinRT::EventRegistrationToken;
use wl_demo::addons::EngineOp;
use wl_demo::ShellCommand;
use wry::WebViewExtWindows;

type Reply = Box<dyn FnOnce(Result<String, String>)>;

const TOO_OLD: &str = "add-ons need a newer Microsoft Edge WebView2. Windows Update brings it";

fn profile(webview: &wry::WebView) -> Option<ICoreWebView2Profile7> {
    unsafe { webview.controller().CoreWebView2().ok()?.cast::<ICoreWebView2_13>().ok()?.Profile().ok()?.cast().ok() }
}

fn id_of(e: &ICoreWebView2BrowserExtension) -> windows::core::Result<String> {
    let mut id = PWSTR::null();
    unsafe { e.Id(&mut id)? };
    Ok(take_pwstr(id))
}

/// Everything loaded, WolfLite's own add-ons and the two Microsoft builds in.
fn all(profile: &ICoreWebView2Profile7, then: impl FnOnce(Vec<ICoreWebView2BrowserExtension>) + 'static) {
    let handler = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |result, list| {
        let mut out = Vec::new();
        if let (Ok(()), Some(list)) = (result, list) {
            let mut n = 0u32;
            unsafe { list.Count(&mut n)? };
            for i in 0..n {
                out.push(unsafe { list.GetValueAtIndex(i)? });
            }
        }
        then(out);
        Ok(())
    }));
    let _ = unsafe { profile.GetBrowserExtensions(&handler) };
}

fn load(profile: &ICoreWebView2Profile7, dir: &Path, reply: Reply) {
    let reply = std::cell::RefCell::new(Some(reply));
    let handler = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |result, ext| {
        let answer = match (result, ext) {
            (Ok(()), Some(e)) => id_of(&e).map_err(|e| e.message()),
            _ => Err("the engine WolfLite runs on refused it. It may need something only its own browser has".to_string()),
        };
        if let Some(r) = reply.take() {
            r(answer);
        }
        Ok(())
    }));
    // (a failure to even start is reported by dropping the reply: the server says so)
    let _ = unsafe { profile.AddBrowserExtension(&HSTRING::from(dir.as_os_str()), &handler) };
}

fn enable(e: &ICoreWebView2BrowserExtension, on: bool, reply: Reply) {
    let reply = std::cell::RefCell::new(Some(reply));
    let handler = BrowserExtensionEnableCompletedHandler::create(Box::new(move |result| {
        if let Some(r) = reply.take() {
            r(result.map(|()| String::new()).map_err(|e| e.message()));
        }
        Ok(())
    }));
    let _ = unsafe { e.Enable(on, &handler) };
}

fn remove(e: &ICoreWebView2BrowserExtension, reply: Reply) {
    let reply = std::cell::RefCell::new(Some(reply));
    let handler = BrowserExtensionRemoveCompletedHandler::create(Box::new(move |result| {
        if let Some(r) = reply.take() {
            r(result.map(|()| String::new()).map_err(|e| e.message()));
        }
        Ok(())
    }));
    let _ = unsafe { e.Remove(&handler) };
}

/// Does what the Add-ons page asked for, and answers when it's done.
pub fn run(webview: &wry::WebView, op: EngineOp, reply: Sender<Result<String, String>>) {
    let answer: Reply = Box::new(move |r| {
        let _ = reply.send(r);
    });
    let Some(p) = profile(webview) else { return answer(Err(TOO_OLD.into())) };
    let (id, on) = match op {
        EngineOp::Load(dir) => return load(&p, &dir, answer),
        EngineOp::Remove(id) => (id, None),
        EngineOp::Enable(id, on) => (id, Some(on)),
    };
    all(&p, move |list| match (list.iter().find(|e| id_of(e).is_ok_and(|x| x == id)), on) {
        (Some(e), Some(on)) => enable(e, on, answer),
        (Some(e), None) => remove(e, answer),
        (None, None) => answer(Ok(String::new())), // gone already
        (None, Some(_)) => answer(Err("the engine doesn't have it any more. Remove it and add it again".into())),
    });
}

/// At start: the engine remembers what it had. Load what is missing, which happens when the
/// data folder was moved, and what has other files than it had. `want`: its id, its folder,
/// whether it is on, and whether its files are other ones. `renamed(old, new)` is told the id
/// it has now: another one if the folder is another one. Its data goes with the id.
pub fn sync(webview: &wry::WebView, want: Vec<(String, PathBuf, bool, bool)>, renamed: impl Fn(&str, &str) + Clone + 'static) {
    let Some(p) = profile(webview).filter(|_| !want.is_empty()) else { return };
    let q = p.clone();
    all(&p, move |list| {
        for (id, dir, on, stale) in want {
            let Some(e) = list.iter().find(|e| !stale && id_of(e).is_ok_and(|x| x == id)) else {
                let renamed = renamed.clone();
                load(&q, &dir, Box::new(move |r| match r {
                    Ok(new) => renamed(&id, &new),
                    Err(e) => eprintln!("WolfLite: an add-on could not be loaded: {e}"),
                }));
                continue;
            };
            let mut now = BOOL(0);
            if unsafe { e.IsEnabled(&mut now) }.is_ok() && now.as_bool() != on {
                enable(e, on, Box::new(|_| ()));
            }
        }
    });
}

/// In an add-on's window: how big its content is, reported when it changes. An add-on's
/// window has no size of its own; as in other browsers, the content is laid out as narrow
/// as it can be.
pub const MEASURE: &str = r#"(() => {
  if (location.protocol !== "chrome-extension:" || window !== top) return;
  const app = window.chrome.webview;   // now: some add-ons replace window.chrome later
  const start = () => {
    const h = document.documentElement;
    h.style.setProperty("width", "min-content", "important");
    h.style.setProperty("max-width", "800px", "important");
    h.style.setProperty("min-width", "0", "important");
    h.style.setProperty("height", "auto", "important");
    h.style.setProperty("outline", "1px solid rgba(128, 128, 128, .5)", "important");
    h.style.setProperty("outline-offset", "-1px", "important");
    let last = "";
    const tell = () => {
      const b = document.body, r = h.getBoundingClientRect(), s = b ? b.getBoundingClientRect() : r;
      const w = Math.ceil(Math.max(r.width, s.width)), t = Math.ceil(Math.max(r.height, s.bottom, b ? b.scrollHeight : 0)), m = w + "x" + t;
      if (m !== last && w > 0 && t > 0) app.postMessage("size " + (last = m));
    };
    new ResizeObserver(tell).observe(h);
    if (document.body) { new ResizeObserver(tell).observe(document.body); new MutationObserver(tell).observe(document.body, { childList: true, subtree: true, attributes: true, characterData: true }); }
    tell();
  };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", start); else start();
})();"#;

/// "size 320x410" from [`MEASURE`], within what other browsers allow a window like this.
pub fn size(message: &str) -> Option<(u32, u32)> {
    let (w, h) = message.strip_prefix("size ")?.split_once('x')?;
    Some((w.parse::<u32>().ok()?.clamp(120, 800), h.parse::<u32>().ok()?.clamp(40, 600)))
}

/// The window closes when you click elsewhere, press Escape, or the add-on closes it.
pub fn close_when_left(webview: &wry::WebView, proxy: EventLoopProxy<ShellCommand>) {
    let controller = webview.controller();
    let mut token = EventRegistrationToken::default();
    let closer = |proxy: &EventLoopProxy<ShellCommand>| {
        let proxy = proxy.clone();
        move || drop(proxy.send_event(ShellCommand::AddonWindow { url: None, right: 0 }))
    };
    unsafe {
        // It gets the focus once it is shown, and only then can lose it.
        let had = std::rc::Rc::new(std::cell::Cell::new(false));
        let has = had.clone();
        let got = FocusChangedEventHandler::create(Box::new(move |_, _| {
            has.set(true);
            Ok(())
        }));
        let _ = controller.add_GotFocus(&got, &mut token);
        let close = closer(&proxy);
        let left = FocusChangedEventHandler::create(Box::new(move |_, _| {
            if had.get() {
                close();
            }
            Ok(())
        }));
        let _ = controller.add_LostFocus(&left, &mut token);
        let close = closer(&proxy);
        let keys = AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let (mut kind, mut vk) = (COREWEBVIEW2_KEY_EVENT_KIND::default(), 0u32);
            args.KeyEventKind(&mut kind)?;
            args.VirtualKey(&mut vk)?;
            if kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN && vk == 0x1B {
                args.SetHandled(true)?;
                close();
            }
            Ok(())
        }));
        let _ = controller.add_AcceleratorKeyPressed(&keys, &mut token);
        if let Ok(core) = controller.CoreWebView2() {
            let close = closer(&proxy);
            let asked = WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
                close();
                Ok(())
            }));
            let _ = core.add_WindowCloseRequested(&asked, &mut token);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_add_ons_window_is_kept_to_a_sensible_size() {
        assert_eq!(size("size 320x410"), Some((320, 410)));
        assert_eq!(size("size 9000x9000"), Some((800, 600)));
        assert_eq!(size("size 1x1"), Some((120, 40)));
        for bad in ["", "size", "size 3", "size axb", "320x410", "size -5x10"] {
            assert_eq!(size(bad), None, "{bad}");
        }
    }
}
