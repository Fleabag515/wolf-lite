//! What can be done with a vault. The service has one [`Session`] for each connection, and a
//! LiteWolf without the service has one of its own.

use crate::crypto::{self, Kdf, Key};
use crate::disk::{now, Folder, Locked};
use crate::format::{self, Entry, Header, Inside, Sealed};
use crate::protocol::{Answer, Request};
use crate::site::{self, Site};
use crate::types::*;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The shortest master password.
pub const SHORTEST_MASTER: usize = 8;
/// So many old passwords are kept of a login.
const HISTORY: usize = 5;
/// So many passwords may be read in a minute.
const PER_MINUTE: usize = 30;

/// When passwords were read lately. All connections of a user share one.
#[derive(Default)]
pub struct Reveals(Mutex<VecDeque<Instant>>);

impl Reveals {
    fn one_more(&self) -> Result<(), Error> {
        const MINUTE: Duration = Duration::from_secs(60);
        let mut times = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        while times.front().is_some_and(|t| now.duration_since(*t) >= MINUTE) {
            times.pop_front();
        }
        if let (true, Some(first)) = (times.len() >= PER_MINUTE, times.front()) {
            let left = MINUTE.saturating_sub(now.duration_since(*first));
            return Err(Error::TooMany { seconds: left.as_secs() + 1 });
        }
        times.push_back(now);
        Ok(())
    }
}

/// The secrets of this computer, the one for new vaults first. More than one if the newest at
/// some time couldn't be read, and another was made.
pub struct Device {
    pub kept: DeviceKey,
    pub secrets: Vec<Key>,
}

pub struct Session {
    folder: Folder,
    device: Arc<Device>,
    protection: Protection,
    reveals: Arc<Reveals>,
    kdf: Kdf,
    /// The vault key. There while unlocked; nothing else is kept between two requests.
    key: Option<Key>,
    /// The inside of the file is broken, which only shows when it is unlocked.
    damaged: bool,
    /// It went back to the backup, which shows in the file once it is unlocked.
    went_back: bool,
    /// What the last copy had put in the place of: when the one before was made, and the changes
    /// since.
    before_copy: (Option<u64>, u64),
}

impl Session {
    pub fn new(folder: PathBuf, device: Arc<Device>, protection: Protection, reveals: Arc<Reveals>) -> Self {
        let folder = Folder::new(folder);
        Self { folder, device, protection, reveals, kdf: Kdf::STANDARD, key: None, damaged: false, went_back: false, before_copy: (None, 0) }
    }

    pub fn unlocked(&self) -> bool {
        self.key.is_some()
    }

    /// There is no vault, or a damaged one.
    pub fn may_restore(&self) -> bool {
        self.damaged || matches!(self.folder.read(), Ok(None) | Err(Error::Damaged))
    }

