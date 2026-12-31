//! Add-ons: getting them, keeping them and their list, and keeping them up to date.
//!
//! Each one is a folder in `addons/` in the data folder, named after where it came from,
//! and an entry in `addons.json`. The engine loads it from that folder (see addons.rs in
//! wolf-shell). Adding one takes two steps: `prepare` gets the package and says what it
//! is and what it may do, and only `add` puts it to work, after you agreed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::{data_dir, load_json, load_mended, mended_list, now_secs, write_atomic};

pub mod adapt;
pub mod store;
pub mod zip;

/// Sent to the window, which owns the engine. The answer to Load is the engine's id for it.
#[derive(Debug, Clone)]
pub enum EngineOp {
    Load(PathBuf),
    Remove(String),
    Enable(String, bool),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Addon {
    /// Its folder, and its name in requests.
    pub key: String,
    /// "firefox:ublock-origin", "chrome:..."
    pub from: String,
    pub guid: String,
    pub on: bool,
    /// It may run in private windows too.
    pub private: bool,
    pub engine_id: String,
    pub added: u64,
    /// A newer version that asks for more than you agreed to. It isn't used by itself.
    pub wants_more: String,
    /// What the engine was last given: the version, with WolfLite's changes to it.
    pub given: String,
    #[serde(flatten)]
    pub about: adapt::About,
}

impl Addon {
    fn now(&self) -> String {
        format!("{} {}", self.about.version, adapt::CHANGES)
    }
    /// Its files are other ones than the engine was given. It goes on with the background it
    /// has until it is given the add-on again.
    pub fn stale(&self) -> bool {
        self.on && self.given != self.now()
    }
}

struct Waiting {
    addon: Addon,
    dir: PathBuf,
    since: Instant,
}

#[derive(Default)]
pub struct Addons {
    /// The folder with each add-on's folder, and the list next to it.
    root: PathBuf,
    list_path: PathBuf,
    pub list: Mutex<Vec<Addon>>,
    /// Got and unpacked, waiting for your yes.
    waiting: Mutex<HashMap<String, Waiting>>,
}

/// A private window's engine folder is deleted when it closes. What the add-ons you allowed
/// there keep for themselves, such as being signed in, waits here for the next one. It is
/// apart from what they keep for your other windows.
fn private_store() -> PathBuf {
    data_dir().join("private-addons")
}

/// Where in an engine's profile the add-on with this id keeps its data.
fn parts_of(id: &str) -> Vec<String> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_lowercase()) {
        return Vec::new();
    }
    let db = format!("IndexedDB/chrome-extension_{id}_0.indexeddb");
    vec![format!("Local Extension Settings/{id}"), format!("Sync Extension Settings/{id}"), format!("{db}.leveldb"), format!("{db}.blob")]
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &to.join(e.file_name()))?;
        } else if e.file_name() != "LOCK" {
            std::fs::copy(e.path(), to.join(e.file_name()))?;
        }
    }
    Ok(())
}

/// Before a private window's engine starts (`profile`: its folder for a profile).
pub fn bring_private_data(profile: &Path) {
    for part in Addons::load_private().list.lock().unwrap().iter().flat_map(|a| parts_of(&a.engine_id)) {
        let from = private_store().join(&part);
        if from.is_dir() {
            if let Err(e) = copy_dir(&from, &profile.join(&part)) {
                eprintln!("WolfLite: an add-on's data for private windows: {e}");
            }
        }
    }
}

/// After it has ended, before the folder is deleted.
pub fn keep_private_data(profile: &Path) {
    for part in Addons::load_private().list.lock().unwrap().iter().flat_map(|a| parts_of(&a.engine_id)) {
        let (from, to) = (profile.join(&part), private_store().join(&part));
        let new = to.with_extension("new");
        let _ = std::fs::remove_dir_all(&new);
        // (the old copy stays if this one can't be made)
        if from.is_dir() && copy_dir(&from, &new).is_ok() {
            let _ = std::fs::remove_dir_all(&to);
            let _ = std::fs::rename(&new, &to);
        }
    }
}

const ABOUT_FILE: &str = "wolflite-about.json";

