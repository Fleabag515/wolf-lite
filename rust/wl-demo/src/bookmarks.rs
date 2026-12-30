//! Bookmarks, in folders that can hold folders. `bookmarks.json` in the data folder is the
//! tree as it is; a plain list, as WolfLite wrote it before there were folders, is one too.
//!
//! Several WolfLite processes use that file (each private window is one). So a change is made to
//! what the file holds at that moment, not to what this process read some time ago, and only one
//! process does that at a time: it holds a lock on `bookmarks.lock` meanwhile.

use std::collections::HashSet;
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};

use crate::{clean_text, data_dir, is_openable_url, is_private, load_json, now_secs, own, quarantine, read_json, write_file, Unreadable};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bookmark {
    /// Names it in requests. 0 in files from before there were folders.
    pub id: u64,
    pub title: String,
    /// Empty for a folder.
    pub url: String,
    pub ts: u64,
    /// What is in it, if it is a folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<Bookmark>>,
}

/// All of them. In requests the top level, which is what the bar shows, is folder 0.
#[derive(Debug, Default)]
pub struct Bookmarks {
    list: Vec<Bookmark>,
    last_id: u64,
    /// Goes up with every change, for whoever shows them.
    pub rev: u64,
    /// See [`own::old_page`]. Empty where WolfLite's own pages don't have a scheme.
    old_ports: Vec<u16>,
    /// The file as it was when it was last read or written here. None: there was none.
    seen: Option<Stamp>,
}

/// When a file was written, and its size: whether it is still the same one.
type Stamp = (SystemTime, u64);

/// How long to wait for another WolfLite that is saving a bookmark.
const TO_SAVE: Duration = Duration::from_secs(5);

type List = Vec<Bookmark>;