    pub fn answer(&mut self, request: Request) -> Result<Answer, Error> {
        use Request as R;
        Ok(match request {
            R::Status => Answer::Status(self.status()?),
            R::Create { master } => Answer::RecoveryKey(self.create(&master)?),
            R::Unlock { master } => {
                self.key = None;
                self.damaged = false;
                self.key = Some(self.check_master(&master)?);
                self.look_inside()?
            }
            R::UnlockWithRecovery { key, new_master } => self.unlock_with_recovery(&key, &new_master)?,
            R::Lock => {
                self.key = None;
                Answer::Done
            }
            R::ChangeMaster { old, new } => self.change_master(&old, &new)?,
            R::NewRecoveryKey { master } => self.new_recovery_key(&master)?,
            R::UseBackup => self.use_backup()?,
            R::List { filter } => Answer::List(self.list(&filter)?),
            R::ForSite { origin } => Answer::ForSite(self.for_site(&origin)?),
            R::Reveal { id, purpose } => Answer::Secret(self.reveal(&id, purpose)?),
            R::Details { id } => self.details(&id)?,
            R::Add { login } => Answer::Id(self.edit(|inside| {
                let entry = entry(login)?;
                let id = entry.id.clone();
                inside.logins.push(entry);
                inside.changed(1);
                Ok(id)
            })?),
            R::Update { id, change } => self.edit(|inside| {
                update(find(&mut inside.logins, &id)?, change);
                inside.changed(1);
                Ok(Answer::Done)
            })?,
            R::Delete { id } => self.edit(|inside| {
                find(&mut inside.logins, &id)?;
                inside.logins.retain(|e| e.id != id);
                inside.changed(1);
                Ok(Answer::Done)
            })?,
            R::Import { logins: new, on_conflict } => {
                Answer::Imported(self.edit(|inside| {
                    let before = inside.logins.clone();
                    let done = import(&mut inside.logins, new, on_conflict)?;
                    let same = before.iter().zip(&inside.logins).filter(|(a, b)| a == b).count();
                    inside.changed((inside.logins.len() - same) as u64);
                    Ok(done)
                })?)
            }
            R::Export { master } => Answer::Export(self.export(&master)?),
            R::Recovery => {
                let (sealed, i) = self.inside()?;
                let (key_checked, copied, changes, logins) = (i.key_checked, i.copied, i.changes, i.logins.len());
                let state = format!("{}-{}-{}", format::hex(&sealed.header.id.0), i.line, i.edits);
                let key_state = format!("{}-{}", sealed.header.recovery_mark(), key_checked.is_some());
                Answer::Recovery(Recovery { key_checked, copied, changes, logins, state, key_state })
            }
            R::ShowRecoveryKey { master } => {
                self.key.as_ref().ok_or(Error::Locked)?;
                self.same_vault(&master)?;
                Answer::RecoveryKey(self.inside()?.1.recovery)
            }
            R::CheckRecoveryKey { key } => Answer::Right(self.check_recovery_key(&key)?),
            R::Copy => Answer::Copy(Copy(self.copy()?)),
            R::CopyLost => {
                let (copied, changes) = std::mem::take(&mut self.before_copy);
                self.edit(|inside| {
                    inside.copied = copied;
                    inside.changes += changes;
                    Ok(Answer::Done)
                })?
            }
            R::Compare { copy } => Answer::Compared(self.compare(&copy.0)?),
            R::Restore { copy, key, new_master } => self.restore(&copy.0, &key, &new_master)?,
        })
    }

    fn status(&self) -> Result<Status, Error> {
        let state = match self.folder.read() {
            _ if self.damaged => State::Damaged,
            Ok(None) => State::None,
            Ok(Some(_)) if self.key.is_some() => State::Unlocked,
            Ok(Some(_)) => State::Locked,
            Err(Error::Damaged) => State::Damaged,
            Err(Error::Unsupported) => State::Unsupported,
            Err(e) => return Err(e),
        };
        Ok(Status { state, protection: self.protection, device_key: self.device.kept })
    }

    fn create(&mut self, master: &Secret) -> Result<Secret, Error> {
        good_master(master)?;
        let locked = self.folder.lock()?;
        if self.folder.read()?.is_some() {
            return Err(Error::Exists);
        }
        let (vault, recovery) = (Key::random()?, Key::random()?);
        let header = Header::new(self.kdf, master, &self.device.secrets[0], &recovery, &vault)?;
        self.folder.write(&locked, &format::file(&header, &vault, &Inside { line: line()?, ..Inside::new(&recovery) })?)?;
        self.key = Some(vault);
        Ok(crypto::recovery_to_text(&recovery))
    }

    /// The vault key, if the master password is right. Wrong ones have to wait.
    fn check_master(&mut self, master: &Secret) -> Result<Key, Error> {
        let header = self.folder.read()?.ok_or(Error::NoVault)?.header;
        let mut device = None;
        for secret in &self.device.secrets {
            if format::device_id(secret)? == header.device {
                device = Some(secret);
            }
        }
        let device = device.ok_or(Error::OtherDevice)?;
        let wait_seconds = self.folder.begin_attempt()?;
        let key = header.open_master(master, device)?.ok_or(Error::WrongPassword { wait_seconds })?;
        self.folder.attempt_was_right()?;
        Ok(key)
    }

    /// Right after unlocking: can the logins be read?
    fn look_inside(&mut self) -> Result<Answer, Error> {
        self.inside()?;
        if self.went_back {
            let line = line()?;
            self.edit(|inside| {
                inside.line = line;
                Ok(())
            })?;
            self.went_back = false;
        }
        Ok(Answer::Done)
    }

