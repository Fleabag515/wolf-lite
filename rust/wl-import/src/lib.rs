//! Switching-browser import: find installed browsers and read their
//! bookmarks, history and saved passwords. Strictly local and read-only: every database is
//! copied to a temp file first (the source browser may be running), nothing
//! is ever written back, and nothing touches the network.
//!
//! Passwords are read only when the user asks for them (`passwords`, `passwords_from_file`),
//! for their own account on this computer, and only handed to the caller: nothing here
//! stores them. Chrome's newer protection on Windows is respected, not worked around; there
//! the user exports a file instead. Passkeys, cookies and payment data are deliberately NOT read.

mod chromium;
mod files;
mod firefox;
mod keyring;
mod passwords;
mod sqlite;
pub use files::passwords_from_file;
pub use passwords::{passwords, passwords_in, NeedsHelp, Passwords, SavedLogin, Secret};
use sqlite::Db;
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    #[serde(skip)]
    pub dir: PathBuf,
    pub bookmarks: usize,
    pub has_history: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Source {
    pub id: String,
    pub name: String,
    #[serde(skip)]
    pub firefox: bool,
    pub profiles: Vec<Profile>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Item {
    pub title: String,
    pub url: String,
    pub ts: u64,
    /// The folder a bookmark was in, outermost first. Empty for the bookmarks bar itself.
    pub folder: Vec<String>,
}

#[derive(Debug, Default, Serialize)]
pub struct Imported {
    pub bookmarks: Vec<Item>,
    pub history: Vec<Item>,
}

/// One place a browser's data may live on this OS.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub id: String,
    pub name: String,
    pub dir: PathBuf,
    pub firefox: bool,
    /// Chromium only: the dir itself is the single profile (Opera).
    pub single: bool,
}

fn cand(id: &str, name: &str, dir: PathBuf, firefox: bool, single: bool) -> Candidate {
    Candidate { id: id.into(), name: name.into(), dir, firefox, single }
}

/// Windows locations (user-data roots come from %LOCALAPPDATA% / %APPDATA%).
pub fn windows_candidates(local: &Path, roaming: &Path) -> Vec<Candidate> {
    vec![
        cand("chrome", "Google Chrome", local.join("Google/Chrome/User Data"), false, false),
        cand("edge", "Microsoft Edge", local.join("Microsoft/Edge/User Data"), false, false),
        cand("brave", "Brave", local.join("BraveSoftware/Brave-Browser/User Data"), false, false),
        cand("vivaldi", "Vivaldi", local.join("Vivaldi/User Data"), false, false),
        cand("chromium", "Chromium", local.join("Chromium/User Data"), false, false),
        cand("opera", "Opera", roaming.join("Opera Software/Opera Stable"), false, true),
        cand("operagx", "Opera GX", roaming.join("Opera Software/Opera GX Stable"), false, true),
        cand("firefox", "Firefox", roaming.join("Mozilla/Firefox"), true, false),
        cand("librewolf", "LibreWolf", roaming.join("librewolf"), true, false),
    ]
}

