//! What add-ons can ask for. Who may ask for what is decided here and nowhere else.

use std::time::Duration;

use gtk::{gio, glib};
use javascriptcore::ValueExt;
use serde_json::{json, Map, Value};
use webkit2gtk::WebViewExt;
use wl_demo::{Request, TabInfo};

use super::{now, origin, pattern, Host, Open, Port, Reply, Where};

const NOBODY: &str = "Could not establish connection. Receiving end does not exist.";

impl Host {
    pub(super) fn call(&mut self, n: u64, m: &str, a: Vec<Value>, reply: Reply) {
        let Some(p) = self.places.get(&n) else { return reply.done(Err("Extension context invalidated.".into())) };
        let (id, own, at) = (p.addon.clone(), p.own, p.at);
        let arg = |i: usize| a.get(i).cloned().unwrap_or(Value::Null);
        // A script in a website can talk to its add-on and use what that keeps. No more than that.
        if !own && !matches!(m, "runtime.sendMessage" | "runtime.connect" | "storage.get" | "storage.set" | "storage.remove" | "storage.clear" | "storage.size") {
            return reply.done(Err("not for scripts in websites".into()));
        }
        let Some(addon) = self.addons.get_mut(&id) else { return };
        let needs = m.split('.').next().filter(|p| matches!(*p, "storage" | "alarms" | "scripting" | "webNavigation"));
        // (the older format puts scripts in pages without a permission for that)
        if needs.is_some_and(|p| !addon.may(p) && !(p == "scripting" && addon.manifest["manifest_version"] == 2)) {
            return reply.done(Err(format!("it has no permission for {m}")));
        }
        if !addon.ready && at != Where::Background && m.starts_with("runtime.") && matches!(m, "runtime.sendMessage" | "runtime.connect") {
            addon.early.push((n, m.to_string(), a, reply));
            return;
        }
        let r: Result<Value, String> = match m {
            // ---- messages
            "runtime.sendMessage" => {
                let to = self.places_of(&id, |p| p.own && p.hears.contains("runtime.onMessage")).into_iter().filter(|x| *x != n).collect();
                return self.ask(n, to, arg(0), reply);
            }
            "tabs.sendMessage" => {
                let (tab, frame) = (arg(0).as_u64(), arg(2).as_u64());
                let to = self.places.iter().filter(|(x, p)| p.addon == id && !p.own && Some(p.at) == tab.map(Where::Tab) && frame.is_none_or(|f| p.number(**x) == f) && p.hears.contains("runtime.onMessage")).map(|(x, _)| *x).collect();
                return self.ask(n, to, arg(1), reply);
            }
            "runtime.connect" | "tabs.connect" => {
                let (port, name, tab, frame) = (arg(0).as_str().unwrap_or("").to_string(), arg(1), arg(2).as_u64(), arg(3).as_u64());
                let to: Vec<u64> = if m == "runtime.connect" {
                    self.places_of(&id, |p| p.own && p.hears.contains("runtime.onConnect")).into_iter().filter(|x| *x != n).collect()
                } else {
                    self.places.iter().filter(|(x, p)| p.addon == id && !p.own && Some(p.at) == tab.map(Where::Tab) && frame.is_none_or(|f| p.number(**x) == f)).map(|(x, _)| *x).collect()
                };
                if to.is_empty() || port.is_empty() || self.ports.contains_key(&port) {
                    Err(NOBODY.into())
                } else {
                    let sender = self.sender(n);
                    self.ports.insert(port.clone(), Port { a: n, b: to.clone() });
                    self.tell(&to, json!({ "t": "connect", "p": port, "name": name, "sender": sender }));
                    Ok(Value::Null)
                }
            }

            // ---- what it keeps
            _ if m.starts_with("storage.") => {
                let area = arg(0).as_str().unwrap_or("").to_string();
                if !matches!(area.as_str(), "local" | "sync") && !(area == "session" && own) {
                    return reply.done(Err("Access to storage is not allowed from this context.".into()));
                }
                let changes = match m {
                    "storage.get" => return reply.done(Ok(addon.store.get(&area, &arg(1)))),
                    "storage.size" => return reply.done(Ok(json!(addon.store.get(&area, &arg(1)).to_string().len()))),
                    "storage.set" => addon.store.set(&area, &arg(1)),
                    "storage.remove" => addon.store.remove(&area, Some(&arg(1))),
                    _ => addon.store.remove(&area, None),
                };
                if !changes.is_empty() {
                    let of = |h: &Host, ev: &str| h.places_of(&id, |p| (p.own || area != "session") && p.hears.contains(ev));
                    let (all, one) = ("storage.onChanged".to_string(), format!("storage.{area}.onChanged"));
                    for (ev, args) in [(&all, json!([changes, area])), (&one, json!([changes, area]))] {
                        let to = of(self, ev);
                        self.tell(&to, json!({ "t": "event", "ev": ev, "a": args }));
                    }
                }
                Ok(Value::Null)
            }

            // ---- itself
            "runtime.getPlatformInfo" => Ok(json!({ "os": "linux", "arch": if cfg!(target_arch = "aarch64") { "arm64" } else { "x86-64" } })),
            "runtime.getBrowserInfo" => Ok(json!({ "name": "Firefox", "vendor": "Mozilla", "version": "140.0", "buildID": "20250101000000" })),
            "runtime.requestUpdateCheck" => Ok(json!("no_update")),
            "runtime.reload" => {
                super::restart(id);
                Ok(Value::Null)
            }
            "runtime.openOptionsPage" => {
                let page = addon.manifest["options_ui"]["page"].as_str().or(addon.manifest["options_page"].as_str()).map(str::to_owned);
                page.ok_or_else(|| "it has no settings page".to_string()).and_then(|p| self.open_tab(&id, &p)).map(|_| Value::Null)
            }
            "permissions.contains" | "permissions.request" => {
                let list = |k: &str| arg(0)[k].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_owned)).collect::<Vec<_>>();
                let sites = list("origins").iter().all(|o| pattern::known(o).is_some_and(|l| l.iter().all(|p| addon.hosts.contains(p) || p.split_once("://").is_some_and(|(s, _)| addon.hosts.contains(&format!("{s}://*/*"))))));
                // (Asking you for more isn't there yet: what it doesn't have is refused.)
                Ok(json!(sites && list("permissions").iter().all(|p| addon.may(p))))
            }
            "permissions.getAll" => Ok(json!({ "permissions": addon.permissions, "origins": addon.hosts })),
            "permissions.remove" => Ok(json!(false)),