    fn unlock_with_recovery(&mut self, key: &Secret, new_master: &Secret) -> Result<Answer, Error> {
        let recovery = crypto::recovery_from_text(key)?;
        good_master(new_master)?;
        self.key = None;
        // (No waiting here: nobody guesses 256 bits.)
        let locked = self.folder.lock()?;
        let sealed = self.folder.read()?.ok_or(Error::NoVault)?;
        self.key = Some(sealed.header.open_recovery(&recovery)?.ok_or(Error::WrongRecoveryKey)?);
        let set = |header: &mut Header, _: &mut Inside, device: &Key, kdf, vault: &Key| header.set_master(kdf, new_master, device, vault);
        if let Err(e) = self.new_header(locked, set) {
            self.key = None;
            return Err(e);
        }
        self.folder.attempt_was_right()?;
        Ok(Answer::Done)
    }

    fn change_master(&mut self, old: &Secret, new: &Secret) -> Result<Answer, Error> {
        self.key.as_ref().ok_or(Error::Locked)?;
        good_master(new)?;
        self.same_vault(old)?;
        let locked = self.folder.lock()?;
        self.new_header(locked, |header, _, device, kdf, vault| header.set_master(kdf, new, device, vault))?;
        Ok(Answer::Done)
    }

    fn new_recovery_key(&mut self, master: &Secret) -> Result<Answer, Error> {
        self.key.as_ref().ok_or(Error::Locked)?;
        self.same_vault(master)?;
        let recovery = Key::random()?;
        let locked = self.folder.lock()?;
        // (Nobody has shown yet that they have it, and no copy opens with it.)
        self.new_header(locked, |header, inside, _, _, vault| {
            let (logins, line) = (std::mem::take(&mut inside.logins), std::mem::take(&mut inside.line));
            *inside = Inside { logins, line, edits: inside.edits, ..Inside::new(&recovery) };
            header.set_recovery(&recovery, vault)
        })?;
        Ok(Answer::RecoveryKey(crypto::recovery_to_text(&recovery)))
    }

    fn check_recovery_key(&mut self, key: &Secret) -> Result<bool, Error> {
        self.key.as_ref().ok_or(Error::Locked)?;
        let key = crypto::recovery_from_text(key)?;
        // (No waiting: nobody guesses 256 bits.)
        if !crypto::recovery_from_text(&self.inside()?.1.recovery)?.same(&key) {
            return Ok(false);
        }
        self.edit(|inside| {
            inside.key_checked = Some(now().as_secs());
            Ok(true)
        })
    }

    /// The date goes into the file first, so that the copy is what is on the disk.
    fn copy(&mut self) -> Result<Vec<u8>, Error> {
        self.key.as_ref().ok_or(Error::Locked)?;
        let locked = self.folder.lock()?;
        let (sealed, mut inside) = self.inside()?;
        let before = (inside.copied, inside.changes);
        (inside.copied, inside.changes) = (Some(now().as_secs()), 0);
        let file = format::file(&sealed.header, self.key.as_ref().ok_or(Error::Locked)?, &inside)?;
        self.folder.write(&locked, &file)?;
        self.before_copy = before;
        Ok(file)
    }

    fn compare(&mut self, file: &[u8]) -> Result<Compared, Error> {
        let (ours, now) = self.inside()?;
        let Ok(theirs) = Sealed::parse(file) else { return Ok(Compared::default()) };
        if theirs.header.id != ours.header.id {
            return Ok(Compared::default());
        }
        let Ok(old) = theirs.inside(self.key.as_ref().ok_or(Error::Locked)?) else { return Ok(Compared::default()) };
        let known: HashMap<&str, &Entry> = now.logins.iter().map(|e| (&e.id[..], e)).collect();
        let same_line = !now.line.is_empty() && old.line == now.line;
        Ok(Compared {
            same_vault: true,
            earlier: same_line && old.edits <= now.edits,
            contained: old.logins.iter().all(|e| known.get(&e.id[..]).is_some_and(|n| *n == e || n.changed > e.changed)),
            up_to_date: same_line && old.edits == now.edits,
            same_key: theirs.header.same_recovery(&ours.header),
            logins: old.logins.len(),
        })
    }

