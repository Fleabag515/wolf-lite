//! Switching-browser import: find installed browsers and read their
//! bookmarks and history. Strictly local and read-only: every database is
//! copied to a temp file first (the source browser may be running), nothing
//! is ever written back, and nothing touches the network.
//!
//! Passwords, cookies and payment data are deliberately NOT read.

use rusqlite::{Connection, OpenFlags};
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
    pub id: &'static str,
    pub name: &'static str,
    #[serde(skip)]
    pub firefox: bool,
    pub profiles: Vec<Profile>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Item {
    pub title: String,
    pub url: String,
    pub ts: u64,
}

#[derive(Debug, Default, Serialize)]
pub struct Imported {
    pub bookmarks: Vec<Item>,
    pub history: Vec<Item>,
}

fn env_dir(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).map(PathBuf::from)
}

/// (id, display name, env var root, relative user-data dir, single-profile)
const CHROMIUM: &[(&str, &str, &str, &str, bool)] = &[
    ("chrome", "Google Chrome", "LOCALAPPDATA", "Google/Chrome/User Data", false),
    ("edge", "Microsoft Edge", "LOCALAPPDATA", "Microsoft/Edge/User Data", false),
    ("brave", "Brave", "LOCALAPPDATA", "BraveSoftware/Brave-Browser/User Data", false),
    ("vivaldi", "Vivaldi", "LOCALAPPDATA", "Vivaldi/User Data", false),
    ("chromium", "Chromium", "LOCALAPPDATA", "Chromium/User Data", false),
    ("opera", "Opera", "APPDATA", "Opera Software/Opera Stable", true),
    ("operagx", "Opera GX", "APPDATA", "Opera Software/Opera GX Stable", true),
];

const FIREFOX: &[(&str, &str, &str, &str)] = &[
    ("firefox", "Firefox", "APPDATA", "Mozilla/Firefox"),
    ("librewolf", "LibreWolf", "APPDATA", "librewolf"),
];

/// Find every supported browser that has at least one readable profile.
pub fn scan() -> Vec<Source> {
    let mut out = Vec::new();
    for &(id, name, root, rel, single) in CHROMIUM {
        let Some(base) = env_dir(root).map(|r| r.join(rel)) else { continue };
        let profiles = chromium_profiles(&base, single);
        if !profiles.is_empty() {
            out.push(Source { id, name, firefox: false, profiles });
        }
    }
    for &(id, name, root, rel) in FIREFOX {
        let Some(base) = env_dir(root).map(|r| r.join(rel)) else { continue };
        let profiles = firefox_profiles(&base);
        if !profiles.is_empty() {
            out.push(Source { id, name, firefox: true, profiles });
        }
    }
    out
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
        let dir = if relative { base.join(&path) } else { PathBuf::from(&path) };
        let id = path.replace('\\', "/");
        if let Some(mut p) = profile_if_data(&dir, &id, &name, true) {
            p.bookmarks = firefox_bookmark_count(&dir).unwrap_or(0);
            out.push(p);
        }
    }
    out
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

/// Flatten a Chromium `Bookmarks` JSON file.
pub fn parse_chromium_bookmarks(json: &str) -> Vec<Item> {
    fn walk(v: &serde_json::Value, out: &mut Vec<Item>) {
        match v["type"].as_str() {
            Some("url") => {
                if let Some(url) = v["url"].as_str().filter(|u| u.starts_with("http")) {
                    let added: i64 = v["date_added"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0);
                    out.push(Item {
                        title: v["name"].as_str().unwrap_or(url).to_string(),
                        url: url.to_string(),
                        ts: webkit_to_unix(added),
                    });
                }
            }
            _ => {
                if let Some(kids) = v["children"].as_array() {
                    kids.iter().for_each(|k| walk(k, out));
                }
            }
        }
    }
    let mut out = Vec::new();
    if let Ok(root) = serde_json::from_str::<serde_json::Value>(json) {
        if let Some(roots) = root["roots"].as_object() {
            roots.values().for_each(|r| walk(r, &mut out));
        }
    }
    out
}

/// Chromium timestamps: microseconds since 1601-01-01.
pub fn webkit_to_unix(t: i64) -> u64 {
    if t <= 0 { 0 } else { (t / 1_000_000 - 11_644_473_600).max(0) as u64 }
}

