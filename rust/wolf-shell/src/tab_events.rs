//! Windows: things a tab's WebView2 would otherwise handle on its own.
//!
//! - **Fullscreen.** When a page asks for fullscreen (a YouTube video, say), WebView2
//!   only fills the webview, which left the video inside the window under the
//!   toolbar. The shell is told, and makes the window cover the screen.
//! - **Keyboard shortcuts.** While a page has focus, the page's webview gets every
//!   key, so the toolbar's Ctrl+T, Ctrl+W and Ctrl+L did nothing. WebView2 shows the
//!   app each shortcut key before the page sees it (AcceleratorKeyPressed). These
//!   (and Ctrl+Shift+T) are passed on to the toolbar, and the page never sees them. A page can't
//!   fake this event or stop it. Ctrl+R, F5 and Alt+arrows are left to WebView2,
//!   which already reloads and goes back or forward.
//! - **Links that open a new window** (target=_blank, window.open). WebView2 would
//!   open a bare window with no toolbar, ad blocking or dimming. They open as a
//!   WolfLite tab instead, and so do pages an add-on opens. A window the site asks for at a set size or position stays
//!   a pop-up window, as in other browsers, because sign-in windows report back to
//!   the page that opened them. A window a site opens without you clicking anything
//!   is blocked: WebView2 has no pop-up blocker of its own. So are pop-up ads you did
//!   click for, as the page has it, and going to an ad without being asked
//!   (popup_guard.rs).
//! - **Address changes without a new page.** YouTube and many other sites go to the
//!   next video or page by changing the address themselves (history.pushState), and
//!   no new page loads, so the address bar kept showing the first page you opened
//!   there. The shell is told each new address (SourceChanged), and it's recorded in
//!   history like any page you visit. A jump within a page (#section) only updates
//!   the address bar.
//! - **Addresses without encryption.** A page that goes to one is stopped, and the tab goes to
//!   the same with https (wl_demo::https_first), which is told how that ends.
//! - **Zoom.** WolfLite remembers it for each site, with steps of its own. The keys are
//!   taken before the page sees them. Ctrl and the wheel are the engine's, after the page had
//!   its turn: it says that it zoomed (ZoomFactorChanged), and its level is replaced by
//!   WolfLite's next one. A level the engine applies by itself is put right.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2, ICoreWebView2Controller, ICoreWebView2Frame2, ICoreWebView2NavigationCompletedEventArgs2, ICoreWebView2NavigationStartingEventArgs3, ICoreWebView2WebMessageReceivedEventArgs,
    ICoreWebView2_10, ICoreWebView2_14, ICoreWebView2_4, ICoreWebView2_5, COREWEBVIEW2_SERVER_CERTIFICATE_ERROR_ACTION_CANCEL, COREWEBVIEW2_WEB_ERROR_STATUS,
    COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_COMMON_NAME_IS_INCORRECT, COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_EXPIRED, COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_IS_INVALID,
    COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_REVOKED, COREWEBVIEW2_WEB_ERROR_STATUS_CLIENT_CERTIFICATE_CONTAINS_ERRORS, COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_ABORTED,
    COREWEBVIEW2_WEB_ERROR_STATUS_DISCONNECTED, COREWEBVIEW2_WEB_ERROR_STATUS_HOST_NAME_NOT_RESOLVED, COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED,
    COREWEBVIEW2_WEB_ERROR_STATUS_UNEXPECTED_ERROR, COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN, COREWEBVIEW2_WEB_ERROR_STATUS_VALID_AUTHENTICATION_CREDENTIALS_REQUIRED,
    COREWEBVIEW2_WEB_ERROR_STATUS_VALID_PROXY_AUTHENTICATION_REQUIRED,
    COREWEBVIEW2_NAVIGATION_KIND, COREWEBVIEW2_NAVIGATION_KIND_NEW_DOCUMENT,
    COREWEBVIEW2_KEY_EVENT_KIND, COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN, COREWEBVIEW2_PHYSICAL_KEY_STATUS,
};
use webview2_com::{
    take_pwstr, CallDevToolsProtocolMethodCompletedHandler, AcceleratorKeyPressedEventHandler, ContainsFullScreenElementChangedEventHandler,
    FrameCreatedEventHandler, FrameWebMessageReceivedEventHandler, NavigationStartingEventHandler, WebMessageReceivedEventHandler,
    NewWindowRequestedEventHandler, SourceChangedEventHandler, ZoomFactorChangedEventHandler,
    BasicAuthenticationRequestedEventHandler, ClientCertificateRequestedEventHandler, ContentLoadingEventHandler, NavigationCompletedEventHandler, ServerCertificateErrorDetectedEventHandler,
};
use windows::core::{w, Interface, HSTRING, PWSTR};
use windows::Win32::Foundation::{BOOL, HWND, POINT};
use windows::Win32::System::WinRT::EventRegistrationToken;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyState, VIRTUAL_KEY, VK_CONTROL, VK_MENU, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, IsChild, WindowFromPoint};
use wl_demo::blocking::host;
use wl_demo::https_first::Why;
use wl_demo::{reputation, ServerHandle};
use wry::WebViewExtWindows;

