//! Passwords: what the toolbar and LiteWolf's own pages ask for, filling them into a page, and
//! the offer to save one. They are kept by wl-vault (docs/PASSWORDS.md).
//!
//! What comes in here comes straight from the web engine, which says who asks: only the toolbar,
//! /passwords and /import are answered ([`heard`]). None of it goes through the server of
//! LiteWolf's other pages, which on Windows is a port that any program can reach.
//!
//! The vault may take seconds to answer, so it is asked on threads; whatever needs a window or a
//! page is then handed to the event loop ([`on_ui`]). The engines' parts are in
//! passwords_linux.rs and passwords_windows.rs, and what runs in a page is assets/login.js.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use serde_json::{json, Value};
use wl_vault::{Change, Conflict, Error, Kinds, Login, Match, OnConflict, Protection, Purpose, Secret, State, Vault};
use zeroize::{Zeroize, Zeroizing};

use crate::Win;
#[cfg(target_os = "linux")]
use crate::passwords_linux as engine;
#[cfg(windows)]
use crate::passwords_windows as engine;
#[cfg(not(any(windows, target_os = "linux")))]
use none as engine;

#[path = "passwords_backup.rs"]
mod backup;

/// A login that was sent is offered for this long.
const OFFER_FOR: Duration = Duration::from_secs(120);
/// One that was made up is kept longer: filling in the rest of the form may take a while, and nobody
/// knows it. Once it is offered, it stays for this long.
const MADE_FOR: Duration = Duration::from_secs(60 * 60);
const MADE_OFFER_FOR: Duration = Duration::from_secs(10 * 60);
/// The name given on one page belongs to the password on the next one for this long.
const NAME_FOR: Duration = Duration::from_secs(300);
/// What was read for an import is forgotten after this.
const IMPORT_FOR: Duration = Duration::from_secs(600);
/// What was copied is taken off the clipboard after this.
const COPY_FOR: Duration = Duration::from_secs(30);
/// The recovery key has to be put somewhere else in that time.
const COPY_KEY_FOR: Duration = Duration::from_secs(120);
/// The longest question of a page: a picture of a QR code, 1600 points each way.
pub const LONGEST: usize = 4 * 1024 * 1024;

// ---- the event loop

type Job = Box<dyn FnOnce(&mut Vec<Win>) + Send>;
static JOBS: Mutex<Vec<Job>> = Mutex::new(Vec::new());
static LOOP: OnceLock<Mutex<tao::event_loop::EventLoopProxy<wl_demo::ShellCommand>>> = OnceLock::new();

pub fn begin(proxy: tao::event_loop::EventLoopProxy<wl_demo::ShellCommand>) {
    let _ = LOOP.set(Mutex::new(proxy));
}

/// Does this where the windows are, soon.
pub fn on_ui(job: impl FnOnce(&mut Vec<Win>) + Send + 'static) {
    hold(&JOBS).push(Box::new(job));
    if let Some(l) = LOOP.get() {
        let _ = hold(l).send_event(wl_demo::ShellCommand::Passwords);
    }
}

pub fn run(wins: &mut Vec<Win>) {
    let jobs = std::mem::take(&mut *hold(&JOBS));
    for job in jobs {
        job(wins);
    }
}

fn hold<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---- what is kept in memory

#[derive(Default)]
struct Kept {
    vault: Option<Arc<Vault>>,
    used: Option<Instant>,
    watched: bool,
    /// By tab. What was sent, and whether the page has moved on from it.
    offers: HashMap<u64, Offer>,
    names: HashMap<u64, (String, String, Instant)>,
    /// The page in the tab has the cursor in a field for a new password.
    fresh: HashMap<u64, Fresh>,
    /// ... or in a field of a login.
    fields: HashMap<u64, Field>,
    /// The origins of the page that is in a tab, and of the one before.
    at: HashMap<u64, [String; 2]>,
    import: Option<Import>,
    /// An encrypted copy of a vault that was chosen, to be restored or imported.
    copy: Option<Vec<u8>>,
    prefs: Option<Prefs>,
}

struct Offer {
    origin: String,
    user: String,
    password: Secret,
    sent: Instant,
    ready: bool,
    /// Made up by LiteWolf.
    made: bool,
}

impl Offer {
    fn lasts(&self) -> Duration {
        match (self.made, self.ready) {
            (false, _) => OFFER_FOR,
            (true, false) => MADE_FOR,
            (true, true) => MADE_OFFER_FOR,
        }
    }
    fn is_over(&self) -> bool {
        self.sent.elapsed() >= self.lasts()
    }
}

struct Fresh {
    origin: String,
    /// For an account that is there already.
    change: bool,
    /// Not on this page any more: it was used, or closed.
    closed: bool,
    at: Spot,
}

/// Where the list of logins goes.
#[derive(Default)]
struct Field {
    origin: String,
    /// It is the one for the password.
    pass: bool,
    /// So much of the name is typed already.
    typed: String,
    /// Escape closed it: not on this page any more.
    closed: bool,
    at: Spot,
}

/// Where a field is in the page, as login.js says it.
#[derive(Clone, Copy, Debug, Default, serde::Deserialize)]
#[serde(default)]
struct Spot {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    /// The width of the whole page in the same measure.
    full: f64,
    /// Scrolled out of sight.
    out: bool,
}

impl Spot {
    fn of(v: &Value) -> Self {
        serde_json::from_value(v["at"].clone()).unwrap_or_default()
    }

    /// For the toolbar: the field, and `area`: the page, which nothing laid at the field leaves. All
    /// as the toolbar counts, with (left, top, right, bottom) of the page.
    fn shown(&self, area: [f64; 4]) -> Value {
        let [left, top, right, bottom] = area;
        let k = (right - left) / self.full;
        if !k.is_finite() || k <= 0.0 {
            return Value::Null;
        }
        json!({ "x": left + self.x * k, "y": top + self.y * k, "w": self.w * k, "h": self.h * k, "out": self.out,
            "area": { "left": left, "top": top, "right": right, "bottom": bottom } })
    }
}

struct Import {
    logins: Vec<Login>,
    conflicts: Vec<Conflict>,
    file: Option<PathBuf>,
    read: Instant,
}

fn kept() -> MutexGuard<'static, Kept> {
    static KEPT: OnceLock<Mutex<Kept>> = OnceLock::new();
    hold(KEPT.get_or_init(Default::default))
}

/// passwords.json in the data folder. Nothing secret, but sites that you named with "never".
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Prefs {
    /// Offer to save what you log in with.
    offer: bool,
    /// Suggest a password where a new one is wanted.
    suggest: bool,
    /// Show the logins you have at the field for them.
    list: bool,
    never: Vec<String>,
    /// What is made up: how long, and with what in it besides small letters.
    length: u64,
    upper: bool,
    digits: bool,
    symbols: bool,
    /// Lock after so many minutes without use. 0: only when LiteWolf closes.
    lock_minutes: u64,
    backup: backup::Sync,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { offer: true, suggest: true, list: true, never: Vec::new(), length: 20, upper: true, digits: true, symbols: true, lock_minutes: 15, backup: Default::default() }
    }
}

fn prefs_file() -> PathBuf {
    wl_demo::data_dir().join("passwords.json")
}