            // ---- its button
            "action.openPopup" => {
                let key = addon.key.clone();
                self.do_it(format!("/api/addons/open?key={key}"));
                Ok(Value::Null)
            }
            "action.getUserSettings" => Ok(json!({ "isOnToolbar": true })),
            _ if m.starts_with("action.") => {
                let what = m.trim_start_matches("action.");
                let o = arg(0);
                match what.strip_prefix("get") {
                    Some(k) => Ok(addon.button.get(k).cloned().unwrap_or(json!(""))),
                    None => {
                        for k in ["text", "title", "popup", "color"] {
                            if let Some(v) = o.get(k) {
                                addon.button.insert(what.trim_start_matches("set").to_string(), v.clone());
                            }
                        }
                        Ok(Value::Null)
                    }
                }
            }

            // ---- alarms
            "alarms.create" => {
                let (name, o) = (arg(0).as_str().unwrap_or("").to_string(), arg(1));
                let every = o["periodInMinutes"].as_f64().filter(|p| *p > 0.0).map(|p| p.max(0.5));
                let wait = o["when"].as_f64().map(|w| (w - now()).max(0.0)).or(o["delayInMinutes"].as_f64().or(every).map(|d| d * 60_000.0)).unwrap_or(0.0);
                let mut alarm = json!({ "name": name, "scheduledTime": now() + wait });
                if let Some(e) = every {
                    alarm["periodInMinutes"] = json!(e);
                }
                self.set_alarm(&id, name, alarm, wait);
                Ok(Value::Null)
            }
            "alarms.get" => Ok(addon.alarms.get(arg(0).as_str().unwrap_or("")).map_or(Value::Null, |(_, a)| a.clone())),
            "alarms.getAll" => Ok(addon.alarms.values().map(|(_, a)| a.clone()).collect()),
            "alarms.clear" => Ok(json!(addon.alarms.remove(arg(0).as_str().unwrap_or("")).is_some())),
            "alarms.clearAll" => {
                addon.alarms.clear();
                Ok(json!(true))
            }

