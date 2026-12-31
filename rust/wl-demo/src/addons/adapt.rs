//! Makes a Firefox (or Chrome) add-on loadable by the engine WolfLite runs on.
//!
//! WebView2 reads the same kind of package Firefox does, and most add-ons run as they
//! are. This changes the handful of things that make it refuse one, or that would open
//! windows outside WolfLite, and puts addon-shim.js in front of the add-on's own scripts.
//! It also works out what to show before installing: name, version and what the add-on
//! is allowed to do.

use std::path::Path;

use serde_json::{json, Map, Value};

/// The file name addon-shim.js gets inside an add-on.
const SHIM: &str = "wolflite-shim.js";
fn shim_js() -> String {
    crate::packed!("addon-shim.js").text()
}
const BACKGROUND: &str = "wolflite-background.js";

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct About {
    pub name: String,
    pub version: String,
    pub summary: String,
    /// Its small window (the toolbar button's), its settings page and its icon: paths inside the package.
    pub popup: String,
    pub options: String,
    pub icon: String,
    /// What it is allowed to do, in plain words.
    pub asks: Vec<String>,
    /// What won't work here.
    pub notes: Vec<String>,
}

/// JSON with // and /* */ comments, which browsers allow in manifests.
fn without_comments(s: &str) -> String {
    let (mut out, mut it, mut text) = (String::with_capacity(s.len()), s.chars().peekable(), false);
    while let Some(c) = it.next() {
        match (text, c, it.peek()) {
            (true, '\\', _) => {
                out.push(c);
                out.extend(it.next());
                continue;
            }
            (_, '"', _) => text = !text,
            (false, '/', Some('/')) => {
                while it.next_if(|c| *c != '\n').is_some() {}
                continue;
            }
            (false, '/', Some('*')) => {
                it.next();
                let mut last = ' ';
                for c in it.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
                continue;
            }
            _ => {}
        }
        out.push(c);
    }
    out
}

fn read_json(path: &Path) -> Option<Value> {
    let text = String::from_utf8(std::fs::read(path).ok()?).ok()?;
    serde_json::from_str(&without_comments(text.trim_start_matches('\u{feff}'))).ok()
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_owned)).collect()
}

/// One to four whole numbers with dots, each at most 65535 and without leading zeros. Firefox
/// takes more ("6.1.7b2"), so whatever comes after the numbers is dropped.
fn plain_version(v: &str) -> String {
    let mut parts = Vec::new();
    for p in v.split('.').take(4) {
        let digits: String = p.chars().take_while(char::is_ascii_digit).collect();
        let Ok(n) = digits.parse::<u64>() else { break };
        parts.push(n.min(65_535).to_string());
        if digits.len() < p.len() {
            break;
        }
    }
    if parts.is_empty() { "1".into() } else { parts.join(".") }
}

/// The engine refuses an add-on over an address pattern it doesn't know (moz-extension://, about:).
fn known_pattern(p: &str) -> bool {
    p == "<all_urls>"
        || p.split_once("://").is_some_and(|(scheme, rest)| matches!(scheme, "*" | "http" | "https" | "file" | "ftp") && rest.contains('/'))
}

/// ... and over a keyboard shortcut it doesn't allow.
fn known_shortcut(k: &str) -> bool {
    let parts: Vec<&str> = k.split('+').map(str::trim).collect();
    let Some((key, mods)) = parts.split_last() else { return false };
    if key.starts_with("Media") {
        return mods.is_empty();
    }
    let named = ["Comma", "Period", "Home", "End", "PageUp", "PageDown", "Space", "Insert", "Delete", "Up", "Down", "Left", "Right"];
    let ok_key = key.len() == 1 && key.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) || named.contains(key);
    let count = |m: &str| mods.iter().filter(|x| **x == m).count();
    ok_key && mods.iter().all(|m| matches!(*m, "Ctrl" | "Alt" | "Shift")) && count("Ctrl") + count("Alt") == 1 && count("Shift") <= 1
}