/// Linux locations: native installs plus Flatpak and Snap sandboxes.
/// `config` is $XDG_CONFIG_HOME (default ~/.config).
pub fn linux_candidates(home: &Path, config: &Path) -> Vec<Candidate> {
    let flat = |app: &str, rel: &str| home.join(".var/app").join(app).join(rel);
    let snap = |app: &str, rel: &str| home.join("snap").join(app).join("common").join(rel);
    vec![
        cand("chrome", "Google Chrome", config.join("google-chrome"), false, false),
        cand("chrome-flatpak", "Google Chrome (Flatpak)", flat("com.google.Chrome", "config/google-chrome"), false, false),
        cand("chromium", "Chromium", config.join("chromium"), false, false),
        cand("chromium-flatpak", "Chromium (Flatpak)", flat("org.chromium.Chromium", "config/chromium"), false, false),
        cand("chromium-snap", "Chromium (Snap)", snap("chromium", "chromium"), false, false),
        cand("edge", "Microsoft Edge", config.join("microsoft-edge"), false, false),
        cand("brave", "Brave", config.join("BraveSoftware/Brave-Browser"), false, false),
        cand("brave-flatpak", "Brave (Flatpak)", flat("com.brave.Browser", "config/BraveSoftware/Brave-Browser"), false, false),
        cand("vivaldi", "Vivaldi", config.join("vivaldi"), false, false),
        cand("opera", "Opera", config.join("opera"), false, true),
        cand("firefox", "Firefox", home.join(".mozilla/firefox"), true, false),
        // (where newer versions put a first profile)
        cand("firefox-config", "Firefox", config.join("mozilla/firefox"), true, false),
        cand("firefox-snap", "Firefox (Snap)", snap("firefox", ".mozilla/firefox"), true, false),
        cand("firefox-flatpak", "Firefox (Flatpak)", flat("org.mozilla.firefox", ".mozilla/firefox"), true, false),
        cand("firefox-flatpak-config", "Firefox (Flatpak)", flat("org.mozilla.firefox", "config/mozilla/firefox"), true, false),
        cand("librewolf", "LibreWolf", home.join(".librewolf"), true, false),
        cand("librewolf-flatpak", "LibreWolf (Flatpak)", flat("io.gitlab.librewolf-community", ".librewolf"), true, false),
    ]
}

fn env_dir(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).map(PathBuf::from)
}

