//! Bookmarks, in folders that can hold folders. `bookmarks.json` in the data folder is the
//! tree as it is; a plain list, as WolfLite wrote it before there were folders, is one too.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::{clean_text, data_dir, is_openable_url, load_mended, now_secs, own, write_file};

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
}

type List = Vec<Bookmark>;

fn path() -> std::path::PathBuf {
    data_dir().join("bookmarks.json")
}

/// Folders in folders, at most. (Two levels of JSON each, and it isn't read back beyond 128.)
const DEEPEST: usize = 50;

fn depth(list: &[Bookmark]) -> usize {
    list.iter().filter_map(|b| b.items.as_deref()).map(|l| 1 + depth(l)).max().unwrap_or(0)
}

/// The bookmarks that can be read, in the folders they were in.
fn mended(was: serde_json::Value) -> Option<List> {
    let serde_json::Value::Array(all) = was else { return None };
    let one = |mut v: serde_json::Value| {
        let inside = v.as_object_mut()?.remove("items").filter(|i| !i.is_null());
        let mut b: Bookmark = serde_json::from_value(v).ok()?;
        b.items = inside.map(|i| mended(i).unwrap_or_default());
        Some(b)
    };
    Some(all.into_iter().filter_map(one).collect())
}

/// The highest id: JavaScript can't tell the numbers beyond it apart.
const LAST_ID: u64 = (1 << 53) / 2;