use crate::{address_change, popup_guard::Guard, secure_first::Attempts, shortcuts::{shortcut, zoom_key}};

/// How a new window that a page may open does.
#[derive(Debug, PartialEq, Eq)]
pub enum NewWindow {
    /// Open the address as a WolfLite tab.
    Tab,
    /// Let WebView2 open its own pop-up window.
    Popup,
}

/// `insecure`: it is to be tried with https first, which only happens in a tab.
pub fn new_window(uri: &str, sized: bool, insecure: bool) -> NewWindow {
    let l = uri.to_ascii_lowercase();
    if insecure || !sized && (l.starts_with("http://") || l.starts_with("https://") || l.starts_with("chrome-extension://")) {
        NewWindow::Tab
    } else {
        NewWindow::Popup
    }
}

fn page_of(core: Option<&ICoreWebView2>) -> String {
    let mut page = PWSTR::null();
    core.and_then(|c| unsafe { c.Source(&mut page) }.ok()).map(|()| take_pwstr(page)).unwrap_or_default()
}

/// How a way ended that led to no page, as WebView2 tells it.
#[derive(Debug, PartialEq, Eq)]
enum Ending {
    /// The site did answer.
    Answered,
    /// No fault of the site: you stopped it, there is no such name, or you are offline.
    Over,
    /// A download, or an error: the error page shows which.
    Unclear,
    Failed(Why),
}

fn ending(status: COREWEBVIEW2_WEB_ERROR_STATUS, http: i32) -> Ending {
    match status {
        _ if http != 0 => Ending::Answered,
        COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_COMMON_NAME_IS_INCORRECT
        | COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_EXPIRED
        | COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_IS_INVALID
        | COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_REVOKED
        | COREWEBVIEW2_WEB_ERROR_STATUS_CLIENT_CERTIFICATE_CONTAINS_ERRORS => Ending::Failed(Why::Certificate),
        COREWEBVIEW2_WEB_ERROR_STATUS_HOST_NAME_NOT_RESOLVED
        | COREWEBVIEW2_WEB_ERROR_STATUS_DISCONNECTED
        | COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED
        | COREWEBVIEW2_WEB_ERROR_STATUS_VALID_AUTHENTICATION_CREDENTIALS_REQUIRED
        | COREWEBVIEW2_WEB_ERROR_STATUS_VALID_PROXY_AUTHENTICATION_REQUIRED => Ending::Over,
        COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN | COREWEBVIEW2_WEB_ERROR_STATUS_UNEXPECTED_ERROR | COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_ABORTED => Ending::Unclear,
        _ => Ending::Failed(Why::Refused),
    }
}