fn prefs() -> Prefs {
    kept().prefs.get_or_insert_with(|| std::fs::read(prefs_file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()).clone()
}

/// One after the other: two may change different things at the same time.
fn change_prefs(f: impl FnOnce(&mut Prefs)) -> Result<(), Error> {
    static CHANGING: Mutex<()> = Mutex::new(());
    let _one = hold(&CHANGING);
    let mut p = prefs();
    f(&mut p);
    if !wl_demo::is_private() {
        wl_demo::write_atomic(&prefs_file(), &serde_json::to_vec_pretty(&p).unwrap_or_default())?;
    }
    kept().prefs = Some(p);
    Ok(())
}

// ---- the vault

/// Where it is without the service.
fn own_folder() -> PathBuf {
    wl_demo::data_dir().join("vault")
}

/// One that is being tested never gets at the vault you use: it has one in its own data folder, or
/// asks the service that WOLFLITE_TEST_VAULT names.
#[cfg(target_os = "linux")]
fn open() -> Result<Vault, Error> {
    if !crate::port::is_tested() {
        return Vault::open(&own_folder());
    }
    use std::os::unix::fs::MetadataExt;
    let file = |p: &std::path::Path| std::fs::metadata(p).ok().map(|m| (m.dev(), m.ino()));
    match std::env::var_os("WOLFLITE_TEST_VAULT") {
        Some(socket) if file(std::path::Path::new(&socket)).is_some_and(|s| Some(s) == file(std::path::Path::new(wl_vault::SOCKET))) => Err(Error::NoService),
        Some(socket) => Vault::connect(std::path::Path::new(&socket)),
        None => Vault::in_process(&own_folder()),
    }
}
#[cfg(not(target_os = "linux"))]
fn open() -> Result<Vault, Error> {
    Vault::open(&own_folder())
}

fn vault() -> Result<Arc<Vault>, Error> {
    if let Some(v) = &kept().vault {
        return Ok(v.clone());
    }
    let v = Arc::new(open()?);
    let mut k = kept();
    if !std::mem::replace(&mut k.watched, true) {
        std::thread::spawn(keep_watch);
        on_ui(|_| engine::lock_with_the_screen());
    }
    Ok(k.vault.get_or_insert(v).clone())
}

/// Locks it, if it is open: the screen was locked, or the computer sleeps.
pub fn lock() {
    let v = kept().vault.clone();
    if let Some(v) = v {
        std::thread::spawn(move || {
            let _ = v.lock();
            changed();
        });
    }
}

/// Locks it when it wasn't used for a while, or after the computer slept.
fn keep_watch() {
    let mut last = SystemTime::now();
    loop {
        std::thread::sleep(Duration::from_secs(5));
        let slept = last.elapsed().map_or(true, |t| t > Duration::from_secs(60));
        last = SystemTime::now();
        let most = Duration::from_secs(prefs().lock_minutes * 60);
        let mut k = kept();
        k.offers.retain(|_, o| !o.is_over());
        k.names.retain(|_, n| n.2.elapsed() < NAME_FOR);
        k.import.take_if(|i| i.read.elapsed() > IMPORT_FOR);
        let idle = !most.is_zero() && k.used.is_some_and(|t| t.elapsed() > most);
        if idle || slept || engine::screen_is_locked() {
            if k.used.take().is_some() {
                drop(k);
                lock();
            }
        }
    }
}

/// Tells all toolbars to look again: the vault was locked or opened, or there is an offer.
fn changed() {
    on_ui(|wins| {
        for w in wins {
            let _ = w.chrome.evaluate_script("window.__wlPasswords && window.__wlPasswords()");
        }
    });
}

/// Tells the toolbar something about the tab in front of its window.
fn tell_toolbar(tab: u64, js: impl FnOnce(&Win) -> String + Send + 'static) {
    on_ui(move |wins| {
        if let Some(w) = wins.iter().find(|w| w.state.active == tab && w.tabs.contains_key(&tab)) {
            let _ = w.chrome.evaluate_script(&js(w));
        }
    });
}

// ---- who asks, and the answer

/// Who the web engine says it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asker {
    Toolbar,
    /// /passwords
    Page,
    /// /import
    Import,
}

/// `path`: of the page that asks, if it is one of LiteWolf's own (never what the page says).
pub fn asker(toolbar: bool, path: Option<&str>) -> Option<Asker> {
    match (toolbar, path?) {
        (true, "/chrome") => Some(Asker::Toolbar),
        (false, "/passwords") => Some(Asker::Page),
        (false, "/import") => Some(Asker::Import),
        _ => None,
    }
}

fn may_ask(who: Asker, what: &str) -> bool {
    match what {
        "state" | "unlock" => true,
        "panel" | "fill" | "fill_new" | "offer" | "offer_save" | "offer_never" | "offer_drop" | "suggest" | "suggest_close" | "field" | "field_shown" | "field_close" | "hint" | "keys" => who == Asker::Toolbar,
        "copy" | "copy_text" | "generate" => who != Asker::Import,
        "find_key" | "read_qr" => who != Asker::Toolbar,
        _ if what.starts_with("import_") => who == Asker::Import,
        _ => who == Asker::Page,
    }
}

/// Where the answer goes: to who asked, and to nobody else who may be there by then.
pub type To = u64;

/// (On the event loop's thread.) `text`: {"c": what, ...}.
pub fn heard(win: u64, who: Option<Asker>, mut text: String, to: To) {
    let asked: Option<Value> = serde_json::from_str(&text).ok();
    text.zeroize();
    let what = asked.as_ref().and_then(|a| a["c"].as_str()).unwrap_or("").to_owned();
    let (Some(asked), true) = (asked, who.is_some_and(|w| may_ask(w, &what))) else {
        return answer(to, Err(Failure::new("refused", "This page may not ask for passwords.")));
    };
    let asked = Asked(asked);
    match &what[..] {
        "fill" | "fill_new" => on_ui(move |wins| fill(wins, win, asked, to)),
        // The toolbar wants the keyboard, for the master password at a field.
        "keys" => on_ui(move |wins| {
            if let Some(w) = wins.iter().find(|w| w.id == win) {
                let _ = w.chrome.focus();
            }
            answer(to, Ok(json!({ "ok": true })));
        }),
        // Some keys are for the list, or not any more.
        "field_shown" => on_ui(move |wins| {
            *hold(&LISTED) = asked.yes("on").then_some((win, false));
            if let Some(e) = wins.iter().find(|w| w.id == win).and_then(|w| w.tabs.get(&w.state.active)) {
                engine::in_page(e, &format!("typeof wlLogin==='object'&&typeof wlLogin.listed==='function'&&wlLogin.listed({})", asked.yes("on")), |_| {});
            }
            answer(to, Ok(json!({ "ok": true })));
        }),
        "panel" | "offer" | "offer_save" | "offer_never" | "offer_drop" | "suggest" | "suggest_close" | "field" | "field_close" | "hint" => on_ui(move |wins| {
            let Some(w) = wins.iter().find(|w| w.id == win) else { return };
            let (tab, origin) = (w.state.active, origin_of(&engine::shown(w, w.state.active)));
            let at = match &what[..] {
                "field" => kept().fields.get(&tab).map(|f| f.at),
                "suggest" => kept().fresh.get(&tab).map(|f| f.at),
                _ => None,
            };
            let at = at.map_or(Value::Null, |at| at.shown(w.page_area()));
            std::thread::spawn(move || {
                let done = toolbar(&what, asked, tab, origin).map(|mut v| {
                    if !at.is_null() {
                        v["at"] = at;
                    }
                    v
                });
                if done.is_ok() {
                    backup::done(&what);
                }
                answer(to, done)
            });
        }),
        "backup_folder" => on_ui(move |wins| {
            let Some(w) = wins.iter().find(|w| w.id == win).filter(|_| !wl_demo::is_private()) else { return answer(to, Err(Failure::new("private", "Do this in a normal window."))) };
            let second = asked.yes("second");
            engine::choose_file(w, Choose::Folder, move |folder| drop(std::thread::spawn(move || answer(to, folder.map_or(Ok(json!({ "none": true })), |f| backup::choose(second, f))))));
        }),
        "import_file" => on_ui(move |wins| {
            let Some(w) = wins.iter().find(|w| w.id == win) else { return };
            engine::choose_file(w, Choose::Passwords, move |file| drop(std::thread::spawn(move || answer(to, file.map_or(Ok(json!({ "none": true })), read_file)))));
        }),
        "restore_file" | "import_copy_file" => on_ui(move |wins| {
            let Some(w) = wins.iter().find(|w| w.id == win) else { return };
            engine::choose_file(w, Choose::Copy, move |file| drop(std::thread::spawn(move || answer(to, file.map_or(Ok(json!({ "none": true })), read_copy)))));
        }),
        _ => drop(std::thread::spawn(move || {
            let done = page(&what, asked);
            if done.is_ok() {
                backup::done(&what);
            }
            answer(to, done)
        })),
    }
}

/// What kind of thing is chosen in the system's window for files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choose {
    /// What another program exported.
    Passwords,
    /// An encrypted copy of a vault.
    Copy,
    /// For the backups.
    Folder,
}