            // ---- tabs and windows
            "tabs.query" => Ok(self.find_tabs(&id, &arg(0))),
            "tabs.getCurrent" => match at {
                Where::Tab(t) => Ok(self.tab(&id, t)),
                _ => return reply.say(&json!({})),
            },
            "tabs.get" => Some(self.tab(&id, arg(0).as_u64().unwrap_or(0))).filter(|t| !t.is_null()).ok_or_else(|| format!("Invalid tab ID: {}", arg(0))),
            "tabs.create" => self.open_tab(&id, arg(0)["url"].as_str().unwrap_or("")),
            "tabs.update" => self.update_tab(&id, arg(0), arg(1)),
            "tabs.remove" => {
                let ids: Vec<u64> = arg(0).as_array().cloned().unwrap_or_else(|| vec![arg(0)]).iter().filter_map(Value::as_u64).collect();
                ids.into_iter().for_each(|t| self.server.close_tab(t));
                Ok(Value::Null)
            }
            "tabs.reload" => {
                let tab = arg(0).as_u64().or_else(|| self.find_tabs(&id, &json!({ "active": true, "currentWindow": true }))[0]["id"].as_u64());
                if let Some(page) = tab.and_then(|t| self.tabs.get(&t)).and_then(|t| t.page.upgrade()) {
                    glib::idle_add_local_once(move || page.reload());
                }
                Ok(Value::Null)
            }
            "windows.getAll" => {
                let (tabs, front) = self.server.all_tabs();
                let mut wins: Vec<u64> = tabs.iter().map(|t| t.win).collect();
                wins.sort_unstable();
                wins.dedup();
                Ok(wins.into_iter().map(|w| self.window(&id, w, front, arg(0)["populate"] == true)).collect())
            }
            "windows.get" | "windows.getCurrent" | "windows.getLastFocused" => {
                let (_, front) = self.server.all_tabs();
                let (w, o) = if m == "windows.get" { (arg(0).as_u64().unwrap_or(front), arg(1)) } else { (front, arg(0)) };
                Ok(self.window(&id, w, front, o["populate"] == true))
            }
            "windows.update" => {
                let (_, front) = self.server.all_tabs();
                Ok(self.window(&id, arg(0).as_u64().unwrap_or(front), front, false))
            }
            // A window of its own would be bare. Open a tab.
            "windows.create" => {
                let urls = arg(0)["url"].as_array().cloned().unwrap_or_else(|| vec![arg(0)["url"].clone()]);
                let tabs: Result<Vec<Value>, String> = urls.iter().map(|u| self.open_tab(&id, u.as_str().unwrap_or(""))).collect();
                let (_, front) = self.server.all_tabs();
                tabs.map(|t| {
                    let mut w = self.window(&id, front, front, false);
                    w["tabs"] = json!(t);
                    w
                })
            }

            // ---- frames
            "webNavigation.getAllFrames" => {
                let tab = Where::Tab(arg(0)["tabId"].as_u64().unwrap_or(0));
                let all = self.places_of(&id, |p| p.at == tab);
                Ok(if all.is_empty() { Value::Null } else { all.into_iter().map(|x| self.frame(x)).collect() })
            }
            "webNavigation.getFrame" => {
                let (tab, frame) = (Where::Tab(arg(0)["tabId"].as_u64().unwrap_or(0)), arg(0)["frameId"].as_u64());
                let it = self.places.iter().find(|(x, p)| p.addon == id && p.at == tab && Some(p.number(**x)) == frame).map(|(x, _)| *x);
                Ok(it.map_or(Value::Null, |x| self.frame(x)))
            }
            "scripting.executeScript" | "scripting.insertCSS" | "scripting.removeCSS" => return self.put_in(&id, m, &arg(0), &arg(1), reply),

