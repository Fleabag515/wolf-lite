//! Windows: stops requests to ad and tracking networks before they are made. Which, and on
//! which pages, says wl_demo::blocking.

use std::cell::RefCell;
use std::rc::Rc;

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{take_pwstr, NavigationStartingEventHandler, WebResourceRequestedEventHandler};
use windows::core::{w, Interface, HSTRING, PWSTR};
use windows::Win32::System::WinRT::EventRegistrationToken;
use wry::WebViewExtWindows;

/// `stops(address, page, behind_the_scenes)`: see `ServerHandle::blocker`.
pub fn install(webview: &wry::WebView, stops: impl Fn(&str, &str, bool) -> bool + 'static) {
    if let Err(e) = unsafe { try_install(webview, stops) } {
        eprintln!("WolfLite: ads are not blocked in this tab: {e}");
    }
}

unsafe fn try_install(webview: &wry::WebView, stops: impl Fn(&str, &str, bool) -> bool + 'static) -> windows::core::Result<()> {
    let core = webview.controller().CoreWebView2()?;
    let env = core.cast::<ICoreWebView2_2>()?.Environment()?;
    let mut token = EventRegistrationToken::default();

    // What the tab itself is opening is never stopped, whatever it is.
    let opening = Rc::new(RefCell::new(String::new()));
    let now = opening.clone();
    let starting = NavigationStartingEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        let mut uri = PWSTR::null();
        args.Uri(&mut uri)?;
        *now.borrow_mut() = take_pwstr(uri);
        Ok(())
    }));
    core.add_NavigationStarting(&starting, &mut token)?;

    // The engine only asks about addresses like these; all others go their way as before.
    // Frames count too, also those in a process of their own: ads are in them.
    let all = core.cast::<ICoreWebView2_22>();
    for p in wl_demo::blocking::patterns().map(HSTRING::from) {
        match &all {
            Ok(c) => c.AddWebResourceRequestedFilterWithRequestSourceKinds(&p, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL, COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL)?,
            Err(_) => core.AddWebResourceRequestedFilter(&p, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?,
        }
    }
    let asked = WebResourceRequestedEventHandler::create(Box::new(move |core, args| {
        let (Some(core), Some(args)) = (core, args) else { return Ok(()) };
        let (mut url, mut page, mut what) = (PWSTR::null(), PWSTR::null(), COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default());
        args.Request()?.Uri(&mut url)?;
        args.ResourceContext(&mut what)?;
        core.Source(&mut page)?;
        let (url, page) = (take_pwstr(url), take_pwstr(page));
        let document = what == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT;
        if document && *opening.borrow() == url {
            return Ok(());
        }
        let behind = [COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING].contains(&what);
        if stops(&url, &page, behind) {
            // (an empty page for a frame: an error would show the engine's own error page)
            let answer = if document { env.CreateWebResourceResponse(None, 200, w!("OK"), w!("Content-Type: text/html"))? } else { env.CreateWebResourceResponse(None, 403, w!("Blocked"), w!(""))? };
            args.SetResponse(&answer)?;
        }
        Ok(())
    }));
    core.add_WebResourceRequested(&asked, &mut token)
}
