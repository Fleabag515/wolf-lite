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
//!   is blocked: WebView2 has no pop-up blocker of its own.
//! - **Address changes without a new page.** YouTube and many other sites go to the
//!   next video or page by changing the address themselves (history.pushState), and
//!   no new page loads, so the address bar kept showing the first page you opened
//!   there. The shell is told each new address (SourceChanged), and it's recorded in
//!   history like any page you visit. A jump within a page (#section) only updates
//!   the address bar.

use tao::event_loop::EventLoopProxy;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_KEY_EVENT_KIND, COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN, COREWEBVIEW2_PHYSICAL_KEY_STATUS,
};
use webview2_com::{
    take_pwstr, AcceleratorKeyPressedEventHandler, ContainsFullScreenElementChangedEventHandler,
    NewWindowRequestedEventHandler, SourceChangedEventHandler,
};
use windows::core::PWSTR;
use windows::Win32::Foundation::BOOL;
use windows::Win32::System::WinRT::EventRegistrationToken;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VIRTUAL_KEY, VK_CONTROL, VK_MENU, VK_SHIFT};
use wry::WebViewExtWindows;

/// The toolbar shortcut a key press stands for, if any (`vk` is a Windows virtual-key code).
pub fn shortcut(vk: u32, ctrl: bool, shift: bool, alt: bool) -> Option<&'static str> {
    // Ctrl+Alt is AltGr on many keyboards: that types a character, it isn't a shortcut.
    if !ctrl || alt {
        return None;
    }
    match (vk, shift) {
        (0x54, false) => Some("t"),     // T: new tab
        (0x54, true) => Some("reopen"), // Shift+T: the tab closed last
        (0x57, false) => Some("w"),     // W: close tab
        (0x4C, false) => Some("l"),     // L: address bar
        (0x44, false) => Some("d"),     // D: bookmark this page
        (0x42, true) => Some("bar"),    // Shift+B: the bookmarks bar
        _ => None,
    }
}

/// What to do with a page's request for a new window.
#[derive(Debug, PartialEq, Eq)]
pub enum NewWindow {
    /// Open the address as a WolfLite tab.
    Tab,
    /// Let WebView2 open its own pop-up window.
    Popup,
    /// Open nothing.
    Block,
}

pub fn new_window(uri: &str, user_initiated: bool, sized: bool) -> NewWindow {
    let l = uri.to_ascii_lowercase();
    if !user_initiated {
        NewWindow::Block
    } else if !sized && (l.starts_with("http://") || l.starts_with("https://") || l.starts_with("chrome-extension://")) {
        NewWindow::Tab
    } else {
        NewWindow::Popup
    }
}

/// A page changed its own address from `before` to `now`: `None` if it's the same,
/// `Some(true)` for a new page (a visit for history), `Some(false)` if only the part
/// after '#' changed.
pub fn address_change(before: &str, now: &str) -> Option<bool> {
    let page = |u: &str| u.split('#').next().unwrap_or("").to_string();
    if before == now {
        None
    } else {
        Some(page(before) != page(now))
    }
}

fn key_down(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(vk.0 as i32) < 0 }
}

/// Hooks these up for tab `tab_id`'s webview. `open_tab` opens a new tab at the given
/// address. `moved(url, visit)` is called when the page changes its own address
/// (`visit` as in [`address_change`]).
pub fn install(
    webview: &wry::WebView,
    tab_id: u64,
    proxy: EventLoopProxy<wl_demo::ShellCommand>,
    open_tab: impl Fn(String) + 'static,
    moved: impl Fn(&str, bool) + 'static,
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
            eprintln!("WolfLite: keyboard shortcuts in pages: {e}");
        }

        let Ok(core) = controller.CoreWebView2() else { return };
        let windows = NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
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
            match new_window(&uri, user.as_bool(), sized) {
                NewWindow::Popup => {}
                NewWindow::Block => args.SetHandled(true)?,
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
    fn the_toolbars_shortcuts_work_in_pages_and_nothing_else_is_taken() {
        assert_eq!(shortcut(0x54, true, false, false), Some("t"));
        assert_eq!(shortcut(0x57, true, false, false), Some("w"));
        assert_eq!(shortcut(0x4C, true, false, false), Some("l"));
        assert_eq!(shortcut(0x54, false, false, false), None, "a plain T is typing");
        assert_eq!(shortcut(0x54, true, true, false), Some("reopen"));
        assert_eq!((shortcut(0x44, true, false, false), shortcut(0x42, true, true, false)), (Some("d"), Some("bar")), "bookmarks");
        assert_eq!((shortcut(0x44, true, true, false), shortcut(0x42, true, false, false)), (None, None));
        assert_eq!(shortcut(0x57, true, true, false), None, "Ctrl+Shift+W is something else");
        assert_eq!(shortcut(0x4C, true, false, true), None, "Ctrl+Alt (AltGr) types a character");
        assert_eq!(shortcut(0x52, true, false, false), None, "Ctrl+R stays with WebView2");
        assert_eq!(shortcut(0x43, true, false, false), None, "Ctrl+C copies");
    }

    #[test]
    fn links_open_as_tabs_sign_in_windows_stay_popups_and_unasked_windows_are_blocked() {
        assert_eq!(new_window("https://github.com/x", true, false), NewWindow::Tab);
        assert_eq!(new_window("HTTP://example.com/", true, false), NewWindow::Tab);
        assert_eq!(new_window("https://accounts.example.com/auth", true, true), NewWindow::Popup);
        assert_eq!(new_window("about:blank", true, false), NewWindow::Popup);
        assert_eq!(new_window("https://ads.example.com/", false, false), NewWindow::Block);
        assert_eq!(new_window("https://ads.example.com/", false, true), NewWindow::Block);
    }

    #[test]
    fn a_new_address_is_a_visit_but_a_jump_within_the_page_is_not() {
        let a = "https://www.youtube.com/watch?v=aaa";
        assert_eq!(address_change(a, "https://www.youtube.com/watch?v=bbb"), Some(true));
        assert_eq!(address_change("https://www.youtube.com/", a), Some(true));
        assert_eq!(address_change("https://en.wikipedia.org/wiki/Wolf", "https://en.wikipedia.org/wiki/Wolf#Diet"), Some(false));
        assert_eq!(address_change("https://x.org/a#one", "https://x.org/a#two"), Some(false));
        assert_eq!(address_change(a, a), None);
    }
}
