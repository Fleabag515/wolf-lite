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

impl Attempts {
    /// The page itself goes to one of these addresses. Is that what is tried? (The time counts
    /// from here, so a slow start of the engine is not held against the site.)
    pub fn began(&self, going: &[&str]) -> bool {
        let Some(n) = self.server.secure_started(self.tab_id, going) else { return false };
        let (proxy, tab_id) = (self.proxy.clone(), self.tab_id);
        std::thread::spawn(move || {
            std::thread::sleep(PATIENCE);
            let _ = proxy.send_event(ShellCommand::SecureLate { tab_id, n });
        });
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
        let tab_id = self.tab_id;
        let cmd = match self.server.secure_met(tab_id, url, redirected, self.guard.clicked_link()) {
            Next::Go { url, n } => ShellCommand::SecureGo { tab_id, url, n, chosen: self.guard.chosen() },
            Next::Warn { id, n } => ShellCommand::ShowWarning { tab_id, id, n, again: false },
            Next::Nothing => return,
        };
        let _ = self.proxy.send_event(cmd);
    }

    /// The way ended without a secure connection. Is there a warning now?
    pub fn failed(&self, why: Why) -> bool {
        let Some((id, n)) = self.server.secure_failed(self.tab_id, why) else { return false };
        let _ = self.proxy.send_event(ShellCommand::ShowWarning { tab_id: self.tab_id, id, n, again: false });
        true
    }
}
