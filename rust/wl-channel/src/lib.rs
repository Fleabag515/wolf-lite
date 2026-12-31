//! How WolfLite's processes on one computer talk to each other, without a network port: a Unix
//! socket on Linux, a named pipe on Windows, open to this user only.
//!
//! Which WolfLite is meant follows from its data folder ([`Which`]). The one that runs holds a
//! lock on a file in that folder; the system lets go of it when the process ends, however it
//! ends. So a socket that a crash left behind is known to be stale, and is replaced.
//!
//! A connection carries one line of JSON each way, and `v` is the version of that:
//!
//! ```text
//! {"v":1,"cmd":"open","url":"https://a.test/","private":false}
//! {"v":1,"ok":true,"answer":{"wolflite":"0.4.1"}}      or {"v":1,"ok":false,"error":"..."}
//! ```
//!
//! [`Command`] is all that can be asked. This is not a way to WolfLite's own API: what is on
//! your computer (history, settings, ...) can't be read or changed through it.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(unix)]
#[path = "unix.rs"]
mod os;
#[cfg(windows)]
#[path = "windows.rs"]
mod os;

const VERSION: u64 = 1;
/// The longest line, either way. (It once was 64 KiB: a WolfLite of then says no to more.)
const LONGEST: usize = 1024 * 1024;
/// What is said to a longer one.
const TOO_LONG: &str = "too long";
/// More at once are turned away.
const AT_ONCE: usize = 16;
/// How long somebody who connects may take to say what they want, and to hear the answer.
const TO_ASK: Duration = Duration::from_secs(5);
/// A WolfLite that runs may be starting or closing: it gets this long to be reached and to answer.
const TO_ANSWER: Duration = Duration::from_secs(10);
/// Another program that has the lock's file open for itself alone lets go of it soon.
const TO_LET_GO: Duration = Duration::from_secs(2);
/// ... and if it ends just then, its lock comes free a moment after its connections are gone.
const TO_END: Duration = Duration::from_secs(1);

