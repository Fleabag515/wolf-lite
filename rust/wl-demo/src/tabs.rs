//! Tabs you can get back: the ones you closed (Ctrl+Shift+T, "Recently closed") and the
//! ones that were open when WolfLite last closed. And the YouTube videos you watched, with
//! how far you got.
//!
//! What is open is written to `tabs.json` in the data folder a moment after it changes
//! and again when WolfLite closes, so a crash loses a second or two at most. Only the
//! address, title and icon's address of web pages are kept, never what was typed into them,
//! and none of WolfLite's own pages. "Clear history" empties the list, and a setting turns off
//! keeping it at all (then it only lasts until WolfLite closes).

use serde::{Deserialize, Serialize};

use crate::{data_dir, is_local_host, load_json, now_secs, write_atomic, TabInfo, Watched};

/// Closed tabs remembered.
const CLOSED_MAX: usize = 40;
/// Tabs brought back from last time at most (a runaway file must not swamp the window).
const LAST_MAX: usize = 200;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedTab {
    /// Names the tab in requests from WolfLite's pages. Given out anew on every start.
    #[serde(default)]
    pub id: u64,
    pub title: String,
    pub url: String,
    /// When it was closed.
    #[serde(default)]
    pub ts: u64,
    /// Its place in the tab strip.
    #[serde(default)]
    pub at: usize,
    /// The window it was in when WolfLite closed, and whether it was the one shown there.
    #[serde(default)]
    pub win: u64,
    #[serde(default)]
    pub front: bool,
    /// The address of its icon, if the page said one. (Anything, if somebody edited the file:
    /// only for TabIcon::remembered.)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub icon: String,
}

/// The file. `open` is what is open now; the next start turns it into `last`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct File {
    open: Vec<SavedTab>,
    /// Which of `open` was in front; none if it was one of WolfLite's own pages.
    active: Option<usize>,
    last: Vec<SavedTab>,
    last_active: Option<usize>,
    closed: Vec<SavedTab>,
    watched: Vec<Watched>,
    saved_at: u64,
}

fn path() -> std::path::PathBuf {
    data_dir().join("tabs.json")
}

/// A web page, as opposed to WolfLite's own pages and about:blank.
pub fn is_web_page(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")) else { return false };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    !authority.is_empty() && !is_local_host(authority.rsplit('@').next().unwrap_or(""))
}

fn icon_of(tab: &TabInfo) -> String {
    if crate::is_private() { String::new() } else { tab.site_icon.to_remember(&tab.url) }
}

/// Tabs to open again, and which of them to show.
#[derive(Debug, Default, PartialEq)]
pub struct Reopen {
    pub tabs: Vec<SavedTab>,
    /// None: none of them was in front, so they open behind the current page.
    pub active: Option<usize>,
}

#[derive(Debug)]
pub struct TabMemory {
    /// Open when WolfLite last closed, and not brought back yet.
    pub last: Vec<SavedTab>,
    /// `last` is from the run just before this one (not offered since longer ago).
    pub last_is_fresh: bool,
    last_active: Option<usize>,
    pub last_ts: u64,
    /// Closed one by one, newest first.
    pub closed: Vec<SavedTab>,
    /// The videos as the last run left them, for the start of this one.
    pub watched: Vec<Watched>,
    next_id: u64,
    /// What this run last wrote to the file; None until it has.
    written: Option<File>,
}

impl Default for TabMemory {
    fn default() -> Self {
        TabMemory { last: Vec::new(), last_is_fresh: false, last_active: None, last_ts: 0, closed: Vec::new(), watched: Vec::new(), next_id: 1, written: None }
    }
}

impl TabMemory {
    /// Reads what the last run left behind.
    pub fn load() -> Self {
        let mut f: File = load_json(&path());
        for list in [&mut f.open, &mut f.last, &mut f.closed] {
            list.retain(|t| is_web_page(&t.url));
        }
        f.watched.retain(|w| crate::is_video_id(&w.id));
        f.watched.truncate(crate::WATCHED_MAX);
        let mut m = TabMemory { closed: f.closed, watched: f.watched, ..Default::default() };
        if f.open.is_empty() {
            // Only the start page was open: what was offered before is still offered.
            (m.last, m.last_active) = (f.last, f.last_active);
        } else {
            // Tabs from the time before, never brought back: still under "Recently closed".
            m.closed.extend(f.last);
            (m.last, m.last_active, m.last_is_fresh) = (f.open, f.active, true);
        }
        m.last.truncate(LAST_MAX);
        m.last_ts = f.saved_at;
        m.tidy();
        for t in m.last.iter_mut().chain(m.closed.iter_mut()) {
            t.id = m.next_id;
            m.next_id += 1;
        }
        m
    }