/// What was asked. Its texts may be passwords, and are wiped.
struct Asked(Value);
impl Asked {
    fn text(&self, name: &str) -> &str {
        self.0[name].as_str().unwrap_or("")
    }
    fn secret(&self, name: &str) -> Secret {
        Secret::new(self.text(name))
    }
    fn yes(&self, name: &str) -> bool {
        self.0[name].as_bool().unwrap_or(false)
    }
}
impl Drop for Asked {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

fn wipe(v: &mut Value) {
    match v {
        Value::String(s) => s.zeroize(),
        Value::Array(a) => a.iter_mut().for_each(wipe),
        Value::Object(o) => o.values_mut().for_each(wipe),
        _ => {}
    }
}

/// What went wrong, for the page (`kind`) and for people.
#[derive(Debug)]
struct Failure {
    kind: String,
    text: String,
    more: Value,
}
type Answer = Result<Value, Failure>;

impl Failure {
    fn new(kind: &str, text: impl Into<String>) -> Self {
        Failure { kind: kind.into(), text: text.into(), more: Value::Null }
    }
    fn with(self, more: Value) -> Self {
        Failure { more, ..self }
    }
}

impl From<Error> for Failure {
    fn from(e: Error) -> Self {
        let n = |s: u64| if s == 1 { "1 second".to_owned() } else { format!("{s} seconds") };
        let (kind, text) = match &e {
            Error::NoVault => ("no_vault", "There is no password vault yet.".into()),
            Error::Exists => ("exists", "There is a password vault already.".into()),
            Error::Locked => ("locked", "Your passwords are locked. Unlock them first.".into()),
            Error::WrongPassword { wait_seconds } => ("wrong", format!("That is not the master password. You can try again in {}.", n(*wait_seconds))),
            Error::Wait { seconds } => ("wait", format!("Wait {} before you try again. What you typed wasn't looked at.", n(*seconds))),
            Error::RecoveryKeyTypo => ("typo", "There is a typing mistake in the recovery key.".into()),
            Error::WrongRecoveryKey => ("wrong_key", "This is not the recovery key of this vault.".into()),
            Error::OtherDevice => ("other_device", "This computer's own key doesn't fit your vault: it was made on another computer, or this one lost its key. Your recovery key opens it.".into()),
            Error::Damaged => ("damaged", "The file with your passwords is damaged. Nothing in it was changed.".into()),
            Error::Unsupported => ("unsupported", "A newer LiteWolf made this vault. Update LiteWolf to open it.".into()),
            Error::WeakMaster => ("weak", format!("The master password needs at least {} characters.", wl_vault::SHORTEST_MASTER)),
            Error::NotFound => ("not_found", "This login isn't there any more.".into()),
            Error::WrongSite => ("wrong_site", "This login is not for this site.".into()),
            Error::AskFirst => ("ask_first", "This login was saved for another address of the same site.".into()),
            Error::NotSecure => ("not_secure", "This page is not encrypted (https). LiteWolf fills no passwords in here.".into()),
            Error::TooMany { seconds } => ("too_many", format!("That were many passwords in one minute. Wait {}.", n(*seconds))),
            Error::Remote => ("remote", "Passwords can't be used from a login over the network (ssh), only at the computer itself.".into()),
            Error::TooLarge => ("too_large", "That is too large for the vault.".into()),
            Error::NoService => ("no_service", "The password service is installed, but doesn't answer. Restart the computer, or start it with: sudo systemctl restart litewolf-vault.socket".into()),
            Error::OtherVersion => ("other_version", "The password service is of another version than this LiteWolf. Close LiteWolf and start it again.".into()),
            Error::Protocol => ("protocol", "The password service gave an answer that makes no sense. Close LiteWolf and start it again.".into()),
            Error::Io(what) => ("io", format!("The vault can't be read or written: {what}")),
        };
        let failure = Failure::new(kind, text);
        match e {
            // (the page counts down, see wlWait in api.js)
            Error::WrongPassword { wait_seconds: s } | Error::Wait { seconds: s } => failure.with(json!({ "seconds": s })),
            _ => failure,
        }
    }
}

fn answer(to: To, what: Answer) {
    let mut v = match what {
        Ok(v) => v,
        Err(f) => json!({ "error": { "kind": f.kind, "text": f.text, "more": f.more } }),
    };
    let text = Zeroizing::new(v.to_string());
    wipe(&mut v);
    on_ui(move |_| engine::reply(to, text));
}

fn used() {
    kept().used = Some(Instant::now());
}

fn unlock(asked: &Asked) -> Result<(), Error> {
    vault()?.unlock(&asked.secret("master"))?;
    used();
    changed();
    Ok(())
}

// ---- /passwords and /import

fn state() -> Answer {
    let (p, mut out) = (prefs(), json!({}));
    match vault().and_then(|v| v.status()) {
        Ok(s) => out = json!({ "state": s.state, "protection": s.protection, "device_key": s.device_key }),
        Err(e) => {
            let f = Failure::from(e);
            out["state"] = "error".into();
            out["error_kind"] = f.kind.into();
            out["error_text"] = f.text.into();
        }
    }
    // (with the service there, one from before it was installed is the weaker of the two)
    out["old_vault"] = (out["protection"] == "service" && own_folder().join("vault").exists()).into();
    out["private"] = wl_demo::is_private().into();
    out["offer"] = p.offer.into();
    out["suggest"] = p.suggest.into();
    out["list"] = p.list.into();
    out["never"] = p.never.into();
    out["lock_minutes"] = p.lock_minutes.into();
    out["shortest"] = wl_vault::SHORTEST_MASTER.into();
    out["backup_on"] = backup::is_on().into();
    out["backup_news"] = backup::news().into();
    out["windows"] = cfg!(windows).into();
    Ok(out)
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|u| u.as_str()).map(|u| u.trim().to_owned()).filter(|u| !u.is_empty()).collect()
}