/// All that one WolfLite can ask another.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "kebab-case")]
pub enum Command {
    /// Who are you?
    Ping,
    /// WolfLite was started once more: open this address, or a window.
    Open {
        #[serde(default)]
        url: Option<String>,
        #[serde(default)]
        private: bool,
    },
    /// A private window has a bookmark to keep or change.
    Bookmark(Bookmark),
    /// To a private window: the one that takes its place is there.
    CloseReplaced,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bookmark {
    pub change: Change,
    #[serde(default)]
    pub id: Option<u64>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    /// The folder, 0 is the bar.
    #[serde(default, rename = "in")]
    pub folder: Option<u64>,
    /// It goes in front of this one, 0 is last.
    #[serde(default)]
    pub before: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Change {
    Add,
    Folder,
    Edit,
    Move,
    Remove,
}

/// What a channel is called. (Not a path: where that name is looked for is not up to who says it.)
#[derive(Debug, Clone, PartialEq)]
pub struct Name(String);
impl Name {
    pub fn parse(s: &str) -> Option<Name> {
        let ok = s.starts_with("wolflite-") && s.len() <= 48 && s.bytes().all(|b| b.is_ascii_digit() || b.is_ascii_lowercase() || b == b'-');
        ok.then(|| Name(s.to_string()))
    }
    /// One for a private window: it is a process of its own, with the same data folder.
    pub fn of_a_private_window(&self) -> io::Result<Name> {
        let mut r = [0; 8];
        getrandom::getrandom(&mut r).map_err(|e| io::Error::other(e.to_string()))?;
        Ok(Name(format!("{}-{}", self.0, hex(&r))))
    }
}
impl std::fmt::Display for Name {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// The WolfLite of a data folder, whether it runs or not. A copy that was asked to use one
/// certain port (`port`) is another one, also with the same data folder.
pub struct Which {
    pub name: Name,
    lock: PathBuf,
}
impl Which {
    pub fn new(data: &Path, port: Option<u16>) -> Which {
        use sha2::Digest;
        let there = std::fs::canonicalize(data).unwrap_or_else(|_| data.to_path_buf());
        let mut h = sha2::Sha256::new();
        h.update(there.as_os_str().as_encoded_bytes());
        h.update([0]);
        h.update(port.map(|p| p.to_string()).unwrap_or_default());
        let file = port.map_or("running.lock".to_string(), |p| format!("running-{p}.lock"));
        Which { name: Name(format!("wolflite-{}", &hex(&h.finalize())[..16])), lock: there.join(file) }
    }
    /// `None` while another process has it.
    fn lock(&self) -> io::Result<Option<Lock>> {
        // (The file stays: deleting it would let two have a lock, on two files of that name.)
        let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&self.lock);
        // (A lock doesn't need more than reading. WolfLite may once have been started with `sudo`,
        // and then the file is root's.)
        let f = f.or_else(|e| if e.kind() == io::ErrorKind::PermissionDenied { std::fs::File::open(&self.lock).map_err(|_| e) } else { Err(e) })?;
        match f.try_lock() {
            Ok(()) => Ok(Some(Lock { _file: f })),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(e)) => Err(e),
        }
    }
    /// Has it ended? (Where files can't be locked: does nobody listen any more?)
    pub fn has_ended(&self) -> bool {
        self.lock().map_or_else(|_| !self.is_there(), |lock| lock.is_some())
    }
    /// Asks the one that runs, if one does.
    pub fn ask(&self, wanted: &Command, patience: Duration) -> Result<Value, Failed> {
        ask_at(&self.name, Some(&self.place()), wanted, patience)
    }
    fn is_there(&self) -> bool {
        os::connect(&self.name, Some(&self.place())).is_ok()
    }

    /// For one that runs already without the lock ([`Held::has_lock`]): the lock, if it can be had
    /// now, and a channel if it has none yet.
    pub fn be_first(&self, has_channel: bool) -> Option<(Held, Option<String>)> {
        let lock = self.lock().ok()??;
        if has_channel {
            return Some((Held { listener: None, lock: Some(lock) }, None));
        }
        Some(self.with_lock(lock))
    }

    /// Starting WolfLite: be the one that runs, or have the one that does so do this.
    pub fn enter(&self, wanted: &Command) -> Entered {
        self.enter_within(wanted, TO_ANSWER)
    }
    /// The lock is tried for longer than anything is asked, so one that ends without having
    /// answered is always noticed, and this one runs in its place.
    ///
    /// Not every file system has locks. Without one, somebody who listens is the sign that one
    /// runs, and this one runs only if there is nobody, twice in a row.
    fn enter_within(&self, wanted: &Command, patience: Duration) -> Entered {
        let since = Instant::now();
        let until = since + patience;
        let mut why = Failed::NotTold(io::ErrorKind::TimedOut.into());
        let mut nobody = false;
        loop {
            match self.lock() {
                Ok(Some(lock)) => {
                    let (held, missing) = self.with_lock(lock);
                    return Entered::First(held, missing);
                }
                Ok(None) => {}
                // Windows: 32 is that another program has it open and shares it with nobody. That
                // passes, and then this one gets the lock and the channel together (`be_first`).
                Err(e) if cfg!(windows) && e.raw_os_error() == Some(32) => {
                    if since.elapsed() >= TO_LET_GO {
                        return self.run(None, None, Some(format!("is one running already? {}: {e}", self.lock.display())));
                    }
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
                Err(_) if self.is_there() => nobody = false,
                Err(_) if !nobody => nobody = true,
                Err(e) => {
                    let no_lock = format!("{}: {e}", self.lock.display());
                    match os::Listener::open(&self.name, false) {
                        Ok(l) => return self.run(None, Some(Listener(l)), Some(format!("no lock, only a channel: {no_lock}"))),
                        // Another start was faster: that one is asked.
                        Err(e) if e.kind() == io::ErrorKind::AddrInUse => nobody = false,
                        Err(e) => return self.run(None, None, Some(format!("no lock and no channel, so a second WolfLite would not be noticed: {no_lock}; {e}"))),
                    }
                }
            }
            let left = until.saturating_duration_since(Instant::now());
            if !left.is_zero() {
                match ask_at(&self.name, Some(&self.place()), wanted, left) {
                    Ok(v) => return Entered::Done(v),
                    Err(Failed::TooLong) => return Entered::TooLong,
                    Err(e @ Failed::Refused(_)) => return Entered::Unreachable(e.to_string()),
                    // It is about to listen, or about to end, or hangs.
                    Err(e) => why = e,
                }
            } else if until.elapsed() >= TO_END {
                return Entered::Unreachable(why.to_string());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    fn with_lock(&self, lock: Lock) -> (Held, Option<String>) {
        let l = Listener::open(&self.name);
        let missing = l.as_ref().err().map(|e| format!("no channel for other windows: {e}"));
        self.held(Some(lock), l.ok(), missing)
    }
    fn run(&self, lock: Option<Lock>, listener: Option<Listener>, missing: Option<String>) -> Entered {
        let (held, missing) = self.held(lock, listener, missing);
        Entered::First(held, missing)
    }
    fn held(&self, lock: Option<Lock>, listener: Option<Listener>, missing: Option<String>) -> (Held, Option<String>) {
        if let Some(l) = &listener {
            l.0.write_down(&self.place());
        }
        (Held { listener, lock }, missing)
    }
    /// Where the one that runs writes down where it listens (see unix.rs), next to its lock.
    fn place(&self) -> PathBuf {
        self.lock.with_extension("socket")
    }
}

/// No other WolfLite starts for this data folder while it is held.
struct Lock {
    _file: std::fs::File,
}

/// What the WolfLite that runs has. It is let go of in the order of the fields, and that has to
/// be this one: with the lock gone first, the next WolfLite could be listening already when the
/// socket is removed. It would lose its own, and nobody could reach it.
pub struct Held {
    listener: Option<Listener>,
    lock: Option<Lock>,
}
impl Held {
    pub fn has_lock(&self) -> bool {
        self.lock.is_some()
    }
    /// This WolfLite runs from here on. The system lets go of the lock when the process has ended.
    pub fn until_the_end(self) -> Option<Listener> {
        std::mem::forget(self.lock);
        self.listener
    }
}

pub enum Entered {
    /// This is the one that runs. Who asks it something gets the answer once it serves. If it
    /// could not have the lock or the channel, that is said here.
    First(Held, Option<String>),
    /// The one that runs has done it, and says this.
    Done(Value),
    /// One runs (it has the lock, or listens) and can't be talked to.
    Unreachable(String),
    /// One runs and answers, but does not take an address of that length.
    TooLong,
}

#[derive(Debug)]
pub enum Failed {
    /// Nobody is there, or they went away without doing it.
    NotTold(io::Error),
    /// It was told, and did not say that it is done.
    NoAnswer(io::Error),
    /// For the one that was asked (an older version takes less), or for any.
    TooLong,
    Refused(String),
}
impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Failed::NotTold(e) => write!(f, "can't reach it: {e}"),
            Failed::NoAnswer(e) => write!(f, "no answer: {e}"),
            Failed::TooLong => write!(f, "refused: {TOO_LONG}"),
            Failed::Refused(why) => write!(f, "refused: {why}"),
        }
    }
}

/// Asks the WolfLite that listens there.
pub fn ask(name: &Name, wanted: &Command, patience: Duration) -> Result<Value, Failed> {
    ask_at(name, None, wanted, patience)
}
/// `place`: the file in which it may have written down where it listens.
fn ask_at(name: &Name, place: Option<&Path>, wanted: &Command, patience: Duration) -> Result<Value, Failed> {
    let until = Instant::now() + patience;
    let mut line = serde_json::to_value(wanted).map_err(|e| Failed::Refused(e.to_string()))?;
    line["v"] = VERSION.into();
    let line = format!("{line}\n");
    if line.len() > LONGEST {
        return Err(Failed::TooLong);
    }
    let mut s = os::connect(name, place).map_err(Failed::NotTold)?;
    // One that has heard enough before the end closes its side, but has said why.
    let written = s.write(line.as_bytes(), patience);
    let said = match read_line(&mut s, until.saturating_duration_since(Instant::now())) {
        Ok(said) => said,
        Err(e) if written.is_err() => return Err(Failed::NotTold(written.err().unwrap_or(e))),
        Err(e) if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::InvalidData) => return Err(Failed::NoAnswer(e)),
        Err(e) => return Err(Failed::NotTold(e)),
    };
    let mut said: Value = serde_json::from_slice(&said).map_err(|e| Failed::NoAnswer(e.into()))?;
    match said["ok"].as_bool() {
        Some(true) => Ok(said["answer"].take()),
        _ if said["error"] == TOO_LONG => Err(Failed::TooLong),
        _ => Err(Failed::Refused(said["error"].as_str().unwrap_or("?").to_string())),
    }
}

/// `TimedOut`, `InvalidData` (too long) or `UnexpectedEof`, or what the system says.
fn read_line(s: &mut os::Stream, patience: Duration) -> io::Result<Vec<u8>> {
    let until = Instant::now() + patience;
    let (mut line, mut part) = (Vec::new(), [0; 4096]);
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let n = s.read(&mut part, left)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let end = part[..n].iter().position(|b| *b == b'\n');
        line.extend_from_slice(&part[..end.unwrap_or(n)]);
        if line.len() >= LONGEST {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if end.is_some() {
            return Ok(line);
        }
    }
}

fn understand(line: &[u8]) -> Result<Command, String> {
    let v: Value = serde_json::from_slice(line).map_err(|_| "not JSON")?;
    if v["v"].as_u64() != Some(VERSION) {
        return Err(format!("this WolfLite speaks version {VERSION}"));
    }
    // (without repeating what was sent)
    serde_json::from_value(v).map_err(|_| "no such command".into())
}

/// The name is taken; [`Self::serve`] answers.
pub struct Listener(os::Listener);
impl Listener {
    /// The name of a [`Which`] is only for who has its lock.
    pub fn open(name: &Name) -> io::Result<Listener> {
        os::Listener::open(name, true).map(Listener)
    }

