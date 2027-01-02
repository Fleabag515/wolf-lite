//! Linux: browser add-ons. WebKitGTK has no support of its own for them that a program could use,
//! so LiteWolf runs them itself. (Windows: addons.rs.)
//!
//! An add-on has an origin of its own, `moz-extension://<a random name>`, which is answered from
//! its folder ([`serve`]). Its background is a page in a webview nobody sees. Its scripts for
//! websites run there in a script world of their own, which neither the website nor another add-on
//! can get at. In each of these places addon-api.js gives it `browser.*`, and has a line to here
//! that only exists in that world. So what a message may ask for is decided by the line it came in
//! on, which the engine keeps apart, and not by what is in it: a script in a website can talk to
//! its add-on and read what it keeps, and everything else is for the add-on's own pages
//! (calls.rs).
//!
//! What it says about itself is checked where it matters: the address of a tab is the one that
//! LiteWolf sees there. Which frame of the page a script is in, only the script can say. It can't
//! be a website that says so, and an add-on would only fool itself.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use glib::gobject_ffi;
use glib::translate::{from_glib_none, ToGlibPtr};
use gtk::prelude::*;
use gtk::{gio, glib};
use javascriptcore::ValueExt;
use serde_json::{json, Map, Value};
use webkit2gtk::{
    LoadEvent, NavigationPolicyDecision, NavigationPolicyDecisionExt, PolicyDecisionExt, PolicyDecisionType, ResponsePolicyDecision, ResponsePolicyDecisionExt, SecurityManagerExt, Settings, SettingsExt, URIRequestExt, URIResponseExt, URISchemeRequest, URISchemeRequestExt,
    URISchemeResponse, URISchemeResponseExt, UserContentInjectedFrames, UserContentManager, UserContentManagerExt, UserScript, UserScriptInjectionTime, UserStyleLevel, UserStyleSheet, WebContext, WebContextExt, WebResourceExt, WebView, WebViewExt,
};
use webkit2gtk_sys as ffi;
use wl_demo::addons::{EngineOp, SCHEME};
use wl_demo::{packed, ServerHandle, ShellCommand};
use wry::WebViewExtUnix;

use crate::popup_guard::Guard;
use crate::shown_linux::Shown;
use crate::Teller;

mod calls;
mod pattern;
mod store;

thread_local! {
    /// None: add-ons are off.
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
    static REGISTERED: Cell<bool> = const { Cell::new(false) };
}

struct Host {
    server: ServerHandle,
    /// By the name in their address.
    addons: BTreeMap<String, Addon>,
    /// Every place where a script of an add-on runs now.
    places: BTreeMap<u64, Place>,
    /// Questions to some of them that are still open.
    open: HashMap<u64, Open>,
    ports: HashMap<String, Port>,
    tabs: HashMap<u64, Tab>,
    /// Counts up, for all that needs a number.
    last: u64,
    /// The tabs as the add-ons know them.
    told: Vec<Value>,
    context: Option<WebContext>,
}

struct Addon {
    /// Its name in LiteWolf's list.
    key: String,
    dir: PathBuf,
    manifest: Value,
    permissions: HashSet<String>,
    /// The websites it may have to do with (see pattern.rs).
    hosts: Vec<String>,
    store: store::Store,
    background: Option<WebView>,
    /// Its background has run once, and hears what is said to it.
    ready: bool,
    /// What was said to it before.
    early: Vec<(u64, String, Vec<Value>, Reply)>,
    alarms: HashMap<String, (u64, Value)>,
    button: Map<String, Value>,
    /// What addon-api.js is to know of it.
    about: Value,
}

struct Tab {
    page: glib::WeakRef<WebView>,
    manager: UserContentManager,
    shown: Shown,
    guard: Rc<Guard>,
    /// LiteWolf, or an add-on, sent it to this page of an add-on.
    sent_to: Option<String>,
    /// A website in it has a frame of this add-on, which may load its own files.
    framed: HashSet<String>,
    lines: HashSet<String>,
    scripts: Vec<(String, UserScript)>,
}

/// Where a line to an add-on ends.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Where {
    Tab(u64),
    Background,
    Window,
}

struct Place {
    addon: String,
    at: Where,
    /// One of the add-on's own pages, not a website.
    own: bool,
    /// The webview it is in.
    view: usize,
    /// Only it knows this.
    secret: String,
    /// Which frame: see `place` in addon-api.js. Empty: the page itself.
    frame: Vec<u64>,
    href: String,
    poll: Option<Reply>,
    queue: Vec<Value>,
    hears: HashSet<String>,
}

struct Open {
    reply: Reply,
    script: bool,
    left: Vec<u64>,
    results: Vec<Value>,
}

struct Port {
    a: u64,
    b: Vec<u64>,
}

/// The promise of the script that asked.
struct Reply(*mut ffi::WebKitScriptMessageReply, javascriptcore::Context);

impl Reply {
    fn say(&self, v: &Value) {
        let value = javascriptcore::Value::new_string(&self.1, Some(&v.to_string()));
        unsafe { ffi::webkit_script_message_reply_return_value(self.0, value.to_glib_none().0) };
    }
    fn done(self, r: Result<Value, String>) {
        self.say(&match r {
            Ok(v) => json!({ "v": v }),
            Err(e) => json!({ "e": e }),
        });
    }
}
impl Drop for Reply {
    fn drop(&mut self) {
        unsafe { ffi::webkit_script_message_reply_unref(self.0) };
    }
}

fn host<R>(f: impl FnOnce(&mut Host) -> R) -> Option<R> {
    HOST.with(|h| h.borrow_mut().as_mut().map(f))
}

pub fn is_on() -> bool {
    HOST.with(|h| h.borrow().is_some())
}