fn path() -> std::path::PathBuf {
    data_dir().join("bookmarks.json")
}
fn stamp() -> Option<Stamp> {
    let m = std::fs::metadata(path()).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// Waits until no other process changes the bookmarks. They can as soon as this is dropped.
fn lock() -> Result<Option<std::fs::File>, String> {
    use std::fs::TryLockError as E;
    let since = Instant::now();
    // (The file stays: deleting it would let two have a lock, on two files of that name.)
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(data_dir().join("bookmarks.lock"));
    let failed = match file {
        Ok(f) => loop {
            match f.try_lock() {
                Ok(()) => return Ok(Some(f)),
                Err(E::WouldBlock) if since.elapsed() < TO_SAVE => std::thread::sleep(Duration::from_millis(10)),
                Err(E::WouldBlock) => return Err("could not save bookmarks: another WolfLite window is busy with them".into()),
                Err(E::Error(e)) => break e,
            }
        },
        Err(e) => e,
    };
    // Some network folders have no locks. A bookmark can be saved there all the same.
    eprintln!("WolfLite: bookmarks.lock: {failed}");
    Ok(None)
}

/// Gives an id to each that has none, or one that came before.
fn number(list: &mut [Bookmark], seen: &mut HashSet<u64>, last: &mut u64) {
    for b in list {
        if b.id == 0 || !seen.insert(b.id) {
            *last += 1;
            b.id = *last;
        }
        number(b.items.as_deref_mut().unwrap_or_default(), seen, last);
    }
}
fn highest(list: &[Bookmark]) -> u64 {
    list.iter().map(|b| b.id.max(highest(b.items.as_deref().unwrap_or_default()))).max().unwrap_or(0)
}

fn find(list: &mut List, id: u64) -> Option<&mut Bookmark> {
    for b in list {
        if b.id == id {
            return Some(b);
        }
        if let Some(found) = b.items.as_mut().and_then(|l| find(l, id)) {
            return Some(found);
        }
    }
    None
}

fn get(list: &[Bookmark], id: u64) -> Option<&Bookmark> {
    list.iter().find_map(|b| if b.id == id { Some(b) } else { get(b.items.as_deref().unwrap_or_default(), id) })
}

/// Takes it out, wherever it is.
fn take(list: &mut List, id: u64) -> Option<Bookmark> {
    match list.iter().position(|b| b.id == id) {
        Some(i) => Some(list.remove(i)),
        None => list.iter_mut().filter_map(|b| b.items.as_mut()).find_map(|l| take(l, id)),
    }
}

fn walk<'a>(list: &'a [Bookmark], folder: u64, f: &mut impl FnMut(&'a Bookmark, u64)) {
    for b in list {
        match &b.items {
            Some(inside) => walk(inside, b.id, f),
            None => f(b, folder),
        }
    }
}

/// WolfLite's own pages have another address than they had when these were made.
fn renew(list: &mut [Bookmark], old_ports: &[u16]) {
    for b in list {
        if let Some(rest) = own::old_page(&b.url, old_ports) {
            b.url = format!("{}{rest}", own::BASE);
        }
        renew(b.items.as_deref_mut().unwrap_or_default(), old_ports);
    }
}

impl Bookmarks {
    /// (What `renew` changes is written down with the next change that is yours.)
    pub fn load(old_ports: Vec<u16>) -> Self {
        let mut b = Bookmarks { seen: stamp(), old_ports, ..Default::default() };
        b.take_over(load_json(&path()));
        b.rev = 0;
        b
    }

    /// This is what the file holds.
    fn take_over(&mut self, mut list: List) {
        renew(&mut list, &self.old_ports);
        // Every process gives the same ids to those without one, whatever it gave out before.
        let mut last = highest(&list);
        number(&mut list, &mut HashSet::new(), &mut last);
        self.last_id = last.max(self.last_id);
        if list != self.list {
            self.list = list;
            self.rev += 1;
        }
    }

    /// Reads them again. If the file is gone, or can't be read, they stay as they are.
    fn reload(&mut self) -> Result<(), Unreadable> {
        let seen = stamp();
        match read_json(&path()) {
            Ok(Some(list)) => self.take_over(list),
            Ok(None) => {}
            // (Not read over and over: it stays like that until somebody writes it.)
            Err(Unreadable::Broken(why)) => {
                self.seen = seen;
                return Err(Unreadable::Broken(why));
            }
            Err(e) => return Err(e),
        }
        self.seen = seen;
        Ok(())
    }

    /// Reads them again if another WolfLite has changed them. To be called before they are shown.
    pub fn refresh(&mut self) {
        let now = stamp();
        if now.is_some() && now != self.seen {
            let _ = self.reload();
        }
    }

    /// Has another process, which was asked for this change and did not answer, made it? (Those
    /// that would not come out the same if they were made twice.) `before`: the tree when it was asked.
    pub(crate) fn made_meanwhile(&mut self, before: &[Bookmark], b: &wl_channel::Bookmark) -> Option<u64> {
        use wl_channel::Change;
        self.refresh();
        match b.change {
            Change::Remove => b.id.filter(|id| get(before, *id).is_some() && get(&self.list, *id).is_none()),
            Change::Folder => {
                let title = clean_text(b.title.as_deref()?, 100);
                let inside = match b.folder.unwrap_or(0) {
                    0 => &self.list,
                    id => get(&self.list, id)?.items.as_ref()?,
                };
                inside.iter().find(|f| f.items.is_some() && f.title == title && get(before, f.id).is_none()).map(|f| f.id)
            }
            _ => None,
        }
    }

    /// The tree.
    pub fn tree(&self) -> &[Bookmark] {
        &self.list
    }

    /// Every bookmark, whatever folder it is in, without the folders.
    pub fn all(&self) -> Vec<&Bookmark> {
        let mut out = Vec::new();
        walk(&self.list, 0, &mut |b, _| out.push(b));
        out
    }

    /// The bookmark for an address, and the folder it is in.
    pub fn of(&self, url: &str) -> Option<(&Bookmark, u64)> {
        let mut found = None;
        walk(&self.list, 0, &mut |b, folder| {
            if found.is_none() && b.url == url {
                found = Some((b, folder));
            }
        });
        found
    }

    fn may_be_one(&self, url: &str) -> bool {
        is_openable_url(url) || !self.old_ports.is_empty() && own::path(url).is_some()
    }

    fn folder(&mut self, id: u64) -> Result<&mut List, String> {
        if id == 0 {
            return Ok(&mut self.list);
        }
        find(&mut self.list, id).and_then(|b| b.items.as_mut()).ok_or_else(|| "that folder is gone".into())
    }

    fn new_id(&mut self) -> u64 {
        self.last_id += 1;
        self.last_id
    }

    /// Makes a change to what the file holds now, and saves it. If either fails, everything stays
    /// as it was. `ids`: those the change is about.
    fn change<R>(&mut self, ids: &[u64], f: impl FnOnce(&mut Self) -> Result<R, String>) -> Result<R, String> {
        let _lock = lock()?;
        let shown = |me: &Self, id| get(&me.list, id).map(|b| (b.ts, b.items.is_some()));
        let meant: Vec<_> = ids.iter().map(|id| shown(self, *id)).collect();
        match self.reload() {
            Ok(()) => {}
            // Set aside, as when WolfLite starts. (A private window leaves that to the others.)
            Err(Unreadable::Broken(why)) if !is_private() => quarantine(&path(), &why),
            Err(Unreadable::Broken(why) | Unreadable::Not(why)) => return Err(format!("could not save bookmarks: the file can't be read: {why}")),
        }
        // Another process may have given the same id to something else.
        if ids.iter().zip(meant).any(|(id, m)| m.is_some() && shown(self, *id).is_some_and(|now| Some(now) != m)) {
            return Err("it is gone".into());
        }
        let before = self.list.clone();
        let done = f(self).and_then(|r| {
            if self.list != before {
                let file = serde_json::to_vec_pretty(&self.list).map_err(|e| e.to_string())?;
                write_file(&path(), &file).map_err(|e| format!("could not save bookmarks: {e}"))?;
                self.seen = stamp();
                self.rev += 1;
            }
            Ok(r)
        });
        if done.is_err() {
            self.list = before;
        }
        done
    }

    /// Bookmarks a page, first in `folder`. One that is bookmarked already stays where it is.
    pub fn add(&mut self, title: &str, url: &str, folder: u64) -> Result<u64, String> {
        self.add_at(title, url, folder, None)
    }

    /// The same, before the bookmark `before` (0: at the end; None: first).
    pub fn add_at(&mut self, title: &str, url: &str, folder: u64, before: Option<u64>) -> Result<u64, String> {
        let good = self.may_be_one(url);
        let title = Some(clean_text(title, 200)).filter(|t| !t.is_empty()).unwrap_or_else(|| url.to_string());
        self.change(&[folder], |me| {
            if let Some((b, _)) = me.of(url) {
                return Ok(b.id);
            }
            if !good {
                return Err("not a web address".into());
            }
            let id = me.new_id();
            let list = me.folder(folder)?;
            let at = before.map_or(0, |b| list.iter().position(|x| x.id == b).unwrap_or(list.len()));
            list.insert(at, Bookmark { id, title, url: url.into(), ts: now_secs(), items: None });
            Ok(id)
        })
    }

    /// A new folder, first in `folder`.
    pub fn add_folder(&mut self, title: &str, folder: u64) -> Result<u64, String> {
        let title = Some(clean_text(title, 100)).filter(|t| !t.is_empty()).ok_or("a folder needs a name")?;
        self.change(&[folder], |me| {
            let id = me.new_id();
            me.folder(folder)?.insert(0, Bookmark { id, title, url: String::new(), ts: now_secs(), items: Some(Vec::new()) });
            Ok(id)
        })
    }

    /// Gives a bookmark or folder another name, or a bookmark another address.
    pub fn edit(&mut self, id: u64, title: Option<&str>, url: Option<&str>) -> Result<u64, String> {
        let good = url.is_none_or(|u| self.may_be_one(u));
        self.change(&[id], |me| {
            let b = find(&mut me.list, id).ok_or("it is gone")?;
            if let Some(t) = title.map(|t| clean_text(t, 200)).filter(|t| !t.is_empty()) {
                b.title = t;
            }
            if let Some(u) = url.filter(|_| b.items.is_none()) {
                if !good {
                    return Err("not a web address".into());
                }
                b.url = u.into();
            }
            Ok(id)
        })
    }

    /// A folder goes with everything in it.
    pub fn remove(&mut self, id: u64) -> Result<u64, String> {
        self.change(&[id], |me| take(&mut me.list, id).map(|b| b.id).ok_or_else(|| "it is gone".into()))
    }

    /// Puts it in `folder`, before the bookmark `before` (0: at the end).
    pub fn put(&mut self, id: u64, folder: u64, before: u64) -> Result<u64, String> {
        if id == before {
            return Ok(id);
        }
        self.change(&[id, folder], |me| {
            // Taken out first: a folder can't be put into itself, it isn't there any more then.
            let b = take(&mut me.list, id).ok_or("it is gone")?;
            let list = me.folder(folder)?;
            let at = list.iter().position(|b| b.id == before).unwrap_or(list.len());
            list.insert(at, b);
            Ok(id)
        })
    }

    /// Adds what another browser had, in folders of the same names. Returns how many were new.
    pub fn import(&mut self, items: Vec<wl_import::Item>) -> Result<usize, String> {
        self.change(&[], |me| {
            let mut have: HashSet<String> = me.all().iter().map(|b| b.url.clone()).collect();
            let new: Vec<_> = items.into_iter().filter(|i| have.insert(i.url.clone())).collect();
            for i in &new {
                let mut folder = 0;
                for name in i.folder.iter().map(|n| clean_text(n, 100)).filter(|n| !n.is_empty()) {
                    let there = me.folder(folder)?.iter().find(|b| b.items.is_some() && b.title == name).map(|b| b.id);
                    folder = match there {
                        Some(id) => id,
                        None => {
                            let id = me.new_id();
                            me.folder(folder)?.push(Bookmark { id, title: name, url: String::new(), ts: i.ts, items: Some(Vec::new()) });
                            id
                        }
                    };
                }
                let id = me.new_id();
                me.folder(folder)?.push(Bookmark { id, title: clean_text(&i.title, 200), url: i.url.clone(), ts: i.ts, items: None });
            }
            Ok(new.len())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "a [work: b [deep: c]] d"
    fn show(list: &[Bookmark]) -> String {
        let one = |b: &Bookmark| match &b.items {
            Some(l) => format!("[{}: {}]", b.title, show(l)).replace(": ]", "]"),
            None => b.title.clone(),
        };
        list.iter().map(one).collect::<Vec<_>>().join(" ")
    }
    fn empty() -> (std::sync::MutexGuard<'static, ()>, Bookmarks) {
        let turn = crate::tabs::tests::turn();
        let _ = std::fs::remove_file(path());
        (turn, Bookmarks::load(Vec::new()))
    }

    #[test]
    fn folders_hold_bookmarks_and_folders_and_all_of_it_is_there_on_the_next_start() {
        let (_turn, mut b) = empty();
        let c = b.add("c", "https://c.test/", 0).unwrap();
        let work = b.add_folder("work", 0).unwrap();
        let deep = b.add_folder("deep", work).unwrap();
        b.add("b", "https://b.test/", work).unwrap();
        b.add("a", "https://a.test/", 0).unwrap();
        assert_eq!(show(b.tree()), "a [work: b [deep]] c");
        b.put(c, deep, 0).unwrap();
        assert_eq!(show(b.tree()), "a [work: b [deep: c]]");
        assert_eq!(b.of("https://c.test/").unwrap().1, deep);
        assert_eq!(b.add("again", "https://c.test/", 0).unwrap(), c, "a page is bookmarked once");
        assert_eq!(b.all().iter().map(|b| b.title.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);
        let again = Bookmarks::load(Vec::new());
        assert_eq!(show(again.tree()), "a [work: b [deep: c]]");
        // Moving to a place, renaming, and removing a folder with what is in it.
        let a = b.of("https://a.test/").unwrap().0.id;
        b.put(a, work, deep).unwrap();
        assert_eq!(show(b.tree()), "[work: b a [deep: c]]");
        b.edit(work, Some("  play\n "), Some("https://no.test/")).unwrap();
        b.edit(a, None, Some("https://a.test/2")).unwrap();
        assert_eq!((show(b.tree()).as_str(), b.of("https://a.test/2").is_some()), ("[play: b a [deep: c]]", true));
        b.remove(deep).unwrap();
        assert_eq!(show(Bookmarks::load(Vec::new()).tree()), "[play: b a]");
        // A new one in a place of its own.
        b.add_at("last", "https://last.test/", 0, Some(0)).unwrap();
        b.add_at("mid", "https://mid.test/", work, Some(a)).unwrap();
        b.add_at("e", "https://e.test/", 0, Some(work)).unwrap();
        assert_eq!(show(b.tree()), "e [play: b mid a] last");
        b.add_at("again", "https://mid.test/", 0, Some(0)).unwrap();
        assert_eq!(show(Bookmarks::load(Vec::new()).tree()), "e [play: b mid a] last", "one that is there stays where it is");
    }

    #[test]
    fn what_makes_no_sense_changes_nothing() {
        let (_turn, mut b) = empty();
        let out = b.add_folder("out", 0).unwrap();
        let inn = b.add_folder("in", out).unwrap();
        let a = b.add("a", "https://a.test/", inn).unwrap();
        let (before, rev) = (show(b.tree()), b.rev);
        assert!(b.put(out, inn, 0).is_err(), "a folder into a folder inside it");
        assert!(b.put(out, out, 0).is_err());
        assert!(b.put(a, a, 0).is_err(), "a bookmark is no folder");
        assert!(b.put(999, 0, 0).is_err() && b.remove(999).is_err() && b.edit(999, Some("x"), None).is_err());
        assert!(b.add("x", "javascript:alert(1)", 0).is_err() && b.edit(a, None, Some("javascript:alert(1)")).is_err());
        assert!(b.add("x", "https://x.test/", 999).is_err() && b.add_folder("  ", 0).is_err());
        assert_eq!((show(b.tree()), b.rev), (before, rev));
    }

    #[test]
    fn a_list_from_before_folders_is_read_and_a_change_that_is_not_saved_is_undone() {
        let (_turn, _) = empty();
        std::fs::write(path(), r#"[{"title":"Old","url":"https://old.test/","ts":5},{"title":"Older","url":"https://older.test/","ts":4}]"#).unwrap();
        let mut b = Bookmarks::load(Vec::new());
        assert_eq!((show(b.tree()).as_str(), b.tree()[0].id, b.tree()[1].id, b.tree()[0].ts), ("Old Older", 1, 2, 5));
        // Nothing can be written: a folder is where the file should go.
        let _ = std::fs::remove_file(path());
        std::fs::create_dir_all(path().join("x")).unwrap();
        assert!(b.remove(1).unwrap_err().contains("could not save"));
        assert_eq!(show(b.tree()), "Old Older");
        std::fs::remove_dir_all(path()).unwrap();
    }

    #[test]
    fn a_bookmark_of_an_own_page_follows_it_to_the_scheme() {
        let (_turn, _) = empty();
        let old = r#"[{"title":"S","url":"http://127.0.0.1:8090/settings#dim","ts":5},{"title":"f","items":[{"title":"H","url":"http://127.0.0.1:18090/history"},{"title":"other","url":"http://127.0.0.1:8090/ui"}]}]"#;
        std::fs::write(path(), old).unwrap();
        let urls = |b: &Bookmarks| b.all().iter().map(|b| b.url.clone()).collect::<Vec<_>>();
        let mut b = Bookmarks::load(own::old_ports());
        let new = ["wolf://localhost/settings#dim", "wolf://localhost/history", "http://127.0.0.1:8090/ui"];
        assert_eq!(urls(&b), new);
        assert_eq!(std::fs::read_to_string(path()).unwrap(), old, "an older WolfLite can still use the file");
        b.reload().unwrap();
        assert_eq!(urls(&b), new);
        b.add("About", "wolf://localhost/about", 0).unwrap();
        assert!(b.add("x", "wolf://localhost/api/history/clear", 0).is_err() && b.edit(1, None, Some("wolf://elsewhere/")).is_err());
        assert_eq!(urls(&Bookmarks::load(own::old_ports())).len(), 4);
        // Where the pages come from a port, nothing changes and the scheme is unknown.
        std::fs::write(path(), old).unwrap();
        let mut b = Bookmarks::load(Vec::new());
        assert_eq!(urls(&b)[0], "http://127.0.0.1:8090/settings#dim");
        assert!(b.add("About", "wolf://localhost/about", 0).is_err());
    }

    #[test]
    fn a_change_is_made_to_what_the_file_holds_now() {
        let (_turn, mut main) = empty();
        let old = main.add("old", "https://old.test/", 0).unwrap();
        let mut private = Bookmarks::load(Vec::new());
        // One is added and one removed; the other process knows nothing of it.
        main.add("new", "https://new.test/", 0).unwrap();
        main.remove(old).unwrap();
        private.add("mine", "https://mine.test/", 0).unwrap();
        assert_eq!(show(private.tree()), "mine new", "nothing is lost, and what was removed stays away");
        assert!(private.edit(old, Some("back"), None).is_err());
        let rev = main.rev;
        main.refresh();
        assert_eq!((show(main.tree()).as_str(), main.rev > rev), ("mine new", true), "seen, and the toolbar is told");
        let rev = main.rev;
        main.refresh();
        assert_eq!(main.rev, rev, "only once");
        // Bookmarked in both: it is there once.
        private.add("p", "https://both.test/", 0).unwrap();
        main.add("m", "https://both.test/", 0).unwrap();
        assert_eq!(show(Bookmarks::load(Vec::new()).tree()), "p mine new");
    }

    #[test]
    fn an_id_that_another_process_gave_to_something_else_is_not_taken_for_the_first() {
        let (_turn, mut b) = empty();
        let id = b.add("a", "https://a.test/", 0).unwrap();
        std::fs::write(path(), format!(r#"[{{"id":{id},"title":"other","url":"https://other.test/","ts":7}}]"#)).unwrap();
        assert_eq!(b.remove(id).unwrap_err(), "it is gone");
        assert_eq!(show(Bookmarks::load(Vec::new()).tree()), "other");
        // Those without an id get the same one each time.
        std::fs::write(path(), r#"[{"title":"x","url":"https://x.test/"},{"title":"y","url":"https://y.test/"}]"#).unwrap();
        let mut b = Bookmarks::load(Vec::new());
        b.edit(2, Some("why"), None).unwrap();
        b.edit(1, Some("ex"), None).unwrap();
        assert_eq!(show(b.tree()), "ex why");
    }

    #[test]
    fn a_file_that_is_gone_or_broken_does_not_take_the_bookmarks_with_it() {
        let (_turn, mut b) = empty();
        b.add("a", "https://a.test/", 0).unwrap();
        std::fs::remove_file(path()).unwrap();
        b.refresh();
        b.add("b", "https://b.test/", 0).unwrap();
        assert_eq!(show(Bookmarks::load(Vec::new()).tree()), "b a");
        std::fs::write(path(), "[{\"title\":\"cut o").unwrap();
        b.refresh();
        assert_eq!(show(b.tree()), "b a");
        b.add("c", "https://c.test/", 0).unwrap();
        assert_eq!(show(Bookmarks::load(Vec::new()).tree()), "c b a");
        let aside = || std::fs::read_dir(data_dir()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("bookmarks.json.corrupt-")).collect::<Vec<_>>();
        assert_eq!(aside().len(), 1, "the broken file is kept");
        aside().iter().for_each(|e| std::fs::remove_file(e.path()).unwrap());
    }

    #[test]
    fn many_at_once_lose_nothing() {
        let (_turn, _) = empty();
        // (each with a list and a lock of its own, like a process)
        let all: Vec<_> = ["m", "p"].into_iter().map(|who| std::thread::spawn(move || {
            let mut b = Bookmarks::load(Vec::new());
            for i in 0..20 {
                b.add(&format!("{who}{i}"), &format!("https://{who}{i}.test/"), 0).unwrap();
            }
        })).collect();
        all.into_iter().for_each(|t| t.join().unwrap());
        let b = Bookmarks::load(Vec::new());
        let ids: HashSet<u64> = b.tree().iter().map(|b| b.id).collect();
        assert_eq!((b.tree().len(), ids.len()), (40, 40));
    }

    #[test]
    fn what_another_process_did_without_saying_so_is_not_done_twice() {
        use wl_channel::{Bookmark as Asked, Change};
        let (_turn, mut main) = empty();
        let (a, b) = (main.add("a", "https://a.test/", 0).unwrap(), main.add("b", "https://b.test/", 0).unwrap());
        main.add_folder("New", 0).unwrap();
        let mut private = Bookmarks::load(Vec::new());
        let before = private.tree().to_vec();
        let ask = |change, id, title: &str| Asked { change, id, title: Some(title.into()), url: None, folder: None, before: None };
        assert_eq!(private.made_meanwhile(&before, &ask(Change::Remove, Some(a), "")), None);
        assert_eq!(private.made_meanwhile(&before, &ask(Change::Folder, None, "New")), None, "that one was there before");
        main.remove(a).unwrap();
        assert_eq!(private.made_meanwhile(&before, &ask(Change::Remove, Some(a), "")), Some(a));
        assert_eq!(private.made_meanwhile(&before, &ask(Change::Remove, Some(b), "")), None);
        let f = main.add_folder("New", 0).unwrap();
        assert_eq!(private.made_meanwhile(&before, &ask(Change::Folder, None, "New")), Some(f));
    }

    #[test]
    fn an_import_keeps_the_folders_and_adds_nothing_twice() {
        let (_turn, mut b) = empty();
        b.add("mine", "https://a.test/", 0).unwrap();
        let item = |t: &str, folder: &[&str]| wl_import::Item { title: t.into(), url: format!("https://{t}.test/"), ts: 1, folder: folder.iter().map(|f| f.to_string()).collect() };
        let all = || vec![item("a", &["work"]), item("b", &["work", "deep"]), item("c", &["work"]), item("d", &[]), item("d", &["work"])];
        assert_eq!(b.import(all()).unwrap(), 3);
        assert_eq!(show(b.tree()), "mine [work: [deep: b] c] d");
        assert_eq!(b.import(all()).unwrap(), 0);
        assert_eq!(b.rev, 2);
    }
}
