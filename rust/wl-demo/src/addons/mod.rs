//! Add-ons: getting them, keeping them and their list, and keeping them up to date.
//!
//! Each one is a folder in `addons/` in the data folder, named after where it came from,
//! and an entry in `addons.json`. The engine loads it from that folder (see addons.rs in
//! wolf-shell). Adding one takes two steps: `prepare` gets the package and says what it
//! is and what it may do, and only `add` puts it to work, after you agreed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};

use crate::{data_dir, load_json, now_secs, write_atomic};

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
    /// The version you allowed in private windows. Another one, which an update brings, isn't.
    /// (Until 0.4.2 it was a yes or no named "private", asked for without saying that what the
    /// add-on stores stays: that no longer counts.)
    pub private_for: String,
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
    /// Did you allow it, as it is now, in private windows?
    pub fn permitted(&self) -> bool {
        !self.private_for.is_empty() && self.private_for == self.about.version
    }
    /// May it run there?
    pub fn in_private(&self) -> bool {
        self.on && self.permitted()
    }
    fn has_safe_key(&self) -> bool {
        zip::safe_path(&self.key).is_some() && !self.key.contains('/')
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
    /// The engine has been given all it is to have at the start.
    pub settled: AtomicBool,
    /// A private window: what the engine has from another one, and you don't allow any more.
    leaving: Mutex<Vec<Addon>>,
}

/// The list as it is on disk, which is left alone. None: it can't be read.
fn read_list(data: &Path) -> Option<Vec<Addon>> {
    let text = match std::fs::read(data.join("addons.json")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(Vec::new()),
        read => String::from_utf8(read.ok()?).ok()?,
    };
    let text = text.trim_start_matches('\u{feff}').trim();
    if text.is_empty() { Some(Vec::new()) } else { serde_json::from_str(text).ok() }
}

/// When the list was last changed.
pub fn list_time() -> Option<SystemTime> {
    std::fs::metadata(data_dir().join("addons.json")).and_then(|m| m.modified()).ok()
}

/// The add-ons that may run in private windows now. None: the list can't be read.
pub fn allowed(data: &Path) -> Option<Vec<Addon>> {
    let mut list = read_list(data)?;
    list.retain(|a| {
        let dir = data.join("addons").join(&a.key);
        // (an update that is in place, but could not be noted in the list)
        let same = |b: Vec<u8>| serde_json::from_slice::<adapt::About>(&b).is_ok_and(|x| x.version == a.about.version);
        a.in_private() && a.has_safe_key() && adapt::why_not_private(&dir).is_none() && std::fs::read(dir.join(ABOUT_FILE)).map_or(true, same)
    });
    Some(list)
}

/// Lies in the folder of the engine that private windows share (Windows) if add-ons run there:
/// the keys of those it was started with. It only gets shorter, and goes with the folder.
pub const MARKER: &str = "with-addons";

fn private_engine(data: &Path) -> PathBuf {
    data.join("private")
}

/// None: there is no marker, so the engine was started without add-ons. (An older version's is
/// empty. That, or a damaged one, says that none is to run in this window.)
pub fn marked(engine: &Path) -> Option<Vec<String>> {
    let path = engine.join(MARKER);
    path.exists().then(|| std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default())
}

pub fn mark(engine: &Path, keys: &[String]) -> std::io::Result<()> {
    let new = engine.join(format!("{MARKER}.{}", std::process::id()));
    std::fs::write(&new, serde_json::to_vec(keys)?)?;
    std::fs::rename(&new, engine.join(MARKER))
}

/// The engine no longer has this one.
pub fn unmark(key: &str) -> Result<(), String> {
    let engine = private_engine(&data_dir());
    let Some(mut keys) = marked(&engine) else { return Ok(()) };
    let had = keys.len();
    keys.retain(|k| k != key);
    if keys.len() == had { Ok(()) } else { mark(&engine, &keys).map_err(|e| e.to_string()) }
}

/// A private window's engine folder is deleted when it closes. What the add-ons you allowed
/// there keep for themselves, such as being signed in, waits here for the next one. It is
/// apart from what they keep for your other windows.
fn private_store(data: &Path) -> PathBuf {
    data.join("private-addons")
}