/// The way on which https is tried first, if the tab is on one.
#[derive(Default)]
struct Way {
    /// Its navigation id (0: none).
    trying: Cell<u64>,
    /// The address it is at.
    at: RefCell<String>,
    error_page: Cell<bool>,
    /// It ended, and only an error page can say that it failed.
    unclear: Cell<bool>,
}

impl Way {
    /// Is it at this host?
    fn at_host(&self, url: &str) -> bool {
        self.trying.get() != 0 && host(&self.at.borrow()) == host(url)
    }
}

/// Way `id` ended at an error page, and the engine doesn't say why. That the site refused is told
/// at once, or, with SmartScreen on, once the page has said that it isn't SmartScreen's.
unsafe fn unclear(core: Option<&ICoreWebView2>, secure: &Rc<Attempts>, way: &Rc<Way>, id: u64) {
    if reputation::refused(reputation::runs(), None) {
        secure.failed(Why::Refused);
        return;
    }
    secure.over(); // (no answer: the engine's page stays)
    let Some(core) = core else { return };
    let (s, w) = (secure.clone(), way.clone());
    let what = HSTRING::from(serde_json::json!({ "expression": reputation::IS_IT_THE_NETWORK, "awaitPromise": true, "returnByValue": true }).to_string());
    let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |_, said| {
        // (unless the tab went elsewhere in the meantime)
        if id == w.trying.get() && reputation::refused(true, Some(&said)) {
            s.failed(Why::Refused);
        }
        Ok(())
    }));
    if let Err(e) = core.CallDevToolsProtocolMethod(w!("Runtime.evaluate"), &what, &done) {
        eprintln!("WolfLite: which error page: {e}");
    }
}

/// Tells how the ways end that `watch` lets begin.
unsafe fn follow(core: &ICoreWebView2, secure: &Rc<Attempts>, way: &Rc<Way>) -> windows::core::Result<()> {
    let mut token = EventRegistrationToken::default();
    let (s, w) = (secure.clone(), way.clone());
    core.add_ContentLoading(&ContentLoadingEventHandler::create(Box::new(move |core, args| {
        let Some(args) = args else { return Ok(()) };
        let (mut error, mut id) = (BOOL(0), 0u64);
        args.IsErrorPage(&mut error)?;
        args.NavigationId(&mut id)?;
        if !error.as_bool() {
            s.server.secure_arrived(s.tab_id, &page_of(core.as_ref()));
        } else if id == w.trying.get() {
            w.error_page.set(true);
            if reputation::runs() {
                s.over(); // (or the time could run out while SmartScreen's warning is there)
            }
            if w.unclear.take() {
                unclear(core.as_ref(), &s, &w, id);
            }
        }
        Ok(())
    })), &mut token)?;
    let (s, w) = (secure.clone(), way.clone());
    core.add_NavigationCompleted(&NavigationCompletedEventHandler::create(Box::new(move |core, args| {
        let Some(args) = args else { return Ok(()) };
        let (mut fine, mut id, mut status, mut http) = (BOOL(0), 0u64, COREWEBVIEW2_WEB_ERROR_STATUS::default(), 0i32);
        args.IsSuccess(&mut fine)?;
        args.NavigationId(&mut id)?;
        if fine.as_bool() || id != w.trying.get() {
            return Ok(());
        }
        args.WebErrorStatus(&mut status)?;
        if let Ok(args) = args.cast::<ICoreWebView2NavigationCompletedEventArgs2>() {
            args.HttpStatusCode(&mut http)?;
        }
        match ending(status, http) {
            Ending::Answered => {}
            Ending::Over => {
                s.over();
                w.trying.set(0);
            }
            Ending::Unclear if !w.error_page.get() => {
                s.over();
                w.unclear.set(true);
            }
            Ending::Unclear => unclear(core.as_ref(), &s, &w, id),
            Ending::Failed(why) => drop(s.failed(why)),
        }
        Ok(())
    })), &mut token)?;
    // (An older WebView2 doesn't have these. What NavigationCompleted says has to do then.)
    if let Ok(core) = core.cast::<ICoreWebView2_14>() {
        let (s, w) = (secure.clone(), way.clone());
        core.add_ServerCertificateErrorDetected(&ServerCertificateErrorDetectedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let mut uri = PWSTR::null();
            args.RequestUri(&mut uri)?;
            if w.at_host(&take_pwstr(uri)) {
                args.SetAction(COREWEBVIEW2_SERVER_CERTIFICATE_ERROR_ACTION_CANCEL)?;
                s.failed(Why::Certificate);
            }
            Ok(())
        })), &mut token)?;
    }
    // A site that asks for a password or a certificate has answered: the time must not run out
    // while you look for it. (What it asks for is WebView2's to show.)
    if let Ok(core) = core.cast::<ICoreWebView2_10>() {
        let (s, w) = (secure.clone(), way.clone());
        core.add_BasicAuthenticationRequested(&BasicAuthenticationRequestedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let mut uri = PWSTR::null();
            args.Uri(&mut uri)?;
            if w.at_host(&take_pwstr(uri)) {
                s.answered(false);
            }
            Ok(())
        })), &mut token)?;
    }
    if let Ok(core) = core.cast::<ICoreWebView2_5>() {
        let (s, w) = (secure.clone(), way.clone());
        core.add_ClientCertificateRequested(&ClientCertificateRequestedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let mut at = PWSTR::null();
            args.Host(&mut at)?;
            if w.at_host(&take_pwstr(at)) {
                s.answered(false);
            }
            Ok(())
        })), &mut token)?;
    }
    Ok(())
}