    /// Newest first, each address once, no more than CLOSED_MAX.
    fn tidy(&mut self) {
        self.closed.sort_by_key(|t| std::cmp::Reverse(t.ts));
        let mut seen = std::collections::HashSet::new();
        self.closed.retain(|t| seen.insert(t.url.clone()));
        self.closed.truncate(CLOSED_MAX);
    }

    /// The tab at place `at` was closed.
    pub fn note_closed(&mut self, tab: &TabInfo, at: usize) {
        if !is_web_page(&tab.url) {
            return;
        }
        let title = if tab.title.is_empty() || tab.title == "New Tab" { tab.url.clone() } else { tab.title.clone() };
        self.closed.retain(|t| t.url != tab.url);
        self.closed.insert(0, SavedTab { id: self.next_id, title, url: tab.url.clone(), ts: now_secs(), at, win: 0, front: false, icon: icon_of(tab) });
        self.next_id += 1;
        self.closed.truncate(CLOSED_MAX);
    }

    /// One tab, from either list.
    pub fn take(&mut self, id: u64) -> Option<SavedTab> {
        if let Some(i) = self.closed.iter().position(|t| t.id == id) {
            return Some(self.closed.remove(i));
        }
        let i = self.last.iter().position(|t| t.id == id)?;
        self.last_active = self.last_active.filter(|a| *a != i).map(|a| if a > i { a - 1 } else { a });
        Some(self.last.remove(i))
    }

    /// Every tab from last time.
    pub fn take_last(&mut self) -> Reopen {
        Reopen { tabs: std::mem::take(&mut self.last), active: self.last_active.take() }
    }

    /// What Ctrl+Shift+T brings back: the tab you closed last or, if you haven't closed
    /// one since starting WolfLite, the tabs from last time.
    pub fn take_newest(&mut self) -> Reopen {
        match self.closed.first() {
            Some(c) if self.last.is_empty() || c.ts > self.last_ts => Reopen { tabs: vec![self.closed.remove(0)], active: Some(0) },
            _ => self.take_last(),
        }
    }

    pub fn clear(&mut self) {
        self.last.clear();
        self.last_active = None;
        self.closed.clear();
    }

    /// Writes the file if something in it changed. Titles alone (some pages change theirs
    /// every second) and how far a video got are written at most once a minute, unless `now`.
    pub fn save(&mut self, open: &[TabInfo], watched: &[Watched], now: bool) -> std::io::Result<()> {
        let saved: Vec<&TabInfo> = open.iter().filter(|t| is_web_page(&t.url)).collect();
        let file = File {
            active: saved.iter().position(|t| t.active), // (of the first window; for older versions)
            open: saved
                .iter()
                .enumerate()
                .map(|(at, t)| SavedTab { id: 0, title: t.title.clone(), url: t.url.clone(), ts: 0, at, win: t.win, front: t.active, icon: icon_of(t) })
                .collect(),
            last: self.last.clone(),
            last_active: self.last_active,
            closed: self.closed.clone(),
            watched: watched.to_vec(),
            saved_at: self.written.as_ref().map_or(0, |w| w.saved_at),
        };
        if let Some(w) = &self.written {
            let addresses = |f: &File| -> Vec<Vec<String>> {
                let mut all: Vec<Vec<String>> = [&f.open, &f.last, &f.closed].iter().map(|l| l.iter().map(|t| t.url.clone()).collect()).collect();
                all.push(f.watched.iter().map(|w| w.id.clone()).collect());
                all
            };
            let only_titles = file.active == w.active && addresses(&file) == addresses(w);
            if file == *w || only_titles && !now && now_secs().saturating_sub(w.saved_at) < 60 {
                return Ok(());
            }
        }
        let file = File { saved_at: now_secs(), ..file };
        write_atomic(&path(), &serde_json::to_vec(&file)?)?;
        self.written = Some(file);
        Ok(())
    }