/// Deletes what an add-on kept there. (Not there is as good.)
fn forget_private_data(data: &Path, id: &str) -> Result<(), String> {
    let mut done = Ok(());
    for part in parts_of(id) {
        match std::fs::remove_dir_all(private_store(data).join(part)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => done = Err(format!("what it stored in private windows could not be deleted: {e}")),
            _ => {}
        }
    }
    done
}

/// Deletes what is kept there and belongs to none of `list` that is still allowed.
fn sweep_private_store(data: &Path, list: &[Addon]) {
    let store = private_store(data);
    let keep: Vec<PathBuf> = list.iter().filter(|a| a.permitted()).flat_map(|a| parts_of(&a.engine_id)).map(|p| store.join(p)).collect();
    // A copy that is just being made (see `keep_private_data`), and not one that was given up.
    let fresh = |e: &std::fs::DirEntry| e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().map_or(true, |t| t.as_secs() < 600));
    for kind in std::fs::read_dir(&store).into_iter().flatten().flatten() {
        for e in std::fs::read_dir(kind.path()).into_iter().flatten().flatten() {
            let path = e.path();
            if !(keep.contains(&path) || keep.iter().any(|k| k.with_extension("new") == path) && fresh(&e)) {
                let _ = std::fs::remove_dir_all(&path).or_else(|_| std::fs::remove_file(&path));
            }
        }
        let _ = std::fs::remove_dir(kind.path()).or_else(|_| std::fs::remove_file(kind.path())); // (if nothing is left in it)
    }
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

