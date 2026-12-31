//! Cookies and what else websites have stored in the engine's profile: when to clear it.
//! (How is in wolf-shell/src/site_data.rs, and the button's way in `clear_site_data`.)
//!
//! Cleared when WolfLite closes, if you want that. If that didn't happen, because it was killed,
//! say, the next start does it: an empty file says that the profile is clean.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use crate::{Components, ShellCommand};

fn marker(dir: &Path) -> PathBuf {
    dir.join("site-data-cleared")
}

/// Called once at every normal start. Is there something to clear? `on`: the setting.
pub fn due_at_start(dir: &Path, on: bool) -> bool {
    let clean = std::fs::remove_file(marker(dir)).is_ok();
    on && !clean
}

/// It was cleared as WolfLite closed.
pub fn note_cleared(dir: &Path) -> std::io::Result<()> {
    std::fs::write(marker(dir), "")
}

/// How long the button waits for the engine. (The shell gives up a little earlier.)
pub const PATIENCE: Duration = Duration::from_secs(30);
const CLOSING: &str = "WolfLite is closing";

impl Components {
    /// Could the page at this address have stored something? Sites on this computer too; not
    /// WolfLite's own pages and those of add-ons.
    pub(crate) fn holds_website(&self, url: &str) -> bool {
        !url.is_empty() && !url.starts_with(self.start_url.trim_end_matches("start")) && !url.starts_with("chrome-extension:") && !url.starts_with("about:")
    }

    /// Clears what websites have stored. Their pages would write it back as they go, so they are
    /// closed first, and those you see are loaded again afterwards. This takes a moment.
    pub(crate) fn clear_site_data(&self) -> Result<(), String> {
        if self.clearing.swap(true, Relaxed) {
            return Err("they are being cleared already".into());
        }
        struct Done<'a>(&'a Components);
        impl Drop for Done<'_> {
            fn drop(&mut self) {
                self.0.clearing.store(false, Relaxed);
            }
        }
        let _done = Done(self);
        self.put_websites_to_sleep();
        let result = self.clear_now();
        self.wake_what_you_see();
        self.touch();
        result
    }

    /// The tabs stay where they are, without their pages, as after a start.
    fn put_websites_to_sleep(&self) {
        let open: Vec<_> = self.tabs.lock().unwrap().iter().filter(|t| !t.asleep && self.holds_website(&t.url)).cloned().collect();
        for t in open {
            let kept = self.kept(&t);
            let win = {
                let mut tabs = self.tabs.lock().unwrap();
                let Some(now) = tabs.iter_mut().find(|n| n.id == t.id && !n.asleep) else { continue };
                if now.url == t.url {
                    now.url = kept.url; // (else it has just gone elsewhere)
                }
                (now.playing, now.sound, now.asleep) = (None, false, true); // (it stays muted, if it is)
                now.win
            };
            self.https.lock().unwrap().forget(t.id);
            self.tell(win, ShellCommand::CloseTab { tab_id: t.id });
        }
    }

    fn clear_now(&self) -> Result<(), String> {
        let tx = self.shell_tx.as_ref().ok_or(CLOSING)?;
        let (reply, staying) = mpsc::channel();
        let _ = tx.send(ShellCommand::CloseSitePopups);
        let _ = tx.send(ShellCommand::Staying { reply });
        // (By then the window has closed the pages. What they still had to write needs a moment.)
        staying.recv_timeout(Duration::from_secs(8)).map_err(|_| CLOSING)?;
        std::thread::sleep(Duration::from_millis(300));
        let (reply, cleared) = mpsc::channel();
        tx.send(ShellCommand::ClearSiteData { reply, again: false }).map_err(|_| CLOSING)?;
        cleared.recv_timeout(PATIENCE).unwrap_or_else(|e| {
            Err(match e {
                RecvTimeoutError::Timeout => "it took too long",
                RecvTimeoutError::Disconnected => "the engine didn't answer",
            }
            .into())
        })
    }

    /// You may have switched, moved or closed tabs in the meantime: what is to be seen now.
    fn wake_what_you_see(&self) {
        let windows: Vec<u64> = self.windows.lock().unwrap().iter().map(|(w, _)| *w).collect();
        for win in windows {
            let right = self.split_with.lock().unwrap().get(&win).copied();
            let Some(front) = self.active_in(win) else { continue };
            let asleep = |id: u64| self.tabs.lock().unwrap().iter().any(|t| t.id == id && t.asleep);
            let wake: Vec<u64> = right.into_iter().chain([front]).filter(|id| asleep(*id)).collect();
            wake.iter().for_each(|id| self.show_tab(*id));
            if let (Some(_), false) = (right, wake.is_empty()) {
                self.tell(win, ShellCommand::SplitLayout { left: front, right });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_due_at_the_start_unless_it_was_done_at_the_end() {
        let dir = std::env::temp_dir().join(format!("wolflite-site-data-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(due_at_start(&dir, true), "never cleared");
        note_cleared(&dir).unwrap();
        assert!(!due_at_start(&dir, true));
        assert!(!marker(&dir).exists() && due_at_start(&dir, true), "that held once");
        note_cleared(&dir).unwrap();
        assert!(!due_at_start(&dir, false) && !marker(&dir).exists(), "switched off, it goes too");
        assert!(!due_at_start(&dir, false));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