/// Has the guard hear what clicks land on, and asks it when the tab is about to go elsewhere.
unsafe fn watch(core: &ICoreWebView2, secure: Rc<Attempts>) -> windows::core::Result<()> {
    let guard = secure.guard.clone();
    let mut token = EventRegistrationToken::default();
    fn hear(guard: &Guard, args: Option<ICoreWebView2WebMessageReceivedEventArgs>) {
        let mut text = PWSTR::null();
        if args.is_some_and(|a| unsafe { a.TryGetWebMessageAsString(&mut text) }.is_ok()) {
            guard.heard(&take_pwstr(text));
        }
    }
    let g = guard.clone();
    core.add_WebMessageReceived(&WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
        hear(&g, args);
        Ok(())
    })), &mut token)?;
    // What a page has in a frame, a video player say. (The engine doesn't tell of frames in frames.)
    if let Ok(core) = core.cast::<ICoreWebView2_4>() {
        let g = guard.clone();
        core.add_FrameCreated(&FrameCreatedEventHandler::create(Box::new(move |_, args| {
            let Some(frame) = args.and_then(|a| a.Frame().ok()).and_then(|f| f.cast::<ICoreWebView2Frame2>().ok()) else { return Ok(()) };
            let g = g.clone();
            frame.add_WebMessageReceived(&FrameWebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                hear(&g, args);
                Ok(())
            })), &mut EventRegistrationToken::default())
        })), &mut token)?;
    }
    let way = Rc::new(Way::default());
    if let Err(e) = follow(core, &secure, &way) {
        eprintln!("WolfLite: secure connections: {e}");
    }
    core.add_NavigationStarting(&NavigationStartingEventHandler::create(Box::new(move |core, args| {
        let Some(args) = args else { return Ok(()) };
        let (mut uri, mut id, mut led_on, mut stopped) = (PWSTR::null(), 0u64, BOOL(0), BOOL(0));
        args.Cancel(&mut stopped)?;
        if stopped.as_bool() {
            return Ok(()); // (by `encrypted_only`, which goes elsewhere instead)
        }
        args.Uri(&mut uri)?;
        args.NavigationId(&mut id)?;
        args.IsRedirected(&mut led_on)?;
        let mut kind = COREWEBVIEW2_NAVIGATION_KIND_NEW_DOCUMENT;
        if let Ok(args) = args.cast::<ICoreWebView2NavigationStartingEventArgs3>() {
            let mut k = COREWEBVIEW2_NAVIGATION_KIND::default();
            args.NavigationKind(&mut k)?;
            kind = k;
        }
        let (uri, led_on, ours) = (take_pwstr(uri), led_on.as_bool(), id == way.trying.get());
        if !guard.may_leave(&page_of(core.as_ref()), &uri, id, led_on, kind != COREWEBVIEW2_NAVIGATION_KIND_NEW_DOCUMENT) {
            args.SetCancel(true)?;
            if ours {
                secure.over();
            }
            return Ok(());
        }
        // (a warning that there isn't: a website tries something)
        if crate::own_page(&uri) == Some("/insecure") && !secure.server.is_warning(&uri) {
            return args.SetCancel(true);
        }
        if secure.server.secure_must(&uri) {
            // A form that is sent goes out as it is: to try again would lose or repeat it.
            let mut form = BOOL(0);
            args.RequestHeaders()?.Contains(w!("Content-Type"), &mut form)?;
            if form.as_bool() {
                return Ok(());
            }
            args.SetCancel(true)?;
            way.trying.set(0); // (or "cancelled", which comes next, would end the new try)
            secure.stopped_at(&uri, led_on);
        } else if led_on {
            if ours {
                secure.answered(true);
                *way.at.borrow_mut() = uri;
            }
        } else {
            way.trying.set(if secure.began(&[&uri]) { id } else { 0 });
            *way.at.borrow_mut() = uri;
            way.error_page.set(false);
            way.unclear.set(false);
        }
        Ok(())
    })), &mut token)
}