/// Windows: files can still be held for a moment by an engine that is just ending, or by a virus
/// scanner that looks at new ones. So this is tried for some seconds.
pub fn note_(s: &str) { note(s) }
fn note(s: &str) {
    use std::io::Write;
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis();
    let _ = std::fs::OpenOptions::new().append(true).create(true).open(std::env::temp_dir().join("retry.txt")).and_then(|mut o| writeln!(o, "{t} {} {:?} {s}", std::process::id(), std::env::args().nth(1)));
}
fn patiently(f: impl Fn() -> std::io::Result<()>) -> std::io::Result<()> {
    for _ in 0..12 {
        match f() {
            Ok(()) => return Ok(()),
            Err(e) => note(&format!("tried again: {e}")),
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    f()
}

/// Before the engine of private windows starts (in this folder).
pub fn bring_private_data(engine: &Path) {
    let data = data_dir();
    note("bring");
    for part in allowed(&data).unwrap_or_default().iter().flat_map(|a| parts_of(&a.engine_id)) {
        let from = private_store(&data).join(&part);
        if from.is_dir() {
            if let Err(e) = copy_dir(&from, &profile(engine).join(&part)) {
                eprintln!("WolfLite: an add-on's data for private windows: {e}");
            }
        }
    }
}

fn profile(engine: &Path) -> PathBuf {
    engine.join("EBWebView").join("Default")
}

/// After it has ended, before the folder is deleted. Only for add-ons that ran there to the
/// end, and that you still allow.
pub fn keep_private_data(engine: &Path) {
    keep_private_data_in(&data_dir(), engine)
}
fn keep_private_data_in(data: &Path, engine: &Path) {
    let ran = marked(engine).unwrap_or_default();
    note(&format!("keep: ran {ran:?}, allowed {:?}", allowed(data).map(|l| l.iter().map(|a| a.key.clone()).collect::<Vec<_>>())));
    if allowed(data).is_none_or(|l| l.is_empty()) { note(&format!("NOT ALLOWED? {:?} {:?}", std::fs::read_to_string(data.join("addons.json")), adapt::why_not_private(&data.join("addons/ch-yes")))); }
    for a in allowed(data).unwrap_or_default().iter().filter(|a| ran.contains(&a.key)) {
        for part in parts_of(&a.engine_id) {
            let (from, to) = (profile(engine).join(&part), private_store(data).join(&part));
            note(&format!("{part}: there {}, {:?}", from.is_dir(), std::fs::read_dir(&from).map(|d| d.flatten().map(|e| (e.file_name(), e.metadata().map(|m| m.len()).ok())).collect::<Vec<_>>())));
            let new = to.with_extension("new");
            // (the old copy stays if this one can't be made)
            let copy = || {
                let _ = std::fs::remove_dir_all(&new);
                copy_dir(&from, &new)
            };
            let put = || {
                let _ = std::fs::remove_dir_all(&to);
                std::fs::rename(&new, &to)
            };
            if from.is_dir() {
                if let Err(e) = patiently(copy).and_then(|()| patiently(put)) {
                    eprintln!("WolfLite: what an add-on stored in a private window could not be kept: {e}");
                }
            }
            let _ = std::fs::remove_dir_all(&new);
        }
        // You may have taken the permission back meanwhile.
        let still = |_| allowed(data).or_else(|| { std::thread::sleep(Duration::from_millis(200)); None });
        if !(0..3).find_map(still).unwrap_or_default().iter().any(|b| b.key == a.key && b.about.version == a.about.version) {
            let _ = forget_private_data(data, &a.engine_id);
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
        Self::private_from(&data_dir())
    }
    fn private_from(data: &Path) -> Self {
        let list = allowed(data).unwrap_or_default();
        Addons { root: data.join("addons"), list_path: data.join("addons.json"), list: Mutex::new(list), ..Default::default() }
    }

    /// For another private window: the engine was started with these and can't be given more. What
    /// isn't allowed any more is taken from it (see `withdraw`).
    pub fn only(&self, marked: &[String]) {
        let mut list = self.list.lock().unwrap();
        list.retain(|a| marked.contains(&a.key));
        let gone = |a: &Addon| marked.contains(&a.key) && !list.iter().any(|b| b.key == a.key);
        *self.leaving.lock().unwrap() = read_list(self.data()).unwrap_or_default().into_iter().filter(gone).collect();
    }

    /// Is there anything that could be withdrawn?
    pub fn any(&self) -> bool {
        !self.list.lock().unwrap().is_empty() || self.any_leaving()
    }
    pub fn any_leaving(&self) -> bool {
        !self.leaving.lock().unwrap().is_empty()
    }

    /// The ones this private window has that aren't in `allowed`, as they are.
    pub fn unwanted(&self, allowed: &[Addon]) -> Vec<Addon> {
        let ok = |a: &Addon| allowed.iter().any(|b| b.key == a.key && b.about.version == a.about.version);
        let list = self.list.lock().unwrap();
        list.iter().filter(|a| !ok(a)).chain(self.leaving.lock().unwrap().iter()).cloned().collect()
    }

    /// Takes those from the engine (`take`), and from the list once that has worked. Returns
    /// how many are gone; the others are still in the list, for the next try.
    pub fn withdraw(&self, unwanted: &[Addon], take: impl Fn(&Addon) -> Result<(), String>) -> usize {
        let mut gone = 0;
        for a in unwanted {
            match take(a) {
                Ok(()) => {
                    self.list.lock().unwrap().retain(|b| b.key != a.key);
                    self.leaving.lock().unwrap().retain(|b| b.key != a.key);
                    gone += 1;
                }
                Err(e) => eprintln!("WolfLite: {} could not be taken out of this private window yet: {e}", a.about.name),
            }
        }
        gone
    }

    /// Lets an add-on, as it is now, into private windows, or not (and then what it kept there
    /// goes).
    pub fn set_private(&self, key: &str, private: bool) -> Result<(), String> {
        let a = self.get(key).ok_or("no such add-on")?;
        if private {
            if !a.on {
                return Err("it is switched off".into());
            }
            if a.about.version.is_empty() {
                return Err("it doesn't say which version it is".into());
            }
            if let Some(why) = self.why_not_private(&a) {
                return Err(why.into());
            }
        }
        let version = if private { a.about.version.clone() } else { String::new() };
        self.list.lock().unwrap().iter_mut().filter(|a| a.key == key).for_each(|a| a.private_for = version.clone());
        self.save()?;
        if private { Ok(()) } else { forget_private_data(self.data(), &a.engine_id) }
    }

    /// Why it can't be allowed there, if so.
    pub fn why_not_private(&self, a: &Addon) -> Option<&'static str> {
        adapt::why_not_private(&self.root.join(&a.key))
    }

    /// The folder all of it is in.
    fn data(&self) -> &Path {
        self.list_path.parent().unwrap_or(Path::new(""))
    }

    fn load_from(data: &Path) -> Self {
        let (root, list_path) = (data.join("addons"), data.join("addons.json"));
        let readable = read_list(data).is_some();
        let mut list: Vec<Addon> = load_json(&list_path);
        list.retain(Addon::has_safe_key);
        let mut changed = false;
        let in_use = private_engine(data).join("EBWebView").join("lockfile").exists();
        for a in list.iter_mut() {
            let (dir, next) = (root.join(&a.key), root.join(format!("{}.next", a.key)));
            let Some(about) = std::fs::read(next.join(ABOUT_FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()) else { continue };
            // (private windows that are open run it from this folder: the next start will do)
            if in_use && !a.private_for.is_empty() {
                continue;
            }
            let old = root.join(format!(".old-{}", random_name()));
            if std::fs::rename(&dir, &old).is_ok() {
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
            if name.starts_with('.') || !list.iter().any(|a| name == a.key || name == format!("{}.next", a.key)) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
        if readable {
            sweep_private_store(data, &list);
        }
        let me = Addons { root, list_path, list: Mutex::new(list), ..Default::default() };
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
        let forgotten = forget_private_data(self.data(), &a.engine_id);
        self.list.lock().unwrap().retain(|a| a.key != key);
        for d in [a.key.clone(), format!("{}.next", a.key)] {
            let _ = std::fs::remove_dir_all(self.root.join(d)); // what is still in use goes on the next start
        }
        self.save().and(forgotten)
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
        Some((std::fs::read(dir.join(icon)).ok().filter(|b| b.len() < 4_000_000)?, kind))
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

    /// A folder with these add-ons, each allowed in private windows.
    fn with_allowed(name: &str, keys: &[&str]) -> (PathBuf, Addons) {
        let d = folder(name);
        let a = Addons::load_from(&d);
        for (n, k) in keys.iter().enumerate() {
            let (token, _) = a.prepare_package("firefox:t", package(k, "1", "")).unwrap();
            a.add(&token, |_| Ok(engine_id(n))).unwrap();
            a.set_private(k, true).unwrap();
        }
        (d, a)
    }
    fn engine_id(n: usize) -> String {
        ["aaa", "bbb", "ccc", "ddd"][n].into()
    }
    fn keys(list: &[Addon]) -> Vec<&str> {
        list.iter().map(|a| a.key.as_str()).collect()
    }

    #[test]
    fn private_windows_are_a_yes_for_one_add_on_in_one_version() {
        let (d, a) = with_allowed("private-yes", &["ff-1"]);
        let ok = |a: &Addons| a.get("ff-1").unwrap().in_private();
        let (token, _) = a.prepare_package("firefox:t", package("ff-2", "1", "")).unwrap();
        assert!(!a.add(&token, |_| Ok("bbb".into())).unwrap().permitted(), "off once it is added");
        assert!(ok(&a) && ok(&Addons::load_from(&d)), "kept, also when WolfLite brings its own part up to date");
        adapt::refresh(&d.join("addons/ff-1"), true, ("aaa", "1"));
        assert!(ok(&Addons::load_from(&d)));
        a.set("ff-1", false, |_| Ok(String::new())).unwrap();
        assert!(!ok(&a) && a.set_private("ff-1", true).is_err(), "one that is off runs nowhere");
        a.set("ff-1", true, |_| Ok(String::new())).unwrap();

        // An update waits as long as private windows run the version before it ...
        a.stage(&a.get("ff-1").unwrap(), &package("ff-1", "2", "")).unwrap();
        let lock = d.join("private/EBWebView/lockfile");
        std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
        std::fs::write(&lock, "").unwrap();
        let waits = Addons::load_from(&d);
        assert!(waits.get("ff-1").unwrap().about.version == "1" && ok(&waits));
        // ... and then takes the yes with it.
        std::fs::remove_file(&lock).unwrap();
        let new = Addons::load_from(&d);
        assert!(new.get("ff-1").unwrap().about.version == "2" && !ok(&new) && allowed(&d).unwrap().is_empty());
        assert_eq!(new.get("ff-1").unwrap().private_for, "1", "so that you can be told");
        new.set_private("ff-1", true).unwrap();
        assert!(ok(&new));

        new.remove("ff-1", |_| Ok(String::new())).unwrap();
        let (token, _) = new.prepare_package("firefox:t", package("ff-1", "2", "")).unwrap();
        assert!(!new.add(&token, |_| Ok("aaa".into())).unwrap().permitted(), "added again: asked again");

        // A yes from before it was said what stays.
        std::fs::write(d.join("addons.json"), r#"[{"key":"ff-1","on":true,"private":true,"version":"2","engine_id":"aaa"}]"#).unwrap();
        assert!(allowed(&d).unwrap().is_empty() && !ok(&Addons::load_from(&d)));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn only_what_is_allowed_beyond_doubt_runs_in_a_private_window() {
        let (d, a) = with_allowed("private-doubt", &["ff-1", "ff-2", "ff-3", "ff-4"]);
        assert_eq!(keys(&allowed(&d).unwrap()), ["ff-1", "ff-2", "ff-3", "ff-4"]);
        a.set("ff-1", false, |_| Ok(String::new())).unwrap();
        a.set_private("ff-2", false).unwrap();
        // An update that could not be noted in the list, and a file that says no.
        std::fs::write(d.join("addons/ff-3").join(ABOUT_FILE), r#"{"version":"2"}"#).unwrap();
        assert_eq!(keys(&allowed(&d).unwrap()), ["ff-4"]);
        assert_eq!(keys(&Addons::private_from(&d).list.lock().unwrap()), ["ff-4"]);
        let manifest = d.join("addons/ff-4/manifest.json");
        std::fs::write(&manifest, r#"{"incognito":"not_allowed"}"#).unwrap();
        assert!(allowed(&d).unwrap().is_empty() && a.set_private("ff-4", true).unwrap_err().contains("maker"));
        std::fs::remove_file(&manifest).unwrap();
        assert!(allowed(&d).unwrap().is_empty(), "it can't be known");

        for (text, readable) in [("", true), ("[]", true), ("[{", false), ("{}", false)] {
            std::fs::write(d.join("addons.json"), text).unwrap();
            assert_eq!(allowed(&d).is_some(), readable, "{text}");
            assert!(Addons::private_from(&d).list.lock().unwrap().is_empty());
            assert_eq!(std::fs::read_to_string(d.join("addons.json")).unwrap(), text, "the file is left as it is");
        }
        std::fs::remove_file(d.join("addons.json")).unwrap();
        assert!(allowed(&d).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn what_an_add_on_stored_in_private_windows_goes_with_the_permission() {
        let (d, a) = with_allowed("private-store", &["ff-1", "ff-2"]);
        let all = |id: &str| parts_of(id).into_iter().map(|p| private_store(&d).join(p)).collect::<Vec<_>>();
        let fill = |id: &str| all(id).iter().for_each(|p| std::fs::create_dir_all(p).and_then(|()| std::fs::write(p.join("x"), "x")).unwrap());
        let there = |id: &str| all(id).iter().filter(|p| p.exists()).count();
        for id in ["aaa", "bbb", "zzz"] {
            fill(id);
        }
        std::fs::create_dir_all(private_store(&d).join("Local Extension Settings/zzz.new")).unwrap();
        // The list can't be read: nothing is known, so nothing goes.
        let list = std::fs::read(d.join("addons.json")).unwrap();
        std::fs::write(d.join("addons.json"), "[{").unwrap();
        Addons::load_from(&d);
        assert_eq!((there("aaa"), there("zzz")), (4, 4));
        std::fs::create_dir_all(d.join("addons")).unwrap();
        std::fs::write(d.join("addons.json"), list).unwrap();
        Addons::load_from(&d);
        assert_eq!((there("aaa"), there("bbb"), there("zzz")), (4, 4, 0));
        assert!(!private_store(&d).join("Local Extension Settings/zzz.new").exists());
        a.set_private("ff-1", false).unwrap();
        assert_eq!((there("aaa"), there("bbb")), (0, 4));
        a.remove("ff-2", |_| Ok(String::new())).unwrap();
        assert_eq!(there("bbb"), 0);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn only_what_ran_to_the_end_and_is_still_allowed_is_kept() {
        let (d, a) = with_allowed("private-keep", &["ff-1", "ff-2", "ff-3"]);
        let engine = private_engine(&d);
        for n in 0..3 {
            for p in parts_of(&engine_id(n)) {
                let p = profile(&engine).join(p);
                std::fs::create_dir_all(&p).unwrap();
                std::fs::write(p.join("x"), "new").unwrap();
            }
        }
        std::fs::create_dir_all(profile(&engine).join("Cache")).unwrap();
        mark(&engine, &["ff-1".into(), "ff-3".into()]).unwrap();
        a.set_private("ff-3", false).unwrap();
        keep_private_data_in(&d, &engine);
        let store = private_store(&d);
        let mut left: Vec<String> = Vec::new();
        for kind in std::fs::read_dir(&store).unwrap().flatten() {
            left.extend(std::fs::read_dir(kind.path()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()));
        }
        left.sort();
        assert_eq!(left, ["aaa", "aaa", "chrome-extension_aaa_0.indexeddb.blob", "chrome-extension_aaa_0.indexeddb.leveldb"]);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn another_private_window_gets_what_the_first_was_started_with_if_that_is_still_allowed() {
        let (d, a) = with_allowed("private-marker", &["ff-1", "ff-2"]);
        let engine = private_engine(&d);
        std::fs::create_dir_all(&engine).unwrap();
        assert_eq!(marked(&engine), None, "without add-ons");
        for damaged in ["", "[\"ff-1\"", "{}"] {
            std::fs::write(engine.join(MARKER), damaged).unwrap();
            assert_eq!(marked(&engine), Some(Vec::new()), "{damaged}: with, but none that is known");
        }
        mark(&engine, &["ff-1".into(), "ff-9".into()]).unwrap();
        let second = Addons::private_from(&d);
        second.only(&marked(&engine).unwrap());
        assert_eq!(keys(&second.list.lock().unwrap()), ["ff-1"], "not the one that was allowed later");
        assert!(second.any() && !second.any_leaving());
        // Not allowed any more, but the engine may still have it.
        a.set_private("ff-1", false).unwrap();
        let third = Addons::private_from(&d);
        third.only(&marked(&engine).unwrap());
        assert!(third.list.lock().unwrap().is_empty() && third.any_leaving());
        assert_eq!(keys(&third.unwanted(&allowed(&d).unwrap())), ["ff-1"]);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn what_is_no_longer_allowed_is_withdrawn_until_that_has_worked() {
        let (d, a) = with_allowed("private-withdraw", &["ff-1", "ff-2", "ff-3"]);
        let window = Addons::private_from(&d);
        assert!(window.unwanted(&allowed(&d).unwrap()).is_empty());
        a.set_private("ff-1", false).unwrap();
        a.set("ff-3", false, |_| Ok(String::new())).unwrap();
        let unwanted = window.unwanted(&allowed(&d).unwrap());
        assert_eq!(keys(&unwanted), ["ff-1", "ff-3"]);
        let gone = window.withdraw(&unwanted, |x| if x.key == "ff-1" { Err("busy".into()) } else { Ok(()) });
        assert_eq!((gone, keys(&window.list.lock().unwrap())), (1, vec!["ff-1", "ff-2"]));
        let again = window.unwanted(&allowed(&d).unwrap());
        assert_eq!((keys(&again), window.withdraw(&again, |_| Ok(()))), (vec!["ff-1"], 1));
        assert_eq!(keys(&window.list.lock().unwrap()), ["ff-2"]);
        assert_eq!(keys(&window.unwanted(&[])), ["ff-2"], "the list can't be read: none");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_switch_says_what_stays() {
        let page = crate::packed!("addons.html").text();
        assert!(page.contains("Allow in private windows") && page.contains("stays on this computer after the window closes"));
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