/// A text from the manifest, looked up in the add-on's translations if it says __MSG_name__.
fn translated(dir: &Path, m: &Value, text: &str) -> String {
    let Some(key) = text.trim().strip_prefix("__MSG_").and_then(|t| t.strip_suffix("__")) else { return text.trim().to_string() };
    let locales = ["en", "en_US", "en_GB", m["default_locale"].as_str().unwrap_or("en")];
    locales
        .iter()
        .find_map(|l| {
            let all = read_json(&dir.join("_locales").join(l).join("messages.json"))?;
            let (_, v) = all.as_object()?.iter().find(|(k, _)| k.eq_ignore_ascii_case(key))?;
            v["message"].as_str().filter(|s| !s.trim().is_empty()).map(|s| s.trim().to_string())
        })
        .unwrap_or_else(|| key.to_string())
}

/// A path from the manifest that names a file in the add-on, as "folder/file.html".
fn inner(dir: &Path, v: &Value) -> Option<String> {
    let path = v.as_str()?.trim_start_matches("./").trim_start_matches('/').to_string();
    let file = path.split(['?', '#']).next().unwrap_or("");
    (super::zip::safe_path(file).is_some() && dir.join(file).is_file()).then_some(path)
}

/// Puts the shim in front of the scripts of one of the add-on's pages.
fn shim_page(dir: &Path, page: &str) {
    let file = dir.join(page.split(['?', '#']).next().unwrap_or(""));
    let Ok(html) = std::fs::read(&file) else { return };
    let tag = format!("<script src=\"/{SHIM}\"></script>");
    if html.windows(tag.len()).any(|w| w == tag.as_bytes()) {
        return;
    }
    let low = html.to_ascii_lowercase();
    let find = |t: &[u8]| low.windows(t.len()).position(|w| w == t);
    // After <head ...>, else before the first script, else at the very start of the page.
    let at = find(b"<head")
        .filter(|i| matches!(low.get(i + 5), Some(b'>' | b' ' | b'\n' | b'\r' | b'\t')))
        .and_then(|i| low[i..].iter().position(|b| *b == b'>').map(|j| i + j + 1))
        .or_else(|| find(b"<script"))
        .or_else(|| find(b"<!doctype").and_then(|i| low[i..].iter().position(|b| *b == b'>').map(|j| i + j + 1)))
        .unwrap_or(0);
    let mut out = html[..at].to_vec();
    out.extend(tag.as_bytes());
    out.extend(&html[at..]);
    let _ = std::fs::write(&file, out);
}

/// The background of an add-on in the newer format: Firefox lists scripts, Chromium wants
/// one service worker.
fn service_worker(dir: &Path, bg: &Value) -> Result<Value, String> {
    let module = bg["type"] == "module";
    let scripts: Vec<String> = match bg["service_worker"].as_str() {
        Some(s) => vec![s.to_string()],
        None => strings(&bg["scripts"]),
    };
    if scripts.is_empty() {
        return Err("it needs a kind of background page only Firefox has".into());
    }
    let own: Vec<String> = std::iter::once(SHIM.to_string()).chain(scripts).map(|s| json!(format!("/{}", s.trim_start_matches("./").trim_start_matches('/'))).to_string()).collect();
    let js = if module { own.iter().map(|s| format!("import {s};\n")).collect() } else { format!("importScripts({});\n", own.join(", ")) };
    let js = if module || bg["service_worker"].is_string() { js } else { with_parts(dir, js) };
    std::fs::write(dir.join(BACKGROUND), js).map_err(|e| e.to_string())?;
    let mut out = json!({ "service_worker": BACKGROUND });
    if module {
        out["type"] = json!("module");
    }
    Ok(out)
}