/// Every candidate location for the OS we are running on.
fn os_candidates() -> Vec<Candidate> {
    if cfg!(windows) {
        match (env_dir("LOCALAPPDATA"), env_dir("APPDATA")) {
            (Some(l), Some(r)) => windows_candidates(&l, &r),
            _ => vec![],
        }
    } else {
        let Some(home) = env_dir("HOME") else { return vec![] };
        let config = env_dir("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
        linux_candidates(&home, &config)
    }
}

/// Find every supported browser that has at least one readable profile.
pub fn scan() -> Vec<Source> {
    scan_candidates(&os_candidates())
}

/// Scan the given locations (separate from `scan` so it can be tested anywhere).
pub fn scan_candidates(cands: &[Candidate]) -> Vec<Source> {
    cands
        .iter()
        .filter_map(|c| {
            let profiles = if c.firefox { firefox_profiles(&c.dir) } else { chromium_profiles(&c.dir, c.single) };
            (!profiles.is_empty()).then(|| Source { id: c.id.clone(), name: c.name.clone(), firefox: c.firefox, profiles })
        })
        .collect()
}

fn chromium_profiles(base: &Path, single: bool) -> Vec<Profile> {
    if !base.is_dir() {
        return vec![];
    }
    if single {
        return profile_if_data(base, "default", "Default", false).into_iter().collect();
    }
    // Friendly names live in Local State -> profile.info_cache.
    let names: serde_json::Value = std::fs::read_to_string(base.join("Local State"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(serde_json::Value::Null);
    let mut dirs: Vec<String> = std::fs::read_dir(base)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n == "Default" || n.starts_with("Profile "))
        .collect();
    dirs.sort();
    dirs.into_iter()
        .filter_map(|d| {
            let friendly = names["profile"]["info_cache"][&d]["name"]
                .as_str()
                .unwrap_or(&d)
                .to_string();
            profile_if_data(&base.join(&d), &d, &friendly, false)
        })
        .collect()
}

fn profile_if_data(dir: &Path, id: &str, name: &str, firefox: bool) -> Option<Profile> {
    let has_history = dir.join(if firefox { "places.sqlite" } else { "History" }).is_file();
    let bookmarks = if firefox {
        0
    } else {
        std::fs::read_to_string(dir.join("Bookmarks"))
            .ok()
            .map(|s| parse_chromium_bookmarks(&s).len())
            .unwrap_or(0)
    };
    if !has_history && bookmarks == 0 {
        return None;
    }
    Some(Profile { id: id.into(), name: name.into(), dir: dir.into(), bookmarks, has_history })
}

fn firefox_profiles(base: &Path) -> Vec<Profile> {
    let Ok(ini) = std::fs::read_to_string(base.join("profiles.ini")) else { return vec![] };
    let mut out = Vec::new();
    for (name, path, relative) in parse_profiles_ini(&ini) {
        if relative && !safe_relative(&path) {
            continue; // a hostile profiles.ini must not point us outside the browser's folder
        }
        let dir = if relative { base.join(&path) } else { PathBuf::from(&path) };
        let id = path.replace('\\', "/");
        if let Some(mut p) = profile_if_data(&dir, &id, &name, true) {
            p.bookmarks = firefox_bookmark_count(&dir).unwrap_or(0);
            out.push(p);
        }
    }
    out
}

/// Only plain http(s) addresses are imported; javascript:, data:, file: etc. never are.
pub fn is_web_url(u: &str) -> bool {
    let l = u.get(..8).unwrap_or(u).to_ascii_lowercase();
    l.starts_with("http://") || l.starts_with("https://")
}

/// A relative profile path may not climb out (`..`) or be rooted.
fn safe_relative(p: &str) -> bool {
    let p = p.replace('\\', "/");
    !p.starts_with('/') && !p.contains(':') && !p.split('/').any(|c| c == "..")
}

/// Minimal profiles.ini reader: returns (Name, Path, IsRelative) per [ProfileN].
pub fn parse_profiles_ini(ini: &str) -> Vec<(String, String, bool)> {
    let (mut out, mut cur): (Vec<_>, Option<(String, String, bool)>) = (vec![], None);
    for line in ini.lines().map(str::trim) {
        if line.starts_with('[') {
            if let Some(c) = cur.take() {
                if !c.1.is_empty() {
                    out.push(c);
                }
            }
            if line.to_ascii_lowercase().starts_with("[profile") {
                cur = Some((String::new(), String::new(), true));
            }
        } else if let (Some(c), Some((k, v))) = (cur.as_mut(), line.split_once('=')) {
            match k.trim().to_ascii_lowercase().as_str() {
                "name" => c.0 = v.trim().to_string(),
                "path" => c.1 = v.trim().to_string(),
                "isrelative" => c.2 = v.trim() != "0",
                _ => {}
            }
        }
    }
    if let Some(c) = cur {
        if !c.1.is_empty() {
            out.push(c);
        }
    }
    out
}

const OTHER: &str = "Other bookmarks";
const MOBILE: &str = "Mobile bookmarks";

/// The bookmarks in a Chromium `Bookmarks` JSON file, each with the folder it is in.
pub fn parse_chromium_bookmarks(json: &str) -> Vec<Item> {
    fn walk(v: &serde_json::Value, folder: &[String], out: &mut Vec<Item>) {
        match v["type"].as_str() {
            Some("url") => {
                if let Some(url) = v["url"].as_str().filter(|u| is_web_url(u)) {
                    let added: i64 = v["date_added"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0);
                    out.push(Item {
                        title: v["name"].as_str().unwrap_or(url).to_string(),
                        url: url.to_string(),
                        ts: webkit_to_unix(added),
                        folder: folder.to_vec(),
                    });
                }
            }
            _ => {
                for k in v["children"].as_array().into_iter().flatten() {
                    match (k["type"].as_str(), k["name"].as_str()) {
                        (Some("folder"), Some(name)) => walk(k, &[folder, &[name.to_string()]].concat(), out),
                        _ => walk(k, folder, out),
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    if let Ok(root) = serde_json::from_str::<serde_json::Value>(json) {
        if let Some(roots) = root["roots"].as_object() {
            for (name, r) in roots {
                let folder = match name.as_str() {
                    "bookmark_bar" => vec![],
                    "synced" => vec![MOBILE.to_string()],
                    _ => vec![OTHER.to_string()],
                };
                walk(r, &folder, &mut out);
            }
        }
    }
    out
}

/// Chromium timestamps: microseconds since 1601-01-01.
pub fn webkit_to_unix(t: i64) -> u64 {
    if t <= 0 { 0 } else { (t / 1_000_000 - 11_644_473_600).max(0) as u64 }
}

/// A folder only this user can look into, gone when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Result<Self, String> {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("wl-import-{}-{n}-{now:x}", std::process::id()));
        #[allow(unused_mut)]
        let mut make = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
        // Fails if it is there already, so nobody can put one in place first.
        make.create(&dir).map_err(|e| format!("could not make a temporary folder: {e}"))?;
        Ok(TempDir(dir))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A copy of another browser's SQLite file. (Closed first, then deleted: in this order.)
struct Copy {
    db: Db,
    _dir: TempDir,
}

/// Copy a (possibly locked) SQLite DB, plus its WAL, to a temp file and open that.
fn open_copy(src: &Path) -> Result<Copy, String> {
    let dir = TempDir::new()?;
    let tmp = dir.0.join("copy.sqlite");
    std::fs::copy(src, &tmp).map_err(|e| format!("could not read {}: {e}", src.display()))?;
    let wal = |p: &Path| PathBuf::from(format!("{}-wal", p.display()));
    if wal(src).is_file() {
        let _ = std::fs::copy(wal(src), wal(&tmp));
    }
    let db = Db::open(&tmp, true).or_else(|_| Db::open(&tmp, false))?;
    Ok(Copy { db, _dir: dir })
}

fn firefox_bookmark_count(dir: &Path) -> Option<usize> {
    firefox_bookmarks(dir).ok().map(|v| v.len())
}

fn firefox_bookmarks(dir: &Path) -> Result<Vec<Item>, String> {
    let copy = open_copy(&dir.join("places.sqlite"))?;
    let conn = &copy.db;
    // Each folder: its name, and the folder it is in. The outermost ones have fixed marks.
    let folders: std::collections::HashMap<i64, (i64, String, String)> = conn
        .rows("SELECT id, parent, COALESCE(title, ''), COALESCE(guid, '') FROM moz_bookmarks WHERE type = 2", None, |r| Some((r.int(0), (r.int(1), r.text(2)?, r.text(3)?))))?
        .into_iter()
        .collect();
    // None: under "tags", which lists bookmarks that are somewhere else too.
    let path = |mut id: i64| {
        let mut out = Vec::new();
        for _ in 0..100 {
            let Some((parent, name, guid)) = folders.get(&id) else { break };
            match guid.as_str() {
                "root________" | "toolbar_____" => break,
                "tags________" => return None,
                "menu________" => out.push("Bookmarks menu".to_string()),
                "unfiled_____" => out.push(OTHER.to_string()),
                "mobile______" => out.push(MOBILE.to_string()),
                _ => out.push(name.clone()),
            }
            id = *parent;
        }
        out.reverse();
        Some(out)
    };
    conn.rows(
        "SELECT COALESCE(b.title, p.title, p.url), p.url, COALESCE(b.dateAdded, 0), b.parent
         FROM moz_bookmarks b JOIN moz_places p ON p.id = b.fk
         WHERE b.type = 1 AND (p.url LIKE 'http://%' OR p.url LIKE 'https://%') ORDER BY b.parent, b.position",
        None,
        |r| Some(Item { folder: path(r.int(3))?, title: r.text(0)?, url: r.text(1)?, ts: (r.int(2).max(0) / 1_000_000) as u64 }),
    )
}

fn query_history(dir: &Path, firefox: bool, limit: usize) -> Result<Vec<Item>, String> {
    let (file, sql, div): (&str, &str, i64) = if firefox {
        ("places.sqlite",
         "SELECT COALESCE(title, url), url, last_visit_date FROM moz_places
          WHERE (url LIKE 'http://%' OR url LIKE 'https://%') AND last_visit_date IS NOT NULL
          ORDER BY last_visit_date DESC LIMIT ?1", 1)
    } else {
        ("History",
         "SELECT COALESCE(NULLIF(title, ''), url), url, last_visit_time FROM urls
          WHERE (url LIKE 'http://%' OR url LIKE 'https://%') AND hidden = 0
          ORDER BY last_visit_time DESC LIMIT ?1", 0)
    };
    open_copy(&dir.join(file))?.db.rows(sql, Some(limit as i64), |r| {
        let t = r.int(2);
        let ts = if div == 1 { (t / 1_000_000).max(0) as u64 } else { webkit_to_unix(t) };
        Some(Item { title: r.text(0)?, url: r.text(1)?, ts, folder: vec![] })
    })
}

/// Read one profile. `history_limit` caps how many recent visits are taken.
pub fn load(source: &str, profile: &str, bookmarks: bool, history: bool, history_limit: usize) -> Result<Imported, String> {
    let src = scan()
        .into_iter()
        .find(|s| s.id == source)
        .ok_or_else(|| format!("browser '{source}' not found"))?;
    let prof = src
        .profiles
        .iter()
        .find(|p| p.id == profile)
        .ok_or_else(|| format!("profile '{profile}' not found"))?;
    let mut out = Imported::default();
    if bookmarks {
        out.bookmarks = if src.firefox {
            firefox_bookmarks(&prof.dir)?
        } else {
            std::fs::read_to_string(prof.dir.join("Bookmarks"))
                .map(|s| parse_chromium_bookmarks(&s))
                .unwrap_or_default()
        };
    }
    if history && prof.has_history {
        out.history = query_history(&prof.dir, src.firefox, history_limit)?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chromium_bookmarks_come_with_their_folders() {
        let j = r#"{"roots":{"bookmark_bar":{"type":"folder","children":[
            {"type":"url","name":"Rust","url":"https://rust-lang.org","date_added":"13300000000000000"},
            {"type":"folder","name":"Dev","children":[{"type":"url","name":"Local","url":"chrome://settings"},
                                        {"type":"url","name":"GH","url":"https://github.com"}]}]},
            "other":{"type":"folder","name":"x","children":[{"type":"folder","name":"In","children":[{"type":"url","name":"O","url":"https://o.test"}]}]}}}"#;
        let b = parse_chromium_bookmarks(j);
        assert_eq!(b.len(), 3, "chrome:// urls are skipped");
        assert_eq!(b.iter().map(|b| b.folder.join("/")).collect::<Vec<_>>(), ["", "Dev", "Other bookmarks/In"]);
        assert_eq!(b[0].url, "https://rust-lang.org");
        assert!(b[0].ts > 1_600_000_000);
    }

    #[test]
    fn only_web_urls_and_safe_paths() {
        assert!(is_web_url("https://a.test") && is_web_url("HTTP://a.test"));
        assert!(!is_web_url("javascript:alert(1)") && !is_web_url("httpx://a") && !is_web_url("data:text/html,x"));
        assert!(safe_relative("Profiles/abc.default"));
        assert!(!safe_relative("../../secret") && !safe_relative("a\\..\\b") && !safe_relative("C:/x") && !safe_relative("/etc"));
    }

    #[test]
    fn webkit_time_converts() {
        assert_eq!(webkit_to_unix(11_644_473_600 * 1_000_000 + 5_000_000), 5);
        assert_eq!(webkit_to_unix(0), 0);
    }

    #[test]
    fn profiles_ini_parses_relative_and_absolute() {
        let ini = "[Install1]\nDefault=Profiles/x\n[Profile0]\nName=default\nIsRelative=1\nPath=Profiles/abc.default\n\n[Profile1]\nName=work\nIsRelative=0\nPath=D:\\ff\\work\n";
        let p = parse_profiles_ini(ini);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0], ("default".into(), "Profiles/abc.default".into(), true));
        assert!(!p[1].2);
    }

    #[test]
    fn reads_chromium_and_firefox_history_from_real_sqlite() {
        let dir = std::env::temp_dir().join(format!("wl-import-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let c = Db::open(&dir.join("History"), true).unwrap();
        c.run("CREATE TABLE urls(url TEXT,title TEXT,last_visit_time INTEGER,hidden INTEGER);
            INSERT INTO urls VALUES('https://a.test','A',13300000000000000,0),('chrome://x','X',1,0),('https://h.test','H',1,1);");
        drop(c);
        let h = query_history(&dir, false, 10).unwrap();
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].url, "https://a.test");

        let f = Db::open(&dir.join("places.sqlite"), true).unwrap();
        f.run("CREATE TABLE moz_places(id INTEGER PRIMARY KEY,url TEXT,title TEXT,last_visit_date INTEGER);
            CREATE TABLE moz_bookmarks(id INTEGER PRIMARY KEY,type INTEGER,fk INTEGER,title TEXT,dateAdded INTEGER,parent INTEGER,position INTEGER,guid TEXT);
            INSERT INTO moz_places VALUES(1,'https://f.test','F',1700000000000000);
            INSERT INTO moz_bookmarks VALUES(1,2,NULL,'',0,0,0,'root________'),(2,2,NULL,'menu',0,1,0,'menu________'),(3,2,NULL,'toolbar',0,1,1,'toolbar_____'),
              (4,2,NULL,'tags',0,1,2,'tags________'),(5,2,NULL,'News',0,3,0,'abc'),(6,2,NULL,'a tag',0,4,0,'def'),
              (11,1,1,'Fav',1700000000000000,5,0,'g'),(12,1,1,NULL,1700000000000000,6,0,'h');");
        drop(f);
        assert_eq!(query_history(&dir, true, 10).unwrap()[0].ts, 1_700_000_000);
        let b = firefox_bookmarks(&dir).unwrap();
        assert_eq!(b.iter().map(|b| (b.title.as_str(), b.folder.join("/"))).collect::<Vec<_>>(), [("Fav", "News".to_string())], "in its folder, and not again under its tag");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn detects_linux_native_and_flatpak_layouts() {
        let home = std::env::temp_dir().join(format!("wl-import-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let bm = r#"{"roots":{"bookmark_bar":{"type":"folder","children":[{"type":"url","name":"A","url":"https://a.test"}]}}}"#;
        // native Chrome with two profiles + friendly name from Local State
        let chrome = home.join(".config/google-chrome");
        std::fs::create_dir_all(chrome.join("Default")).unwrap();
        std::fs::create_dir_all(chrome.join("Profile 1")).unwrap();
        std::fs::write(chrome.join("Default/Bookmarks"), bm).unwrap();
        std::fs::write(chrome.join("Profile 1/Bookmarks"), bm).unwrap();
        std::fs::write(chrome.join("Local State"), r#"{"profile":{"info_cache":{"Profile 1":{"name":"Work"}}}}"#).unwrap();
        // Flatpak Chromium (single Default profile)
        let fc = home.join(".var/app/org.chromium.Chromium/config/chromium/Default");
        std::fs::create_dir_all(&fc).unwrap();
        std::fs::write(fc.join("Bookmarks"), bm).unwrap();
        // Snap Firefox with profiles.ini
        let ff = home.join("snap/firefox/common/.mozilla/firefox");
        std::fs::create_dir_all(ff.join("abc.default")).unwrap();
        std::fs::write(ff.join("profiles.ini"), "[Profile0]
Name=default
IsRelative=1
Path=abc.default
").unwrap();
        let c = Db::open(&ff.join("abc.default/places.sqlite"), true).unwrap();
        c.run("CREATE TABLE moz_places(id INTEGER PRIMARY KEY,url TEXT,title TEXT,last_visit_date INTEGER);
            CREATE TABLE moz_bookmarks(id INTEGER PRIMARY KEY,type INTEGER,fk INTEGER,title TEXT,dateAdded INTEGER,parent INTEGER,position INTEGER,guid TEXT);");
        drop(c);

        let found = scan_candidates(&linux_candidates(&home, &home.join(".config")));
        let ids: Vec<&str> = found.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["chrome", "chromium-flatpak", "firefox-snap"], "{ids:?}");
        let names: Vec<&str> = found[0].profiles.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Default", "Work"]);
        assert_eq!(found[1].name, "Chromium (Flatpak)");
        assert!(found[2].firefox && found[2].profiles[0].has_history);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// For trying it on real profiles: HOME decides which, and it prints no passwords.
    /// WL_FILE can name an exported file as well.
    /// HOME=… cargo test -p wl-import real_profiles -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_profiles() {
        let primary = std::env::var("WL_PRIMARY").ok();
        if let Ok(f) = std::env::var("WL_FILE") {
            println!("{:#?}", passwords_from_file(&std::fs::read(&f).unwrap(), &f));
        }
        for s in scan() {
            for p in &s.profiles {
                println!("{} / {}: {:#?}", s.id, p.id, passwords_in(&s, p, primary.as_deref()));
            }
        }
    }
}