    /// Nothing is kept on disk any more.
    pub fn forget_file(&mut self) {
        crate::remove_kept(&path());
        self.written = None;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn tab(id: u64, url: &str, active: bool) -> TabInfo {
        TabInfo { id, win: 1, url: url.into(), title: format!("Page {id}"), active, split: false, asleep: false, title_url: String::new(), playing: None, there: true, going_to: None, going_since: None, icon: None, site_icon: Default::default() }
    }
    fn urls(l: &[SavedTab]) -> Vec<&str> {
        l.iter().map(|t| t.url.as_str()).collect()
    }
    /// The tests that use this file or change the settings share a data folder, so they take
    /// turns. Each starts with no tabs remembered and the settings as they come.
    pub(crate) fn turn() -> std::sync::MutexGuard<'static, ()> {
        static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
        crate::tests::isolate();
        let g = L.lock().unwrap_or_else(|e| e.into_inner());
        let _ = std::fs::remove_file(path());
        let _ = std::fs::remove_file(data_dir().join("settings.json"));
        g
    }

    #[test]
    fn the_address_of_an_icon_is_kept_and_a_whole_picture_is_not() {
        let _turn = turn();
        let with = |id, icon: &str| {
            let mut t = tab(id, "https://a.test/x", id == 1);
            t.site_icon.set("https://a.test".into(), Some(icon), std::time::Instant::now());
            t
        };
        let mut m = TabMemory::default();
        m.note_closed(&TabInfo { url: "https://a.test/closed".into(), ..with(3, "https://cdn.test/3.png") }, 0);
        // (one that was for the site before)
        let moved = TabInfo { url: "https://b.test/".into(), ..with(4, "https://cdn.test/4.png") };
        m.save(&[with(1, "https://cdn.test/1.svg"), with(2, "data:image/png,PICTURE"), moved], &[], true).unwrap();
        let text = std::fs::read_to_string(path()).unwrap();
        assert!(!text.contains("PICTURE") && !text.contains("4.png"), "{text}");
        let m = TabMemory::load();
        assert_eq!(m.last.iter().map(|t| t.icon.as_str()).collect::<Vec<_>>(), ["https://cdn.test/1.svg", "", ""]);
        assert_eq!(m.closed[0].icon, "https://cdn.test/3.png");
        // From a version that didn't keep them.
        std::fs::write(path(), r#"{"open":[{"title":"A","url":"https://a.test/"}],"active":0}"#).unwrap();
        assert_eq!((urls(&TabMemory::load().last), TabMemory::load().last[0].icon.as_str()), (vec!["https://a.test/"], ""));
    }

    #[test]
    fn only_web_pages_are_kept() {
        for (url, keep) in [
            ("https://example.com/a?b=c#d", true),
            ("http://192.168.1.5/", true),
            ("http://127.0.0.1:8090/start", false),
            ("http://localhost:8090/history", false),
            ("https://user@127.0.0.1/", false),
            ("about:blank", false),
            ("javascript:alert(1)", false),
            ("https://", false),
        ] {
            assert_eq!(is_web_page(url), keep, "{url}");
        }
    }

    #[test]
    fn closed_tabs_come_back_newest_first_each_address_once() {
        let mut m = TabMemory::default();
        m.note_closed(&tab(1, "https://a.test/", false), 0);
        m.note_closed(&tab(2, "https://b.test/", false), 1);
        m.note_closed(&tab(3, "http://127.0.0.1:8090/settings", false), 2);
        m.note_closed(&tab(4, "https://a.test/", false), 3);
        assert_eq!(urls(&m.closed), ["https://a.test/", "https://b.test/"]);
        let r = m.take_newest();
        assert_eq!((urls(&r.tabs), r.tabs[0].at, r.active), (vec!["https://a.test/"], 3, Some(0)));
        let id = m.closed[0].id;
        assert_eq!(m.take(id).unwrap().url, "https://b.test/");
        assert!(m.take(id).is_none());
        assert_eq!(m.take_newest(), Reopen::default(), "nothing left");
        for i in 0..100 {
            m.note_closed(&tab(i, &format!("https://{i}.test/"), false), 0);
        }
        assert_eq!(m.closed.len(), CLOSED_MAX);
    }

    #[test]
    fn what_was_open_is_offered_after_a_restart_until_other_tabs_replace_it() {
        let _turn = turn();
        let open = [tab(1, "http://127.0.0.1:8090/start", false), tab(2, "https://a.test/", false), tab(3, "https://b.test/", true)];
        TabMemory::load().save(&open, &[], true).unwrap();

        // Only the start page was open that time: still offered after yet another start.
        for _ in 0..2 {
            let mut m = TabMemory::load();
            assert_eq!(urls(&m.last), ["https://a.test/", "https://b.test/"]);
            m.save(&open[..1], &[], true).unwrap();
        }
        // Ctrl+Shift+T brings them all back, the same one in front.
        let mut m = TabMemory::load();
        assert_eq!(m.take_newest().active, Some(1));
        m.save(&open, &[], true).unwrap();

        // Not brought back, and other pages opened: those are offered next, and the old
        // ones are still under "Recently closed".
        let mut m = TabMemory::load();
        assert_eq!(m.last.len(), 2);
        m.save(&[tab(9, "https://c.test/", true)], &[], true).unwrap();
        let mut m = TabMemory::load();
        assert_eq!(urls(&m.last), ["https://c.test/"]);
        assert_eq!(m.closed.len(), 2);

        // A tab closed after the start comes back before the tabs from last time.
        m.last_ts = now_secs() - 5;
        m.note_closed(&tab(10, "https://d.test/", true), 0);
        assert_eq!(urls(&m.take_newest().tabs), ["https://d.test/"]);
        assert_eq!(urls(&m.take_newest().tabs), ["https://c.test/"]);
    }

    #[test]
    fn picking_one_tab_from_last_time_leaves_the_others_and_the_one_in_front() {
        let _turn = turn();
        TabMemory::load().save(&[tab(1, "https://a.test/", false), tab(2, "https://b.test/", true)], &[], true).unwrap();
        let mut m = TabMemory::load();
        let first = m.last[0].id;
        assert_eq!(m.take(first).unwrap().url, "https://a.test/");
        let r = m.take_last();
        assert_eq!((urls(&r.tabs), r.active), (vec!["https://b.test/"], Some(0)));
    }

    #[test]
    fn a_video_in_the_small_player_is_what_its_tab_comes_back_with() {
        let _turn = turn();
        let mut t = tab(1, "https://www.youtube.com/results?search_query=x", true);
        assert_eq!(t.address(), t.url);
        t.playing = Some("abc_DEF-123".into());
        assert_eq!(t.address(), "https://www.youtube.com/watch?v=abc_DEF-123");
        for (page, own) in [("https://www.youtube.com/watch?v=other000000", true), ("https://example.com/", true), ("https://www.youtube.com.evil.test/", true), ("https://www.youtube.com/", false)] {
            let t = TabInfo { url: page.into(), ..t.clone() };
            assert_eq!(t.address() == page, own, "{page}");
        }
        let mut m = TabMemory::load();
        m.note_closed(&t.shown(), 0);
        assert_eq!(urls(&m.closed), ["https://www.youtube.com/watch?v=abc_DEF-123"]);
    }

    #[test]
    fn what_you_watched_is_there_on_the_next_start() {
        let _turn = turn();
        let v = |id: &str, t: f64| Watched { id: id.into(), title: "A video".into(), t, dur: 600.0, ..Default::default() };
        let mut m = TabMemory::load();
        m.save(&[], &[v("abc_DEF-123", 30.0)], false).unwrap();
        m.save(&[], &[v("abc_DEF-123", 31.0)], false).unwrap();
        assert_eq!(TabMemory::load().watched, [v("abc_DEF-123", 30.0)], "how far it got can wait");
        m.save(&[], &[v("other_00000", 1.0), v("abc_DEF-123", 31.0), v("<bad>", 1.0)], false).unwrap();
        assert_eq!(TabMemory::load().watched, [v("other_00000", 1.0), v("abc_DEF-123", 31.0)], "another video can't");
        // The file as WolfLite 0.2 wrote it.
        std::fs::write(path(), r#"{"open":[],"closed":[],"saved_at":5}"#).unwrap();
        assert!(TabMemory::load().watched.is_empty());
    }

    #[test]
    fn the_file_is_written_when_addresses_change_and_not_for_every_new_title() {
        let _turn = turn();
        let mut m = TabMemory::load();
        let mut t = tab(1, "https://a.test/", true);
        m.save(&[t.clone()], &[], false).unwrap();
        let on_disk = || std::fs::read_to_string(path()).unwrap();
        assert!(on_disk().contains("Page 1"));
        t.title = "(1) Page 1".into();
        m.save(&[t.clone()], &[], false).unwrap();
        assert!(!on_disk().contains("(1) Page 1"), "a title alone can wait");
        m.save(&[t.clone()], &[], true).unwrap();
        assert!(on_disk().contains("(1) Page 1"), "but not when WolfLite closes");
        t.url = "https://a.test/next".into();
        m.save(&[t], &[], false).unwrap();
        assert!(on_disk().contains("a.test/next"));

        m.clear();
        m.forget_file();
        assert!(!path().exists());
        std::fs::write(path(), "{ not json").unwrap();
        assert!(TabMemory::load().last.is_empty(), "a damaged file is set aside, not fatal");
    }
}