    /// Has `does` answer each command, on a thread of its own.
    pub fn serve(self, does: impl Fn(Command) -> Result<Value, String> + Send + Sync + 'static) -> Serving {
        let (over, mut listener) = (Arc::new(AtomicBool::new(false)), self.0);
        let serving = Serving { over: Arc::clone(&over), closer: listener.closer() };
        let (does, busy) = (Arc::new(does), Arc::new(AtomicUsize::new(0)));
        std::thread::spawn(move || {
            while !over.load(Ordering::SeqCst) {
                let Ok(mut s) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                };
                let turn = Turn(Arc::clone(&busy));
                if busy.fetch_add(1, Ordering::SeqCst) >= AT_ONCE || over.load(Ordering::SeqCst) {
                    continue;
                }
                let (does, over) = (Arc::clone(&does), Arc::clone(&over));
                std::thread::spawn(move || {
                    let _turn = turn;
                    let _ = talk(&mut s, &*does, &over);
                });
            }
        });
        serving
    }
}

struct Turn(Arc<AtomicUsize>);
impl Drop for Turn {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn talk(s: &mut os::Stream, does: &dyn Fn(Command) -> Result<Value, String>, over: &AtomicBool) -> io::Result<()> {
    let done = match read_line(s, TO_ASK) {
        Ok(line) => match understand(&line) {
            // Who has given up on us does it in another way.
            Ok(_) if over.load(Ordering::SeqCst) || s.is_gone() => return Ok(()),
            Ok(command) => does(command),
            Err(why) => Err(why),
        },
        Err(e) if e.kind() == io::ErrorKind::InvalidData => Err(TOO_LONG.into()),
        Err(e) => return Err(e),
    };
    let said = match done {
        Ok(answer) => serde_json::json!({ "v": VERSION, "ok": true, "answer": answer }),
        Err(why) => serde_json::json!({ "v": VERSION, "ok": false, "error": why }),
    };
    s.write(format!("{said}\n").as_bytes(), TO_ASK)?;
    s.until_heard(TO_ASK);
    Ok(())
}

pub struct Serving {
    over: Arc<AtomicBool>,
    closer: os::Closer,
}
impl Serving {
    /// WolfLite is closing. Who asks something from now on hears nothing, and tries again.
    pub fn stop(&self) {
        if !self.over.swap(true, Ordering::SeqCst) {
            self.closer.close();
        }
    }
}
impl Drop for Serving {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests;