/// Before the first webview is made. Without this, nothing else here does anything.
pub fn begin(server: &ServerHandle) {
    if !server.runs_addons() || wl_demo::is_private() {
        return;
    }
    let mut h = Host { server: server.clone(), addons: BTreeMap::new(), places: BTreeMap::new(), open: HashMap::new(), ports: HashMap::new(), tabs: HashMap::new(), last: 0, told: Vec::new(), context: None };
    for (id, dir, on, _) in server.addons() {
        if on {
            match Addon::read(&id, &dir) {
                Ok(a) => drop(h.addons.insert(id, a)),
                Err(e) => eprintln!("LiteWolf: an add-on could not be loaded: {e}"),
            }
        }
    }
    HOST.with(|x| x.replace(Some(h)));
    glib::timeout_add_local(Duration::from_millis(250), || {
        host(|h| {
            h.tell_about_tabs();
            h.addons.values_mut().for_each(|a| a.store.save());
        });
        glib::ControlFlow::Continue
    });
}

/// Once the toolbar is up: the backgrounds start.
pub fn start(chrome: &wry::WebView) {
    let Some(context) = WebViewExt::context(&chrome.webview()) else { return };
    let ids: Vec<String> = host(|h| {
        h.context = Some(context);
        h.addons.keys().cloned().collect()
    }).unwrap_or_default();
    ids.iter().for_each(|id| start_background(id));
}

/// LiteWolf is closing.
pub fn end() {
    host(|h| h.addons.values_mut().for_each(|a| a.store.save()));
}

/// What the Add-ons page asked for.
pub fn run(op: EngineOp, reply: std::sync::mpsc::Sender<Result<String, String>>) {
    let r = if !is_on() {
        Err("add-ons are switched off here".to_string())
    } else {
        match op {
            EngineOp::Load(dir) => {
                let n = wl_demo::random_name();
                let id = [&n[..8], &n[8..12], &n[12..16], &n[16..20], &n[20..32]].join("-");
                load(&id, &dir).map(|()| id)
            }
            EngineOp::Remove(id) => {
                unload(&id);
                let _ = std::fs::remove_dir_all(store::dir(&id));
                Ok(String::new())
            }
            EngineOp::Enable(id, false) => {
                unload(&id);
                Ok(String::new())
            }
            EngineOp::Enable(id, true) => match host(|h| h.server.addons()).unwrap_or_default().into_iter().find(|a| a.0 == id) {
                Some((_, dir, ..)) => load(&id, &dir).map(|()| String::new()),
                None => Err("it isn't there any more. Remove it and add it again".into()),
            },
        }
    };
    let _ = reply.send(r);
}

fn load(id: &str, dir: &Path) -> Result<(), String> {
    unload(id);
    let addon = Addon::read(id, dir)?;
    host(|h| {
        h.addons.insert(id.to_string(), addon);
        for tab in h.tabs.keys().copied().collect::<Vec<_>>() {
            h.equip_tab(tab, id);
        }
    });
    start_background(id);
    Ok(())
}

fn unload(id: &str) {
    let gone = host(|h| {
        for p in h.places_of(id, |_| true) {
            h.leave(p);
        }
        for t in h.tabs.values_mut() {
            for (_, s) in t.scripts.extract_if(.., |(a, _)| a == id) {
                t.manager.remove_script(&s);
            }
        }
        let mut a = h.addons.remove(id)?;
        a.store.save();
        Some(a)
    });
    if let Some(view) = gone.flatten().and_then(|a| a.background) {
        unsafe { view.destroy() };
    }
}

impl Addon {
    fn read(id: &str, dir: &Path) -> Result<Addon, String> {
        let manifest = wl_demo::addons::adapt::manifest(dir).ok_or("it has no readable manifest.json")?;
        let list = |v: &Value| -> Vec<String> { v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_owned)).collect() };
        let mut asked = list(&manifest["permissions"]);
        asked.extend(list(&manifest["host_permissions"]));
        let hosts = pattern::all(asked.iter().map(String::as_str));
        let permissions = asked.into_iter().filter(|p| !p.contains("://") && p != "<all_urls>").collect();
        let lang = glib::language_names().first().map(|l| l.split(['.', '@']).next().unwrap_or("en").replace('_', "-")).filter(|l| l.len() > 1 && l != "C").unwrap_or_else(|| "en-US".into());
        let base = format!("{SCHEME}://{id}");
        let about = json!({
            "id": id, "base": base, "lang": lang, "manifest": manifest, "messages": messages(dir, &manifest, &lang),
            "background": background_page(&manifest).map(|p| format!("{base}/{p}")),
        });
        Ok(Addon {
            key: dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            dir: dir.to_path_buf(),
            permissions,
            hosts,
            store: store::Store::open(store::dir(id)),
            background: None,
            ready: background_page(&manifest).is_none(),
            early: Vec::new(),
            alarms: HashMap::new(),
            button: Map::new(),
            about,
            manifest,
        })
    }

    fn may(&self, permission: &str) -> bool {
        self.permissions.contains(permission)
    }

    /// Its file, if it has one with this name.
    fn file(&self, path: &str) -> Option<PathBuf> {
        let file = self.dir.join(wl_demo::addons::zip::safe_path(path.trim_start_matches("./").trim_start_matches('/'))?);
        file.is_file().then_some(file)
    }

    fn text(&self, path: &str) -> Result<String, String> {
        let file = self.file(path).ok_or_else(|| format!("Could not load file: '{path}'."))?;
        std::fs::read(file).map(|b| String::from_utf8_lossy(&b).into_owned()).map_err(|e| e.to_string())
    }

    /// addon-api.js for one of the places it runs in.
    fn api(&self, role: &str, line: &str) -> String {
        let mut what = self.about.clone();
        (what["role"], what["line"]) = (json!(role), json!(line));
        packed!("addon-api.js").text().replace("(WHAT);", &format!("({what});"))
    }

    /// May a website at this address show or load this file of it?
    fn lends(&self, file: &str, to: &str) -> bool {
        let fits = |list: &Value| list.as_array().into_iter().flatten().filter_map(Value::as_str).any(|r| pattern::glob(r.trim_start_matches('/'), file));
        self.manifest["web_accessible_resources"].as_array().into_iter().flatten().any(|r| match r {
            Value::String(r) => pattern::glob(r.trim_start_matches('/'), file) && (to.starts_with("http://") || to.starts_with("https://")),
            r => fits(&r["resources"]) && pattern::fits(&pattern::all(r["matches"].as_array().into_iter().flatten().filter_map(Value::as_str)), to),
        })
    }
}

