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
//!   LiteWolf tab instead, and so do pages an add-on opens. A window the site asks for at a set size or position stays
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

use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2, ICoreWebView2Frame2, ICoreWebView2NavigationStartingEventArgs3, ICoreWebView2WebMessageReceivedEventArgs, ICoreWebView2_4,
    COREWEBVIEW2_NAVIGATION_KIND, COREWEBVIEW2_NAVIGATION_KIND_NEW_DOCUMENT,
    COREWEBVIEW2_KEY_EVENT_KIND, COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN, COREWEBVIEW2_PHYSICAL_KEY_STATUS,
};
use webview2_com::{
    take_pwstr, AcceleratorKeyPressedEventHandler, FocusChangedEventHandler, ContainsFullScreenElementChangedEventHandler,
    FrameCreatedEventHandler, FrameWebMessageReceivedEventHandler, NavigationCompletedEventHandler, NavigationStartingEventHandler, WebMessageReceivedEventHandler,
    NewWindowRequestedEventHandler, SourceChangedEventHandler,
};
use windows::core::{Interface, PWSTR};
use windows::Win32::Foundation::BOOL;
use windows::Win32::System::WinRT::EventRegistrationToken;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VIRTUAL_KEY, VK_CONTROL, VK_MENU, VK_SHIFT};
use wry::WebViewExtWindows;

use crate::{address_change, popup_guard::Guard, shortcuts::shortcut};

/// How a new window that a page may open does.
#[derive(Debug, PartialEq, Eq)]
pub enum NewWindow {
    /// Open the address as a LiteWolf tab.
    Tab,
    /// Let WebView2 open its own pop-up window.
    Popup,
}

pub fn new_window(uri: &str, sized: bool) -> NewWindow {
    let l = uri.to_ascii_lowercase();
    if !sized && (l.starts_with("http://") || l.starts_with("https://") || l.starts_with("chrome-extension://")) {
        NewWindow::Tab
    } else {
        NewWindow::Popup
    }
}

fn page_of(core: Option<&ICoreWebView2>) -> String {
    let mut page = PWSTR::null();
    core.and_then(|c| unsafe { c.Source(&mut page) }.ok()).map(|()| take_pwstr(page)).unwrap_or_default()
}

/// Has the guard hear what clicks land on, and asks it when the tab is about to go elsewhere.
/// `icon`: as in [`install`].
unsafe fn watch(core: &ICoreWebView2, guard: std::rc::Rc<Guard>, icon: impl Fn(&str, &str) + 'static) -> windows::core::Result<()> {
    let mut token = EventRegistrationToken::default();
    fn text(args: &ICoreWebView2WebMessageReceivedEventArgs) -> Option<String> {
        let mut text = PWSTR::null();
        unsafe { args.TryGetWebMessageAsString(&mut text) }.is_ok().then(|| take_pwstr(text))
    }
    let g = guard.clone();
    core.add_WebMessageReceived(&WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
        let Some((args, said)) = args.and_then(|a| text(&a).map(|t| (a, t))) else { return Ok(()) };
        // (Only here, where the tab's page itself is heard, and never a frame in it.)
        if said.starts_with(crate::ICON_REPORT) {
            // The engine says which page it is, whatever the message does.
            let mut from = PWSTR::null();
            args.Source(&mut from)?;
            icon(&take_pwstr(from), &said);
        } else {
            g.heard(&said);
        }
        Ok(())
    })), &mut token)?;
    // What a page has in a frame, a video player say. (The engine doesn't tell of frames in frames.)
    if let Ok(core) = core.cast::<ICoreWebView2_4>() {
        let g = guard.clone();
        core.add_FrameCreated(&FrameCreatedEventHandler::create(Box::new(move |_, args| {
            let Some(frame) = args.and_then(|a| a.Frame().ok()).and_then(|f| f.cast::<ICoreWebView2Frame2>().ok()) else { return Ok(()) };
            let g = g.clone();
            frame.add_WebMessageReceived(&FrameWebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                if let Some(said) = args.and_then(|a| text(&a)) {
                    g.heard(&said);
                }
                Ok(())
            })), &mut EventRegistrationToken::default())
        })), &mut token)?;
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
        if !guard.may_leave(&page_of(core.as_ref()), &take_pwstr(uri), id, led_on.as_bool(), kind != COREWEBVIEW2_NAVIGATION_KIND_NEW_DOCUMENT) {
            args.SetCancel(true)?;
        }
        Ok(())
    })), &mut token)
}

fn key_down(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(vk.0 as i32) < 0 }
}