/// The files a bundler split off, to be loaded when needed: each starts by adding itself to
/// a list named webpackChunk...
fn parts(dir: &Path) -> Vec<String> {
    fn look(dir: &Path, at: &str, deep: u8, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let (name, path) = (e.file_name().to_string_lossy().into_owned(), e.path());
            if path.is_dir() {
                if deep > 0 {
                    look(&path, &format!("{at}{name}/"), deep - 1, out);
                }
            } else if name.ends_with(".js") {
                let mut start = Vec::new();
                let _ = std::fs::File::open(&path).and_then(|f| std::io::Read::read_to_end(&mut std::io::Read::take(f, 300), &mut start));
                let start = String::from_utf8_lossy(&start);
                if ["webpackChunk", "rspackChunk"].iter().any(|w| start.find(w).is_some_and(|i| i < 120 && !start[..i].contains('{'))) {
                    out.push(format!("{at}{name}"));
                }
            }
        }
    }
    let mut out = Vec::new();
    look(dir, "/", 4, &mut out);
    out.sort();
    out
}

/// `js`, which starts a background made for a page, with what it takes to load its parts.
fn with_parts(dir: &Path, js: String) -> String {
    match parts(dir) {
        p if p.is_empty() => js,
        p => format!("{}{js}", crate::packed!("addon-parts.js").text().replace("(PARTS);", &format!("({});", json!(p)))),
    }
}

/// The shim for an add-on you already had.
fn shim_for((id, version): (&str, &str)) -> String {
    shim_js().replace("const before = null;", &format!("const before = {};", json!([id, version])))
}

/// Which of WolfLite's changes the engine must have been given an add-on with. Give this
/// another value only for a change that add-ons already in place can't do without: each of
/// them is then given to the engine again, once.
pub const CHANGES: &str = "f93bbc32c0e86d89";

/// Brings an add-on that an older WolfLite put in place up to date with this one's changes.
/// Only WolfLite's own files are written, so the add-on keeps its id and its data.
/// `had` is the id and version the engine has it under.
pub fn refresh(dir: &Path, firefox: bool, had: (&str, &str)) {
    let put = |name: &str, new: &str| {
        if std::fs::read(dir.join(name)).is_ok_and(|old| old != new.as_bytes()) {
            let _ = std::fs::write(dir.join(name), new);
        }
    };
    put(SHIM, &shim_for(had));
    // Its last line is the one that loads the add-on's own scripts.
    let old = std::fs::read_to_string(dir.join(BACKGROUND)).unwrap_or_default();
    if let Some(last) = old.lines().last().filter(|l| firefox && l.starts_with("importScripts(")) {
        put(BACKGROUND, &with_parts(dir, format!("{last}\n")));
    }
}

/// The hosts an add-on may read and change: None for "all of them".
fn sites(patterns: &[String]) -> Option<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for p in patterns {
        let Some(host) = p.split_once("://").map(|(_, r)| r.split('/').next().unwrap_or("")) else {
            if p == "<all_urls>" {
                return None;
            }
            continue;
        };
        let host = host.trim_start_matches("*.").trim_start_matches("www.");
        if host == "*" || !host.is_empty() && !host.contains('.') && host != "localhost" {
            return None; // "*", or a whole ending such as "*.com"
        }
        if !host.is_empty() && !out.iter().any(|o| o == host) {
            out.push(host.to_string());
        }
    }
    Some(out)
}

/// What the add-on may do, most far-reaching first.
fn asks(m: &Value) -> Vec<String> {
    let mut all = strings(&m["permissions"]);
    all.extend(strings(&m["host_permissions"]));
    for c in m["content_scripts"].as_array().into_iter().flatten() {
        all.extend(strings(&c["matches"]));
    }
    let hosts: Vec<String> = all.iter().filter(|p| known_pattern(p)).cloned().collect();
    let has = |n: &str| all.iter().any(|p| p == n);
    let mut out = Vec::new();
    match sites(&hosts) {
        None => out.push("Read and change everything on every website you visit".to_string()),
        Some(s) if s.len() > 4 => out.push(format!("Read and change what you see on {} and {} other sites", s[..3].join(", "), s.len() - 3)),
        Some(s) if !s.is_empty() => out.push(format!("Read and change what you see on {}", s.join(", "))),
        _ => {}
    }
    for (name, text) in [
        ("nativeMessaging", "Talk to other programs on this computer"),
        ("proxy", "Decide how WolfLite connects to the internet"),
        ("tabs", "See the addresses of your open tabs"),
        ("downloads", "Download files"),
        ("clipboardRead", "Read what you copy"),
        ("clipboardWrite", "Change what you have copied"),
        ("geolocation", "Know where you are"),
        ("management", "See your other add-ons and switch them off"),
        ("notifications", "Show notifications"),
    ] {
        if has(name) {
            out.push(text.to_string());
        }
    }
    if out.is_empty() {
        out.push("Nothing beyond its own pages".into());
    }
    out
}

