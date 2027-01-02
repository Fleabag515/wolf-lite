//! Backup sync: an encrypted copy in a folder that the user chose, in the place of the last one.
//!
//! `litewolf-backup.wolfvault` is the newest one, and `litewolf-backup-previous.wolfvault` the one
//! before. What is there may be all that is left of somebody's passwords, so:
//! - a file is never written over in place, and nothing is put away before its successor is on
//!   the disk as a whole;
//! - only an earlier state of this vault is put away. If the file is of another vault (or of
//!   another computer that went on from the same copy, or broken), it stays, and this vault takes
//!   `litewolf-backup-2.wolfvault` and so on;
//! - an empty vault is not backed up, and a backup with more than twice as many logins is kept as
//!   the one before until the user says otherwise.

use crate::disk::private;
use crate::format::LARGEST;
use crate::protocol::{Answer, Request};
use crate::types::{Compared, Copy, Error, Recovery};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// Who answers: the vault, unlocked.
type Ask<'a> = &'a mut dyn FnMut(Request) -> Result<Answer, Error>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    pub file: PathBuf,
    /// To be given to the next one. `Some(true)`: the one before has many more logins and is
    /// kept. `Some(false)`: it needn't be. `None`: nobody knows.
    pub hold: Option<bool>,
    /// The usual name is taken by the backup of another vault.
    pub other: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// The folder isn't there.
    NoFolder,
    /// There are no logins.
    Empty,
    /// The vault can't be asked.
    Vault(Error),
    Full,
    ReadOnly,
    /// Something else with the folder or a file in it.
    Disk(String),
}

impl From<Error> for Trouble {
    fn from(e: Error) -> Self {
        Trouble::Vault(e)
    }
}

impl From<io::Error> for Trouble {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Trouble::Full,
            io::ErrorKind::ReadOnlyFilesystem | io::ErrorKind::PermissionDenied => Trouble::ReadOnly,
            _ => Trouble::Disk(e.to_string()),
        }
    }
}

/// A file that is there.
struct There {
    bytes: Vec<u8>,
    is: Compared,
}

/// One pair of names, and what has them.
struct Place {
    number: u32,
    newest: PathBuf,
    previous: PathBuf,
    now: Option<There>,
    before: Option<Compared>,
}

fn name(number: u32, more: &str) -> String {
    let number = if number == 1 { String::new() } else { format!("-{number}") };
    format!("litewolf-backup{number}{more}.wolfvault")
}

