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
/// everything was cleared. WebView2 can't be told to drop that, so there the shell has it cleared
/// twice. (On Linux `clear` does all that is needed by itself.)
pub const TWICE: bool = cfg!(windows);
/// How long such an answer may take, where WolfLite can only wait.
pub const LATE_ANSWERS: Duration = Duration::from_secs(3);
/// How long the button waits. (Less than `clear_now` in wl-demo, which then loads the pages again.)
pub const PATIENCE: Duration = Duration::from_secs(25);

#[derive(Clone, Copy, PartialEq)]
pub enum When {
    /// Before any website is loaded.
    Start,
    /// The button.
    Button,
    /// WolfLite is about to end.
    End,
}

/// The service workers of websites outlive their pages, until they are cleared. What one is
/// writing at that moment can be there again afterwards. This much later it is over.
#[cfg(target_os = "linux")]
const WORKERS_END: Duration = Duration::from_millis(500);

/// Without waiting: `done` gets the outcome, at the latest after `patience`. (On Windows it may
/// never be called: have a time limit.) No website may be open.
#[cfg(target_os = "linux")]
pub fn clear(toolbar: &wry::WebView, when: When, patience: Duration, done: impl FnOnce(Result<(), String>) + Send + 'static) {
    use gtk::glib;
    use webkit2gtk::{CookieAcceptPolicy, CookieManagerExt, WebViewExt, WebsiteDataManagerExt};
    use wry::WebViewExtUnix;
    let Some((data, cookies)) = toolbar.webview().website_data_manager().and_then(|d| Some((d.clone(), d.cookie_manager()?))) else {
        return done(Err("the engine didn't answer".into()));
    };
    // They end in any case (see `pass`), but by themselves they would leave half a file behind.
    crate::downloads_linux::stop_all();
    // No new cookies until what the pages sent at the end (`sendBeacon`, say) is over.
    cookies.set_accept_policy(CookieAcceptPolicy::Never);
    let finish = Finish::new(move |r| {
        if when != When::End {
            cookies.set_accept_policy(CookieAcceptPolicy::NoThirdParty); // (what WebKit does by itself)
        }
        done(r);
    });
    let late = finish.clone();
    glib::timeout_add_local_once(patience, move || late.call(Err("it took too long".into())));
    pass(data, if when == When::Start { 1 } else { 2 }, finish);
}

/// Clears `times` times.
#[cfg(target_os = "linux")]
fn pass(data: webkit2gtk::WebsiteDataManager, times: u32, finish: Finish) {
    use gtk::{gio, glib};
    use webkit2gtk::{NetworkProxyMode, WebsiteDataManagerExt, WebsiteDataManagerExtManual, WebsiteDataTypes};
    let after = glib::thread_guard::ThreadGuard::new((data.clone(), finish)); // (this thread is where it is called)
    // (0: from all time)
    data.clear(WebsiteDataTypes::ALL, glib::TimeSpan::from_seconds(0), gio::Cancellable::NONE, move |r| {
        let (data, finish) = after.into_inner();
        if finish.is_over() {
            return; // It took too long, and pages are loading again: hands off.
        }
        // When the proxy changes, WebKit drops all that is under way, downloads too. (To spare
        // those would let a website keep its cookie: it can start one by itself.) So it changes, and
        // back to the system's. (Only Tor windows have another, and nothing is cleared there.)
        data.set_network_proxy_settings(NetworkProxyMode::NoProxy, None);
        data.set_network_proxy_settings(NetworkProxyMode::Default, None);
        if r.is_ok() && times > 1 {
            glib::timeout_add_local_once(WORKERS_END, move || {
                if !finish.is_over() {
                    pass(data, times - 1, finish);
                }
            });
        } else {
            finish.call(r.map_err(|e| e.message().to_string()));
        }
    });
}

/// Is called once: with the outcome, or because it took too long.
#[cfg(target_os = "linux")]
#[derive(Clone)]
struct Finish(std::rc::Rc<std::cell::RefCell<Option<Box<dyn FnOnce(Result<(), String>)>>>>);

#[cfg(target_os = "linux")]
impl Finish {
    fn new(f: impl FnOnce(Result<(), String>) + 'static) -> Self {
        Finish(std::rc::Rc::new(std::cell::RefCell::new(Some(Box::new(f)))))
    }
    fn is_over(&self) -> bool {
        self.0.borrow().is_none()
    }
    fn call(&self, r: Result<(), String>) {
        // (let go of it first: it may do anything)
        let f = self.0.borrow_mut().take();
        if let Some(f) = f {
            f(r);
        }
    }
}

#[cfg(windows)]
pub fn clear(toolbar: &wry::WebView, _when: When, _patience: Duration, done: impl FnOnce(Result<(), String>) + Send + 'static) {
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
pub fn clear(_toolbar: &wry::WebView, _when: When, _patience: Duration, done: impl FnOnce(Result<(), String>) + Send + 'static) {
    done(Err("the engine didn't answer".into()))
}

/// Waits for it, before the event loop runs. Nothing may be borrowed meanwhile that the engine's
/// events need.
pub fn clear_and_wait(toolbar: &wry::WebView, patience: Duration) -> Result<(), String> {
    let (tx, rx) = std::sync::mpsc::channel();
    clear(toolbar, When::Start, patience, move |r| drop(tx.send(r)));
    let until = Instant::now() + patience + Duration::from_millis(500); // (on Linux `clear` says so itself, and tidies up)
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

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn only_the_first_outcome_counts() {
        let said = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let s = said.clone();
        let finish = Finish::new(move |r| s.borrow_mut().push(r));
        let engine = finish.clone();
        assert!(!engine.is_over());
        finish.call(Err("it took too long".into()));
        assert!(engine.is_over(), "so the engine's late answer changes nothing any more");
        engine.call(Ok(()));
        assert_eq!(*said.borrow(), [Err("it took too long".to_string())]);
    }

    #[test]
    fn the_button_gives_up_before_the_pages_are_loaded_again() {
        assert!(PATIENCE < wl_demo::site_data::PATIENCE);
    }
}
