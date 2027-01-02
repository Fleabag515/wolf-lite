//! Backup sync: when an encrypted copy goes to the folder that the user chose, and what the
//! passwords page says about it. How it is written, and what it never takes the place of, is in
//! wl-vault (backup.rs). Only the main program does this, and only while the vault is unlocked.

use super::*;
use std::path::Path;
use std::sync::Condvar;
use wl_vault::{Recovery, Trouble};

/// Changes are gathered for this long.
const GATHER: Duration = Duration::from_secs(60);
/// Looked at again after this: one that failed, or that is due by the day.
const AGAIN: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Every {
    #[default]
    Change,
    Day,
    Week,
    Month,
    Off,
}

impl Every {
    fn seconds(self) -> Option<u64> {
        const DAY: u64 = 86400;
        match self {
            Every::Change => Some(0),
            Every::Day => Some(DAY),
            Every::Week => Some(7 * DAY),
            Every::Month => Some(30 * DAY),
            Every::Off => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Folder {
    path: PathBuf,
    /// See [`wl_vault::Saved`].
    #[serde(default)]
    hold: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Last {
    when: u64,
    file: PathBuf,
    /// Into the second folder.
    second: bool,
    other: bool,
    /// What the vault was then: see [`Recovery`].
    state: String,
    key_state: String,
}

/// In passwords.json.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct Sync {
    every: Every,
    /// The second one is for when the first isn't there.
    folders: Vec<Folder>,
    last: Option<Last>,
    /// What was wrong with the folders the last time, and since when nothing could be saved.
    wrong: Vec<String>,
    failed_since: Option<u64>,
}

#[derive(Debug, PartialEq)]
enum Due {
    No,
    Yes,
    /// The last one went to the second folder, and the first may be there again.
    First,
}

impl Sync {
    fn changed(&self, r: &Recovery) -> bool {
        self.last.as_ref().is_none_or(|l| l.state != r.state || l.key_state != r.key_state)
    }

    fn due(&self, r: &Recovery, now: u64, is_there: impl Fn(&Path) -> bool) -> Due {
        let (Some(every), Some(first)) = (self.every.seconds(), self.folders.first()) else { return Due::No };
        let Some(last) = &self.last else { return Due::Yes };
        // (A new recovery key doesn't wait, and a clock that was set back is no reason to.)
        if last.key_state != r.key_state || last.state != r.state && (now < last.when || now - last.when >= every) {
            return Due::Yes;
        }
        if last.second && is_there(&first.path) { Due::First } else { Due::No }
    }
}

fn say(t: &Trouble) -> String {
    match t {
        Trouble::NoFolder => "the folder isn\u{2019}t there".into(),
        Trouble::Full => "the disk is full".into(),
        Trouble::ReadOnly => "nothing may be written there".into(),
        Trouble::Disk(why) => why.clone(),
        Trouble::Empty => "the vault has no logins".into(),
        Trouble::Vault(e) => Failure::from(e.clone()).text,
    }
}

/// One at a time.
static SAVING: Mutex<()> = Mutex::new(());
/// Something may be new to the page.
static NEWS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn change(f: impl FnOnce(&mut Sync)) -> Result<(), Error> {
    NEWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    change_prefs(|p| f(&mut p.backup))
}

pub(super) fn news() -> u64 {
    NEWS.load(std::sync::atomic::Ordering::Relaxed)
}

pub(super) fn is_on() -> bool {
    let b = prefs().backup;
    !b.folders.is_empty() && b.every != Every::Off
}

/// Saves one into the first folder that takes it. What is wrong with the folders is for the page
/// ([`status`]); what is wrong with the vault is the answer.
fn save(v: &Vault, by_hand: bool, only_first: bool) -> Result<(), Trouble> {
    let b = prefs().backup;
    let r = v.recovery()?;
    let mut wrong = vec![];
    for (i, folder) in b.folders.iter().enumerate().take(if only_first { 1 } else { 2 }) {
        match v.back_up(&folder.path, folder.hold, by_hand) {
            Ok(saved) => {
                let last = Last { when: now(), file: saved.file, second: i == 1, other: saved.other, state: r.state, key_state: r.key_state };
                change(|b| {
                    // (Another folder may have been chosen in the meantime.)
                    if let Some(f) = b.folders.iter_mut().find(|f| f.path == folder.path) {
                        f.hold = saved.hold;
                        (b.last, b.wrong, b.failed_since) = (Some(last), wrong, None);
                    }
                })?;
                return Ok(());
            }
            Err(t @ (Trouble::Empty | Trouble::Vault(_))) => return Err(t),
            Err(t) => wrong.push(say(&t)),
        }
    }
    if !only_first && !b.folders.is_empty() && (b.wrong != wrong || b.failed_since.is_none()) {
        change(|b| {
            b.wrong = wrong;
            b.failed_since.get_or_insert(now());
        })?;
    }
    Ok(())
}

/// Saves one if it is time. Is there a reason to look again later?
fn look() -> bool {
    let b = prefs().backup;
    if b.folders.is_empty() || b.every == Every::Off {
        return false;
    }
    let _one = hold(&SAVING);
    let Ok(v) = vault() else { return true };
    let Ok(r) = v.recovery() else { return false }; // (locked: looked at after the next unlock)
    match prefs().backup.due(&r, now(), Path::is_dir) {
        Due::No => {}
        due => {
            if let Err(Trouble::Vault(e)) = save(&v, false, due == Due::First) {
                if e != Error::Locked {
                    let _ = change(|b| {
                        b.wrong = vec![say(&Trouble::Vault(e))];
                        b.failed_since.get_or_insert(now());
                    });
                }
            }
        }
    }
    true
}

static NEXT: Mutex<Option<Instant>> = Mutex::new(None);
static WAKE: Condvar = Condvar::new();

fn in_a_while(wait: Duration) {
    let at = Instant::now() + wait;
    let mut next = hold(&NEXT);
    *next = Some(next.map_or(at, |n| n.min(at)));
    WAKE.notify_one();
}

/// This was done with the vault. (Called after all that may change it, or unlock it.)
pub(super) fn done(what: &str) {
    if wl_demo::is_private() {
        return;
    }
    let wait = match what {
        "unlock" | "unlock_recovery" | "restore" | "new_recovery" | "check_recovery" => Duration::ZERO,
        "add" | "update" | "delete" | "import_store" | "import_differ" | "move" | "change_master" | "offer_save" => gather(),
        _ => return,
    };
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| drop(std::thread::spawn(keep_saving)));
    in_a_while(wait);
}

/// FOR TESTS ONLY: WOLFLITE_TEST_BACKUP_WAIT=MS, instead of the minute and the ten.
fn for_a_test() -> Option<Duration> {
    std::env::var("WOLFLITE_TEST_BACKUP_WAIT").ok()?.parse().ok().filter(|_| crate::port::is_tested()).map(Duration::from_millis)
}

fn gather() -> Duration {
    for_a_test().unwrap_or(GATHER)
}

fn keep_saving() {
    loop {
        let mut next = hold(&NEXT);
        loop {
            let wait = next.map(|n| n.saturating_duration_since(Instant::now()));
            next = match wait {
                Some(Duration::ZERO) => break,
                Some(t) => WAKE.wait_timeout(next, t).unwrap_or_else(|e| e.into_inner()).0,
                None => WAKE.wait(next).unwrap_or_else(|e| e.into_inner()),
            };
        }
        *next = None;
        drop(next);
        if look() {
            in_a_while(for_a_test().unwrap_or(AGAIN));
        }
    }
}

// ---- for the page

/// A folder was chosen.
pub(super) fn choose(second: bool, folder: PathBuf) -> Answer {
    if folder.to_str().is_none() {
        return Err(Failure::new("folder", "The name of this folder has letters in it that LiteWolf can\u{2019}t keep. Choose another one."));
    }
    if !folder.is_dir() {
        return Err(Failure::new("folder", "This folder isn\u{2019}t there."));
    }
    let (b, at) = (prefs().backup, usize::from(second && !prefs().backup.folders.is_empty()));
    if b.folders.iter().enumerate().any(|(i, f)| i != at && f.path == folder) {
        return Err(Failure::new("folder", "This is the other folder already. Choose one on another disk."));
    }
    if b.folders.get(at).is_some_and(|f| f.path == folder) {
        return status();
    }
    change(|b| {
        if b.folders.is_empty() {
            b.every = Every::Change;
        }
        b.folders.truncate(2);
        let it = Folder { path: folder, hold: None };
        match b.folders.get_mut(at) {
            Some(f) => *f = it,
            None => b.folders.push(it),
        }
        if at == 0 {
            (b.last, b.failed_since) = (None, None);
            b.wrong.clear();
        }
    })?;
    if at == 0 {
        let _one = hold(&SAVING);
        let _ = save(&*vault()?, false, false); // (what is wrong is in the status)
    }
    in_a_while(for_a_test().unwrap_or(AGAIN));
    done("add");
    status()
}

pub(super) fn page(what: &str, a: &Asked) -> Answer {
    if wl_demo::is_private() {
        return Err(Failure::new("private", "Do this in a normal window."));
    }
    match what {
        "backup" => {}
        "backup_now" => {
            let _one = hold(&SAVING);
            match save(&*vault()?, true, false) {
                Ok(()) => {}
                Err(Trouble::Empty) => return Err(Failure::new("empty", "There are no logins in your vault. A backup that is there already stays as it is.")),
                Err(Trouble::Vault(e)) => return Err(e.into()),
                Err(t) => return Err(Failure::new("write", say(&t))),
            }
        }
        "backup_every" => {
            let every = serde_json::from_value(a.0["every"].clone()).map_err(|_| Failure::new("refused", "LiteWolf doesn't know this."))?;
            change(|b| b.every = every)?;
            done("unlock");
        }
        "backup_remove" => {
            let second = a.yes("second");
            change(|b| {
                let at = usize::from(second);
                if at < b.folders.len() {
                    b.folders.remove(at);
                }
                // (The second one takes the place of the first, and what is in it is known.)
                match b.last.take_if(|l| l.second || !second) {
                    Some(l) if l.second && !second => b.last = Some(Last { second: false, ..l }),
                    _ => {}
                }
                (b.wrong, b.failed_since) = (vec![], None);
            })?;
            done("unlock");
        }
        _ => return Err(Failure::new("refused", "LiteWolf doesn't know this.")),
    }
    status()
}

fn status() -> Answer {
    let b = prefs().backup;
    let r = vault()?.recovery()?;
    let hold = b.last.as_ref().and_then(|l| b.folders.get(usize::from(l.second))).and_then(|f| f.hold) == Some(true);
    Ok(json!({
        "folders": b.folders.iter().map(|f| f.path.to_string_lossy()).collect::<Vec<_>>(),
        "every": b.every, "wrong": b.wrong, "failed_since": b.failed_since, "changed": b.changed(&r), "empty": r.logins == 0, "held": hold,
        "last": b.last.as_ref().map(|l| json!({ "when": l.when, "file": l.file.to_string_lossy(), "second": l.second, "other": l.other })),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn when_one_is_due() {
        let r = |state: &str, key: &str| Recovery { state: state.into(), key_state: key.into(), ..Recovery::default() };
        let last = |second| Last { when: 1000, file: "/a/f".into(), second, other: false, state: "s1".into(), key_state: "k1".into() };
        let folder = |p: &str| Folder { path: p.into(), hold: None };
        let sync = |every, last| Sync { every, folders: vec![folder("/a"), folder("/b")], last, ..Sync::default() };
        let (yes, no) = (|_: &Path| true, |_: &Path| false);
        assert_eq!(Sync::default().due(&r("s1", "k1"), 1000, yes), Due::No, "no folder");
        assert_eq!(sync(Every::Change, None).due(&r("s1", "k1"), 1000, yes), Due::Yes);
        assert_eq!(sync(Every::Off, None).due(&r("s1", "k1"), 1000, yes), Due::No);
        for (every, wait) in [(Every::Change, 0), (Every::Day, 86400), (Every::Week, 7 * 86400), (Every::Month, 30 * 86400)] {
            let s = sync(every, Some(last(false)));
            assert_eq!(s.due(&r("s1", "k1"), 1000 + 9 * wait, yes), Due::No, "nothing changed");
            assert_eq!(s.due(&r("s2", "k1"), 1000 + wait, yes), Due::Yes);
            assert!(wait == 0 || s.due(&r("s2", "k1"), 999 + wait, yes) == Due::No);
            assert_eq!(s.due(&r("s2", "k1"), 900, yes), Due::Yes, "the clock was set back");
            assert_eq!(s.due(&r("s2", "k2"), 1001, yes), Due::Yes, "a new recovery key");
            let s = sync(every, Some(last(true)));
            assert_eq!((s.due(&r("s1", "k1"), 1001, yes), s.due(&r("s1", "k1"), 1001, no)), (Due::First, Due::No));
        }
        let s = sync(Every::Month, Some(last(true)));
        assert_eq!(serde_json::from_value::<Sync>(json!(s)).unwrap(), s);
    }
}