/// `None`: there is nothing. What is no file, or too large for a vault, is no backup of ours.
fn read(at: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::metadata(at) {
        Ok(m) if !m.is_file() => return Ok(Some(vec![])),
        Ok(_) => {}
        // (A link that leads nowhere is something, too.)
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(fs::symlink_metadata(at).is_ok().then(Vec::new)),
        Err(e) => return Err(e),
    }
    let mut bytes = Vec::new();
    File::open(at)?.take(LARGEST as u64 + 1).read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

fn look(ask: Ask, at: &Path) -> Result<Option<There>, Trouble> {
    let Some(bytes) = read(at)? else { return Ok(None) };
    if bytes.is_empty() || bytes.len() > LARGEST {
        return Ok(Some(There { bytes, is: Compared::default() }));
    }
    match ask(Request::Compare { copy: Copy(bytes.clone()) })? {
        Answer::Compared(is) => Ok(Some(There { bytes, is })),
        _ => Err(Error::Protocol.into()),
    }
}

/// The names that are this vault's in the folder, or else the first that nobody has.
fn place(ask: Ask, folder: &Path) -> Result<Place, Trouble> {
    let (mut free, mut contained) = (None, None);
    for number in 1..=20 {
        let (newest, previous) = (folder.join(name(number, "")), folder.join(name(number, "-previous")));
        let (now, before) = (look(ask, &newest)?, look(ask, &previous)?.map(|t| t.is));
        if before.is_some_and(|b| !b.same_vault) {
            continue;
        }
        // (Without the newest one, the one before is the best there is.)
        let best = now.as_ref().map(|n| n.is).or(before);
        let it = Place { number, newest, previous, now, before };
        match best {
            None => free = free.or(Some(it)),
            Some(b) if b.earlier => return Ok(it),
            Some(b) if b.same_vault && b.contained => contained = contained.or(Some(it)),
            Some(_) => {}
        }
    }
    contained.or(free).ok_or_else(|| Trouble::Disk("there are too many backups of other vaults in it".into()))
}

/// A file that isn't there any more when this is dropped.
struct Half(PathBuf);
impl Drop for Half {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

impl Half {
    fn new(of: &Path) -> io::Result<(Self, File)> {
        let at = of.with_extension("wolfvault.tmp");
        let _ = fs::remove_file(&at); // (left by one that was interrupted)
        let file = private(&mut OpenOptions::new()).create_new(true).open(&at)?;
        Ok((Half(at), file))
    }

    /// As a whole on the disk, or an error.
    fn fill(&self, mut file: File, bytes: &[u8]) -> io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        match read(&self.0)? {
            Some(there) if there == bytes => Ok(()),
            _ => Err(io::Error::other("what was written is not what can be read there")),
        }
    }

    fn becomes(self, at: &Path) -> io::Result<()> {
        fs::rename(&self.0, at) // (there is nothing left to remove then)
    }
}

/// The renames too are on the disk after this. (Windows has no such thing for a folder.)
fn sync(folder: &Path) {
    #[cfg(unix)]
    if let Ok(folder) = File::open(folder) {
        let _ = folder.sync_all();
    }
    #[cfg(not(unix))]
    let _ = folder;
}

/// `by_hand`: the user asked for it just now.
pub fn save(ask: Ask, folder: &Path, hold: Option<bool>, by_hand: bool) -> Result<Saved, Trouble> {
    if !folder.is_dir() {
        return Err(Trouble::NoFolder); // (never made: it may be a stick that isn't plugged in)
    }
    let Answer::Recovery(Recovery { key_checked, logins, .. }) = ask(Request::Recovery)? else { return Err(Error::Protocol.into()) };
    if logins == 0 {
        return Err(Trouble::Empty);
    }
    let Place { number, newest, previous, now, before } = place(ask, folder)?;
    let is = now.as_ref().map(|n| n.is);

    let many = |n: usize| n > 2 * logins;
    let fell = is.is_some_and(|n| many(n.logins));
    let hold_before = !by_hand && before.is_some_and(|b| hold.unwrap_or(many(b.logins)));
    // The one before opens with the key that the user has, and nobody has shown the new one yet.
    let unproven = key_checked.is_none() && is.is_some_and(|n| n.same_key) && before.is_some_and(|b| !b.same_key);
    // What opens only with the old key goes once the user has the new one.
    let old_key = |c: Option<Compared>| key_checked.is_some() && c.is_some_and(|c| !c.same_key);
    let put_away = match (is, before) {
        (None, _) => false,
        (Some(n), _) if n.up_to_date && n.same_key => false,
        (Some(_), _) if unproven => false,
        (Some(n), Some(b)) if hold_before => fell && n.logins >= b.logins,
        (is, _) => fell || !old_key(is),
    };
    let held = fell || hold_before;
    let saved = Saved {
        file: newest.clone(),
        hold: if held { Some(true) } else if by_hand { Some(false) } else { hold },
        other: number > 1,
    };

    if by_hand || !is.is_some_and(|n| n.up_to_date && n.same_key) {
        // (Made first: whether anything can be written there shows before the vault is asked.)
        let (half, file) = Half::new(&newest)?;
        let Answer::Copy(Copy(copy)) = ask(Request::Copy)? else { return Err(Error::Protocol.into()) };
        let done = (|| {
            half.fill(file, &copy)?;
            if let (true, Some(now)) = (put_away, &now) {
                let (half, file) = Half::new(&previous)?;
                half.fill(file, &now.bytes)?;
                half.becomes(&previous)?;
            }
            // (Another computer's may have come into a cloud folder in the meantime.)
            if read(&newest)? != now.as_ref().map(|n| n.bytes.clone()) {
                return Err(io::Error::other("another program changed the backup just then"));
            }
            half.becomes(&newest)
        })();
        if let Err(e) = done {
            let _ = ask(Request::CopyLost);
            return Err(e.into());
        }
        sync(folder);
    }
    if !held && !put_away && old_key(before) {
        let _ = fs::remove_file(&previous);
    }
    Ok(saved)
}