/// Gives an id to each that has none, or one that came before.
fn number(list: &mut [Bookmark], seen: &mut HashSet<u64>, last: &mut u64) {
    for b in list {
        if b.id == 0 || b.id > LAST_ID || !seen.insert(b.id) {
            *last += 1;
            b.id = *last;
        }
        number(b.items.as_deref_mut().unwrap_or_default(), seen, last);
    }
}
fn highest(list: &[Bookmark]) -> u64 {
    list.iter().map(|b| Some(b.id).filter(|id| *id <= LAST_ID).unwrap_or(0).max(highest(b.items.as_deref().unwrap_or_default()))).max().unwrap_or(0)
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
        let mut b = Bookmarks { list: load_mended(&path(), mended), old_ports, ..Default::default() };
        renew(&mut b.list, &b.old_ports);
        b.last_id = highest(&b.list);
        number(&mut b.list, &mut HashSet::new(), &mut b.last_id);
        b
    }

    /// Reads them again: another WolfLite changed them.
    pub fn reload(&mut self) {
        *self = Bookmarks { rev: self.rev + 1, ..Self::load(std::mem::take(&mut self.old_ports)) };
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
        is_openable_url(url) || !self.old_ports.is_empty() && own::path(url).is_some() && !url.chars().any(|c| c.is_whitespace() || c.is_control())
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

    /// Makes a change and saves it. If either fails, everything stays as it was.
    fn change<R>(&mut self, f: impl FnOnce(&mut Self) -> Result<R, String>) -> Result<R, String> {
        let before = self.list.clone();
        let done = f(self).and_then(|r| {
            let file = serde_json::to_vec_pretty(&self.list).map_err(|e| e.to_string())?;
            write_file(&path(), &file).map_err(|e| format!("could not save bookmarks: {e}"))?;
            Ok(r)
        });
        match done {
            Ok(_) => self.rev += 1,
            Err(_) => self.list = before,
        }
        done
    }

    /// Bookmarks a page, first in `folder`. One that is bookmarked already stays where it is.
    pub fn add(&mut self, title: &str, url: &str, folder: u64) -> Result<u64, String> {
        self.add_at(title, url, folder, None)
    }

    /// The same, before the bookmark `before` (0: at the end; None: first).
    pub fn add_at(&mut self, title: &str, url: &str, folder: u64, before: Option<u64>) -> Result<u64, String> {
        if let Some((b, _)) = self.of(url) {
            return Ok(b.id);
        }
        if !self.may_be_one(url) {
            return Err("not a web address".into());
        }
        let title = Some(clean_text(title, 200)).filter(|t| !t.is_empty()).unwrap_or_else(|| url.to_string());
        self.change(|me| {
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
        self.change(|me| {
            let id = me.new_id();
            me.folder(folder)?.insert(0, Bookmark { id, title, url: String::new(), ts: now_secs(), items: Some(Vec::new()) });
            me.not_too_deep()?;
            Ok(id)
        })
    }

    fn not_too_deep(&self) -> Result<(), String> {
        if depth(&self.list) > DEEPEST { Err(format!("folders can't be more than {DEEPEST} deep")) } else { Ok(()) }
    }

    /// Gives a bookmark or folder another name, or a bookmark another address.
    pub fn edit(&mut self, id: u64, title: Option<&str>, url: Option<&str>) -> Result<u64, String> {
        let good = url.is_none_or(|u| self.may_be_one(u));
        self.change(|me| {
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
        self.change(|me| take(&mut me.list, id).map(|b| b.id).ok_or_else(|| "it is gone".into()))
    }

    /// Puts it in `folder`, before the bookmark `before` (0: at the end).
    pub fn put(&mut self, id: u64, folder: u64, before: u64) -> Result<u64, String> {
        if id == before {
            return Ok(id);
        }
        self.change(|me| {
            // Taken out first: a folder can't be put into itself, it isn't there any more then.
            let b = take(&mut me.list, id).ok_or("it is gone")?;
            let list = me.folder(folder)?;
            let at = list.iter().position(|b| b.id == before).unwrap_or(list.len());
            let folder = b.items.is_some();
            list.insert(at, b);
            if folder {
                me.not_too_deep()?;
            }
            Ok(id)
        })
    }

    /// Adds what another browser had, in folders of the same names. Returns how many were new.
    pub fn import(&mut self, items: Vec<wl_import::Item>) -> Result<usize, String> {
        let mut have: HashSet<String> = self.all().iter().map(|b| b.url.clone()).collect();
        let new: Vec<_> = items.into_iter().filter(|i| have.insert(i.url.clone())).collect();
        if new.is_empty() {
            return Ok(0);
        }
        self.change(|me| {
            // (Those that follow each other in one folder together: looking for it takes a while if there are many.)
            for together in new.chunk_by(|a, b| a.folder == b.folder) {
                let (i, mut folder) = (&together[0], 0);
                for name in i.folder.iter().map(|n| clean_text(n, 100)).filter(|n| !n.is_empty()).take(DEEPEST) {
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
                let first = me.last_id + 1;
                me.last_id += together.len() as u64;
                let marks = (first..).zip(together).map(|(id, i)| Bookmark { id, title: clean_text(&i.title, 200), url: i.url.clone(), ts: i.ts, items: None });
                me.folder(folder)?.extend(marks);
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
        b.reload();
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
    fn what_is_saved_can_be_read_again() {
        let (_turn, mut b) = empty();
        let mut at = 0;
        for i in 0..DEEPEST {
            at = b.add_folder(&format!("f{i}"), at).unwrap();
        }
        assert!(b.add_folder("too deep", at).is_err());
        b.add("deep", "https://deep.test/", at).unwrap();
        let more = wl_import::Item { title: "i".into(), url: "https://i.test/".into(), ts: 0, folder: (0..200).map(|i| format!("d{i}")).collect() };
        b.import(vec![more]).unwrap();
        assert_eq!(Bookmarks::load(Vec::new()).tree(), b.tree());
        // One that is wrong, and a number JavaScript can't tell from others.
        std::fs::write(path(), format!(r#"[{{"id":{},"title":"a","url":"https://a.test/"}},{{"title":null}},{{"title":"f","items":[{{"title":1}},{{"title":"b","url":"https://b.test/"}}]}}]"#, u64::MAX)).unwrap();
        let mut b = Bookmarks::load(Vec::new());
        assert_eq!(show(b.tree()), "a [f: b]");
        assert!(b.add("c", "https://c.test/", 0).unwrap() < LAST_ID);
        for p in crate::copies(&path()) {
            std::fs::remove_file(p).unwrap();
        }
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
