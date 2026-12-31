//! Has the engine clear cookies and what else websites have stored: site storage, service workers
//! and cached files. When is decided in wl-demo/src/site_data.rs.
//!
//! wry's `clear_all_browsing_data` won't do: on Windows it takes passwords and settings along, and
//! it says nothing if it fails. All windows and tabs share one profile. It is always asked for by
//! way of a toolbar, as a tab may be closed before the engine has answered.

use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

/// A website has opened a small window that is WebView2's own. WolfLite can't close it, so it may
/// store something after all was cleared.
#[cfg_attr(not(windows), allow(dead_code))]
pub static SITE_POPUP: AtomicBool = AtomicBool::new(false);

/// What a page sends as it is closed goes on without it, and the answer may set cookies after
/// everything was cleared. WebView2 can't be told to drop that, so there it is cleared twice.
pub const TWICE: bool = cfg!(windows);
/// How long such an answer may take, where WolfLite can only wait.
pub const LATE_ANSWERS: Duration = Duration::from_secs(3);

/// Without waiting: `done` gets the outcome. (It may never be called: have a time limit.)
/// `ending`: WolfLite is about to end. No website may be open.
#[cfg(target_os = "linux")]
pub fn clear(toolbar: &wry::WebView, ending: bool, done: impl FnOnce(Result<(), String>) + Send + 'static) {
    use gtk::{gio, glib};
    use webkit2gtk::{CookieAcceptPolicy, CookieManagerExt, NetworkProxyMode, WebViewExt, WebsiteDataManagerExt, WebsiteDataManagerExtManual, WebsiteDataTypes};
    use wry::WebViewExtUnix;
    let Some((data, cookies)) = toolbar.webview().website_data_manager().and_then(|d| Some((d.clone(), d.cookie_manager()?))) else {
        return done(Err("the engine didn't answer".into()));
    };
    // No new cookies until what the pages sent at the end (`sendBeacon`, say) is over.
    cookies.set_accept_policy(CookieAcceptPolicy::Never);
    let after = glib::thread_guard::ThreadGuard::new((data.clone(), cookies)); // (this thread is where it is called)
    // (0: from all time)
    data.clear(WebsiteDataTypes::ALL, glib::TimeSpan::from_seconds(0), gio::Cancellable::NONE, move |r| {
        let r = r.map_err(|e| e.message().to_string());
        let (data, cookies) = after.into_inner();
        // (what WebKit does by itself)
        let as_before = move || cookies.set_accept_policy(CookieAcceptPolicy::NoThirdParty);
        if !ending && crate::downloads_linux::any() {
            // Those are not to be cut off, so it is only waited for.
            glib::timeout_add_local_once(LATE_ANSWERS, move || {
                as_before();
                done(r);
            });
            return;
        }
        // When the proxy changes, WebKit drops all that is under way. So it changes, and back to
        // the system's. (Only Tor windows have another, and nothing is cleared there.)
        data.set_network_proxy_settings(NetworkProxyMode::NoProxy, None);
        data.set_network_proxy_settings(NetworkProxyMode::Default, None);
        if !ending {
            as_before();
        }
        done(r);
    });
}

#[cfg(windows)]
pub fn clear(toolbar: &wry::WebView, _ending: bool, done: impl FnOnce(Result<(), String>) + Send + 'static) {
    use webview2_com::ClearBrowsingDataCompletedHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2Profile2, ICoreWebView2_13, COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_SITE, COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE,
    };
    use windows::core::Interface;
    use windows::Win32::Foundation::E_ABORT;
    use wry::WebViewExtWindows;
    let profile = || unsafe { toolbar.controller().CoreWebView2()?.cast::<ICoreWebView2_13>()?.Profile()?.cast::<ICoreWebView2Profile2>() };
    let Ok(profile) = profile() else {
        return done(Err("this needs a newer Microsoft Edge WebView2. Windows Update brings it".into()));
    };
    let done = std::rc::Rc::new(std::cell::RefCell::new(Some(done)));
    let answer = {
        let done = done.clone();
        move |r: windows::core::Result<()>| {
            // (let go of it first: `done` may do anything)
            let done = done.borrow_mut().take();
            if let Some(done) = done {
                done(r.map_err(|e| if e.code() == E_ABORT { "it was interrupted".into() } else { e.message() }));
            }
        }
    };
    let handler = ClearBrowsingDataCompletedHandler::create(Box::new({
        let answer = answer.clone();
        move |result| {
            answer(result);
            Ok(())
        }
    }));
    // (Service workers are among the first. Named by themselves, an older WebView2 may refuse them.)
    let what = COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_SITE | COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE;
    if let Err(e) = unsafe { profile.ClearBrowsingData(what, &handler) } {
        answer(Err(e));
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn clear(_toolbar: &wry::WebView, _ending: bool, done: impl FnOnce(Result<(), String>) + Send + 'static) {
    done(Err("the engine didn't answer".into()))
}

/// Waits for it, before the event loop runs. Nothing may be borrowed meanwhile that the engine's
/// events need.
pub fn clear_and_wait(toolbar: &wry::WebView, patience: Duration) -> Result<(), String> {
    let (tx, rx) = std::sync::mpsc::channel();
    clear(toolbar, false, move |r| drop(tx.send(r)));
    let until = Instant::now() + patience;
    loop {
        match rx.try_recv() {
            Ok(r) => return r,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => return Err("the engine didn't answer".into()),
            Err(_) if Instant::now() >= until => return Err("it took too long".into()),
            Err(_) => {}
        }
        if !let_the_engine_work() {
            return Err("WolfLite is closing".into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Passes on what has arrived for this thread. `false`: it is to end.
fn let_the_engine_work() -> bool {
    #[cfg(target_os = "linux")]
    {
        // (not for good, should there always be something)
        let until = Instant::now() + Duration::from_millis(50);
        while gtk::events_pending() && Instant::now() < until {
            gtk::main_iteration_do(false);
        }
    }
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, PeekMessageW, PostQuitMessage, TranslateMessage, MSG, PM_REMOVE, WM_QUIT};
        let until = Instant::now() + Duration::from_millis(50);
        let mut msg = MSG::default();
        while Instant::now() < until && unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            if msg.message == WM_QUIT {
                unsafe { PostQuitMessage(msg.wParam.0 as i32) };
                return false;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    true
}