/// The page that is made up for a background that only consists of scripts.
const BACKGROUND: &str = "_generated_background_page.html";

fn background_scripts(m: &Value) -> Vec<String> {
    let bg = &m["background"];
    let mut all: Vec<String> = bg["scripts"].as_array().into_iter().flatten().filter_map(|s| s.as_str().map(str::to_owned)).collect();
    if all.is_empty() {
        all.extend(bg["service_worker"].as_str().map(str::to_owned));
    }
    all
}

fn background_page(m: &Value) -> Option<String> {
    m["background"]["page"].as_str().map(|p| p.trim_start_matches('/').to_string()).or_else(|| (!background_scripts(m).is_empty()).then(|| BACKGROUND.to_string()))
}

/// Its texts: English, then the language it names, then yours over that.
fn messages(dir: &Path, m: &Value, lang: &str) -> Value {
    let mut all = Map::new();
    let own = lang.replace('-', "_");
    for l in ["en", m["default_locale"].as_str().unwrap_or("en"), own.split('_').next().unwrap_or("en"), &own] {
        let Some(Value::Object(texts)) = wl_demo::addons::zip::safe_path(l).and_then(|l| wl_demo::addons::adapt::read_json(&dir.join("_locales").join(l).join("messages.json"))) else { continue };
        all.extend(texts.into_iter().filter(|(_, v)| v["message"].is_string()).map(|(k, v)| (k.to_lowercase(), v)));
    }
    Value::Object(all)
}

fn line_name(id: &str, own: bool) -> String {
    format!("wlAddon{}{}", if own { "P" } else { "C" }, id.replace('-', ""))
}
/// The script world for its scripts in websites, and the one for the line in its own pages.
fn world(id: &str, own: bool) -> String {
    format!("addon-{id}{}", if own { "-page" } else { "" })
}

/// Opens the line in one script world of a webview.
fn listen(manager: &UserContentManager, page: &glib::WeakRef<WebView>, id: &str, own: bool, at: Where, teller: Option<Teller>) {
    struct Line {
        addon: String,
        own: bool,
        at: Where,
        page: glib::WeakRef<WebView>,
        teller: Option<Teller>,
    }
    unsafe extern "C" fn drop_it(data: glib::ffi::gpointer, _: *mut gobject_ffi::GClosure) {
        drop(Box::from_raw(data as *mut Line));
    }
    unsafe extern "C" fn asked(_: *mut ffi::WebKitUserContentManager, message: *mut javascriptcore_rs_sys::JSCValue, reply: *mut ffi::WebKitScriptMessageReply, data: glib::ffi::gpointer) -> glib::ffi::gboolean {
        let line = &*(data as *const Line);
        let message: javascriptcore::Value = from_glib_none(message);
        let Some(context) = message.context() else { return glib::ffi::GFALSE };
        let reply = Reply(ffi::webkit_script_message_reply_ref(reply), context);
        let text = if message.is_string() { message.to_string() } else { String::new() };
        // (If it isn't answered, its promise stays open.)
        if let (Ok(m), Some(page)) = (serde_json::from_str::<Value>(&text), line.page.upgrade()) {
            if let (Some(size), Some(t)) = (m["size"].as_str(), &line.teller) {
                if let Some((width, height)) = size_of(size) {
                    let _ = t.send_event(ShellCommand::AddonWindowSize { width, height });
                }
            }
            host(|h| h.heard(&line.addon, line.own, line.at, &page, m, reply));
        }
        glib::ffi::GTRUE
    }
    let (name, world) = (line_name(id, own), world(id, own));
    let line = Box::into_raw(Box::new(Line { addon: id.to_string(), own, at, page: page.clone(), teller }));
    let (signal, name) = (std::ffi::CString::new(format!("script-message-with-reply-received::{name}")).unwrap(), std::ffi::CString::new(name).unwrap());
    // (webkit2gtk-rs leaves this signal out.)
    unsafe {
        gobject_ffi::g_signal_connect_data(manager.as_ptr().cast(), signal.as_ptr(), Some(std::mem::transmute::<*const (), unsafe extern "C" fn()>(asked as *const ())), line.cast(), Some(drop_it), 0);
        ffi::webkit_user_content_manager_register_script_message_handler_with_reply(manager.to_glib_none().0, name.as_ptr(), std::ffi::CString::new(world).unwrap().as_ptr());
    }
}

/// "320x410", within what other browsers allow a window like this.
fn size_of(text: &str) -> Option<(u32, u32)> {
    let (w, h) = text.strip_prefix("size ")?.split_once('x')?;
    Some((w.parse::<u32>().ok()?.clamp(120, 800), h.parse::<u32>().ok()?.clamp(40, 600)))
}

const ALL: UserContentInjectedFrames = UserContentInjectedFrames::AllFrames;

