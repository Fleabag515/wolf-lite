//! Sees to it that the toolbar is there. Without it there are no tabs, no address bar and no
//! button to close the window, so if its page didn't load, hangs or its process is gone, it
//! is replaced by a new one.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tao::event_loop::EventLoopProxy;
use wl_demo::ShellCommand;

/// How often it is asked, and how many times in a row it may fail to answer. That doubles
/// with each try, so that a slow computer gets the time it needs.
const EVERY: Duration = Duration::from_secs(1);
const MISSES: u32 = 6;

/// Has all toolbars looked at, again and again.
pub fn keep_checking(proxy: EventLoopProxy<ShellCommand>) {
    std::thread::spawn(move || loop {
        std::thread::sleep(EVERY);
        if proxy.send_event(ShellCommand::ToolbarCheck).is_err() {
            return;
        }
    });
}

pub struct Watch {
    answered: Arc<AtomicBool>,
    misses: u32,
    allowed: u32,
    crashed: Option<Instant>,
}

impl Watch {
    pub fn new() -> Self {
        Watch { answered: Arc::default(), misses: 0, allowed: MISSES, crashed: None }
    }

    /// Did it answer since the last time? Asks again.
    pub fn check(&mut self, chrome: &wry::WebView) -> bool {
        let there = self.answered.swap(false, Relaxed);
        self.misses += 1;
        if there {
            (self.misses, self.allowed) = (0, MISSES);
        }
        let answered = self.answered.clone();
        // Its last element, so that half a page doesn't count, and no other site's page does.
        let ours = crate::js_str(&(crate::port::own_base() + "/chrome"));
        let _ = chrome.evaluate_script_with_callback(&format!("!!document.getElementById('setbtn') && location.protocol + '//' + location.host + location.pathname === {ours}"), move |r| {
            if r == "true" {
                answered.store(true, Relaxed);
            }
        });
        there
    }

    /// After a check: did it miss too many?
    pub fn is_gone(&mut self) -> bool {
        let gone = self.misses > self.allowed;
        if gone {
            (self.misses, self.allowed) = (0, (self.allowed * 2).min(60));
        }
        gone
    }

    /// The engine says that its process has ended: is it to be replaced at once? If that
    /// happens again and again, only at the pace of the checks.
    pub fn crashed(&mut self) -> bool {
        let first = self.crashed.replace(Instant::now()).is_none_or(|t| t.elapsed() > Duration::from_secs(30));
        if first {
            self.misses = 0;
        }
        first
    }
}

/// Calls `gone` when the process of the page in this webview has ended: the toolbar, or the tab
/// that is kept ready.
#[cfg(target_os = "linux")]
pub fn when_gone(webview: &wry::WebView, gone: impl Fn() + 'static) {
    use webkit2gtk::WebViewExt;
    use wry::WebViewExtUnix;
    webview.webview().connect_web_process_terminated(move |_, _| gone());
}
#[cfg(windows)]
pub fn when_gone(webview: &wry::WebView, gone: impl Fn() + 'static) {
    use webview2_com::{Microsoft::Web::WebView2::Win32::*, ProcessFailedEventHandler};
    use wry::WebViewExtWindows;
    let failed = ProcessFailedEventHandler::create(Box::new(move |_, args| {
        let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
        if let Some(args) = args {
            unsafe { args.ProcessFailedKind(&mut kind)? };
        }
        if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED {
            gone();
        }
        Ok(())
    }));
    let mut token = Default::default();
    if let Err(e) = unsafe { webview.controller().CoreWebView2().and_then(|c| c.add_ProcessFailed(&failed, &mut token)) } {
        eprintln!("WolfLite: a page that crashes is noticed late: {e}");
    }
}