fn key_down(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(vk.0 as i32) < 0 }
}

/// Is the mouse on the page of this controller?
unsafe fn mouse_on(c: &ICoreWebView2Controller) -> bool {
    let (mut at, mut own) = (POINT::default(), HWND::default());
    if GetCursorPos(&mut at).is_err() || c.ParentWindow(&mut own).is_err() {
        return false;
    }
    let under = WindowFromPoint(at);
    under == own || IsChild(own, under).as_bool()
}

/// Gives each page that loads the level of its site, and makes WolfLite's steps of the
/// engine's when you turn the wheel.
unsafe fn zoom(controller: &ICoreWebView2Controller, server: ServerHandle) -> windows::core::Result<()> {
    let mut token = EventRegistrationToken::default();
    // How often a level the engine chose by itself was put right on this page. (Two private
    // windows share what the engine keeps, and could go on correcting each other.)
    let put_right = std::rc::Rc::new(std::cell::Cell::new(0u8));
    let (c, s, n) = (controller.clone(), server.clone(), put_right.clone());
    controller.CoreWebView2()?.add_ContentLoading(&ContentLoadingEventHandler::create(Box::new(move |core, _| {
        n.set(0);
        c.SetZoomFactor(s.zoom_for(&page_of(core.as_ref())) as f64 / 100.0)
    })), &mut token)?;
    controller.add_ZoomFactorChanged(&ZoomFactorChangedEventHandler::create(Box::new(move |c, _| {
        let Some(c) = c else { return Ok(()) };
        let mut factor = 0f64;
        c.ZoomFactor(&mut factor)?;
        let page = page_of(c.CoreWebView2().ok().as_ref());
        let (now, want) = (factor * 100.0, server.zoom_for(&page) as f64);
        if (now - want).abs() < 0.5 {
            return Ok(());
        }
        // The event doesn't say why. Only Ctrl with the mouse on this very page is you.
        let ctrl = GetAsyncKeyState(VK_CONTROL.0 as i32) < 0;
        let to = match (ctrl, ctrl && mouse_on(&c)) {
            (_, true) => {
                put_right.set(0);
                server.zoom_step(&page, if now > want { 1 } else { -1 }) as f64
            }
            // The wheel turns on another page: that one tells all of the site.
            (true, _) => return Ok(()),
            _ if put_right.get() < 3 => {
                put_right.set(put_right.get() + 1);
                want
            }
            _ => return Ok(()),
        };
        c.SetZoomFactor(to / 100.0)
    })), &mut token)
}