impl Host {
    fn next(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    /// Scripts for its own pages: in a webview of its own, or in a tab or frame that shows one.
    fn page_scripts(a: &Addon, id: &str) -> Vec<UserScript> {
        let (only, line) = (format!("{SCHEME}://{id}/*"), line_name(id, true));
        vec![
            UserScript::for_world(&a.api("relay", &line), ALL, UserScriptInjectionTime::Start, &world(id, true), &[&only], &[]),
            UserScript::new(&a.api("page", &line), ALL, UserScriptInjectionTime::Start, &[&only], &[]),
        ]
    }

    fn equip_tab(&mut self, tab: u64, id: &str) {
        let (Some(a), Some(t)) = (self.addons.get(id), self.tabs.get_mut(&tab)) else { return };
        if t.lines.insert(id.to_string()) {
            listen(&t.manager, &t.page, id, true, Where::Tab(tab), None);
            listen(&t.manager, &t.page, id, false, Where::Tab(tab), None);
        }
        let mut scripts = Self::page_scripts(a, id);
        let world = world(id, false);
        let list = |v: &Value| pattern::all(v.as_array().into_iter().flatten().filter_map(Value::as_str));
        let of: Vec<&Value> = a.manifest["content_scripts"].as_array().into_iter().flatten().collect();
        let mut all = a.hosts.clone();
        all.extend(of.iter().flat_map(|c| list(&c["matches"])));
        let all: Vec<&str> = all.iter().map(String::as_str).collect();
        if !all.is_empty() {
            scripts.push(UserScript::for_world(&a.api("content", &line_name(id, false)), ALL, UserScriptInjectionTime::Start, &world, &all, &[]));
        }
        for c in of {
            let (yes, no) = (list(&c["matches"]), list(&c["exclude_matches"]));
            let (yes, no): (Vec<&str>, Vec<&str>) = (yes.iter().map(String::as_str).collect(), no.iter().map(String::as_str).collect());
            if yes.is_empty() {
                continue; // (else it would be for everything)
            }
            let frames = if c["all_frames"] == true { ALL } else { UserContentInjectedFrames::TopFrame };
            let when = if c["run_at"] == "document_start" { UserScriptInjectionTime::Start } else { UserScriptInjectionTime::End };
            for f in c["js"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                let Ok(js) = a.text(f) else { continue };
                scripts.push(if c["world"] == "MAIN" { UserScript::new(&js, frames, when, &yes, &no) } else { UserScript::for_world(&js, frames, when, &world, &yes, &no) });
            }
            for f in c["css"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                if let Ok(css) = a.text(f) {
                    t.manager.add_style_sheet(&UserStyleSheet::for_world(&css, frames, UserStyleLevel::Author, &world, &yes, &no));
                }
            }
        }
        for s in scripts {
            t.manager.add_script(&s);
            t.scripts.push((id.to_string(), s));
        }
    }

    /// The address of the page in a tab, as LiteWolf sees it.
    fn shown(&self, tab: u64) -> String {
        self.tabs.get(&tab).map(|t| t.shown.borrow().clone()).unwrap_or_default()
    }

    fn places_of(&self, id: &str, which: impl Fn(&Place) -> bool) -> Vec<u64> {
        self.places.iter().filter(|(_, p)| p.addon == id && which(p)).map(|(n, _)| *n).collect()
    }

    /// Something came in on a line.
    fn heard(&mut self, id: &str, own: bool, at: Where, page: &WebView, m: Value, reply: Reply) {
        let gone = json!({ "gone": true });
        if !self.addons.contains_key(id) {
            return reply.say(&gone);
        }
        let s = |k: &str| m[k].as_str().unwrap_or("").to_string();
        let frame: Vec<u64> = m["place"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect();
        if m["t"] == "hello" {
            let href = s("href");
            // A small window that a website opened shares the line with its tab (see
            // `script_window` in tab_events_linux.rs), and add-ons aren't told of it.
            let here = match at {
                Where::Tab(tab) => {
                    let shown = self.shown(tab);
                    if frame.is_empty() { plain(&shown) == plain(&href) } else { origin(&shown) == s("top") }
                }
                _ => true,
            };
            let fits = href.starts_with(&format!("{SCHEME}://{id}/")) == own;
            if !here || !fits {
                return reply.say(&gone);
            }
            if let (Where::Tab(_), true) = (at, frame.is_empty()) {
                for p in self.places_of(id, |p| p.at == at) {
                    self.leave(p);
                }
            }
            let n = self.next();
            let secret = wl_demo::random_name();
            reply.say(&json!({ "c": format!("{n}:{secret}") }));
            self.places.insert(n, Place { addon: id.into(), at, own, view: page.as_ptr() as usize, secret, frame, href, poll: None, queue: Vec::new(), hears: HashSet::new() });
            if let (Where::Tab(tab), false) = (at, own) {
                let p = &self.places[&n];
                let d = json!({ "tabId": tab, "frameId": p.number(n), "parentFrameId": self.parent(n), "url": p.href, "timeStamp": now() });
                self.emit(id, "webNavigation.onCommitted", vec![d]);
            }
            return;
        }
        let who = m["c"].as_str().and_then(|c| c.split_once(':')).and_then(|(n, secret)| Some((n.parse::<u64>().ok()?, secret)));
        let known = who.and_then(|(n, secret)| self.places.get_mut(&n).filter(|p| p.secret == secret && p.addon == id && p.own == own && p.at == at && p.view == page.as_ptr() as usize).map(|p| (n, p)));
        let Some((n, p)) = known else { return reply.say(&gone) };
        // (A page can change its address, but not to another site's.)
        if m["href"].as_str().is_some_and(|u| origin(u) == origin(&p.href)) {
            p.href = s("href");
            p.frame = frame;
        }
        let ok = json!({});
        match m["t"].as_str().unwrap_or("") {
            "poll" => {
                p.poll = Some(reply);
                p.flush();
            }
            "on" => {
                if m["on"] == true { p.hears.insert(s("ev")); } else { p.hears.remove(&s("ev")); }
                reply.say(&ok);
            }
            "bye" => {
                reply.say(&ok);
                self.leave(n);
            }
            "ready" if at == Where::Background => {
                reply.say(&ok);
                self.is_ready(id);
            }
            "answer" => {
                reply.say(&ok);
                self.answered(n, m["id"].as_u64().unwrap_or(0), m["k"].as_str().unwrap_or(""), m["v"].clone());
            }
            "port" => {
                reply.say(&ok);
                let to: Vec<u64> = self.ports.get(&s("p")).map(|p| if p.a == n { p.b.clone() } else if p.b.contains(&n) { vec![p.a] } else { vec![] }).unwrap_or_default();
                self.tell(&to, json!({ "t": "port", "p": m["p"], "m": m["m"] }));
            }
            "portgone" => {
                reply.say(&ok);
                self.hang_up(&s("p"), n);
            }
            "call" => {
                let a = m["a"].as_array().cloned().unwrap_or_default();
                self.call(n, &s("m"), a, reply);
            }
            _ => reply.say(&ok),
        }
    }

    fn tell(&mut self, to: &[u64], what: Value) {
        for n in to {
            if let Some(p) = self.places.get_mut(n) {
                p.queue.push(what.clone());
                p.flush();
            }
        }
    }

    /// An event, to all that listen for it.
    fn emit(&mut self, id: &str, event: &str, args: Vec<Value>) {
        let to = self.places_of(id, |p| p.hears.contains(event));
        self.tell(&to, json!({ "t": "event", "ev": event, "a": args }));
    }

    /// One end of a port is gone: the others hear of it.
    fn hang_up(&mut self, port: &str, n: u64) {
        let Some(p) = self.ports.get_mut(port) else { return };
        let to = if p.a == n {
            std::mem::take(&mut p.b)
        } else {
            p.b.retain(|x| *x != n);
            if p.b.is_empty() { vec![p.a] } else { return }
        };
        self.ports.remove(port);
        self.tell(&to, json!({ "t": "gone", "p": port }));
    }

    /// The page with this script is no more.
    fn leave(&mut self, n: u64) {
        let Some(p) = self.places.remove(&n) else { return };
        if let Some(poll) = p.poll {
            poll.say(&json!({ "gone": true }));
        }
        for port in self.ports.iter().filter(|(_, p)| p.a == n || p.b.contains(&n)).map(|(k, _)| k.clone()).collect::<Vec<_>>() {
            self.hang_up(&port, n);
        }
        for id in self.open.iter().filter(|(_, o)| o.left.contains(&n)).map(|(id, _)| *id).collect::<Vec<_>>() {
            self.answered(n, id, "left", Value::Null);
        }
    }

    fn leave_all(&mut self, which: impl Fn(&Place) -> bool) {
        for n in self.places.iter().filter(|(_, p)| which(p)).map(|(n, _)| *n).collect::<Vec<_>>() {
            self.leave(n);
        }
    }

    fn answered(&mut self, n: u64, id: u64, kind: &str, v: Value) {
        let Some(o) = self.open.get_mut(&id).filter(|o| o.left.contains(&n)) else { return };
        o.left.retain(|x| *x != n);
        if o.script {
            if kind != "left" {
                let number = self.places.get(&n).map_or(0, |p| p.number(n));
                o.results.push(if kind == "error" { json!({ "frameId": number, "error": v }) } else { json!({ "frameId": number, "result": v }) });
            }
            if o.left.is_empty() {
                let o = self.open.remove(&id).unwrap();
                let failed = o.results.iter().find(|r| !r["error"].is_null()).filter(|_| o.results.iter().all(|r| !r["error"].is_null()));
                let r = failed.map_or(Ok(json!(o.results)), |r| Err(r["error"].as_str().unwrap_or("").to_string()));
                o.reply.done(r);
            }
        } else if matches!(kind, "value" | "error") || o.left.is_empty() {
            let o = self.open.remove(&id).unwrap();
            match kind {
                "value" => o.reply.done(Ok(v)),
                "error" => o.reply.done(Err(v.as_str().unwrap_or("").to_string())),
                "left" => o.reply.done(Err("The message port closed before a response was received.".into())),
                _ => o.reply.say(&json!({})),
            }
        }
    }

    /// The background has run: it learns why it was started, and what was said meanwhile.
    fn is_ready(&mut self, id: &str) {
        let Some(a) = self.addons.get_mut(id).filter(|a| !a.ready) else { return };
        a.ready = true;
        let version = a.manifest["version"].as_str().unwrap_or("").to_string();
        let seen = store::dir(id).join("version");
        let before = std::fs::read_to_string(&seen).ok();
        let early = std::mem::take(&mut a.early);
        match before {
            Some(b) if b == version => self.emit(id, "runtime.onStartup", vec![]),
            Some(b) => self.emit(id, "runtime.onInstalled", vec![json!({ "reason": "update", "previousVersion": b, "temporary": false })]),
            None => self.emit(id, "runtime.onInstalled", vec![json!({ "reason": "install", "temporary": false })]),
        }
        use std::os::unix::fs::DirBuilderExt;
        let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(store::dir(id)).and_then(|()| std::fs::write(&seen, &version));
        for (n, m, a, reply) in early {
            self.call(n, &m, a, reply);
        }
    }
}

impl Place {
    /// The number of its frame, for the add-on.
    fn number(&self, n: u64) -> u64 {
        if self.frame.is_empty() { 0 } else { n }
    }
    fn flush(&mut self) {
        if let Some(poll) = self.poll.take_if(|_| !self.queue.is_empty()) {
            poll.say(&json!({ "q": std::mem::take(&mut self.queue) }));
        }
    }
}

fn plain(url: &str) -> &str {
    url.split('#').next().unwrap_or("")
}

/// "https://a.test:8443"
fn origin(url: &str) -> String {
    let u = url::Url::parse(url).ok();
    u.and_then(|u| Some(format!("{}://{}{}", u.scheme(), u.host_str()?, u.port().map(|p| format!(":{p}")).unwrap_or_default()))).unwrap_or_default()
}

fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_millis() as f64)
}

