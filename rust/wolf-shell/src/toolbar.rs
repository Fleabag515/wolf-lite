//! Sees to it that the toolbar is there. Without it there are no tabs, no address bar and no
//! button to close the window, so if its page didn't load, or its process is gone, it is
//! loaded again. (That doesn't help a page caught in an endless loop.)

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;
use tao::event_loop::EventLoopProxy;
use wl_demo::ShellCommand;

/// How often it is asked, and how many times in a row it may fail to answer. That doubles
/// with each try, so that a slow computer gets the time it needs.
const EVERY: Duration = Duration::from_secs(1);
const MISSES: u32 = 6;

pub struct Watch {
    answered: Arc<AtomicBool>,
    misses: u32,
    allowed: u32,
}

impl Watch {
    pub fn new(proxy: EventLoopProxy<ShellCommand>) -> Self {
        std::thread::spawn(move || loop {
            std::thread::sleep(EVERY);
            if proxy.send_event(ShellCommand::ToolbarCheck).is_err() {
                return;
            }
        });
        Watch { answered: Arc::default(), misses: 0, allowed: MISSES }
    }

    /// Did it answer since the last time? Asks again, and loads it anew after too many misses.
    pub fn check(&mut self, chrome: &wry::WebView) -> bool {
        let there = self.answered.swap(false, Relaxed);
        self.misses += 1;
        if there {
            (self.misses, self.allowed) = (0, MISSES);
        }
        if self.misses > self.allowed {
            (self.misses, self.allowed) = (0, (self.allowed * 2).min(60));
            eprintln!("WolfLite: the toolbar was gone; loading it again");
            let _ = chrome.load_url(&format!("http://127.0.0.1:{}/chrome", crate::PORT));
        }
        let answered = self.answered.clone();
        // Its last element, so that half a page doesn't count.
        let _ = chrome.evaluate_script_with_callback("!!document.getElementById('setbtn') && location.pathname === '/chrome'", move |r| {
            if r == "true" {
                answered.store(true, Relaxed);
            }
        });
        there
    }
}