/// Hooks these up for tab `tab_id`'s webview. `open_tab` opens a new tab at the given
/// address. `secure`: for a tab, whose page can also be zoomed (an add-on's little window has none).
/// `moved(url, visit)` is called when the page changes its own address (`visit` as in [`address_change`]).
pub fn install(
    webview: &wry::WebView,
    tab_id: u64,
    proxy: crate::Teller,
    secure: Option<Rc<Attempts>>,
    open_tab: impl Fn(String) + 'static,
    moved: impl Fn(&str, bool) + 'static,
) {
    let controller = webview.controller();
    let mut token = EventRegistrationToken::default();
    let fs_proxy = proxy.clone();
    let sizes = secure.as_ref().map(|s| s.server.clone());
    let sizes_by_key = sizes.clone();
    unsafe {
        let keys = AcceleratorKeyPressedEventHandler::create(Box::new(move |sender, args| {
            let Some(args) = args else { return Ok(()) };
            let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
            args.KeyEventKind(&mut kind)?;
            if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN {
                return Ok(());
            }
            let mut vk = 0u32;
            args.VirtualKey(&mut vk)?;
            if let (Some(server), Some(by)) = (&sizes_by_key, zoom_key(vk, key_down(VK_CONTROL), key_down(VK_MENU))) {
                args.SetHandled(true)?;
                // (Holding the key goes on zooming. The page itself is set by C::Zoom, later.)
                server.zoom_step(&page_of(sender.and_then(|c| c.CoreWebView2().ok()).as_ref()), by);
                return Ok(());
            }
            let Some(key) = shortcut(vk, key_down(VK_CONTROL), key_down(VK_SHIFT), key_down(VK_MENU)) else {
                return Ok(());
            };
            args.SetHandled(true)?;
            // Holding the keys down repeats them: close one tab, not every tab.
            let mut status = COREWEBVIEW2_PHYSICAL_KEY_STATUS::default();
            args.PhysicalKeyStatus(&mut status)?;
            if !status.WasKeyDown.as_bool() {
                // (muting is about this tab, in split view the pane you are in)
                let key = if key == "m" && tab_id != 0 { format!("m:{tab_id}") } else { key.to_string() };
                let _ = proxy.send_event(wl_demo::ShellCommand::Shortcut { key });
            }
            Ok(())
        }));
        if let Err(e) = controller.add_AcceleratorKeyPressed(&keys, &mut token) {
            eprintln!("WolfLite: keyboard shortcuts in pages: {e}");
        }

        if let Some(Err(e)) = sizes.map(|server| zoom(&controller, server)) {
            eprintln!("WolfLite: zoom: {e}");
        }

        let Ok(core) = controller.CoreWebView2() else { return };
        if let Some(Err(e)) = secure.clone().map(|s| watch(&core, s)) {
            eprintln!("WolfLite: pop-up ads: {e}");
        }
        let windows = NewWindowRequestedEventHandler::create(Box::new(move |core, args| {
            let Some(args) = args else { return Ok(()) };
            let mut uri = PWSTR::null();
            args.Uri(&mut uri)?;
            let uri = take_pwstr(uri);
            let mut user = BOOL(0);
            args.IsUserInitiated(&mut user)?;
            let sized = match args.WindowFeatures() {
                Ok(f) => {
                    let (mut size, mut pos) = (BOOL(0), BOOL(0));
                    f.HasSize(&mut size)?;
                    f.HasPosition(&mut pos)?;
                    size.as_bool() || pos.as_bool()
                }
                Err(_) => false,
            };
            let user = user.as_bool();
            // (also if you continued to its host: a website must not find out by this)
            let insecure = secure.as_ref().is_some_and(|s| s.server.secure_could(&uri));
            if !secure.as_ref().map_or(user, |s| s.guard.may_open(&page_of(core.as_ref()), &uri, user, sized && !insecure)) {
                return args.SetHandled(true);
            }
            match new_window(&uri, sized, insecure) {
                // (WebView2's own: WolfLite can't close it before it clears what sites have stored)
                NewWindow::Popup => crate::site_data::SITE_POPUP.store(true, std::sync::atomic::Ordering::Relaxed),
                NewWindow::Tab => {
                    args.SetHandled(true)?;
                    open_tab(uri);
                }
            }
            Ok(())
        }));
        if let Err(e) = core.add_NewWindowRequested(&windows, &mut token) {
            eprintln!("WolfLite: links that open a new window: {e}");
        }

        let fullscreen = ContainsFullScreenElementChangedEventHandler::create(Box::new(move |sender, _| {
            let Some(sender) = sender else { return Ok(()) };
            let mut on = BOOL(0);
            sender.ContainsFullScreenElement(&mut on)?;
            let _ = fs_proxy.send_event(wl_demo::ShellCommand::Fullscreen { tab_id, on: on.as_bool() });
            Ok(())
        }));
        if let Err(e) = core.add_ContainsFullScreenElementChanged(&fullscreen, &mut token) {
            eprintln!("WolfLite: fullscreen: {e}");
        }

        // This also fires when a new page starts showing; that's reported by the
        // page-load handler, so it's only noted here.
        let mut last = String::new();
        let source = SourceChangedEventHandler::create(Box::new(move |sender, args| {
            let (Some(sender), Some(args)) = (sender, args) else { return Ok(()) };
            let mut uri = PWSTR::null();
            sender.Source(&mut uri)?;
            let uri = take_pwstr(uri);
            let mut new_page = BOOL(0);
            args.IsNewDocument(&mut new_page)?;
            let before = std::mem::replace(&mut last, uri);
            if !new_page.as_bool() {
                if let Some(visit) = address_change(&before, &last) {
                    moved(&last, visit);
                }
            }
            Ok(())
        }));
        if let Err(e) = core.add_SourceChanged(&source, &mut token) {
            eprintln!("WolfLite: address changes: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_open_as_tabs_and_sign_in_windows_stay_popups() {
        assert_eq!(new_window("https://github.com/x", false, false), NewWindow::Tab);
        assert_eq!(new_window("HTTP://example.com/", false, false), NewWindow::Tab);
        assert_eq!(new_window("https://accounts.example.com/auth", true, false), NewWindow::Popup);
        assert_eq!(new_window("http://192.168.1.1/", true, false), NewWindow::Popup);
        assert_eq!(new_window("http://example.com/auth", true, true), NewWindow::Tab, "it is tried securely there");
        assert_eq!(new_window("about:blank", false, false), NewWindow::Popup);
    }

    #[test]
    fn only_a_site_that_is_at_fault_gets_the_warning() {
        use webview2_com::Microsoft::Web::WebView2::Win32::*;
        for (status, end) in [
            (COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_EXPIRED, Ending::Failed(Why::Certificate)),
            (COREWEBVIEW2_WEB_ERROR_STATUS_CLIENT_CERTIFICATE_CONTAINS_ERRORS, Ending::Failed(Why::Certificate)),
            (COREWEBVIEW2_WEB_ERROR_STATUS_HOST_NAME_NOT_RESOLVED, Ending::Over),
            (COREWEBVIEW2_WEB_ERROR_STATUS_DISCONNECTED, Ending::Over),
            (COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED, Ending::Over),
            (COREWEBVIEW2_WEB_ERROR_STATUS_VALID_PROXY_AUTHENTICATION_REQUIRED, Ending::Over),
            (COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN, Ending::Unclear),
            (COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_ABORTED, Ending::Unclear),
            (COREWEBVIEW2_WEB_ERROR_STATUS_CANNOT_CONNECT, Ending::Failed(Why::Refused)),
            (COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_RESET, Ending::Failed(Why::Refused)),
            (COREWEBVIEW2_WEB_ERROR_STATUS_TIMEOUT, Ending::Failed(Why::Refused)),
        ] {
            assert_eq!(ending(status, 0), end, "{status:?}");
            assert_eq!(ending(status, 404), Ending::Answered);
        }
    }
}