// ---------------------------------------------------------------- its own webviews

/// A webview for an add-on's own pages. Only there do requests to the websites it may have to do
/// with work without the website saying so.
fn own_view(id: &str, at: Where, teller: Option<Teller>) -> Option<WebView> {
    let (context, hosts, scripts) = host(|h| {
        let a = h.addons.get(id)?;
        Some((h.context.clone()?, a.hosts.clone(), Host::page_scripts(a, id)))
    })??;
    let manager = UserContentManager::new();
    let settings = Settings::new();
    settings.set_enable_back_forward_navigation_gestures(false);
    settings.set_enable_page_cache(false);
    if crate::port::is_tested() {
        settings.set_enable_write_console_messages_to_stdout(true);
    }
    let view = WebView::builder().web_context(&context).user_content_manager(&manager).settings(&settings).build();
    view.set_cors_allowlist(&hosts.iter().map(String::as_str).collect::<Vec<_>>());
    scripts.iter().for_each(|s| manager.add_script(s));
    let weak = view.downgrade();
    listen(&manager, &weak, id, true, at, teller);
    let base = format!("{SCHEME}://{id}/");
    // It stays with its own pages. Anything else is opened as a tab.
    let b = base.clone();
    view.connect_decide_policy(move |_, decision, kind| {
        if let Some(d) = decision.dynamic_cast_ref::<ResponsePolicyDecision>().filter(|d| d.is_main_frame_main_resource()) {
            let to = d.request().and_then(|r| r.uri()).unwrap_or_default();
            if !to.starts_with(&b) {
                decision.ignore();
                return true;
            }
        } else if let Some(d) = decision.dynamic_cast_ref::<NavigationPolicyDecision>().filter(|_| kind == PolicyDecisionType::NewWindowAction) {
            let to = d.navigation_action().and_then(|a| a.request()).and_then(|r| r.uri()).unwrap_or_default();
            open_page(&b, &to);
            decision.ignore();
            return true;
        }
        false
    });
    let b = base.clone();
    view.connect_create(move |_, action| {
        open_page(&b, &action.request().and_then(|r| r.uri()).unwrap_or_default());
        None
    });
    let name = view.as_ptr() as usize;
    let of = id.to_string();
    view.connect_web_process_terminated(move |_, _| {
        host(|h| h.leave_all(|p| p.view == name));
        if at == Where::Background {
            let of = of.clone();
            glib::timeout_add_local_once(Duration::from_secs(2), move || revive(&of, name));
        }
    });
    view.connect_destroy(move |_| {
        // (this may come while something here is at work)
        glib::idle_add_local_once(move || host(|h| h.leave_all(|p| p.view == name)).unwrap_or_default());
    });
    Some(view)
}