    fn restore(&mut self, copy: &[u8], key: &Secret, new_master: &Secret) -> Result<Answer, Error> {
        good_master(new_master)?;
        let locked = self.folder.lock()?;
        let broken = match self.folder.read() {
            Ok(None) => false,
            Err(Error::Damaged) => true,
            Ok(Some(there)) if self.damaged => {
                // (Another connection may have gone back to the backup since.)
                let good = there.header.open_recovery(&crypto::recovery_from_text(key)?)?;
                if good.is_some_and(|k| there.inside(&k).is_ok()) {
                    return Err(Error::Exists);
                }
                true
            }
            Ok(Some(_)) => return Err(Error::Exists),
            Err(e) => return Err(e),
        };
        let (mut header, vault, mut inside) = opened(copy, key)?;
        // (With our own numbers, whatever the file says.)
        header.set_master(self.kdf, new_master, &self.device.secrets[0], &vault)?;
        inside.key_checked = Some(now().as_secs());
        inside.line = line()?;
        let file = format::file(&header, &vault, &inside)?;
        match broken {
            true => self.folder.replace(&locked, &file)?,
            false => self.folder.write(&locked, &file)?,
        }
        drop(locked); // (the count of wrong tries takes it too)
        self.folder.attempt_was_right()?;
        self.key = Some(vault);
        self.damaged = false;
        Ok(Answer::Done)
    }

    /// Asks for the master password once more, for what goes beyond single passwords.
    fn same_vault(&mut self, master: &Secret) -> Result<(), Error> {
        let key = self.check_master(master)?;
        if !self.key.as_ref().is_some_and(|k| k.same(&key)) {
            self.key = None;
            return Err(Error::Locked);
        }
        Ok(())
    }

    fn new_header(
        &mut self,
        locked: Locked,
        change: impl FnOnce(&mut Header, &mut Inside, &Key, Kdf, &Key) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let (mut sealed, mut inside) = self.inside()?;
        let vault = self.key.as_ref().ok_or(Error::Locked)?;
        change(&mut sealed.header, &mut inside, &self.device.secrets[0], self.kdf, vault)?;
        inside.edits += 1; // (no change to the logins, but a file that opens in another way)
        self.folder.write_both(&locked, &format::file(&sealed.header, vault, &inside)?)
    }

    fn use_backup(&mut self) -> Result<Answer, Error> {
        if self.status()?.state != State::Damaged {
            return Err(Error::Exists);
        }
        let locked = self.folder.lock()?;
        self.folder.use_backup(&locked)?;
        self.went_back = true;
        self.key = None;
        self.damaged = false;
        Ok(Answer::Done)
    }

    /// The file as it is now: another connection may have changed it.
    fn inside(&mut self) -> Result<(Sealed, Inside), Error> {
        let key = self.key.as_ref().ok_or(Error::Locked)?;
        let sealed = self.folder.read()?.ok_or(Error::NoVault)?;
        match sealed.inside(key) {
            Ok(inside) => Ok((sealed, inside)),
            Err(e) => {
                self.key = None;
                self.damaged = e == Error::Damaged;
                Err(e)
            }
        }
    }

    fn edit<T>(&mut self, change: impl FnOnce(&mut Inside) -> Result<T, Error>) -> Result<T, Error> {
        self.key.as_ref().ok_or(Error::Locked)?;
        let locked = self.folder.lock()?;
        let (sealed, mut inside) = self.inside()?;
        let done = change(&mut inside)?;
        let vault = self.key.as_ref().ok_or(Error::Locked)?;
        self.folder.write(&locked, &format::file(&sealed.header, vault, &inside)?)?;
        Ok(done)
    }

    fn list(&mut self, filter: &str) -> Result<Vec<Summary>, Error> {
        let filter = filter.to_lowercase();
        let has = |text: &String| text.to_lowercase().contains(&filter);
        let logins = self.inside()?.1.logins;
        Ok(logins
            .iter()
            .filter(|e| has(&e.title) || has(&e.username) || e.urls.iter().any(has))
            .map(summary)
            .collect())
    }

    fn for_site(&mut self, origin: &str) -> Result<Vec<SiteLogin>, Error> {
        let page = Site::page(origin)?;
        let logins = self.inside()?.1.logins;
        let mut found: Vec<SiteLogin> = logins
            .iter()
            .filter_map(|e| Some(SiteLogin { login: summary(e), fits: site::fits(&e.urls, &page)? }))
            .collect();
        found.sort_by_key(|f| (f.fits, std::cmp::Reverse(f.login.changed)));
        Ok(found)
    }