            _ => Err(format!("{m} isn't there in LiteWolf")),
        };
        reply.done(r);
    }

    /// Passes a message on. The first answer counts.
    fn ask(&mut self, n: u64, to: Vec<u64>, msg: Value, reply: Reply) {
        if to.is_empty() {
            return reply.done(Err(NOBODY.into()));
        }
        let (q, sender) = (self.next(), self.sender(n));
        self.open.insert(q, Open { reply, script: false, left: to.clone(), results: Vec::new() });
        self.tell(&to, json!({ "t": "msg", "id": q, "msg": msg, "sender": sender }));
    }

    /// Who says something, as LiteWolf knows it.
    fn sender(&self, n: u64) -> Value {
        let Some(p) = self.places.get(&n) else { return Value::Null };
        let url = self.url_of(n);
        let mut s = json!({ "id": p.addon, "origin": origin(&url), "url": url });
        if let Where::Tab(t) = p.at {
            (s["tab"], s["frameId"]) = (self.tab(&p.addon, t), json!(p.number(n)));
        }
        s
    }

    fn url_of(&self, n: u64) -> String {
        match self.places.get(&n) {
            Some(p) => match p.at {
                Where::Tab(t) if p.frame.is_empty() => self.shown(t),
                _ => p.href.clone(),
            },
            None => String::new(),
        }
    }

    pub(super) fn parent(&self, n: u64) -> i64 {
        let Some(p) = self.places.get(&n) else { return -1 };
        let Some((_, up)) = p.frame.split_last() else { return -1 };
        self.places.iter().find(|(_, x)| x.addon == p.addon && x.at == p.at && x.frame == up).map_or(0, |(k, x)| x.number(*k) as i64)
    }

    fn frame(&self, n: u64) -> Value {
        let Some(p) = self.places.get(&n) else { return Value::Null };
        let tab = if let Where::Tab(t) = p.at { json!(t) } else { json!(-1) };
        json!({ "frameId": p.number(n), "parentFrameId": self.parent(n), "url": self.url_of(n), "tabId": tab, "errorOccurred": false })
    }

    // ---- tabs

    /// A tab as this add-on gets to see it: the address and title only of a website it may have to
    /// do with, or of a page of its own. Never of LiteWolf's own pages.
    fn seen(&self, id: &str, t: &TabInfo, index: usize) -> Value {
        let here = self.tabs.get(&t.id);
        let url = here.map(|h| h.shown.borrow().clone()).filter(|u| !u.is_empty()).unwrap_or_else(|| t.url.clone());
        let loading = here.and_then(|h| h.page.upgrade()).is_some_and(|p| p.is_loading());
        let a = self.addons.get(id);
        let may = url.starts_with(&format!("{}://{id}/", super::SCHEME)) || a.is_some_and(|a| pattern::fits(&a.hosts, &url) || a.may("tabs") && (url.starts_with("http://") || url.starts_with("https://")));
        let mut v = json!({ "id": t.id, "index": index, "windowId": t.win, "active": t.active, "highlighted": t.active, "selected": t.active, "pinned": false, "incognito": false, "hidden": false, "discarded": t.asleep, "status": if loading { "loading" } else { "complete" } });
        if may {
            (v["url"], v["title"]) = (json!(url), json!(t.title));
        }
        v
    }

    fn all_seen(&self, id: &str) -> Vec<Value> {
        let (tabs, _) = self.server.all_tabs();
        let mut index = std::collections::HashMap::<u64, usize>::new();
        tabs.iter().map(|t| {
            let i = index.entry(t.win).or_default();
            *i += 1;
            self.seen(id, t, *i - 1)
        }).collect()
    }

    fn tab(&self, id: &str, tab: u64) -> Value {
        self.all_seen(id).into_iter().find(|t| t["id"] == tab).unwrap_or(Value::Null)
    }

    fn find_tabs(&self, id: &str, q: &Value) -> Value {
        let (_, front) = self.server.all_tabs();
        let urls = match &q["url"] {
            Value::Null => None,
            Value::String(u) => Some(pattern::all([u.as_str()])),
            l => Some(pattern::all(l.as_array().into_iter().flatten().filter_map(Value::as_str))),
        };
        let here = q["currentWindow"] == true || q["lastFocusedWindow"] == true || q["windowId"] == -2;
        let same = |t: &Value, k: &str| q.get(k).is_none_or(|v| *v == t[k]);
        self.all_seen(id)
            .into_iter()
            .filter(|t| ["active", "status", "pinned", "highlighted", "discarded", "index", "title"].iter().all(|k| same(t, k)))
            .filter(|t| !here || t["windowId"] == front)
            .filter(|t| q["windowId"].as_u64().is_none_or(|w| t["windowId"] == w))
            .filter(|t| urls.as_ref().is_none_or(|u| t["url"].as_str().is_some_and(|x| pattern::fits(u, x))))
            .collect()
    }

    fn window(&self, id: &str, win: u64, front: u64, with_tabs: bool) -> Value {
        let mut w = json!({ "id": win, "focused": win == front, "type": "normal", "state": "normal", "incognito": false, "alwaysOnTop": false });
        if with_tabs {
            w["tabs"] = json!(self.all_seen(id).into_iter().filter(|t| t["windowId"] == win).collect::<Vec<_>>());
        }
        w
    }

    /// An address an add-on wants in a tab: a website's, or one of its own pages.
    fn address(&self, id: &str, url: &str) -> Result<String, String> {
        let base = format!("{}://{id}/", super::SCHEME);
        let full = url::Url::parse(&base).and_then(|b| b.join(url)).map_err(|e| e.to_string())?;
        let ok = !url.is_empty() && (matches!(full.scheme(), "http" | "https") || full.as_str().starts_with(&base));
        ok.then(|| full.to_string()).ok_or_else(|| format!("Illegal URL: {url}"))
    }

    /// What LiteWolf's toolbar can do as well.
    fn do_it(&self, path: String) {
        drop(self.server.answer(&Request::from_scheme(path, true, Some(wl_demo::own::key()), String::new())));
    }

    fn open_tab(&mut self, id: &str, url: &str) -> Result<Value, String> {
        let url = self.address(id, url)?;
        let tab = self.server.open_for_addon(&url).ok_or_else(|| format!("Illegal URL: {url}"))?;
        Ok(self.tab(id, tab))
    }

    /// ([id of the tab,] what is to change)
    fn update_tab(&mut self, id: &str, a: Value, b: Value) -> Result<Value, String> {
        let (tab, o) = if a.is_object() { (None, a) } else { (a.as_u64(), b) };
        let tab = tab.or_else(|| self.find_tabs(id, &json!({ "active": true, "currentWindow": true }))[0]["id"].as_u64()).ok_or("no such tab")?;
        if self.tab(id, tab).is_null() {
            return Err(format!("Invalid tab ID: {tab}"));
        }
        if let Some(url) = o["url"].as_str() {
            let url: String = url::form_urlencoded::byte_serialize(self.address(id, url)?.as_bytes()).collect();
            self.do_it(format!("/api/tabs/navigate?id={tab}&url={url}"));
        }
        if o["active"] == true {
            self.do_it(format!("/api/tabs/activate?id={tab}"));
        }
        Ok(self.tab(id, tab))
    }

    /// Tells the add-ons what happened to the tabs since the last time.
    pub(super) fn tell_about_tabs(&mut self) {
        if self.addons.is_empty() {
            return;
        }
        let (tabs, front) = self.server.all_tabs();
        let plain = |t: &TabInfo| {
            let here = self.tabs.get(&t.id);
            json!({ "id": t.id, "win": t.win, "active": t.active, "url": here.map(|h| h.shown.borrow().clone()).unwrap_or_default(), "title": t.title, "loading": here.and_then(|h| h.page.upgrade()).is_some_and(|p| p.is_loading()) })
        };
        let mut now: Vec<Value> = tabs.iter().map(plain).collect();
        now.push(json!({ "front": front }));
        if now == self.told {
            return;
        }
        let before = std::mem::replace(&mut self.told, now.clone());
        if before.is_empty() {
            return;
        }
        let find = |l: &[Value], id: &Value| l.iter().find(|t| t["id"] == *id && !id.is_null()).cloned();
        for a in self.addons.keys().cloned().collect::<Vec<_>>() {
            for t in before.iter().filter(|t| !t["id"].is_null() && find(&now, &t["id"]).is_none()) {
                self.emit(&a, "tabs.onRemoved", vec![t["id"].clone(), json!({ "windowId": t["win"], "isWindowClosing": false })]);
            }
            for t in now.iter().filter(|t| !t["id"].is_null()) {
                let seen = self.tab(&a, t["id"].as_u64().unwrap_or(0));
                let old = find(&before, &t["id"]);
                if old.is_none() {
                    self.emit(&a, "tabs.onCreated", vec![seen.clone()]);
                }
                let old = old.unwrap_or(json!({ "loading": false }));
                let mut change = Map::new();
                let other = |k: &str| t[k] != old[k];
                if other("loading") || other("url") {
                    change.insert("status".into(), seen["status"].clone());
                }
                for k in ["url", "title"] {
                    if other(k) && !seen[k].is_null() {
                        change.insert(k.into(), seen[k].clone());
                    }
                }
                if !change.is_empty() {
                    self.emit(&a, "tabs.onUpdated", vec![t["id"].clone(), Value::Object(change), seen]);
                }
                if t["active"] == true && other("active") {
                    self.emit(&a, "tabs.onActivated", vec![json!({ "tabId": t["id"], "windowId": t["win"] })]);
                }
            }
            if before.last() != now.last() {
                self.emit(&a, "windows.onFocusChanged", vec![json!(front)]);
            }
        }
    }

    // ---- alarms

    fn set_alarm(&mut self, id: &str, name: String, alarm: Value, wait: f64) {
        let n = self.next();
        let Some(a) = self.addons.get_mut(id) else { return };
        a.alarms.insert(name.clone(), (n, alarm.clone()));
        let id = id.to_string();
        glib::timeout_add_local_once(Duration::from_millis(wait as u64), move || {
            super::host(|h| {
                let Some(a) = h.addons.get_mut(&id).filter(|a| a.alarms.get(&name).is_some_and(|(x, _)| *x == n)) else { return };
                a.alarms.remove(&name);
                h.emit(&id, "alarms.onAlarm", vec![alarm.clone()]);
                if let Some(every) = alarm["periodInMinutes"].as_f64() {
                    let mut next = alarm;
                    next["scheduledTime"] = json!(now() + every * 60_000.0);
                    h.set_alarm(&id, name, next, every * 60_000.0);
                }
            });
        });
    }

    // ---- scripts and styles in a page

    fn put_in(&mut self, id: &str, m: &str, target: &Value, what: &Value, reply: Reply) {
        let addon = &self.addons[id];
        let tab = target["tabId"].as_u64().unwrap_or(0);
        let code = match what["code"].as_str() {
            Some(c) => Ok(c.to_string()),
            None => what["files"].as_array().into_iter().flatten().map(|f| addon.text(f.as_str().unwrap_or(""))).collect::<Result<Vec<_>, _>>().map(|all| all.join("\n;\n")),
        };
        let code = match code {
            Ok(c) => c,
            Err(e) => return reply.done(Err(e)),
        };
        let frames = target["frameIds"].as_array().map(|l| l.iter().filter_map(Value::as_u64).collect::<Vec<_>>());
        let wanted = |x: u64| frames.as_ref().map_or(x == 0 || target["allFrames"] == true, |l| l.contains(&x));
        // (the script of its own that is there by now shows that the website is one of its own)
        let to: Vec<u64> = self.places_of(id, |p| p.at == Where::Tab(tab) && !p.own).into_iter().filter(|n| wanted(self.places[n].number(*n)) && pattern::fits(&addon.hosts, &self.url_of(*n))).collect();
        if to.is_empty() {
            return reply.done(Err("Missing host permission for the tab, or no such frame.".into()));
        }
        let q = self.next();
        self.open.insert(q, Open { reply, script: true, left: to.clone(), results: Vec::new() });
        for n in to {
            let (top, t) = (self.places[&n].frame.is_empty(), &self.tabs[&tab]);
            match (m, what["world"] == "MAIN") {
                ("scripting.executeScript", true) if top => {
                    let Some(page) = t.page.upgrade() else { continue };
                    t.guard.ran();
                    page.evaluate_javascript(&code, None, None, gio::Cancellable::NONE, move |r| {
                        let (kind, v) = match r {
                            Ok(v) => ("value", v.to_json(0).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null)),
                            Err(e) => ("error", json!(e.to_string())),
                        };
                        super::host(|h| h.answered(n, q, kind, v));
                    });
                }
                ("scripting.executeScript", true) => self.tell(&[n], json!({ "t": "main", "id": q, "code": code })),
                ("scripting.executeScript", false) => {
                    t.guard.ran();
                    self.tell(&[n], json!({ "t": "exec", "id": q, "code": code }));
                }
                ("scripting.insertCSS", _) => self.tell(&[n], json!({ "t": "css", "id": q, "key": code, "code": code })),
                _ => self.tell(&[n], json!({ "t": "uncss", "id": q, "key": code })),
            }
        }
    }
}