fn page(what: &str, a: Asked) -> Answer {
    if what == "state" {
        return state();
    }
    let ok = || Ok(json!({ "ok": true }));
    if what == "generate" {
        return generate(&a);
    }
    if what == "copy_text" {
        return copy(a.secret("text"));
    }
    if what == "find_key" {
        return found_key(wl_vault::recovery_key_in(a.text("text")), "There is no recovery key in this file.");
    }
    if what == "read_qr" {
        let grey = Zeroizing::new(BASE64.decode(a.text("grey")).unwrap_or_default());
        let size = |name: &str| a.0[name].as_u64().unwrap_or(0) as usize;
        let key = crate::qr::read(size("width"), size("height"), &grey).into_iter().map(Zeroizing::new).find_map(|t| wl_vault::recovery_key_in(&t));
        return found_key(key, "No recovery key was found in this picture. Take it from straight above, in good light, with all of the code in it. Or type the key.");
    }
    if let Some(what) = what.strip_prefix("import_") {
        return import(what, &a);
    }
    if what.starts_with("backup") {
        return backup::page(what, &a);
    }
    if what == "settings" {
        change_prefs(|p| {
            if let Some(on) = a.0["offer"].as_bool() {
                p.offer = on;
            }
            if let Some(on) = a.0["suggest"].as_bool() {
                p.suggest = on;
            }
            if let Some(on) = a.0["list"].as_bool() {
                p.list = on;
            }
            if let Some(m) = a.0["lock_minutes"].as_u64() {
                p.lock_minutes = m.min(24 * 60);
            }
            if let Some(site) = a.0["forget_never"].as_str() {
                p.never.retain(|s| s != site);
            }
        })?;
        changed();
        return ok();
    }
    let v = vault()?;
    let id = a.text("id");
    // (An open login asks for its next code by itself: that is no use of it.)
    if what != "code" {
        used();
    }
    match what {
        "create" => {
            let key = v.create(&a.secret("master"))?;
            changed();
            Ok(json!({ "recovery": key.expose() }))
        }
        "unlock" => unlock(&a).map_err(Failure::from).and_then(|()| ok()),
        "unlock_recovery" => {
            v.unlock_with_recovery(&a.secret("key"), &a.secret("master"))?;
            changed();
            ok()
        }
        "lock" => {
            v.lock()?;
            changed();
            ok()
        }
        "change_master" => v.change_master(&a.secret("old"), &a.secret("new")).map_err(Failure::from).and_then(|()| ok()),
        "new_recovery" => Ok(json!({ "recovery": v.new_recovery_key(&a.secret("master"))?.expose() })),
        "recovery" => Ok(json!(v.recovery()?)),
        "show_recovery" => Ok(json!({ "recovery": v.show_recovery_key(&a.secret("master"))?.expose() })),
        "check_recovery" => Ok(json!({ "right": v.check_recovery_key(&a.secret("key"))? })),
        "qr" => {
            let (size, bits) = crate::qr::squares(a.text("key")).ok_or(Error::RecoveryKeyTypo)?;
            Ok(json!({ "size": size, "bits": bits }))
        }
        "copy_key" => {
            on_ui(move |_| engine::copy(a.secret("key"), COPY_KEY_FOR));
            Ok(json!({ "minutes": COPY_KEY_FOR.as_secs() / 60 }))
        }
        "save_key" => save_key(&a),
        "save_copy" => save_copy(&v, &a),
        "restore" => {
            let file = kept().copy.clone().ok_or_else(no_copy)?;
            v.restore(file, &a.secret("key"), &a.secret("master")).map_err(of_copy)?;
            kept().copy = None;
            changed();
            Ok(json!({ "count": v.recovery()?.logins }))
        }
        "use_backup" => match v.use_backup() {
            Err(Error::NotFound | Error::Damaged) => Err(Failure::new("no_backup", "The one before can't be used either. Restore from an encrypted copy, if you have one.")),
            done => done.map_err(Failure::from).and_then(|()| ok()),
        },
        "list" => Ok(json!({ "logins": v.list(a.text("filter"))? })),
        "show" => Ok(json!({ "password": v.reveal(id, Purpose::Show)?.expose() })),
        "copy" => copy(v.reveal(id, Purpose::Copy)?),
        "details" => {
            let d = v.details(id)?;
            Ok(json!({ "notes": d.notes.expose(), "has_totp": d.totp.is_some(), "code": code(d.totp.as_ref()),
                "history": d.history.iter().map(|h| json!({ "password": h.password.expose(), "until": h.until })).collect::<Vec<_>>() }))
        }
        "code" => Ok(json!({ "code": code(v.details(id)?.totp.as_ref()) })),
        "add" => {
            check_totp(&a)?;
            let login = Login { title: a.text("title").trim().into(), urls: strings(&a.0["urls"]), username: a.text("username").into(), password: a.secret("password"), notes: a.secret("notes"), totp: Some(a.secret("totp")).filter(|t| !t.is_empty()), ..Login::default() };
            let id = v.add(login)?;
            Ok(json!({ "id": id }))
        }
        "update" => {
            check_totp(&a)?;
            let text = |name: &str| a.0[name].as_str().map(str::to_owned);
            let secret = |name: &str| a.0[name].as_str().map(Secret::new);
            let change = Change { title: text("title"), urls: a.0["urls"].as_array().map(|_| strings(&a.0["urls"])), username: text("username"), password: secret("password"), totp: secret("totp"), notes: secret("notes") };
            v.update(id, change)?;
            ok()
        }
        "delete" => v.delete(id).map_err(Failure::from).and_then(|()| ok()),
        "export" => export(&v, &a),
        "move" => move_here(&v, &a),
        _ => Err(Failure::new("refused", "LiteWolf doesn't know this.")),
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn code(secret: Option<&Secret>) -> Value {
    match secret.and_then(|s| crate::otp::code(s.expose(), now())) {
        Some((code, left, period)) => json!({ "text": code, "left": left, "period": period }),
        None => Value::Null,
    }
}

fn check_totp(a: &Asked) -> Result<(), Failure> {
    let t = a.text("totp");
    if t.is_empty() || crate::otp::code(t, now()).is_some() {
        return Ok(());
    }
    Err(Failure::new("totp", "This is not a key for one-time codes. It is the long text a site shows next to the picture to scan, or an address that begins with otpauth://totp."))
}

/// With what was chosen last, as far as nothing else is asked for. `keep`: that is chosen now.
fn generate(a: &Asked) -> Answer {
    let mut p = prefs();
    p.length = a.0["length"].as_u64().unwrap_or(p.length).clamp(8, 64);
    for (name, on) in [("upper", &mut p.upper), ("digits", &mut p.digits), ("symbols", &mut p.symbols)] {
        *on = a.0[name].as_bool().unwrap_or(*on);
    }
    let kinds = Kinds { lower: true, upper: p.upper, digits: p.digits, symbols: p.symbols };
    let password = wl_vault::generate(p.length as usize, kinds)?;
    let out = json!({ "password": password.expose(), "length": p.length, "upper": p.upper, "digits": p.digits, "symbols": p.symbols });
    if a.yes("keep") {
        let _ = change_prefs(|now| (now.length, now.upper, now.digits, now.symbols) = (p.length, p.upper, p.digits, p.symbols)); // (a full disk is no reason to have no password)
    }
    Ok(out)
}

fn copy(text: Secret) -> Answer {
    on_ui(move |_| engine::copy(text, COPY_FOR));
    Ok(json!({ "ok": true, "seconds": COPY_FOR.as_secs() }))
}

/// Writes a file that only you can read, and that other browsers and password managers take.
fn export(v: &Vault, a: &Asked) -> Answer {
    let all = v.export(&a.secret("master"))?;
    let text = csv(&all);
    let file = write_new("litewolf-passwords", "csv", || Ok(text.as_bytes()))?;
    Ok(json!({ "file": file, "count": all.len() }))
}

/// Writes a new file into the downloads that only you can read. It is made before `what` is asked
/// for.
fn write_new<T: AsRef<[u8]>>(name: &str, ending: &str, what: impl FnOnce() -> Result<T, Failure>) -> Result<String, Failure> {
    let folder = engine::downloads();
    let _ = std::fs::create_dir_all(&folder);
    for n in 1..1000 {
        let file = folder.join(if n == 1 { format!("{name}.{ending}") } else { format!("{name}-{n}.{ending}") });
        let mut options = std::fs::OpenOptions::new();
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        match options.write(true).create_new(true).open(&file) {
            Ok(mut f) => {
                let done = what().and_then(|w| std::io::Write::write_all(&mut f, w.as_ref()).and_then(|()| f.sync_all()).map_err(cant_write));
                if let Err(e) = done {
                    let _ = std::fs::remove_file(&file);
                    return Err(e);
                }
                return Ok(file.to_string_lossy().into_owned());
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(cant_write(e)),
        }
    }
    Err(Failure::new("io", "There are too many files of this kind in your downloads folder."))
}

fn cant_write(e: std::io::Error) -> Failure {
    Failure::new("write", format!("The file can't be written into your downloads folder: {e}"))
}

// ---- the recovery kit

fn found_key(key: Option<Secret>, none: &str) -> Answer {
    key.map(|k| json!({ "key": k.expose() })).ok_or_else(|| Failure::new("no_key", none))
}

/// The date as the page says it (it knows where you are), for the names of files.
fn day(a: &Asked) -> &str {
    let d = a.text("day");
    if d.len() == 10 && d.chars().all(|c| c.is_ascii_digit() || c == '-') { d } else { "undated" }
}

fn save_key(a: &Asked) -> Answer {
    let key = wl_vault::recovery_key_in(a.text("key")).ok_or(Error::RecoveryKeyTypo)?;
    let name = format!("litewolf-recovery-key-{}", day(a));
    let file = match a.text("as") {
        // (The card, as the page drew it: what is saved is what was seen.)
        "png" => {
            let card = BASE64.decode(a.text("card")).ok().map(Zeroizing::new).filter(|c| c.starts_with(b"\x89PNG\r\n\x1a\n"));
            write_new(&name, "png", || card.ok_or_else(|| Failure::new("picture", "The picture couldn't be made. Save the key as a text file.")))?
        }
        _ => write_new(&name, "txt", || Ok(Zeroizing::new(key_file(&key, day(a)).into_bytes())))?,
    };
    Ok(json!({ "file": file }))
}

fn key_file(key: &Secret, day: &str) -> String {
    format!("\
LiteWolf recovery key

{}

Saved on {day}. Together with an encrypted copy of your passwords
(a file that ends in .wolfvault), this key brings them back on any computer.

How to use it:
1. Install LiteWolf, open its Passwords page and choose \"Restore from an
   encrypted copy\".
2. Choose your encrypted copy, and then this file (or type the key).
3. Choose a new master password.
If you only forgot the master password: choose \"I forgot it\" on the
Passwords page, and give it this key.

Keep this file away from this computer, and away from the encrypted copy:
whoever has both has all your passwords.
", key.expose()).replace('\n', "\r\n")
}

/// The vault as it is, encrypted.
fn save_copy(v: &Vault, a: &Asked) -> Answer {
    let mut made = false;
    let file = write_new(&format!("litewolf-passwords-{}", day(a)), "wolfvault", || {
        let copy = v.copy()?;
        made = true;
        Ok(copy)
    });
    if file.is_err() && made {
        let _ = v.copy_lost(); // (a full disk: it must not count as the last one)
    }
    Ok(json!({ "file": file? }))
}

fn no_copy() -> Failure {
    Failure::new("no_copy", "Choose the encrypted copy first, a file that ends in .wolfvault. The recovery key alone brings nothing back: your passwords are in the copy.")
}

/// What goes wrong with a copy is not about the vault that is here.
fn of_copy(e: Error) -> Failure {
    match e {
        Error::Damaged | Error::TooLarge => Failure::new("bad_copy", "This is not an encrypted copy from LiteWolf, or it is damaged. It is a file that ends in .wolfvault."),
        Error::Unsupported => Failure::new("bad_copy", "A newer LiteWolf made this copy. Update LiteWolf to open it."),
        Error::WrongRecoveryKey => Failure::new("wrong_key", "This recovery key doesn't open this copy. If you made a new key at some time, a copy from before still needs the key from before."),
        e => e.into(),
    }
}

fn read_copy(file: PathBuf) -> Answer {
    const MOST: u64 = 64 << 20;
    let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let cant = |e: std::io::Error| Failure::new("io", format!("{name} can't be read: {e}"));
    if std::fs::metadata(&file).map_err(cant)?.len() > MOST {
        return Err(of_copy(Error::TooLarge));
    }
    let bytes = std::fs::read(&file).map_err(cant)?;
    if std::str::from_utf8(&bytes).is_ok_and(|t| wl_vault::recovery_key_in(t).is_some()) {
        return Err(Failure::new("no_copy", "This file is your recovery key. It is needed too, but your passwords are in the encrypted copy, a file that ends in .wolfvault."));
    }
    wl_vault::looks_like_copy(&bytes).map_err(of_copy)?;
    kept().copy = Some(bytes);
    Ok(json!({ "file": name }))
}

fn csv(all: &[Login]) -> Zeroizing<String> {
    let mut out = Zeroizing::new(String::from("name,url,username,password,note,totp\r\n"));
    for l in all {
        let urls = l.urls.join(", ");
        let row = [&l.title[..], &urls, &l.username, l.password.expose(), l.notes.expose(), l.totp.as_ref().map_or("", |t| t.expose())];
        for (i, field) in row.into_iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push('"');
            for c in field.chars() {
                if c == '"' {
                    out.push('"');
                }
                out.push(c);
            }
            out.push('"');
        }
        out.push_str("\r\n");
    }
    out
}

/// From the vault that this program kept by itself before the service was there, to the service.
/// The old one is deleted once all that was in it has been found in the new one.
fn move_here(v: &Vault, a: &Asked) -> Answer {
    if v.protection() != Protection::Service || !own_folder().join("vault").exists() {
        return Err(Failure::new("not_found", "There is no older vault to move."));
    }
    let (old_master, new_master) = (a.secret("old"), a.secret("master"));
    let old = Vault::in_process(&own_folder())?;
    old.unlock(&old_master)?;
    let all = old.export(&old_master)?;
    let recovery = match v.status()?.state {
        State::None => Some(v.create(&new_master)?),
        _ => {
            v.unlock(&new_master)?;
            None
        }
    };
    let count = all.len();
    let moved = (|| {
        // What the new one has under the same name with something else in it stays as well.
        v.import(all.clone(), OnConflict::Both)?;
        // (All of them are the same only if nothing is missing.)
        if v.import(all, OnConflict::Both)?.same != count {
            return Err(Failure::new("io", "Not everything arrived in the new vault, so the old one was kept as it is."));
        }
        drop(old);
        std::fs::remove_dir_all(own_folder()).map_err(|e| Failure::from(Error::from(e)))
    })();
    used();
    changed();
    // (The recovery key of a vault that was made just now is never shown again.)
    let recovery = json!({ "moved": count, "recovery": recovery.as_ref().map(|r| r.expose()) });
    match moved {
        Ok(()) => Ok(recovery),
        Err(f) => Err(f.with(recovery)),
    }
}

// ---- import

fn login(l: wl_import::SavedLogin) -> Login {
    let some = |t: &str| Some(Secret::new(t)).filter(|t| !t.is_empty());
    Login {
        title: l.title,
        urls: std::iter::once(l.url).chain(l.more_urls).filter(|u| !u.trim().is_empty()).collect(),
        username: l.username,
        password: Secret::new(&l.password[..]),
        totp: l.totp.as_ref().and_then(|t| some(t)),
        notes: Secret::new(&l.notes[..]),
        created: l.created,
        changed: l.changed,
        history: vec![],
    }
}

fn was_read(p: wl_import::Passwords, file: Option<PathBuf>) -> Answer {
    let out = json!({ "found": p.logins.len(), "unreadable": p.unreadable, "why": p.why, "file": file.as_ref().and_then(|f| f.file_name()).map(|n| n.to_string_lossy()) });
    kept().import = Some(Import { logins: p.logins.into_iter().map(login).collect(), conflicts: vec![], file, read: Instant::now() });
    Ok(out)
}

fn read_file(file: PathBuf) -> Answer {
    const MOST: u64 = 200 << 20;
    let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let cant = |e: std::io::Error| Failure::new("io", format!("{name} can't be read: {e}"));
    if std::fs::metadata(&file).map_err(cant)?.len() > MOST {
        return Err(Failure::new("io", format!("{name} is too big to be a list of passwords.")));
    }
    let bytes = Zeroizing::new(std::fs::read(&file).map_err(cant)?);
    let p = wl_import::passwords_from_file(&bytes, &name).map_err(|e| Failure::new("file", e))?;
    was_read(p, Some(file))
}

fn import(what: &str, a: &Asked) -> Answer {
    use wl_import::NeedsHelp as N;
    if wl_demo::is_private() {
        return Err(Failure::new("private", "Import passwords in a normal window."));
    }
    let gone = || Failure::new("gone", "That took too long, and what was read has been forgotten. Start again.");
    match what {
        "read" => {
            let primary = Some(a.secret("primary")).filter(|p| !p.is_empty());
            match wl_import::passwords(a.text("source"), a.text("profile"), primary.as_ref().map(|p| p.expose())) {
                Ok(p) => was_read(p, None),
                Err(N::PrimaryPassword) => Ok(json!({ "need": "primary" })),
                Err(N::WrongPrimaryPassword) => Ok(json!({ "need": "primary", "wrong": true })),
                Err(N::KeyringLocked) => Ok(json!({ "need": "keyring" })),
                Err(N::ExportFile { how }) => Ok(json!({ "need": "file", "how": how })),
                Err(N::Nothing) => Ok(json!({ "found": 0, "unreadable": 0, "why": [] })),
                Err(N::Other(e)) => Err(Failure::new("read", e)),
            }
        }
        "copy" => {
            let logins = {
                let k = kept();
                wl_vault::open_copy(k.copy.as_ref().ok_or_else(no_copy)?, &a.secret("key")).map_err(of_copy)?
            };
            let n = logins.len();
            let mut k = kept();
            k.copy = None;
            k.import = Some(Import { logins, conflicts: vec![], file: None, read: Instant::now() });
            Ok(json!({ "found": n, "unreadable": 0, "why": [] }))
        }
        "store" => {
            used();
            let logins = kept().import.as_ref().ok_or_else(gone)?.logins.clone();
            let done = vault()?.import(logins, OnConflict::Keep)?;
            let some: Vec<Value> = done.conflicts.iter().take(50).map(|c| json!({ "title": c.title, "username": c.username })).collect();
            let out = json!({ "added": done.added, "same": done.same, "differ": done.conflicts.len(), "some": some });
            let mut k = kept();
            let i = k.import.as_mut().ok_or_else(gone)?;
            i.logins = done.conflicts.iter().map(|c| i.logins[c.index].clone()).collect();
            i.conflicts = done.conflicts;
            i.read = Instant::now();
            Ok(out)
        }
        // For those that are there with another password.
        "differ" => {
            used();
            let v = vault()?;
            let (logins, conflicts) = {
                let k = kept();
                let i = k.import.as_ref().ok_or_else(gone)?;
                (i.logins.clone(), i.conflicts.clone())
            };
            let n = conflicts.len();
            match a.text("how") {
                "both" => drop(v.import(logins, OnConflict::Both)?),
                "replace" => drop(v.import(logins, OnConflict::Replace)?),
                _ => return Err(Failure::new("refused", "LiteWolf doesn't know this.")),
            }
            if let Some(i) = &mut kept().import {
                (i.logins, i.conflicts) = (vec![], vec![]);
            }
            Ok(json!({ "done": n }))
        }
        "delete_file" => {
            let file = kept().import.as_ref().and_then(|i| i.file.clone()).ok_or_else(gone)?;
            std::fs::remove_file(&file).map_err(Error::from)?;
            kept().import = None;
            Ok(json!({ "ok": true }))
        }
        "forget" => {
            let mut k = kept();
            (k.import, k.copy) = (None, None);
            Ok(json!({ "ok": true }))
        }
        _ => Err(Failure::new("refused", "LiteWolf doesn't know this.")),
    }
}

// ---- the toolbar's panel

/// "https://a.test:81" of "https://a.test:81/b?c". Empty if it has none.
fn origin_of(address: &str) -> String {
    match url::Url::parse(address).map(|u| u.origin()) {
        Ok(o @ url::Origin::Tuple(..)) if address.starts_with("http") => o.ascii_serialization(),
        _ => String::new(),
    }
}

fn host_of(origin: &str) -> String {
    url::Url::parse(origin).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_default()
}

/// A site's name as it is shown, with its port.
fn named(origin: &str) -> String {
    let port = url::Url::parse(origin).ok().and_then(|u| u.port()).map(|p| format!(":{p}")).unwrap_or_default();
    wl_vault::show_host(&host_of(origin)).text + &port
}

/// Is what is sent to this site offered to be saved?
fn is_offered(origin: &str) -> bool {
    let p = prefs();
    !wl_demo::is_private() && p.offer && !p.never.contains(&host_of(origin))
}

/// A site that passwords are filled into: an encrypted one, or one on this computer.
fn is_safe(origin: &str) -> bool {
    origin.starts_with("https://") || wl_vault::same_site(origin, "http://localhost") || origin.starts_with("http://127.0.0.1:")
}

fn close_suggestion(tab: u64) {
    if let Some(f) = kept().fresh.get_mut(&tab) {
        f.closed = true;
    }
}

fn toolbar(what: &str, a: Asked, tab: u64, origin: String) -> Answer {
    let (prefs_suggest, keeps) = (prefs().suggest, is_offered(&origin));
    match what {
        "panel" => panel(&origin),
        "offer" => offer(tab),
        "offer_save" => save(tab, &a),
        "offer_never" => {
            let o = kept().offers.remove(&tab);
            if let Some(o) = o {
                let host = host_of(&o.origin);
                change_prefs(|p| {
                    if !p.never.contains(&host) {
                        p.never.push(host);
                    }
                })?;
            }
            Ok(json!({ "ok": true }))
        }
        "suggest" => Ok(match kept().fresh.get(&tab).filter(|f| !f.closed && f.origin == origin) {
            Some(f) if prefs_suggest => json!({ "site": named(&origin), "change": f.change, "keeps": keeps }),
            _ => json!({ "none": true }),
        }),
        "suggest_close" => {
            close_suggestion(tab);
            Ok(json!({ "ok": true }))
        }
        "field" => field(tab, &origin),
        // `page`: not on this page any more. Else until the cursor comes back.
        "field_close" => {
            let mut k = kept();
            if !a.yes("page") {
                k.fields.remove(&tab);
            } else if let Some(f) = k.fields.get_mut(&tab) {
                f.closed = true;
            }
            Ok(json!({ "ok": true }))
        }
        // Are there logins for this site that no list tells of?
        "hint" => {
            let v = kept().vault.clone();
            let there = v.filter(|_| !prefs().list && !origin.is_empty()).is_some_and(|v| v.status().is_ok_and(|s| s.state == State::Unlocked) && v.for_site(&origin).is_ok_and(|l| !l.is_empty()));
            Ok(json!({ "there": there }))
        }
        _ => {
            kept().offers.remove(&tab);
            Ok(json!({ "ok": true }))
        }
    }
}

/// The window in which the list of logins can be seen, and whether one of them is marked.
static LISTED: Mutex<Option<(u64, bool)>> = Mutex::new(None);

/// Linux: a key that was pressed while a page has the keyboard. Is it for the list? Then the page
/// doesn't get it. (On Windows login.js takes it, and a page that listens first may see it.)
#[cfg(target_os = "linux")]
pub fn takes_key(win: u64, key: &'static str) -> bool {
    {
        let mut listed = hold(&LISTED);
        let Some((_, marked)) = listed.as_mut().filter(|l| l.0 == win) else { return false };
        let was_marked = std::mem::replace(marked, matches!(key, "up" | "down"));
        if key.is_empty() || key == "enter" && !was_marked || !kept().fields.values().any(|f| !f.closed) {
            return false;
        }
    }
    on_ui(move |wins| {
        let Some(w) = wins.iter().find(|w| w.id == win) else { return };
        if let (true, Some(f)) = (key == "esc", kept().fields.get_mut(&w.state.active)) {
            f.closed = true;
        }
        let _ = w.chrome.evaluate_script(&format!("window.__wlKey&&window.__wlKey({})", json!(key)));
    });
    true
}

/// The logins for the field that has the cursor. (To look at them is no use of the vault: a page can
/// put the cursor there as often as it likes.)
fn field(tab: u64, origin: &str) -> Answer {
    let none = || Ok(json!({ "none": true }));
    let there = kept().fields.get(&tab).filter(|f| !f.closed && f.origin == origin).map(|f| (f.pass, f.typed.to_lowercase()));
    let Some((pass, typed)) = there.filter(|_| prefs().list) else { return none() };
    let v = vault()?;
    match v.status()?.state {
        State::Locked => return if typed.is_empty() { Ok(json!({ "locked": true })) } else { none() },
        State::Unlocked => {}
        _ => return none(),
    }
    let logins: Vec<_> = v.for_site(origin)?.into_iter().filter(|l| l.login.username.to_lowercase().starts_with(&typed) && (pass || !l.login.username.is_empty())).collect();
    if logins.is_empty() { none() } else { Ok(json!({ "typed": typed, "logins": logins })) }
}

fn panel(origin: &str) -> Answer {
    let mut out = state()?;
    out["keeps"] = is_offered(origin).into();
    let shown = wl_vault::show_host(&host_of(origin));
    out["site"] = named(origin).into();
    if shown.suspicious {
        out["warning"] = format!("The address of this site has letters in it that look like others. In plain letters it is {}.", shown.ascii).into();
    }
    if out["state"] != "unlocked" || origin.is_empty() {
        return Ok(out);
    }
    used();
    let v = vault()?;
    match v.for_site(origin) {
        Ok(logins) => {
            if logins.is_empty() {
                let all = v.list("")?;
                if let Some(like) = wl_vault::looks_like(&host_of(origin), all.iter().flat_map(|l| l.urls.iter().map(|u| &u[..]))) {
                    out["warning"] = format!("Careful: you have a login for {like}, and this is another site ({}) with a name that looks like it.", named(origin)).into();
                }
            }
            out["logins"] = json!(logins);
        }
        Err(e @ (Error::NotSecure | Error::WrongSite)) => out["cant"] = Failure::from(e).text.into(),
        Err(e) => return Err(e.into()),
    }
    Ok(out)
}

// ---- filling

const LOGIN_JS: fn() -> String = || wl_demo::packed!("login.js").text();

/// Steps: what does the page have, and where does its form go? Then the vault, which checks the
/// site again by itself. Then the page, which has to be the very same one still.
fn fill(wins: &mut [Win], win: u64, a: Asked, to: To) {
    let Some(w) = wins.iter().find(|w| w.id == win) else { return };
    let tab = w.state.active;
    let (Some(e), origin) = (w.tabs.get(&tab), origin_of(&engine::shown(w, tab))) else { return };
    if origin.is_empty() {
        return answer(to, Err(Error::WrongSite.into()));
    }
    let mark = wl_demo::random_name();
    let js = format!("{};JSON.stringify(wlLogin.look({}))", LOGIN_JS(), json!(mark));
    engine::in_page(e, &js, move |said| {
        let look: Value = said.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        std::thread::spawn(move || {
            if let Err(f) = filled(&a, win, tab, origin, mark, look, to) {
                answer(to, Err(f));
            }
        });
    });
}

fn filled(a: &Asked, win: u64, tab: u64, origin: String, mark: String, look: Value, to: To) -> Result<(), Failure> {
    let moved = || Failure::new("moved", "The page changed in the meantime, so nothing was filled in.");
    let new = a.text("c") == "fill_new";
    if look["origin"] != origin[..] {
        return Err(moved());
    }
    let any = |name: &str| look[name].as_bool().unwrap_or(false);
    if !any("pass") && (new || !any("user")) && look["fresh"].as_u64().unwrap_or(0) == 0 {
        return Err(Failure::new("none", if new { "There is no field for a password on this page that can be seen." } else { "There is no login field on this page that can be seen. Open the page where you log in, or copy the password." }));
    }
    // (A yes is for the name that was shown, and not for what the page has made of it since.)
    let other_host_ok = a.text("other_host") == named(&origin);
    let targets = strings(&look["targets"]);
    let here = |o: &str| url::Url::parse(o).is_ok_and(|u| u.host_str().is_some_and(|h| h == "localhost" || h.ends_with(".localhost") || h == "127.0.0.1" || h == "[::1]"));
    for t in &targets {
        if !t.starts_with("https://") && !(t.starts_with("http://") && here(t) && here(&origin)) {
            return Err(Failure::new("target_http", format!("This form would send your password without encryption ({t}), so LiteWolf doesn't fill it in.")));
        }
        if !wl_vault::same_site(t, &origin) && a.text("other_target") != named(t) {
            return Err(Failure::new("ask_target", format!("This form sends what is in it to another site: {}.", named(t))).with(json!({ "target": named(t) })));
        }
    }
    let (kind, user, password) = if new {
        ("new", String::new(), a.secret("password"))
    } else {
        let (v, id) = (vault()?, a.text("id"));
        used();
        let all = v.for_site(&origin)?;
        let l = all.iter().find(|l| l.login.id == id).ok_or(Error::WrongSite)?;
        if l.fits == Match::OtherHost && !other_host_ok {
            let saved = l.login.urls.iter().map(|u| named(&origin_of(u))).find(|h| !h.is_empty()).unwrap_or_else(|| l.login.title.clone());
            return Err(Failure::from(Error::AskFirst).with(json!({ "saved": saved, "here": named(&origin) })));
        }
        ("login", l.login.username.clone(), v.reveal(id, Purpose::Fill { origin: origin.clone(), other_host_ok })?)
    };
    wait_for_a_test();
    let made = new.then(|| Offer { origin: origin.clone(), user: look["name"].as_str().unwrap_or("").trim().to_owned(), password: password.clone(), sent: Instant::now(), ready: false, made: true });
    on_ui(move |wins| {
        let w = wins.iter().find(|w| w.id == win && w.state.active == tab);
        // (so that it isn't even sent to another page's process)
        let Some(e) = w.filter(|w| origin_of(&engine::shown(w, tab)) == origin).and_then(|w| w.tabs.get(&tab)) else { return answer(to, Err(moved())) };
        let js = Zeroizing::new(format!("typeof wlLogin==='object'&&typeof wlLogin.fill==='function'?wlLogin.fill({},{},{},{},{},{}):'moved'", json!(mark), json!(origin), json!(targets), json!(kind), json!(user), json!(password.expose())));
        engine::in_page(e, &js, move |said| {
            // (From now on nobody knows it but the page: see to it that it isn't lost.)
            if let Some(made) = made.filter(|_| said.as_deref() == Some("done")) {
                let offered = is_offered(&made.origin) && is_safe(&made.origin);
                close_suggestion(tab);
                if offered {
                    kept().offers.insert(tab, made);
                }
                changed();
            }
            if matches!(said.as_deref(), Some("done" | "name")) && kept().fields.remove(&tab).is_some() {
                changed();
            }
            answer(to, match said.as_deref() {
                Some("done") => Ok(json!({ "ok": true })),
                Some("name") => Ok(json!({ "ok": true, "name_only": true })),
                Some("none") => Err(Failure::new("none", "The login field is gone, so nothing was filled in.")),
                _ => Err(moved()),
            });
        });
        let _ = e.webview.focus();
    });
    Ok(())
}

/// FOR TESTS ONLY: WOLFLITE_TEST_FILL_WAIT=MS, for a page that goes elsewhere just then.
fn wait_for_a_test() {
    if let Some(ms) = std::env::var("WOLFLITE_TEST_FILL_WAIT").ok().and_then(|s| s.parse().ok()).filter(|_| crate::is_test_copy() || crate::port::is_tested()) {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

// ---- the offer to save

/// What watches a page that has just come up: for a login that is sent (not in a private window,
/// or where you don't want to be asked), and for a field that wants a new password. `send`: the
/// function that hands it over.
pub fn watcher(page: &str, send: &str) -> Option<String> {
    if !page.starts_with("http") || crate::own_page(page).is_some() {
        return None;
    }
    let origin = origin_of(page);
    let mut js = String::new();
    let p = prefs();
    if (p.suggest || p.list) && is_safe(&origin) {
        js += &format!("wlLogin.fields({send},{},{});", p.list, p.suggest);
    }
    if is_offered(&origin) {
        js += &format!("wlLogin.watch({send});");
    }
    (!js.is_empty()).then(|| format!("{};if(!globalThis.wlWatches){{globalThis.wlWatches=true;{js}}}", LOGIN_JS()))
}

/// A tab shows another page.
pub fn page_is(tab: u64, url: &str) {
    let (origin, mut k) = (origin_of(url), kept());
    let at = k.at.entry(tab).or_default();
    if at[0] != origin {
        *at = [origin, std::mem::take(&mut at[0])];
        k.fresh.remove(&tab);
        k.fields.remove(&tab);
    }
}

pub fn tab_closed(tab: u64) {
    let mut k = kept();
    k.offers.remove(&tab);
    k.names.remove(&tab);
    k.fresh.remove(&tab);
    k.fields.remove(&tab);
    k.at.remove(&tab);
}

/// login.js says so, by a way that the page's own scripts don't have.
pub fn said(tab: u64, mut text: String) {
    let v: Option<Value> = Some(&text).filter(|t| t.len() < 20_000).and_then(|t| serde_json::from_str(t).ok());
    text.zeroize();
    let Some(v) = v.map(Asked) else { return };
    let origin = v.text("origin").to_owned();
    let (offered, suggests, prefs_list) = (is_offered(&origin), prefs().suggest && is_safe(&origin), prefs().list);
    let mut k = kept();
    // (What was sent may be heard of only when the next page is there.)
    if !k.at.get(&tab).is_some_and(|at| !origin.is_empty() && at.contains(&origin)) {
        return;
    }
    match v.text("w") {
        // Another page is there, which may have taken the place of one of the same site.
        "new" => {
            if k.fresh.remove(&tab).is_some() | k.fields.remove(&tab).is_some() {
                drop(k);
                changed();
            }
        }
        // The cursor is in a field of a login, or something was typed there.
        "field" if prefs_list && is_safe(&origin) => {
            let f = k.fields.entry(tab).or_default();
            if f.closed && f.origin == origin {
                return;
            }
            *f = Field { origin, pass: v.yes("pass"), typed: v.text("typed").to_owned(), closed: false, at: Spot::of(&v.0) };
            drop(k);
            changed();
        }
        "off" => {
            if k.fields.get(&tab).is_some_and(|f| !f.closed) {
                k.fields.remove(&tab);
                drop(k);
                changed();
            }
        }
        // The page scrolled, or was laid out anew.
        what @ ("field_at" | "fresh_at") => {
            let at = Spot::of(&v.0);
            let name = if what == "field_at" { "field" } else { "fresh" };
            match name {
                "field" => k.fields.get_mut(&tab).filter(|f| !f.closed).map(|f| f.at = at),
                _ => k.fresh.get_mut(&tab).filter(|f| !f.closed).map(|f| f.at = at),
            };
            tell_toolbar(tab, move |w| format!("window.__wlAt&&window.__wlAt({},{})", json!(name), at.shown(w.page_area())));
        }
        "key" => {
            let key = v.text("key").to_owned();
            if let (true, Some(f)) = (key == "esc", k.fields.get_mut(&tab)) {
                f.closed = true;
            }
            drop(k);
            tell_toolbar(tab, move |_| format!("window.__wlKey&&window.__wlKey({})", json!(key)));
        }
        // The field went away.
        "left" => {
            if k.fresh.get(&tab).is_some_and(|f| !f.closed) {
                k.fresh.remove(&tab);
                drop(k);
                changed();
            }
        }
        "fresh" if suggests => {
            if k.fresh.get(&tab).is_some_and(|f| f.origin == origin) {
                return; // (it is shown, or was closed on this page)
            }
            k.fresh.insert(tab, Fresh { origin, change: v.yes("change"), closed: false, at: Spot::of(&v.0) });
            drop(k);
            changed();
        }
        "esc" => {
            drop(k);
            close_suggestion(tab);
            changed();
        }
        _ if !offered => {}
        "name" => {
            k.names.insert(tab, (origin, v.text("user").into(), Instant::now()));
        }
        "tried" if is_safe(&origin) => {
            let mut user = v.text("user").to_owned();
            if user.is_empty() {
                user = k.names.get(&tab).filter(|n| n.2.elapsed() < NAME_FOR && wl_vault::same_site(&n.0, &origin)).map(|n| n.1.clone()).unwrap_or_default();
            }
            let password = v.secret("password");
            let made = k.offers.get(&tab).filter(|o| o.made && o.password == password && wl_vault::same_site(&o.origin, &origin));
            if let Some(o) = made.filter(|_| user.is_empty()) {
                user = o.user.clone();
            }
            let made = made.is_some();
            k.offers.insert(tab, Offer { origin, user, password, sent: Instant::now(), ready: false, made });
        }
        // The page moved on. If there is a field for a password still, or again, it didn't work.
        // (After signing up, many sites ask you to log in: for one that was made up, only a field
        // for a new one counts.)
        w @ ("gone" | "here") => {
            let Some(o) = k.offers.get_mut(&tab).filter(|o| !o.ready && (w == "gone" || !v.yes(if o.made { "fresh" } else { "pass" }))) else { return };
            (o.ready, o.sent) = (true, if o.made { Instant::now() } else { o.sent });
            drop(k);
            changed();
        }
        _ => {}
    }
}

/// The login in the vault that this one would change.
fn same_login(v: &Vault, o: &Offer) -> Result<Option<wl_vault::Summary>, Error> {
    let mut all: Vec<_> = v.for_site(&o.origin)?.into_iter().filter(|l| l.fits == Match::Same).map(|l| l.login).collect();
    if o.user.is_empty() && all.len() == 1 {
        return Ok(all.pop());
    }
    Ok(all.into_iter().find(|l| l.username == o.user))
}

fn with_offer<T>(tab: u64, f: impl FnOnce(&Offer) -> T) -> Option<T> {
    kept().offers.get(&tab).filter(|o| o.ready && !o.is_over()).map(f)
}

fn offer(tab: u64) -> Answer {
    let none = || Ok(json!({ "none": true }));
    let Some((origin, user, password, minutes)) = with_offer(tab, |o| (o.origin.clone(), o.user.clone(), o.password.clone(), o.lasts().as_secs() / 60)) else { return none() };
    let state = vault()?.status()?.state;
    let mut kind = "save";
    if state == State::Unlocked {
        let v = vault()?;
        let o = Offer { origin: origin.clone(), user: user.clone(), password, sent: Instant::now(), ready: true, made: false };
        if let Some(l) = same_login(&v, &o)? {
            if v.reveal(&l.id, Purpose::Fill { origin: origin.clone(), other_host_ok: false })? == o.password {
                kept().offers.remove(&tab); // (it is there already)
                return none();
            }
            kind = "update";
        }
    }
    Ok(json!({ "kind": kind, "site": named(&origin), "user": user, "state": state, "minutes": minutes }))
}

fn save(tab: u64, a: &Asked) -> Answer {
    let gone = || Failure::new("gone", "That was too long ago. Log in once more to be asked again.");
    if !a.text("master").is_empty() {
        with_offer(tab, |_| ()).ok_or_else(gone)?;
        unlock(a)?;
    }
    let v = vault()?;
    used();
    let mut o = with_offer(tab, |o| Offer { origin: o.origin.clone(), user: o.user.clone(), password: o.password.clone(), sent: o.sent, ready: true, made: o.made }).ok_or_else(gone)?;
    if let Some(user) = a.0["user"].as_str() {
        o.user = user.trim().to_owned();
    }
    let there = same_login(&v, &o)?;
    match &there {
        Some(l) => v.update(&l.id, Change { password: Some(o.password.clone()), ..Change::default() })?,
        None => drop(v.add(Login { title: named(&o.origin), urls: vec![o.origin.clone()], username: o.user.clone(), password: o.password.clone(), ..Login::default() })?),
    }
    kept().offers.remove(&tab);
    Ok(json!({ "ok": true, "updated": there.is_some() }))
}

/// A system LiteWolf has no such parts for yet.
#[cfg(not(any(windows, target_os = "linux")))]
mod none {
    use super::*;
    pub fn shown(_: &Win, _: u64) -> String {
        String::new()
    }
    pub fn in_page(_: &crate::TabEntry, _: &str, done: impl FnOnce(Option<String>) + 'static) {
        done(None)
    }
    pub fn reply(_: To, _: Zeroizing<String>) {}
    pub fn copy(_: Secret, _: Duration) {}
    pub fn choose_file(_: &Win, _: Choose, done: impl FnOnce(Option<PathBuf>) + Send + 'static) {
        done(None)
    }
    pub fn downloads() -> PathBuf {
        std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join("Downloads")
    }
    pub fn lock_with_the_screen() {}
    pub fn screen_is_locked() -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_these_pages_may_ask_and_only_for_their_own() {
        assert_eq!(asker(true, Some("/chrome")), Some(Asker::Toolbar));
        assert_eq!((asker(false, Some("/passwords")), asker(false, Some("/import"))), (Some(Asker::Page), Some(Asker::Import)));
        for (toolbar, path) in [(false, Some("/chrome")), (false, None), (true, None), (true, Some("/passwords")), (false, Some("/settings")), (false, Some("/start")), (false, Some("/passwords/"))] {
            assert_eq!(asker(toolbar, path), None, "{path:?}");
        }
        for (who, what, may) in [
            (Asker::Toolbar, "fill", true), (Asker::Page, "fill", false), (Asker::Toolbar, "show", false), (Asker::Toolbar, "export", false), (Asker::Page, "export", true),
            (Asker::Import, "show", false), (Asker::Import, "import_store", true), (Asker::Page, "import_store", false), (Asker::Import, "list", false), (Asker::Toolbar, "offer_save", true), (Asker::Import, "copy", false), (Asker::Toolbar, "suggest", true), (Asker::Toolbar, "field", true), (Asker::Page, "field", false), (Asker::Import, "hint", false), (Asker::Page, "suggest", false),
            (Asker::Page, "show_recovery", true), (Asker::Page, "restore_file", true), (Asker::Import, "import_copy_file", true), (Asker::Import, "find_key", true), (Asker::Import, "show_recovery", false), (Asker::Import, "save_copy", false), (Asker::Toolbar, "show_recovery", false), (Asker::Toolbar, "read_qr", false), (Asker::Page, "import_copy", false), (Asker::Page, "backup_now", true), (Asker::Import, "backup_folder", false), (Asker::Toolbar, "backup", false),
        ] {
            assert_eq!(may_ask(who, what), may, "{who:?} {what}");
        }
    }

    #[test]
    fn what_is_exported_can_be_imported() {
        let all = [
            Login { title: "A, \"b\"".into(), urls: vec!["https://a.test/x".into(), "https://b.test".into()], username: "ann".into(), password: Secret::new("quote \" comma ,\nline"), notes: Secret::new("two\nlines"), totp: Some(Secret::new("GEZDGNBVGY3TQOJQ")), ..Login::default() },
            Login { title: "C".into(), username: "".into(), password: Secret::new("=1+1"), ..Login::default() },
        ];
        let back: Vec<Login> = wl_import::passwords_from_file(csv(&all).as_bytes(), "x.csv").unwrap().logins.into_iter().map(login).collect();
        assert_eq!(back, all);
    }

    #[test]
    fn the_key_is_found_in_the_file_it_was_saved_in() {
        // (made up; the end of it finds typing mistakes)
        let key = Secret::new("0000-0000-0000-0000-0000-0000-0000-0000-0000-0000-0000-0000-0008-AC6G");
        let text = key_file(&key, "2027-01-01");
        assert!(text.contains(key.expose()) && text.lines().all(|l| l.len() < 80), "{text}");
        assert_eq!(wl_vault::recovery_key_in(&text), Some(key));
    }

    #[test]
    fn addresses() {
        for (address, origin, name) in [("https://a.test:443/b", "https://a.test", "a.test"), ("http://localhost:81/", "http://localhost:81", "localhost:81"), ("https://xn--mnchen-3ya.de/", "https://xn--mnchen-3ya.de", "münchen.de")] {
            assert_eq!((&*origin_of(address), &*named(&origin_of(address))), (origin, name));
        }
        for no in ["", "about:blank", "wolf://localhost/start", "data:text/html,x", "file:///x", "blob:https://a.test/1"] {
            assert_eq!(origin_of(no), "", "{no}");
        }
    }

    #[test]
    fn an_offer_needs_a_login_that_was_sent_and_a_page_that_moved_on() {
        let say = |tab: u64, what: Value| said(tab, what.to_string());
        let ready = |tab: u64| with_offer(tab, |o| (o.user.clone(), o.password.expose().to_owned()));
        kept().prefs = Some(Prefs { never: vec!["never.test".into()], ..Prefs::default() });
        page_is(901, "https://a.test/login");
        say(901, json!({ "w": "name", "origin": "https://a.test", "user": "ann" }));
        say(901, json!({ "w": "tried", "origin": "https://a.test", "user": "", "password": "made up" }));
        assert_eq!(ready(901), None, "the page is still there");
        say(901, json!({ "w": "here", "origin": "https://a.test", "pass": true }));
        assert_eq!(ready(901), None, "it asks again");
        say(901, json!({ "w": "here", "origin": "https://a.test", "pass": false }));
        assert_eq!(ready(901), Some(("ann".into(), "made up".into())));
        // Not from a page that isn't there, an unencrypted one, or one you don't want it for.
        for (at, from) in [("https://a.test", "https://b.test"), ("http://c.test", "http://c.test"), ("https://never.test", "https://never.test"), ("about:blank", "")] {
            page_is(902, at);
            say(902, json!({ "w": "tried", "origin": from, "user": "x", "password": "y" }));
            say(902, json!({ "w": "gone", "origin": from }));
            assert_eq!(ready(902), None, "{from} in {at}");
        }
        tab_closed(901);
        assert_eq!(ready(901), None);

        // One that was made up is offered though the next page asks for it, and lasts longer.
        page_is(903, "https://a.test/join");
        let made = |sent| Offer { origin: "https://a.test".into(), user: "gus".into(), password: Secret::new("made up"), sent, ready: false, made: true };
        kept().offers.insert(903, made(Instant::now()));
        say(903, json!({ "w": "tried", "origin": "https://a.test", "user": "", "password": "made up" }));
        say(903, json!({ "w": "here", "origin": "https://a.test", "pass": true, "fresh": true }));
        assert_eq!(ready(903), None, "the form is there again");
        say(903, json!({ "w": "here", "origin": "https://a.test", "pass": true, "fresh": false }));
        assert_eq!(ready(903), Some(("gus".into(), "made up".into())));

        // A field for a new password: suggested once on each page.
        let suggested = |tab: u64| toolbar("suggest", Asked(json!({})), tab, "https://a.test".into()).unwrap()["none"].is_null();
        let fresh = json!({ "w": "fresh", "origin": "https://a.test" });
        assert!(!suggested(903));
        say(903, fresh.clone());
        assert!(suggested(903));
        say(903, json!({ "w": "esc", "origin": "https://a.test" }));
        say(903, fresh.clone());
        assert!(!suggested(903), "it was closed");
        say(903, json!({ "w": "new", "origin": "https://a.test" }));
        say(903, fresh);
        assert!(suggested(903), "another page");
        page_is(903, "https://b.test/");
        assert!(!suggested(903));
    }

    #[test]
    fn a_list_is_at_the_field_of_the_page_that_is_there() {
        let say = |what: Value| said(905, what.to_string());
        let there = || kept().fields.get(&905).filter(|f| !f.closed).map(|f| (f.typed.clone(), f.at.y));
        let field = |from: &str, typed: &str| json!({ "w": "field", "origin": from, "typed": typed, "at": { "y": 7.5, "full": 100 } });
        page_is(905, "https://a.test/login");
        say(field("https://b.test", ""));
        assert_eq!(there(), None, "another site");
        say(field("https://a.test", "an"));
        assert_eq!(there(), Some(("an".into(), 7.5)));
        say(json!({ "w": "field_at", "origin": "https://a.test", "at": { "y": 9 } }));
        assert_eq!(there(), Some(("an".into(), 9.0)));
        say(json!({ "w": "off", "origin": "https://a.test" }));
        assert_eq!(there(), None);
        say(field("https://a.test", ""));
        say(json!({ "w": "key", "key": "esc", "origin": "https://a.test" }));
        say(field("https://a.test", ""));
        assert_eq!(there(), None, "closed for this page");
        say(json!({ "w": "new", "origin": "https://a.test" }));
        say(field("https://a.test", ""));
        assert!(there().is_some(), "another page");
        page_is(905, "http://c.test/");
        say(field("http://c.test", ""));
        assert_eq!(there(), None, "not encrypted");
    }

    #[test]
    fn where_a_field_is_for_the_toolbar() {
        // (the right half of a window, with a page at 200 %: 300 px are 600)
        let at = Spot { x: 10.0, y: 20.0, w: 100.0, h: 15.0, full: 300.0, out: false }.shown([604.0, 84.0, 1204.0, 800.0]);
        assert_eq!([&at["x"], &at["y"], &at["w"], &at["h"]], [624.0, 124.0, 200.0, 30.0]);
        assert_eq!(at["area"]["left"], 604.0);
        assert!(Spot::default().shown([0.0, 84.0, 800.0, 600.0]).is_null());
    }
}