    fn reveal(&mut self, id: &str, purpose: Purpose) -> Result<Secret, Error> {
        let mut logins = self.inside()?.1.logins;
        let entry = find(&mut logins, id)?;
        if let Purpose::Fill { origin, other_host_ok } = purpose {
            match site::fits(&entry.urls, &Site::page(&origin)?) {
                Some(Match::Same) => {}
                Some(Match::OtherHost) if other_host_ok => {}
                Some(Match::OtherHost) => return Err(Error::AskFirst),
                None => return Err(Error::WrongSite),
            }
        }
        self.allowed()?;
        Ok(entry.password.clone())
    }

    fn details(&mut self, id: &str) -> Result<Answer, Error> {
        let mut logins = self.inside()?.1.logins;
        let entry = find(&mut logins, id)?;
        self.allowed()?;
        Ok(Answer::Details(Details {
            totp: entry.totp.clone(),
            notes: entry.notes.clone(),
            history: std::mem::take(&mut entry.history),
        }))
    }

    /// Asked before every secret that goes out. The place for a fingerprint (fprintd) too, once
    /// there is a setting for it.
    fn allowed(&self) -> Result<(), Error> {
        self.reveals.one_more()
    }

    fn export(&mut self, master: &Secret) -> Result<Vec<Login>, Error> {
        self.key.as_ref().ok_or(Error::Locked)?;
        self.same_vault(master)?;
        let logins = self.inside()?.1.logins;
        Ok(all(logins))
    }
}

fn all(logins: Vec<Entry>) -> Vec<Login> {
    logins
        .into_iter()
        .map(|e| Login {
            title: e.title,
            urls: e.urls,
            username: e.username,
            password: e.password,
            totp: e.totp,
            notes: e.notes,
            created: Some(e.created),
            changed: Some(e.changed),
            history: e.history,
        })
        .collect()
}

/// A copy, with its recovery key.
fn opened(copy: &[u8], key: &Secret) -> Result<(Header, Key, Inside), Error> {
    let recovery = crypto::recovery_from_text(key)?;
    let sealed = Sealed::parse(copy)?;
    let vault = sealed.header.open_recovery(&recovery)?.ok_or(Error::WrongRecoveryKey)?;
    let mut inside = sealed.inside(&vault)?;
    inside.recovery = crypto::recovery_to_text(&recovery);
    Ok((sealed.header, vault, inside))
}

/// The logins in a copy, for who has another vault already.
pub fn open_copy(copy: &[u8], key: &Secret) -> Result<Vec<Login>, Error> {
    Ok(all(opened(copy, key)?.2.logins))
}

/// Is it a copy of a vault, as far as can be told without its key?
pub fn looks_like_copy(file: &[u8]) -> Result<(), Error> {
    Sealed::parse(file).map(drop)
}

/// The recovery key that is in a text, alone or on a line of its own, as it is shown.
pub fn recovery_key_in(text: &str) -> Option<Secret> {
    let key = |t: &str| crypto::recovery_from_text(&Secret::new(t)).ok().map(|k| crypto::recovery_to_text(&k));
    key(text).or_else(|| text.lines().find_map(key))
}

/// See [`Inside::line`].
fn line() -> Result<String, Error> {
    Ok(format::hex(&crypto::random::<8>()?))
}

fn good_master(master: &Secret) -> Result<(), Error> {
    if master.expose().chars().count() < SHORTEST_MASTER {
        return Err(Error::WeakMaster);
    }
    Ok(())
}

fn find<'a>(logins: &'a mut [Entry], id: &str) -> Result<&'a mut Entry, Error> {
    logins.iter_mut().find(|e| e.id == id).ok_or(Error::NotFound)
}

fn summary(e: &Entry) -> Summary {
    Summary {
        id: e.id.clone(),
        title: e.title.clone(),
        urls: e.urls.clone(),
        username: e.username.clone(),
        has_totp: e.totp.is_some(),
        has_notes: !e.notes.is_empty(),
        created: e.created,
        changed: e.changed,
    }
}

fn entry(login: Login) -> Result<Entry, Error> {
    let now = now().as_secs();
    let created = login.created.or(login.changed).unwrap_or(now);
    let mut title = login.title;
    if title.trim().is_empty() {
        title = login.urls.iter().find_map(|u| Site::saved(u)).map(|s| s.host).unwrap_or_default();
    }
    Ok(Entry {
        id: format::hex(&crypto::random::<16>()?),
        title,
        urls: login.urls,
        username: login.username,
        password: login.password,
        totp: login.totp.filter(|t| !t.is_empty()),
        notes: login.notes,
        created,
        changed: login.changed.unwrap_or(created),
        history: login.history,
    })
}