/// Copy a (possibly locked) SQLite DB, plus its WAL, to a temp file and open it read-only.
fn open_copy(src: &Path) -> Result<(Connection, Vec<PathBuf>), String> {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = std::env::temp_dir().join(format!("wl-import-{}-{}.sqlite", std::process::id(), n));
    std::fs::copy(src, &tmp).map_err(|e| format!("could not read {}: {e}", src.display()))?;
    let mut made = vec![tmp.clone()];
    let wal = PathBuf::from(format!("{}-wal", src.display()));
    if wal.is_file() {
        let tw = PathBuf::from(format!("{}-wal", tmp.display()));
        if std::fs::copy(&wal, &tw).is_ok() {
            made.push(tw);
        }
    }
    let conn = Connection::open_with_flags(&tmp, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .or_else(|_| Connection::open_with_flags(&tmp, OpenFlags::SQLITE_OPEN_READ_ONLY))
        .map_err(|e| e.to_string())?;
    made.push(PathBuf::from(format!("{}-shm", tmp.display())));
    Ok((conn, made))
}

fn cleanup(files: Vec<PathBuf>) {
    for f in files {
        let _ = std::fs::remove_file(f);
    }
}

fn firefox_bookmark_count(dir: &Path) -> Option<usize> {
    firefox_bookmarks(dir).ok().map(|v| v.len())
}

fn firefox_bookmarks(dir: &Path) -> Result<Vec<Item>, String> {
    let (conn, files) = open_copy(&dir.join("places.sqlite"))?;
    let r = (|| -> rusqlite::Result<Vec<Item>> {
        let mut st = conn.prepare(
            "SELECT COALESCE(b.title, p.title, p.url), p.url, COALESCE(b.dateAdded, 0)
             FROM moz_bookmarks b JOIN moz_places p ON p.id = b.fk
             WHERE b.type = 1 AND p.url LIKE 'http%'",
        )?;
        let rows = st.query_map([], |r| {
            Ok(Item { title: r.get(0)?, url: r.get(1)?, ts: (r.get::<_, i64>(2)?.max(0) / 1_000_000) as u64 })
        })?;
        rows.collect()
    })();
    drop(conn);
    cleanup(files);
    r.map_err(|e| e.to_string())
}

fn query_history(dir: &Path, firefox: bool, limit: usize) -> Result<Vec<Item>, String> {
    let (file, sql, div): (&str, &str, i64) = if firefox {
        ("places.sqlite",
         "SELECT COALESCE(title, url), url, last_visit_date FROM moz_places
          WHERE url LIKE 'http%' AND last_visit_date IS NOT NULL
          ORDER BY last_visit_date DESC LIMIT ?1", 1)
    } else {
        ("History",
         "SELECT COALESCE(NULLIF(title, ''), url), url, last_visit_time FROM urls
          WHERE url LIKE 'http%' AND hidden = 0
          ORDER BY last_visit_time DESC LIMIT ?1", 0)
    };
    let (conn, files) = open_copy(&dir.join(file))?;
    let r = (|| -> rusqlite::Result<Vec<Item>> {
        let mut st = conn.prepare(sql)?;
        let rows = st.query_map([limit as i64], |r| {
            let t: i64 = r.get(2)?;
            let ts = if div == 1 { (t / 1_000_000).max(0) as u64 } else { webkit_to_unix(t) };
            Ok(Item { title: r.get(0)?, url: r.get(1)?, ts })
        })?;
        rows.collect()
    })();
    drop(conn);
    cleanup(files);
    r.map_err(|e| e.to_string())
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
    fn chromium_bookmarks_flatten_nested_folders() {
        let j = r#"{"roots":{"bookmark_bar":{"type":"folder","children":[
            {"type":"url","name":"Rust","url":"https://rust-lang.org","date_added":"13300000000000000"},
            {"type":"folder","children":[{"type":"url","name":"Local","url":"chrome://settings"},
                                        {"type":"url","name":"GH","url":"https://github.com"}]}]},
            "other":{"type":"folder","children":[]}}}"#;
        let b = parse_chromium_bookmarks(j);
        assert_eq!(b.len(), 2, "chrome:// urls are skipped");
        assert_eq!(b[0].url, "https://rust-lang.org");
        assert!(b[0].ts > 1_600_000_000);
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
        let c = Connection::open(dir.join("History")).unwrap();
        c.execute_batch("CREATE TABLE urls(url TEXT,title TEXT,last_visit_time INTEGER,hidden INTEGER);
            INSERT INTO urls VALUES('https://a.test','A',13300000000000000,0),('chrome://x','X',1,0),('https://h.test','H',1,1);").unwrap();
        drop(c);
        let h = query_history(&dir, false, 10).unwrap();
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].url, "https://a.test");

        let f = Connection::open(dir.join("places.sqlite")).unwrap();
        f.execute_batch("CREATE TABLE moz_places(id INTEGER PRIMARY KEY,url TEXT,title TEXT,last_visit_date INTEGER);
            CREATE TABLE moz_bookmarks(id INTEGER PRIMARY KEY,type INTEGER,fk INTEGER,title TEXT,dateAdded INTEGER);
            INSERT INTO moz_places VALUES(1,'https://f.test','F',1700000000000000);
            INSERT INTO moz_bookmarks VALUES(1,1,1,'Fav',1700000000000000);").unwrap();
        drop(f);
        assert_eq!(query_history(&dir, true, 10).unwrap()[0].ts, 1_700_000_000);
        assert_eq!(firefox_bookmarks(&dir).unwrap()[0].title, "Fav");
        let _ = std::fs::remove_dir_all(dir);
    }
}