/// Why the add-on in this folder can't be allowed in private windows, if so. (What it may ask for
/// later, while it runs, counts like what it has from the start.)
pub fn why_not_private(dir: &Path) -> Option<&'static str> {
    let Some(m) = read_json(&dir.join("manifest.json")) else { return Some("WolfLite can't read what it does.") };
    if m["incognito"] == "not_allowed" {
        return Some("Its maker doesn't allow it in private windows.");
    }
    let keys: &[&str] = if crate::own::broken("optional") { &["permissions"] } else { &["permissions", "optional_permissions"] };
    let outlasts = keys.iter().flat_map(|k| strings(&m[*k])).any(|p| matches!(p.as_str(), "downloads" | "nativeMessaging" | "debugger"));
    outlasts.then_some("It can save files or work outside its own storage, which would outlast a private window.")
}

/// Reads the package unpacked in `dir`, changes what has to be changed, and says what it is.
/// `Err` says why it can't work in WolfLite.
pub fn adapt(dir: &Path) -> Result<About, String> {
    let mut m = read_json(&dir.join("manifest.json")).filter(Value::is_object).ok_or("it isn't a browser add-on (no readable manifest.json)")?;
    for (key, what) in [("theme", "it is a theme, which only changes how Firefox itself looks"), ("dictionaries", "it is a dictionary for Firefox"), ("langpack_id", "it is a language for Firefox"), ("experiment_apis", "it changes Firefox itself")] {
        if m.get(key).is_some() {
            return Err(what.into());
        }
    }
    let v3 = m["manifest_version"] == 3;
    let permissions = strings(&m["permissions"]);
    let has = |n: &str| permissions.iter().any(|p| p == n);
    if has("contextualIdentities") {
        return Err("it needs Firefox's containers, which WolfLite doesn't have".into());
    }

    if m["user_scripts"]["api_script"].is_string() {
        return Err("its Firefox version runs scripts in a way only Firefox can. Its Chrome version may work: look for it in the Chrome Web Store".into());
    }

    let button = ["action", "browser_action", "page_action"].iter().find_map(|k| m.get(*k)).cloned().unwrap_or(Value::Null);
    let options = Some(&m["options_ui"]["page"]).filter(|v| v.is_string()).unwrap_or(&m["options_page"]).clone();
    let biggest = |v: &Value| -> Option<String> {
        if v.is_string() {
            return inner(dir, v);
        }
        // The largest that is no more than 128 px, or else the smallest.
        let mut by_size: Vec<(u32, &Value)> = v.as_object()?.iter().filter_map(|(k, p)| Some((k.parse().ok()?, p))).collect();
        by_size.sort_by_key(|(s, _)| if *s <= 128 { (0, 128 - s) } else { (1, *s) });
        by_size.into_iter().find_map(|(_, p)| inner(dir, p))
    };
    let mut about = About {
        name: translated(dir, &m, m["name"].as_str().unwrap_or("Add-on")).chars().filter(|c| !c.is_control()).take(80).collect(),
        version: m["version"].as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(40).collect(),
        summary: translated(dir, &m, m["description"].as_str().unwrap_or("")).chars().filter(|c| !c.is_control()).take(300).collect(),
        popup: inner(dir, &button["default_popup"]).unwrap_or_default(),
        options: inner(dir, &options).unwrap_or_default(),
        icon: biggest(&m["icons"]).or_else(|| biggest(&button["default_icon"])).unwrap_or_default(),
        asks: asks(&m),
        notes: Vec::new(),
    };
    if m.get("sidebar_action").is_some() && about.popup.is_empty() {
        about.notes.push("Its main part is a Firefox sidebar, which WolfLite doesn't have".into());
    }
    if has("nativeMessaging") {
        about.notes.push("The parts that work with a program on your computer may not work".into());
    }
    if v3 && has("webRequestBlocking") {
        about.notes.push("It may not be able to block or change what pages load".into());
    }

    // ---- what the engine would refuse
    let version = plain_version(&about.version);
    if version != about.version {
        m["version_name"] = json!(about.version);
        m["version"] = json!(version);
    }
    let o: &mut Map<String, Value> = m.as_object_mut().unwrap();
    for key in ["key", "update_url", "chrome_settings_overrides", "browser_specific_settings", "applications", "sidebar_action"] {
        o.remove(key);
    }
    if o.contains_key("browser_action") {
        o.remove("page_action"); // Firefox allows both buttons, the engine one
    }
    if let Some(list) = o.get_mut("content_scripts").and_then(Value::as_array_mut) {
        for c in list.iter_mut() {
            for k in ["matches", "exclude_matches"] {
                if let Some(l) = c.get_mut(k).and_then(Value::as_array_mut) {
                    l.retain(|p| p.as_str().is_some_and(known_pattern));
                }
            }
        }
        list.retain(|c| c["matches"].as_array().is_some_and(|l| !l.is_empty()));
    }
    if let Some(commands) = o.get_mut("commands").and_then(Value::as_object_mut) {
        let mut left = 4; // it takes four suggested shortcuts at most
        for c in commands.values_mut().filter_map(Value::as_object_mut) {
            let key = c.get("suggested_key").and_then(|k| if k.is_string() { Some(k) } else { k.get("default") }).and_then(Value::as_str).map(str::to_owned);
            match key.filter(|k| left > 0 && known_shortcut(k)) {
                Some(k) => {
                    c.insert("suggested_key".into(), json!({ "default": k }));
                    left -= 1;
                }
                None => drop(c.remove("suggested_key")),
            }
        }
    }
    if !o.contains_key("default_locale") {
        if let Some(l) = ["en", "en_US"].iter().find(|l| dir.join("_locales").join(l).is_dir()) {
            o.insert("default_locale".into(), json!(l));
        }
    }
    // An add-on's settings open in a tab; the engine would open a bare window for them.
    if !about.options.is_empty() {
        o.remove("options_page");
        o.insert("options_ui".into(), json!({ "page": about.options, "open_in_tab": true }));
    }

    // ---- its background, with the shim first
    std::fs::write(dir.join(SHIM), shim_js()).map_err(|e| e.to_string())?;
    if let Some(bg) = o.get("background").cloned() {
        let bg = if v3 {
            service_worker(dir, &bg)?
        } else {
            let mut bg = bg;
            if let Some(page) = inner(dir, &bg["page"]) {
                shim_page(dir, &page);
            } else if let Some(s) = bg.get_mut("scripts").and_then(Value::as_array_mut) {
                s.insert(0, json!(SHIM));
            }
            // An add-on that watches requests has to stay loaded; the engine insists.
            if permissions.iter().any(|p| p.starts_with("webRequest")) {
                bg.as_object_mut().map(|b| b.remove("persistent"));
            }
            bg
        };
        o.insert("background".into(), bg);
    }
    for page in [&about.popup, &about.options] {
        if !page.is_empty() {
            shim_page(dir, page);
        }
    }
    // Names starting with _ are the engine's own; signatures say nothing about the changed package.
    for extra in ["_metadata", "__MACOSX", "META-INF"] {
        let _ = std::fs::remove_dir_all(dir.join(extra));
    }
    std::fs::write(dir.join("manifest.json"), serde_json::to_vec_pretty(&m).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    Ok(about)
}

/// A second try, for an add-on the engine still refused: without the parts of the manifest
/// it is strict about and most add-ons can do without.
pub fn simplify(dir: &Path) -> Result<(), String> {
    let path = dir.join("manifest.json");
    let mut m = read_json(&path).ok_or("no manifest")?;
    if let Some(o) = m.as_object_mut() {
        for key in ["commands", "omnibox", "chrome_url_overrides", "externally_connectable", "user_scripts", "minimum_chrome_version", "storage"] {
            o.remove(key);
        }
        // (its maker's no to private windows is kept)
        if o.get("incognito").is_some_and(|v| v != "not_allowed") {
            o.remove("incognito");
        }
    }
    std::fs::write(path, serde_json::to_vec_pretty(&m).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unpacked(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("wl-adapt-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for (f, text) in files {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        d
    }
    fn manifest(d: &Path) -> Value {
        read_json(&d.join("manifest.json")).unwrap()
    }

    #[test]
    fn a_background_in_parts_can_load_them_and_an_installed_one_is_repaired() {
        let part = "\"use strict\";(self.webpackChunkx=self.webpackChunkx||[]).push([[1],{}]);";
        let files = [("manifest.json", r#"{ "manifest_version": 3, "name": "P", "version": "1", "background": { "scripts": ["bg.js"] } }"#), ("bg.js", "(()=>{ self.webpackChunkx })()"), ("chunk.a.js", part), ("locales/de.js", part), ("popup.js", "(()=>{let e})()")];
        let d = unpacked("parts", &files);
        adapt(&d).unwrap();
        let bg = std::fs::read_to_string(d.join(BACKGROUND)).unwrap();
        assert!(bg.contains(r#"(["/chunk.a.js","/locales/de.js"]);"#) && bg.ends_with("importScripts(\"/wolflite-shim.js\", \"/bg.js\");\n"), "{bg}");
        // As WolfLite 0.2.3 left it.
        std::fs::write(d.join(BACKGROUND), "importScripts(\"/wolflite-shim.js\", \"/bg.js\");\n").unwrap();
        std::fs::write(d.join(SHIM), "old").unwrap();
        refresh(&d, false, ("x", "1"));
        assert!(std::fs::read_to_string(d.join(BACKGROUND)).unwrap().starts_with("importScripts"));
        refresh(&d, true, ("x", "1"));
        refresh(&d, true, ("x", "1"));
        assert_eq!(std::fs::read_to_string(d.join(BACKGROUND)).unwrap(), bg);
        assert!(std::fs::read_to_string(d.join(SHIM)).unwrap().contains(r#"const before = ["x","1"];"#));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_firefox_add_on_is_read_and_made_loadable() {
        let d = unpacked("mv2", &[
            ("manifest.json", r#"{
                // a comment, as Firefox allows
                "manifest_version": 2, "name": "__MSG_extName__", "description": "Says \"// hi\"", "version": "6.1.7b2", "default_locale": "en",
                "browser_specific_settings": { "gecko": { "id": "x@y" } }, "key": "abc",
                "icons": { "16": "i16.png", "48": "i48.png", "256": "i256.png", "96": "missing.png" },
                "browser_action": { "default_popup": "/popup/index.html" }, "page_action": { "default_popup": "other.html" },
                "options_ui": { "page": "options.html#top", "browser_style": true },
                "background": { "scripts": ["bg.js"], "persistent": false },
                "permissions": ["webRequest", "tabs", "*://*.youtube.com/*", "https://www.youtube.com/*", "menus"],
                "content_scripts": [{ "matches": ["*://*.youtube.com/*", "moz-extension://*/*"], "js": ["c.js"] }, { "matches": ["about:reader*"], "js": ["c.js"] }],
                "commands": { "a": { "suggested_key": { "default": "Alt+Shift+D" } }, "b": { "suggested_key": { "default": "F8" } }, "c": { "suggested_key": { "default": "Ctrl+Alt+X", "mac": "x" } } }
            }"#),
            ("_locales/en/messages.json", r#"{ "extname": { "message": "My Add-on" } }"#),
            ("popup/index.html", "<!DOCTYPE html><html><HEAD lang=x><script src=p.js></script></HEAD></html>"),
            ("options.html", "<script src=o.js></script>"),
            ("i16.png", ""), ("i48.png", ""), ("i256.png", ""), ("bg.js", ""), ("c.js", ""), ("_metadata/x", ""), ("META-INF/mozilla.rsa", ""),
        ]);
        let a = adapt(&d).unwrap();
        assert_eq!((a.name.as_str(), a.version.as_str(), a.summary.as_str()), ("My Add-on", "6.1.7b2", "Says \"// hi\""));
        assert_eq!((a.popup.as_str(), a.options.as_str(), a.icon.as_str()), ("popup/index.html", "options.html#top", "i48.png"));
        assert_eq!(a.asks, ["Read and change what you see on youtube.com", "See the addresses of your open tabs"]);
        assert!(a.notes.is_empty());
        let m = manifest(&d);
        assert_eq!((&m["version"], &m["version_name"]), (&json!("6.1.7"), &json!("6.1.7b2")));
        assert_eq!(m["background"], json!({ "scripts": [SHIM, "bg.js"] }), "the shim first, and it stays loaded");
        assert_eq!(m["options_ui"], json!({ "page": "options.html#top", "open_in_tab": true }));
        assert_eq!(m["content_scripts"], json!([{ "matches": ["*://*.youtube.com/*"], "js": ["c.js"] }]));
        assert_eq!(m["commands"], json!({ "a": { "suggested_key": { "default": "Alt+Shift+D" } }, "b": {}, "c": {} }));
        assert!(m.get("key").is_none() && m.get("page_action").is_none() && m.get("browser_specific_settings").is_none());
        let page = |f: &str| std::fs::read_to_string(d.join(f)).unwrap();
        assert!(page("popup/index.html").contains("<HEAD lang=x><script src=\"/wolflite-shim.js\"></script><script src=p.js>"));
        assert!(page("options.html").starts_with("<script src=\"/wolflite-shim.js\"></script>"));
        assert!(d.join(SHIM).is_file() && !d.join("_metadata").exists() && !d.join("META-INF").exists());
        // Again on the same folder: nothing is added twice.
        adapt(&d).unwrap();
        assert_eq!(page("options.html").matches(SHIM).count(), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_newer_format_gets_a_service_worker() {
        for (bg, js, ty) in [
            (r#"{ "scripts": ["a.js", "./b/c.js"] }"#, "importScripts(\"/wolflite-shim.js\", \"/a.js\", \"/b/c.js\");\n", Value::Null),
            (r#"{ "scripts": ["a.js"], "type": "module" }"#, "import \"/wolflite-shim.js\";\nimport \"/a.js\";\n", json!("module")),
            (r#"{ "service_worker": "sw.js", "scripts": ["a.js"] }"#, "importScripts(\"/wolflite-shim.js\", \"/sw.js\");\n", Value::Null),
        ] {
            let d = unpacked("mv3", &[("manifest.json", &format!(r#"{{ "manifest_version": 3, "name": "N", "version": "1.0", "background": {bg}, "host_permissions": ["<all_urls>"] }}"#))]);
            assert_eq!(adapt(&d).unwrap().asks[0], "Read and change everything on every website you visit");
            assert_eq!(std::fs::read_to_string(d.join("wolflite-background.js")).unwrap(), js);
            assert_eq!(manifest(&d)["background"]["type"], ty);
            assert!(manifest(&d)["background"].get("scripts").is_none());
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn what_cannot_work_says_why() {
        for (extra, why) in [
            (r#""theme": {}"#, "a theme"),
            (r#""permissions": ["contextualIdentities"]"#, "containers"),
            (r#""experiment_apis": {}"#, "Firefox itself"),
            (r#""user_scripts": { "api_script": "x.js" }"#, "Chrome version may work"),
            (r#""background": { "page": "bg.html" }"#, "only Firefox has"),
        ] {
            let d = unpacked("no", &[("manifest.json", &format!(r#"{{ "manifest_version": 3, "name": "N", "version": "1", {extra} }}"#))]);
            assert!(adapt(&d).unwrap_err().contains(why), "{why}");
            let _ = std::fs::remove_dir_all(d);
        }
        let d = unpacked("none", &[("readme.txt", "x")]);
        assert!(adapt(&d).unwrap_err().contains("isn't a browser add-on"));
        let d2 = unpacked("side", &[("manifest.json", r#"{ "manifest_version": 2, "name": "N", "version": "1", "sidebar_action": {}, "permissions": ["nativeMessaging"] }"#)]);
        assert_eq!(adapt(&d2).unwrap().notes.len(), 2);
        let _ = (std::fs::remove_dir_all(d), std::fs::remove_dir_all(d2));
    }

    #[test]
    fn some_can_not_be_allowed_in_private_windows() {
        for (extra, why) in [
            (r#""incognito": "spanning", "permissions": ["tabs", "storage"], "optional_permissions": ["bookmarks"]"#, None),
            (r#""permissions": ["tabs", "storage"], "optional_permissions": ["downloads"]"#, Some("outlast")),
            (r#""optional_permissions": ["bookmarks", "nativeMessaging"]"#, Some("outlast")),
            (r#""optional_permissions": ["debugger"]"#, Some("outlast")),
            (r#""incognito": "not_allowed""#, Some("maker")),
            (r#""permissions": ["downloads"]"#, Some("outlast")),
            (r#""permissions": ["tabs", "nativeMessaging"]"#, Some("outlast")),
            (r#""permissions": ["debugger"]"#, Some("outlast")),
        ] {
            let d = unpacked("private", &[("manifest.json", &format!(r#"{{ "manifest_version": 3, "name": "N", "version": "1", {extra} }}"#))]);
            for step in [|_: &Path| Ok(()), |d: &Path| adapt(d).map(drop), |d: &Path| simplify(d)] {
                step(&d).unwrap();
                assert_eq!(why_not_private(&d).is_some(), why.is_some(), "{extra}");
                assert!(why.is_none_or(|w| why_not_private(&d).unwrap().contains(w)), "{extra}");
            }
            let _ = std::fs::remove_dir_all(d);
        }
        assert!(why_not_private(Path::new("/nowhere")).is_some());
    }

    #[test]
    fn versions_patterns_shortcuts_and_sites() {
        for (v, want) in [("1.2.3", "1.2.3"), ("2026.11.2", "2026.11.2"), ("1.2.3.4.5", "1.2.3.4"), ("1.02", "1.2"), ("5.0b1", "5.0"), ("v2", "1"), ("99999.1", "65535.1"), ("", "1")] {
            assert_eq!(plain_version(v), want, "{v}");
        }
        for (k, ok) in [("Alt+Shift+D", true), ("Ctrl+1", true), ("Ctrl+Alt+X", false), ("F8", false), ("Shift+A", false), ("MediaPlayPause", true), ("Alt+Period", true), ("Alt+d", false), ("", false)] {
            assert_eq!(known_shortcut(k), ok, "{k}");
        }
        let s = |l: &[&str]| sites(&l.iter().map(|x| x.to_string()).collect::<Vec<_>>());
        assert_eq!(s(&["*://*/*"]), None);
        assert_eq!(s(&["https://*/*", "https://a.com/*"]), None);
        assert_eq!(s(&["*://*.com/*"]), None);
        assert_eq!(s(&["https://www.a.com/*", "*://*.a.com/x*", "http://b.org/*"]), Some(vec!["a.com".into(), "b.org".into()]));
    }
}