fn update(entry: &mut Entry, change: Change) {
    let now = now().as_secs();
    if let Some(password) = change.password.filter(|p| *p != entry.password) {
        let old = std::mem::replace(&mut entry.password, password);
        if !old.is_empty() {
            entry.history.insert(0, OldPassword { password: old, until: now });
            entry.history.truncate(HISTORY);
        }
    }
    if let Some(title) = change.title {
        entry.title = title;
    }
    if let Some(urls) = change.urls {
        entry.urls = urls;
    }
    if let Some(username) = change.username {
        entry.username = username;
    }
    if let Some(totp) = change.totp {
        entry.totp = Some(totp).filter(|t| !t.is_empty());
    }
    if let Some(notes) = change.notes {
        entry.notes = notes;
    }
    entry.changed = now;
}

/// What `login` has and this doesn't yet is added to it. Nothing that was there goes.
fn complete(entry: &mut Entry, login: &Login) {
    if entry.totp.is_none() {
        entry.totp = login.totp.clone().filter(|t| !t.is_empty());
    }
    let (old, new) = (entry.notes.expose(), login.notes.expose());
    if !old.contains(new) {
        entry.notes = Secret::new(if old.is_empty() { new.to_owned() } else { format!("{old}\n\n{new}") });
    }
    for url in &login.urls {
        let site = Site::saved(url);
        if !entry.urls.iter().any(|u| u == url || site.is_some() && Site::saved(u) == site) {
            entry.urls.push(url.clone());
        }
    }
}

fn import(logins: &mut Vec<Entry>, new: Vec<Login>, on_conflict: OnConflict) -> Result<Imported, Error> {
    /// What makes two logins one: an address of the same site, and the username.
    fn keys(urls: &[String], username: &str) -> Vec<(String, String)> {
        let site = |u: &String| match Site::saved(u) {
            Some(s) => format!("{}:{}", s.host, s.port.unwrap_or(0)),
            None => u.trim().to_owned(), // android://...
        };
        let mut sites: Vec<String> = urls.iter().map(site).collect();
        if sites.is_empty() {
            sites.push(String::new());
        }
        sites.into_iter().map(|s| (s, username.to_owned())).collect()
    }
    let mut known: HashMap<(String, String), Vec<usize>> = HashMap::new();
    for (i, e) in logins.iter().enumerate() {
        for key in keys(&e.urls, &e.username) {
            known.entry(key).or_default().push(i);
        }
    }
    let mut done = Imported::default();
    for (index, login) in new.into_iter().enumerate() {
        let keys = keys(&login.urls, &login.username);
        let there: Vec<usize> = keys.iter().filter_map(|k| known.get(k)).flatten().copied().collect();
        // (Two without any address are only the same if their titles are, too.)
        let there: Vec<usize> =
            there.into_iter().filter(|i| !login.urls.is_empty() || logins[*i].title == login.title).collect();
        let codes = login.totp.as_ref().filter(|t| !t.is_empty());
        let same = there.iter().copied().find(|i| {
            let e = &logins[*i];
            e.password == login.password
                && match on_conflict {
                    OnConflict::Both => login.is_in(e),
                    _ => codes.is_none() || e.totp.is_none() || e.totp.as_ref() == codes,
                }
        });
        if let Some(i) = same {
            complete(&mut logins[i], &login);
            done.same += 1;
        } else if let (Some(&i), true) = (there.first(), on_conflict != OnConflict::Both) {
            let old = &mut logins[i];
            done.conflicts.push(Conflict {
                id: old.id.clone(),
                index,
                title: old.title.clone(),
                username: old.username.clone(),
            });
            if on_conflict == OnConflict::Replace {
                let totp = codes.cloned();
                update(old, Change { password: Some(login.password.clone()), totp, ..Change::default() });
                complete(old, &login);
            }
        } else {
            for key in keys {
                known.entry(key).or_default().push(logins.len());
            }
            logins.push(entry(login)?);
            done.added += 1;
        }
    }
    Ok(done)
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
