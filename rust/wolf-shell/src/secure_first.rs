//! HTTPS first, for one tab: passes on what its web engine does (tab_events.rs,
//! tab_events_linux.rs) to wl_demo::https_first, where it is decided, and what is to happen
//! then to the event loop.

use std::rc::Rc;
use std::time::Duration;

use wl_demo::https_first::{Next, Why};
use wl_demo::{ServerHandle, ShellCommand};

use crate::popup_guard::Guard;

/// How long a site has to give any sign of life.
const PATIENCE: Duration = Duration::from_secs(3);

pub struct Attempts {
    pub tab_id: u64,
    pub server: ServerHandle,
    pub proxy: crate::Teller,
    pub guard: Rc<Guard>,
}

/// Looks at try `n` again when that time is up.
pub fn be_patient(proxy: crate::Teller, tab_id: u64, n: u64) {
    std::thread::spawn(move || {
        std::thread::sleep(PATIENCE);
        let _ = proxy.send_event(ShellCommand::SecureLate { tab_id, n });
    });
}

impl Attempts {
    /// The page itself goes to one of these addresses. Is that what is tried? (The time counts
    /// from here, so a slow start of the engine is not held against the site.)
    pub fn began(&self, going: &[&str]) -> bool {
        let Some(n) = self.server.secure_started(self.tab_id, going) else { return false };
        be_patient(self.proxy.clone(), self.tab_id, n);
        true
    }

    pub fn answered(&self, led_on: bool) {
        self.server.secure_answered(self.tab_id, led_on);
    }
    pub fn over(&self) {
        self.server.secure_over(self.tab_id);
    }

    /// The engine was stopped on its way to this http address. To be called from within its
    /// event: what it reports next must not be taken for the end of the new try.
    pub fn stopped_at(&self, url: &str, redirected: bool) {
        match self.server.secure_met(self.tab_id, url, redirected, self.guard.clicked()) {
            Next::Go { url, n } => self.go(url, n),
            Next::Warn { id, n } => self.warn(id, n),
            Next::Nothing => {}
        }
    }

    fn go(&self, url: String, n: u64) {
        let _ = self.proxy.send_event(ShellCommand::SecureGo { tab_id: self.tab_id, url, n, chosen: self.guard.chosen(), again: false });
    }
    fn warn(&self, id: String, n: u64) {
        let _ = self.proxy.send_event(ShellCommand::ShowWarning { tab_id: self.tab_id, id, n, again: false });
    }

    /// Linux: the engine is on its way to this http address, and takes the one with https
    /// instead by itself. May it? (If not, there is a warning now.)
    #[cfg(target_os = "linux")]
    pub fn upgraded(&self, url: &str, redirected: bool) -> bool {
        match self.server.secure_met(self.tab_id, url, redirected, self.guard.clicked()) {
            Next::Go { url, .. } => drop(self.began(&[&url])),
            Next::Warn { id, n } => {
                self.warn(id, n);
                return false;
            }
            Next::Nothing => {}
        }
        true
    }

    /// Linux: it didn't, and the answer came over http. It is asked for once more.
    #[cfg(target_os = "linux")]
    pub fn came_over_http(&self, url: &str) {
        match self.server.secure_again(self.tab_id, url) {
            Some((url, n)) => self.go(url, n),
            None => self.stopped_at(url, false),
        }
    }

    /// The way ended without a secure connection. Is there a warning now?
    pub fn failed(&self, why: Why) -> bool {
        let Some((id, n)) = self.server.secure_failed(self.tab_id, why) else { return false };
        self.warn(id, n);
        true
    }
}