fn open_page(base: &str, to: &str) {
    if to.starts_with(base) || to.starts_with("http://") || to.starts_with("https://") {
        host(|h| h.server.open_for_addon(to));
    }
}

fn start_background(id: &str) {
    let Some(Some(page)) = host(|h| h.addons.get(id).and_then(|a| background_page(&a.manifest))) else { return };
    let Some(view) = own_view(id, Where::Background, None) else { return };
    let v = view.clone();
    host(|h| h.addons.get_mut(id).map(|a| a.background = Some(v)));
    view.load_uri(&format!("{SCHEME}://{id}/{page}"));
}

/// The process its background was in has ended.
fn revive(id: &str, name: usize) {
    let old = host(|h| {
        let a = h.addons.get_mut(id).filter(|a| a.background.as_ref().is_some_and(|v| v.as_ptr() as usize == name))?;
        a.ready = false;
        a.background.take()
    });
    if let Some(Some(old)) = old {
        unsafe { old.destroy() };
        start_background(id);
    }
}

/// Starts all of it again.
fn restart(id: String) {
    glib::idle_add_local_once(move || {
        let Some(Some((id, dir))) = host(|h| h.addons.get(&id).map(|a| (id.clone(), a.dir.clone()))) else { return };
        if let Err(e) = load(&id, &dir) {
            eprintln!("LiteWolf: an add-on could not be loaded again: {e}");
        }
    });
}

/// The little window under its button.
pub struct Window {
    pub view: WebView,
    pub url: String,
    /// Where its right edge goes (logical px; 0: the window's edge).
    pub right: u32,
    /// Its content's size in logical px, once known. Until then it stays out of sight.
    pub size: Option<(u32, u32)>,
}

impl Window {
    pub fn open(url: &str, right: u32, container: &gtk::Layout, teller: Teller) -> Option<Window> {
        let id = url.strip_prefix(SCHEME)?.strip_prefix("://")?.split('/').next()?.to_string();
        let view = own_view(&id, Where::Window, Some(teller.clone()))?; // (the same as on Windows, with the line there is here)
        let line = "{ postMessage: (size) => dispatchEvent(new CustomEvent('wlAddonAsk', { detail: JSON.stringify({ n: 0, t: JSON.stringify({ t: 'size', size }) }) })) }";
        let size = packed!("addon-window.js").text().replace("\"chrome-extension:\"", &format!("\"{SCHEME}:\"")).replace("window.chrome.webview", line);
        if let Some(m) = view.user_content_manager() {
            m.add_script(&UserScript::new(&size, UserContentInjectedFrames::TopFrame, UserScriptInjectionTime::Start, &[], &[]));
        }
        let close = move || teller.send_event(ShellCommand::AddonWindow { url: None, right: 0 }).unwrap_or_default();
        let c = close.clone();
        view.connect_close(move |_| c());
        let c = close.clone();
        view.connect_focus_out_event(move |_, _| {
            c();
            glib::Propagation::Proceed
        });
        view.connect_key_press_event(move |_, key| {
            if key.keyval() != gtk::gdk::keys::constants::Escape {
                return glib::Propagation::Proceed;
            }
            close();
            glib::Propagation::Stop
        });
        crate::overlay_linux::draw_over_others(&view);
        container.put(&view, -2000, 0);
        view.set_size_request(800, 600);
        view.show();
        view.load_uri(url);
        Some(Window { view, url: url.to_string(), right, size: None })
    }