fn random_name() -> String {
    let mut b = [0u8; 12];
    getrandom::getrandom(&mut b).expect("OS random source unavailable");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Is version `a` newer than `b`? Compared number by number.
fn newer(a: &str, b: &str) -> bool {
    let n = |v: &str| v.split(['.', '-']).map(|p| p.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    let (mut a, mut b) = (n(a), n(b));
    let len = a.len().max(b.len());
    a.resize(len, 0);
    b.resize(len, 0);
    a > b
}

impl Addons {
    /// Reads the list, and puts newer versions got meanwhile in place: the engine isn't
    /// running yet, so their files aren't in use.
    pub fn load() -> Self {
        Self::load_from(&data_dir())
    }

    /// For a private window: the ones you allowed there, as they are.
    pub fn load_private() -> Self {
        let data = data_dir();
        let (root, list_path) = (data.join("addons"), data.join("addons.json"));
        let mut list: Vec<Addon> = load_json(&list_path);
        list.retain(|a| a.on && a.private && zip::safe_path(&a.key).is_some() && !a.key.contains('/'));
        Addons { root, list_path, list: Mutex::new(list), waiting: Mutex::new(HashMap::new()) }
    }

    /// Lets an add-on into private windows, or not (and then what it kept there goes).
    pub fn set_private(&self, key: &str, private: bool) -> Result<(), String> {
        let a = self.get(key).ok_or("no such add-on")?;
        self.list.lock().unwrap().iter_mut().filter(|a| a.key == key).for_each(|a| a.private = private);
        if !private {
            for part in parts_of(&a.engine_id) {
                let _ = std::fs::remove_dir_all(private_store().join(part));
            }
        }
        self.save()
    }

    fn load_from(data: &Path) -> Self {
        let (root, list_path) = (data.join("addons"), data.join("addons.json"));
        // Without a list it can't be known what isn't needed any more, so all of it stays.
        let known = std::fs::read(&list_path).is_ok_and(|b| serde_json::from_slice::<Vec<serde::de::IgnoredAny>>(&b).is_ok());
        let mut list: Vec<Addon> = load_mended(&list_path, mended_list);
        list.retain(|a| zip::safe_path(&a.key).is_some() && !a.key.contains('/'));
        let mut changed = false;
        for a in list.iter_mut() {
            let (dir, next) = (root.join(&a.key), root.join(format!("{}.next", a.key)));
            let Some(about) = std::fs::read(next.join(ABOUT_FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()) else { continue };
            let old = root.join(format!(".old-{}", random_name()));
            // (none there: WolfLite was killed between these two)
            if std::fs::rename(&dir, &old).is_ok() || !dir.exists() {
                if std::fs::rename(&next, &dir).is_ok() {
                    a.about = about;
                    a.wants_more.clear();
                    changed = true;
                } else {
                    let _ = std::fs::rename(&old, &dir);
                }
            }
        }
        for a in &list {
            // (`given` is the version, a space, and WolfLite's changes; older lists don't have it)
            let had = a.given.split(' ').next().filter(|v| !v.is_empty()).unwrap_or(&a.about.version);
            adapt::refresh(&root.join(&a.key), a.from.starts_with("firefox:"), (&a.engine_id, had));
        }
        // Leftovers: packages nobody said yes to, and versions that were replaced.
        for e in std::fs::read_dir(&root).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || known && !list.iter().any(|a| name == a.key || name == format!("{}.next", a.key)) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
        let me = Addons { root, list_path, list: Mutex::new(list), waiting: Mutex::new(HashMap::new()) };
        if changed {
            let _ = me.save();
        }
        me
    }

    fn save(&self) -> Result<(), String> {
        let list = self.list.lock().unwrap();
        write_atomic(&self.list_path, &serde_json::to_vec_pretty(&*list).map_err(|e| e.to_string())?).map_err(|e| format!("could not save the list of add-ons: {e}"))
    }

    /// Unpacks and adapts a package into `dir`.
    fn unpack(p: &store::Package, dir: &Path) -> Result<adapt::About, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("could not make a folder for it: {e}"))?;
        let about = zip::unpack(&p.zip, dir).and_then(|()| adapt::adapt(dir)).and_then(|about| {
            if let Some(k) = &p.public_key {
                // Keeps the id it has in Chrome, which some depend on.
                let path = dir.join("manifest.json");
                let mut m: serde_json::Value = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).ok_or("no manifest")?;
                m["key"] = serde_json::json!(store::base64(k));
                std::fs::write(&path, m.to_string()).map_err(|e| e.to_string())?;
            }
            Ok(about)
        });
        if about.is_err() {
            let _ = std::fs::remove_dir_all(dir);
        }
        about
    }

    /// Gets an add-on and says what it is. Returns the name to `add` it by.
    pub fn prepare(&self, id: &str) -> Result<(String, Addon), String> {
        let package = store::fetch(id)?;
        self.prepare_package(id, package)
    }

    fn prepare_package(&self, id: &str, package: store::Package) -> Result<(String, Addon), String> {
        if self.list.lock().unwrap().iter().any(|a| a.key == package.key) {
            return Err("you already have it".into());
        }
        let token = random_name();
        let dir = self.root.join(format!(".new-{token}"));
        let about = Self::unpack(&package, &dir)?;
        let addon = Addon { key: package.key, from: id.to_string(), guid: package.guid, on: true, about, ..Default::default() };
        let mut w = self.waiting.lock().unwrap();
        // What was looked at and never answered.
        w.retain(|_, x| x.since.elapsed() < Duration::from_secs(1800) || std::fs::remove_dir_all(&x.dir).is_err());
        w.insert(token.clone(), Waiting { addon: addon.clone(), dir, since: Instant::now() });
        Ok((token, addon))
    }

    pub fn cancel(&self, token: &str) {
        if let Some(w) = self.waiting.lock().unwrap().remove(token) {
            let _ = std::fs::remove_dir_all(w.dir);
        }
    }

    /// Puts a prepared add-on to work.
    pub fn add(&self, token: &str, engine: impl Fn(EngineOp) -> Result<String, String>) -> Result<Addon, String> {
        let w = self.waiting.lock().unwrap().remove(token).ok_or("that took too long. Try again")?;
        let mut addon = w.addon;
        let dir = self.root.join(&addon.key);
        let have = |k: &str| self.list.lock().unwrap().iter().any(|a| a.key == k);
        if have(&addon.key) {
            let _ = std::fs::remove_dir_all(w.dir);
            return Err("you already have it".into());
        }
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::rename(&w.dir, &dir).map_err(|e| format!("could not put it in place: {e}"))?;
        let loaded = engine(EngineOp::Load(dir.clone())).or_else(|_| {
            adapt::simplify(&dir)?;
            engine(EngineOp::Load(dir.clone()))
        });
        match loaded {
            Ok(id) => addon.engine_id = id,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(e);
            }
        }
        addon.added = now_secs();
        addon.given = addon.now();
        self.list.lock().unwrap().push(addon.clone());
        self.save()?;
        Ok(addon)
    }

    /// The engine was given the add-on it knew as `old` again, and knows it as `new`.
    pub fn renamed(&self, old: &str, new: &str) {
        self.list.lock().unwrap().iter_mut().filter(|a| a.engine_id == old).for_each(|a| {
            a.engine_id = new.to_string();
            a.given = a.now();
        });
        if let Err(e) = self.save() {
            eprintln!("WolfLite: {e}");
        }
    }

    pub fn get(&self, key: &str) -> Option<Addon> {
        self.list.lock().unwrap().iter().find(|a| a.key == key).cloned()
    }

    pub fn set(&self, key: &str, on: bool, engine: impl Fn(EngineOp) -> Result<String, String>) -> Result<(), String> {
        let a = self.get(key).ok_or("no such add-on")?;
        engine(EngineOp::Enable(a.engine_id, on))?;
        self.list.lock().unwrap().iter_mut().filter(|a| a.key == key).for_each(|a| a.on = on);
        self.save()
    }

    pub fn remove(&self, key: &str, engine: impl Fn(EngineOp) -> Result<String, String>) -> Result<(), String> {
        let a = self.get(key).ok_or("no such add-on")?;
        engine(EngineOp::Remove(a.engine_id.clone()))?;
        for part in parts_of(&a.engine_id) {
            let _ = std::fs::remove_dir_all(private_store().join(part));
        }
        self.list.lock().unwrap().retain(|a| a.key != key);
        for d in [a.key.clone(), format!("{}.next", a.key)] {
            let _ = std::fs::remove_dir_all(self.root.join(d)); // what is still in use goes on the next start
        }
        self.save()
    }

    /// The folder the engine loads `key` from.
    pub fn dir(&self, key: &str) -> PathBuf {
        self.root.join(key)
    }

    /// Its icon: the file's content and type.
    pub fn icon(&self, key: &str) -> Option<(Vec<u8>, &'static str)> {
        let a = self.get(key).filter(|a| !a.about.icon.is_empty())?;
        self.read_icon(&self.dir(key), &a.about.icon)
    }
    pub fn waiting_icon(&self, token: &str) -> Option<(Vec<u8>, &'static str)> {
        let (dir, icon) = self.waiting.lock().unwrap().get(token).map(|w| (w.dir.clone(), w.addon.about.icon.clone()))?;
        self.read_icon(&dir, &icon)
    }
    fn read_icon(&self, dir: &Path, icon: &str) -> Option<(Vec<u8>, &'static str)> {
        let kind = match icon.rsplit('.').next()?.to_ascii_lowercase().as_str() {
            "png" => "image/png",
            "svg" => "image/svg+xml",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            "ico" => "image/x-icon",
            _ => return None,
        };
        zip::safe_path(icon)?;
        let file = std::fs::canonicalize(dir.join(icon)).ok()?;
        // (a link in it may lead elsewhere)
        if !file.is_file() || !file.starts_with(std::fs::canonicalize(dir).ok()?) {
            return None;
        }
        Some((std::fs::read(file).ok().filter(|b| b.len() < 4_000_000)?, kind))
    }

    /// Gets newer versions. They are used from the next start on.
    pub fn update(&self) -> Result<usize, String> {
        let have: Vec<Addon> = self.list.lock().unwrap().iter().filter(|a| !a.guid.is_empty()).cloned().collect();
        let of = |from: &str| have.iter().filter(|a| a.from.starts_with(from)).map(|a| a.guid.as_str()).collect::<Vec<_>>();
        let (mozilla, chrome) = (of("firefox:"), of("chrome:"));
        let mut all = if mozilla.is_empty() { Vec::new() } else { store::newest(&mozilla)? };
        if !chrome.is_empty() {
            all.extend(store::newest_chrome(&chrome)?);
        }
        let mut got = 0;
        for (guid, id, version) in all {
            let Some(a) = have.iter().find(|a| a.guid == guid) else { continue };
            let next = self.root.join(format!("{}.next", a.key));
            let waiting = std::fs::read(next.join(ABOUT_FILE)).ok().and_then(|b| serde_json::from_slice::<adapt::About>(&b).ok()).map(|n| n.version);
            if !newer(&version, waiting.as_deref().unwrap_or(&a.about.version)) {
                continue;
            }
            if a.wants_more == version {
                continue;
            }
            let Ok(package) = store::fetch(&id) else { continue };
            if package.key == a.key && self.stage(a, &package).is_ok() {
                got += 1;
            }
        }
        Ok(got)
    }

    /// Lays a newer version of `a` ready next to it, unless it asks for more than you agreed to.
    fn stage(&self, a: &Addon, package: &store::Package) -> Result<(), String> {
        let (tmp, next) = (self.root.join(format!(".new-{}", random_name())), self.root.join(format!("{}.next", a.key)));
        let about = Self::unpack(package, &tmp)?;
        let more = about.asks.iter().any(|x| !a.about.asks.contains(x));
        if more {
            self.list.lock().unwrap().iter_mut().filter(|x| x.key == a.key).for_each(|x| x.wants_more = about.version.clone());
            self.save()?;
        }
        let done = if more { Err("it asks for more".to_string()) } else {
            serde_json::to_vec(&about).map_err(|e| e.to_string())
                .and_then(|b| std::fs::write(tmp.join(ABOUT_FILE), b).map_err(|e| e.to_string()))
                .and_then(|()| { let _ = std::fs::remove_dir_all(&next); std::fs::rename(&tmp, &next).map_err(|e| e.to_string()) })
        };
        if done.is_err() {
            let _ = std::fs::remove_dir_all(&tmp);
        }
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("wl-addons-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }
    fn package(key: &str, version: &str, permissions: &str) -> store::Package {
        let m = format!(r#"{{ "manifest_version": 2, "name": "Test", "version": "{version}", "icons": {{ "48": "i.png" }}, "permissions": [{permissions}] }}"#);
        store::Package { key: key.into(), guid: "a@b".into(), zip: zip::pack(&[("manifest.json", m.as_bytes()), ("i.png", b"PNG")]), public_key: None }
    }

    #[test]
    fn an_add_on_is_only_put_to_work_after_a_yes_and_leaves_nothing_when_removed() {
        let d = folder("yes");
        let root = d.join("addons");
        let ops = Mutex::new(Vec::new());
        let engine = |op: EngineOp| {
            ops.lock().unwrap().push(format!("{op:?}"));
            Ok("enginesname".to_string())
        };
        let a = Addons::load_from(&d);
        let (token, about) = a.prepare_package("firefox:test", package("ff-1", "1.0", "\"tabs\"")).unwrap();
        assert_eq!(about.about.asks, ["See the addresses of your open tabs"]);
        assert!(a.list.lock().unwrap().is_empty() && ops.lock().unwrap().is_empty(), "nothing happens before you agree");
        assert_eq!(a.waiting_icon(&token).unwrap().0, b"PNG");
        a.cancel(&token);
        assert!(a.add(&token, engine).unwrap_err().contains("Try again"));
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);

        let (token, _) = a.prepare_package("firefox:test", package("ff-1", "1.0", "")).unwrap();
        assert_eq!(a.add(&token, engine).unwrap().engine_id, "enginesname");
        assert!(a.prepare_package("firefox:test", package("ff-1", "1.0", "")).unwrap_err().contains("already"));
        assert_eq!(a.icon("ff-1").unwrap(), (b"PNG".to_vec(), "image/png"));
        a.set("ff-1", false, engine).unwrap();
        let again = Addons::load_from(&d);
        assert!(!again.get("ff-1").unwrap().on, "kept for the next start");
        again.remove("ff-1", engine).unwrap();
        assert!(Addons::load_from(&d).list.lock().unwrap().is_empty() && !root.join("ff-1").exists());
        assert_eq!(ops.lock().unwrap().len(), 3);
    }

    #[test]
    fn no_add_on_is_lost_with_its_list_or_when_wolflite_is_killed_while_it_is_replaced() {
        let d = folder("lost");
        let root = d.join("addons");
        let a = Addons::load_from(&d);
        let (token, _) = a.prepare_package("firefox:t", package("ff-4", "1", "")).unwrap();
        let old = a.add(&token, |_| Ok("id".into())).unwrap();
        a.stage(&old, &package("ff-4", "2", "")).unwrap();
        std::fs::rename(root.join("ff-4"), root.join(".old-x")).unwrap();
        assert_eq!(Addons::load_from(&d).get("ff-4").unwrap().about.version, "2");
        assert!(root.join("ff-4").is_dir() && !root.join(".old-x").exists());
        for damage in ["[{\"key\":", "{}", ""] {
            std::fs::write(d.join("addons.json"), damage).unwrap();
            Addons::load_from(&d);
            assert!(root.join("ff-4").is_dir(), "{damage}");
        }
        std::fs::write(d.join("addons.json"), "[]").unwrap();
        Addons::load_from(&d);
        assert!(!root.join("ff-4").exists(), "removed while it was in use");
    }

    #[test]
    fn one_the_engine_refuses_gets_a_second_try_and_then_is_gone() {
        let d = folder("refused");
        let root = d.join("addons");
        let a = Addons::load_from(&d);
        let tries = Mutex::new(0);
        let (token, _) = a.prepare_package("firefox:t", package("ff-2", "1", "")).unwrap();
        let e = a.add(&token, |_| { *tries.lock().unwrap() += 1; Err("the engine refused it".into()) }).unwrap_err();
        assert_eq!((e.as_str(), *tries.lock().unwrap()), ("the engine refused it", 2));
        assert!(!root.join("ff-2").exists() && a.list.lock().unwrap().is_empty());
    }

    #[test]
    fn a_newer_version_waits_for_the_next_start_and_never_gets_more_rights_by_itself() {
        let d = folder("newer");
        let root = d.join("addons");
        let a = Addons::load_from(&d);
        let (token, _) = a.prepare_package("firefox:t", package("ff-3", "1.9", "")).unwrap();
        let old = a.add(&token, |_| Ok("id".into())).unwrap();
        assert!(a.stage(&old, &package("ff-3", "1.11", "\"tabs\"")).unwrap_err().contains("more"));
        assert_eq!(a.get("ff-3").unwrap().wants_more, "1.11", "you are told instead");
        a.stage(&old, &package("ff-3", "1.10", "")).unwrap();
        assert_eq!(a.get("ff-3").unwrap().about.version, "1.9", "the running one is left alone");
        let next = Addons::load_from(&d);
        assert_eq!(next.get("ff-3").unwrap().about.version, "1.10");
        assert_eq!(next.get("ff-3").unwrap().engine_id, "id", "in the same folder, so with the same id and its data");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1, "no leftovers");
        assert!(newer("1.10", "1.9") && newer("2", "1.9.9") && !newer("1.0", "1") && !newer("1.9", "1.10"));
    }
}