/// Hooks these up for tab `tab_id`'s webview. `open_tab` opens a new tab at the given
/// address. `moved(url, visit)` is called when the page changes its own address
/// (`visit` as in [`address_change`]). `settled()`: it isn't on the way to anywhere any more.
/// `icon(page, said)`: that page said this about its icon.
pub fn install(
    webview: &wry::WebView,
    tab_id: u64,
    proxy: crate::Teller,
    guard: Option<std::rc::Rc<Guard>>,
    open_tab: impl Fn(String) + 'static,
    moved: impl Fn(&str, bool) + 'static,
    icon: impl Fn(&str, &str) + 'static,
    settled: impl Fn() + 'static,
) {
    let controller = webview.controller();
    let mut token = EventRegistrationToken::default();
    let fs_proxy = proxy.clone();
    unsafe {
        let keys = AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
            args.KeyEventKind(&mut kind)?;
            if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN {
                return Ok(());
            }
            let mut vk = 0u32;
            args.VirtualKey(&mut vk)?;
            let Some(key) = shortcut(vk, key_down(VK_CONTROL), key_down(VK_SHIFT), key_down(VK_MENU)) else {
                return Ok(());
            };
            args.SetHandled(true)?;
            // Holding the keys down repeats them: close one tab, not every tab.
            let mut status = COREWEBVIEW2_PHYSICAL_KEY_STATUS::default();
            args.PhysicalKeyStatus(&mut status)?;
            if !status.WasKeyDown.as_bool() {
                let _ = proxy.send_event(wl_demo::ShellCommand::Shortcut { key: key.to_string() });
            }
            Ok(())
        }));
        if let Err(e) = controller.add_AcceleratorKeyPressed(&keys, &mut token) {
            eprintln!("LiteWolf: keyboard shortcuts in pages: {e}");
        }

        let Ok(core) = controller.CoreWebView2() else { return };
        if let Some(Err(e)) = guard.clone().map(|g| watch(&core, g, icon)) {
            eprintln!("LiteWolf: pop-up ads: {e}");
        }
        let sends = guard.clone();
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
            if !guard.as_ref().map_or(user, |g| g.may_open(&page_of(core.as_ref()), &uri, user, sized)) {
                return args.SetHandled(true);
            }
            // (Behind Tor an address that isn't encrypted opens as a tab, where `encrypted_only`
            // sees it. Later ones of a small window are stopped at the door: see wl_demo::tor.)
            let plain = wl_demo::tor::port().and_then(|_| wl_demo::tor::encrypted(&uri)).is_some();
            match new_window(&uri, sized && !plain) {
                NewWindow::Popup => {}
                NewWindow::Tab => {
                    args.SetHandled(true)?;
                    open_tab(uri);
                }
            }
            Ok(())
        }));
        if let Err(e) = core.add_NewWindowRequested(&windows, &mut token) {
            eprintln!("LiteWolf: links that open a new window: {e}");
        }

        let fullscreen = ContainsFullScreenElementChangedEventHandler::create(Box::new(move |sender, _| {
            let Some(sender) = sender else { return Ok(()) };
            let mut on = BOOL(0);
            sender.ContainsFullScreenElement(&mut on)?;
            let _ = fs_proxy.send_event(wl_demo::ShellCommand::Fullscreen { tab_id, on: on.as_bool() });
            Ok(())
        }));
        if let Err(e) = core.add_ContainsFullScreenElementChanged(&fullscreen, &mut token) {
            eprintln!("LiteWolf: fullscreen: {e}");
        }

        // The way the tab is on, and whether it came to an end: at another page, or because it
        // was cancelled. (One that another took the place of ends as well, maybe before the other
        // one sets out.)
        let way = std::rc::Rc::new(std::cell::Cell::new(0u64));
        let w = way.clone();
        let started = NavigationStartingEventHandler::create(Box::new(move |_, args| {
            let mut id = 0u64;
            if let Some(args) = args {
                args.NavigationId(&mut id)?;
            }
            w.set(id);
            Ok(())
        }));
        let ended = NavigationCompletedEventHandler::create(Box::new(move |_, args| {
            let mut id = 0u64;
            if let Some(args) = args {
                args.NavigationId(&mut id)?;
            }
            if id == way.get() && !sends.as_ref().is_some_and(|g| g.expects()) {
                settled();
            }
            Ok(())
        }));
        if let Err(e) = core.add_NavigationStarting(&started, &mut token).and_then(|_| core.add_NavigationCompleted(&ended, &mut token)) {
            eprintln!("LiteWolf: pages that don't load: {e}");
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
            eprintln!("LiteWolf: address changes: {e}");
        }
    }
}

/// Calls this when the page gets the keyboard, as with a click into it.
pub fn when_entered(webview: &wry::WebView, entered: impl Fn() + 'static) {
    let got = FocusChangedEventHandler::create(Box::new(move |_, _| {
        entered();
        Ok(())
    }));
    if let Err(e) = unsafe { webview.controller().add_GotFocus(&got, &mut EventRegistrationToken::default()) } {
        eprintln!("LiteWolf: clicks in split view: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_open_as_tabs_and_sign_in_windows_stay_popups() {
        assert_eq!(new_window("https://github.com/x", false), NewWindow::Tab);
        assert_eq!(new_window("HTTP://example.com/", false), NewWindow::Tab);
        assert_eq!(new_window("https://accounts.example.com/auth", true), NewWindow::Popup);
        assert_eq!(new_window("about:blank", false), NewWindow::Popup);
    }
}