    /// Under the toolbar, its right edge below its button, inside the window. (Logical px.)
    pub fn place(&self, container: &gtk::Layout, top: i32, width: i32, height: i32) {
        let (w, h) = self.size.unwrap_or((800, 600));
        let (w, h) = ((w as i32).min(width.max(1)), (h as i32).min((height - 12).max(1)));
        let right = if self.right == 0 { width - 8 } else { (self.right as i32).min(width - 8) };
        let x = if self.size.is_some() { (right - w).max(0) } else { -2000 };
        container.move_(&self.view, x, top + 4);
        self.view.set_size_request(w, h);
        if let Some(w) = self.view.window() {
            w.raise();
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        unsafe { self.view.destroy() };
    }
}

// ---------------------------------------------------------------- tabs

/// For every tab, before it loads anything.
pub fn install(webview: &wry::WebView, tab: u64, first: &str, shown: Shown, guard: Rc<Guard>) {
    if !is_on() {
        return;
    }
    let page = webview.webview();
    let Some(manager) = page.user_content_manager() else { return };
    register(&page);
    host(|h| {
        let t = Tab { page: page.downgrade(), manager, shown, guard, sent_to: None, framed: HashSet::new(), lines: HashSet::new(), scripts: Vec::new() };
        h.tabs.insert(tab, t);
        for id in h.addons.keys().cloned().collect::<Vec<_>>() {
            h.equip_tab(tab, &id);
        }
    });
    sent(webview, first);
    page.connect_load_changed(move |_, event| {
        if event == LoadEvent::Committed {
            host(|h| {
                h.leave_all(|p| p.at == Where::Tab(tab));
                if let Some(t) = h.tabs.get_mut(&tab) {
                    t.framed.clear();
                    t.sent_to = None;
                }
            });
        }
    });
    page.connect_web_process_terminated(move |_, _| host(|h| h.leave_all(|p| p.at == Where::Tab(tab))).unwrap_or_default());
    page.connect_destroy(move |_| {
        glib::idle_add_local_once(move || {
            host(|h| {
                h.leave_all(|p| p.at == Where::Tab(tab));
                h.tabs.remove(&tab);
            });
        });
    });
    page.connect_resource_load_started(move |page, resource, request| {
        let url = request.uri().unwrap_or_default().to_string();
        let to: Vec<String> = host(|h| {
            let hears = |id: &str| h.places.values().any(|p| p.addon == id && p.hears.iter().any(|e| e.starts_with("webRequest.")));
            h.addons.iter().filter(|(id, a)| a.may("webRequest") && pattern::fits(&a.hosts, &url) && hears(id)).map(|(id, _)| id.clone()).collect()
        }).unwrap_or_default();
        if to.is_empty() {
            return;
        }
        let method = request.http_method().map(|m| m.to_string()).unwrap_or_else(|| "GET".into());
        let main = page.main_resource().is_some_and(|r| r == *resource);
        let kind = if main { "main_frame" } else { kind_of(&url, &method) };
        let what = Rc::new(move |event: &str, more: Value| {
            host(|h| {
                let mut d = json!({ "url": url, "method": method, "type": kind, "tabId": tab, "frameId": 0, "parentFrameId": -1, "timeStamp": now(), "originUrl": h.shown(tab), "documentUrl": h.shown(tab) });
                d.as_object_mut().unwrap().extend(more.as_object().cloned().unwrap_or_default());
                for id in &to {
                    h.emit(id, event, vec![d.clone()]);
                }
            });
        });
        let id = host(|h| h.next()).unwrap_or(0).to_string();
        what("webRequest.onBeforeRequest", json!({ "requestId": id }));
        let failed = Rc::new(Cell::new(false));
        let (f, w, i) = (failed.clone(), what.clone(), id.clone());
        resource.connect_failed(move |_, e| {
            f.set(true);
            w("webRequest.onErrorOccurred", json!({ "requestId": i, "error": e.message() }));
        });
        resource.connect_finished(move |r| {
            if !failed.get() {
                let status = r.response().map_or(0, |r| r.status_code());
                what("webRequest.onCompleted", json!({ "requestId": id, "statusCode": status, "fromCache": false }));
            }
        });
    });
}

/// What a request that isn't for the page itself is for. (The engine doesn't say.)
fn kind_of(url: &str, method: &str) -> &'static str {
    if method != "GET" {
        return "xmlhttprequest";
    }
    let path = url.split(['?', '#']).next().unwrap_or("");
    match path.rsplit('/').next().and_then(|f| f.rsplit_once('.')).map(|(_, e)| e.to_ascii_lowercase()).as_deref() {
        Some("js" | "mjs") => "script",
        Some("css") => "stylesheet",
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "ico" | "avif") => "image",
        Some("woff" | "woff2" | "ttf" | "otf") => "font",
        Some("mp4" | "webm" | "mp3" | "m4s" | "ts") => "media",
        Some("html" | "htm") => "sub_frame",
        _ => "xmlhttprequest",
    }
}

/// LiteWolf sends a tab there itself (what an add-on asked for included).
pub fn sent(webview: &wry::WebView, url: &str) {
    let page = webview.webview();
    host(|h| {
        for t in h.tabs.values_mut().filter(|t| t.page.upgrade().as_ref() == Some(&page)) {
            t.sent_to = Some(url.to_string()).filter(|u| is_scheme(u));
        }
    });
}

pub fn is_scheme(url: &str) -> bool {
    url.strip_prefix(SCHEME).is_some_and(|r| r.starts_with(':'))
}

/// You went back, forward or reloaded, to a page of an add-on that was there before.
pub fn again(page: &WebView, url: &str) {
    host(|h| {
        for t in h.tabs.values_mut().filter(|t| t.page.upgrade().as_ref() == Some(page)) {
            t.sent_to = Some(url.to_string());
        }
    });
}

// ---------------------------------------------------------------- its files

fn register(page: &WebView) {
    if REGISTERED.replace(true) {
        return;
    }
    // (All webviews share a context, and WebKit takes a scheme only once for that.)
    let Some(context) = WebViewExt::context(page) else { return };
    if let Some(m) = context.security_manager() {
        m.register_uri_scheme_as_secure(SCHEME);
        m.register_uri_scheme_as_cors_enabled(SCHEME);
    }
    context.register_uri_scheme(SCHEME, |request| match serve(request) {
        Some((body, kind, rules)) => {
            let answer = URISchemeResponse::new(&gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(body)), -1);
            answer.set_status(200, None);
            answer.set_content_type(kind);
            let headers = soup::MessageHeaders::new(soup::MessageHeadersType::Response);
            headers.append("Content-Type", kind);
            headers.append("Content-Security-Policy", &rules);
            // (What a website may have at all was decided before this.)
            headers.append("Access-Control-Allow-Origin", "*");
            headers.append("Cache-Control", "no-store");
            answer.set_http_headers(headers);
            request.finish_with_response(&answer);
        }
        None => request.finish_error(&mut glib::Error::new(gio::IOErrorEnum::PermissionDenied, "not for this page")),
    });
}

/// The file that is asked for, its type and its content rules; None: there is none, or it isn't for
/// the page that asks.
fn serve(request: &URISchemeRequest) -> Option<(Vec<u8>, &'static str, String)> {
    let url = url::Url::parse(&request.uri()?).ok()?;
    let id = url.host_str()?;
    let path = unescaped(url.path().trim_start_matches('/'))?;
    let view = request.web_view()?;
    host(|h| {
        let a = h.addons.get(id)?;
        let kind = type_of(&path);
        let tab = h.tabs.values_mut().find(|t| t.page.upgrade().as_ref() == Some(&view));
        let for_it = match tab {
            // One of the webviews it has to itself. (No website is ever shown in one.)
            None => h.places.values().any(|p| p.view == view.as_ptr() as usize && p.addon == id) || view.uri().is_some_and(|u| u.starts_with(&format!("{SCHEME}://{id}/"))),
            Some(t) => {
                let shown = t.shown.borrow().clone();
                let own = shown.starts_with(&format!("{SCHEME}://{id}/")) || t.sent_to.as_deref().map(plain) == Some(plain(url.as_str()));
                let lent = a.lends(&path, &shown);
                // A frame of the add-on loads what it consists of. Who asks isn't said, but
                // nothing is secret in a package that anyone can download.
                if lent && kind.starts_with("text/html") {
                    t.framed.insert(id.to_string());
                }
                own || lent || !kind.starts_with("text/html") && t.framed.contains(id)
            }
        };
        if !for_it {
            return None;
        }
        let m = &a.manifest["content_security_policy"];
        let rules = m.as_str().or_else(|| m["extension_pages"].as_str()).unwrap_or("script-src 'self'; object-src 'self'").replace(['\r', '\n'], " ");
        if path == BACKGROUND {
            let module = if a.manifest["background"]["type"] == "module" { " type=\"module\"" } else { "" };
            let esc = |s: &str| s.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
            let scripts: String = background_scripts(&a.manifest).iter().map(|s| format!("<script{module} src=\"/{}\"></script>", esc(s.trim_start_matches("./").trim_start_matches('/')))).collect();
            return Some((format!("<!doctype html><meta charset=\"utf-8\"><body>{scripts}</body>").into_bytes(), "text/html; charset=utf-8", rules));
        }
        Some((std::fs::read(a.file(&path)?).ok()?, kind, rules))
    })?
}

fn unescaped(path: &str) -> Option<String> {
    let (mut out, mut b) = (Vec::new(), path.bytes());
    while let Some(c) = b.next() {
        out.push(if c == b'%' { u8::from_str_radix(std::str::from_utf8(&[b.next()?, b.next()?]).ok()?, 16).ok()? } else { c });
    }
    String::from_utf8(out).ok()
}

fn type_of(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "wasm" => "application/wasm",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "csv" => "text/csv",
        "txt" => "text/plain; charset=utf-8",
        "mp3" => "audio/mpeg",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_add_ons_window_script_has_what_is_replaced_in_it() {
        let t = packed!("addon-window.js").text();
        assert!(t.contains("\"chrome-extension:\"") && t.contains("window.chrome.webview"));
        assert!(packed!("addon-api.js").text().trim_end().ends_with("(WHAT);"));
        assert_eq!((size_of("size 320x410"), size_of("size 9000x1"), size_of("320x1")), (Some((320, 410)), Some((800, 40)), None));
    }

    #[test]
    fn names_of_files_are_read_as_written() {
        assert_eq!(unescaped("a%20b/%C3%B6.js").as_deref(), Some("a b/\u{f6}.js"));
        for bad in ["a%2", "a%zz", "%ff"] {
            assert_eq!(unescaped(bad), None, "{bad}");
        }
        assert_eq!(origin("https://a.test:8443/x?y#z"), "https://a.test:8443");
        assert_eq!(origin("about:blank"), "");
    }
}
