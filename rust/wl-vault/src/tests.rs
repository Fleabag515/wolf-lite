use super::*;
use crate::crypto::{recovery_from_text, recovery_to_text};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;

/// Quick, and weak: these are for tests only.
const QUICK: Kdf = Kdf { m_kib: 64, t: 1, p: 1 };
const MASTER: &str = "made up master";

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let at = std::env::temp_dir().join(format!("wolflite-vault-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&at);
        Self(at)
    }
    fn vault(&self) -> PathBuf {
        self.0.join("vault")
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn device() -> Arc<Device> {
    Arc::new(Device { kept: DeviceKey::File, secrets: vec![Key::random().unwrap()] })
}

fn session(at: &Path, device: &Arc<Device>) -> Session {
    let mut s = Session::new(at.to_owned(), device.clone(), Protection::InProcess, Arc::default());
    s.kdf = QUICK;
    s
}

fn master() -> Secret {
    Secret::new(MASTER)
}

fn login(url: &str, username: &str, password: &str) -> Login {
    Login { urls: vec![url.into()], username: username.into(), password: Secret::new(password), ..Login::default() }
}

fn add(s: &mut Session, l: Login) -> String {
    match s.answer(Request::Add { login: l }) {
        Ok(Answer::Id(id)) => id,
        other => panic!("{other:?}"),
    }
}

fn unlock(s: &mut Session, with: &str) -> Result<(), Error> {
    s.answer(Request::Unlock { master: Secret::new(with) }).map(drop)
}

fn state(s: &Session) -> State {
    s.status().unwrap().state
}

#[test]
fn from_nothing_to_a_password() {
    let (at, device) = (Temp::new("whole"), device());
    let mut s = session(&at.0, &device);
    assert_eq!(state(&s), State::None);
    assert_eq!(unlock(&mut s, MASTER), Err(Error::NoVault));
    assert_eq!(s.create(&Secret::new("short")), Err(Error::WeakMaster));
    s.create(&master()).unwrap();
    assert_eq!(s.create(&master()), Err(Error::Exists));
    let id = add(&mut s, login("https://a.test/login", "me", "pass-one"));
    assert_eq!(s.list("").unwrap()[0].title, "a.test");
    assert_eq!(s.list("nothing").unwrap(), []);
    for (password, notes) in [("pass-two", "a note"), ("pass-three", "b")] {
        let change = Change { password: Some(Secret::new(password)), notes: Some(Secret::new(notes)), ..Change::default() };
        s.answer(Request::Update { id: id.clone(), change }).unwrap();
    }
    assert_eq!(s.reveal(&id, Purpose::Show).unwrap().expose(), "pass-three");
    let Answer::Details(details) = s.details(&id).unwrap() else { panic!() };
    assert_eq!(details.notes.expose(), "b");
    assert_eq!(details.history.iter().map(|h| h.password.expose()).collect::<Vec<_>>(), ["pass-two", "pass-one"]);

    // Another session of the same user is locked, and sees changes once it is unlocked.
    let mut other = session(&at.0, &device);
    assert_eq!(state(&other), State::Locked);
    assert_eq!(other.list(""), Err(Error::Locked));
    assert_eq!(other.reveal(&id, Purpose::Show), Err(Error::Locked));
    unlock(&mut other, MASTER).unwrap();
    add(&mut s, login("https://b.test", "me", "x"));
    assert_eq!(other.list("").unwrap().len(), 2);
    other.answer(Request::Delete { id: id.clone() }).unwrap();
    assert_eq!(s.reveal(&id, Purpose::Show), Err(Error::NotFound));
    s.answer(Request::Lock).unwrap();
    assert_eq!(s.list(""), Err(Error::Locked));

    // Nothing readable in the files.
    for file in fs::read_dir(&at.0).unwrap() {
        let bytes = fs::read(file.unwrap().path()).unwrap();
        for word in ["pass-", "a.test", "b.test", "a note", MASTER] {
            assert!(!bytes.windows(word.len()).any(|w| w == word.as_bytes()), "{word}");
        }
    }
}

#[test]
#[cfg(unix)]
fn files_are_private() {
    use std::os::unix::fs::MetadataExt;
    let at = Temp::new("private");
    let mut s = session(&at.0, &device());
    s.create(&master()).unwrap();
    add(&mut s, login("https://a.test", "me", "x"));
    assert_eq!(fs::metadata(&at.0).unwrap().mode() & 0o777, 0o700);
    for file in fs::read_dir(&at.0).unwrap() {
        assert_eq!(file.unwrap().metadata().unwrap().mode() & 0o777, 0o600);
    }
}

#[test]
fn fills_only_where_it_belongs() {
    let at = Temp::new("fill");
    let mut s = session(&at.0, &device());
    s.create(&master()).unwrap();
    let id = add(&mut s, login("https://a.test.com", "me", "x"));
    let mut fill = |origin: &str, other_host_ok| s.reveal(&id, Purpose::Fill { origin: origin.into(), other_host_ok });
    assert_eq!(fill("https://a.test.com", false).unwrap().expose(), "x");
    assert_eq!(fill("https://b.test.com", false), Err(Error::AskFirst));
    assert_eq!(fill("https://b.test.com", true).unwrap().expose(), "x");
    for ok in [false, true] {
        assert_eq!(fill("https://a.test.com.evil.net", ok), Err(Error::WrongSite));
        assert_eq!(fill("http://a.test.com", ok), Err(Error::NotSecure));
        assert_eq!(fill("null", ok), Err(Error::WrongSite));
    }
    let second = add(&mut s, login("https://www.test.com", "me2", "y"));
    let found = s.for_site("https://www.test.com").unwrap();
    assert_eq!(found.iter().map(|f| f.fits).collect::<Vec<_>>(), [Match::Same, Match::OtherHost]);
    assert_eq!(found[0].login.id, second);
}

#[test]
fn not_too_many_at_once() {
    let at = Temp::new("many");
    let mut s = session(&at.0, &device());
    s.create(&master()).unwrap();
    let id = add(&mut s, login("https://a.test", "me", "x"));
    for _ in 0..PER_MINUTE {
        s.reveal(&id, Purpose::Copy).unwrap();
    }
    assert!(matches!(s.reveal(&id, Purpose::Copy), Err(Error::TooMany { .. })));
    assert!(matches!(s.details(&id), Err(Error::TooMany { .. })));
}

#[test]
fn wrong_master_passwords_wait() {
    let (at, device) = (Temp::new("wrong"), device());
    session(&at.0, &device).create(&master()).unwrap();
    let mut s = session(&at.0, &device);
    assert_eq!(unlock(&mut s, "not the master"), Err(Error::WrongPassword { wait_seconds: 1 }));
    // Even the right one, in another session (so after a restart too).
    let mut s = session(&at.0, &device);
    assert_eq!(unlock(&mut s, MASTER), Err(Error::Wait { seconds: 1 }));
    std::thread::sleep(Duration::from_millis(1100));
    assert_eq!(unlock(&mut s, "not the master"), Err(Error::WrongPassword { wait_seconds: 2 }));
    std::thread::sleep(Duration::from_millis(2100));
    unlock(&mut s, MASTER).unwrap();
    unlock(&mut s, MASTER).unwrap(); // (the count starts again)
    // Export asks for it again.
    assert!(matches!(s.export(&Secret::new("not the master")), Err(Error::WrongPassword { .. })));
}

#[test]
fn recovery() {
    let (at, first) = (Temp::new("recovery"), device());
    let mut s = session(&at.0, &first);
    let key = s.create(&master()).unwrap();
    assert_eq!(key.expose().len(), 14 * 5 - 1);
    add(&mut s, login("https://a.test", "me", "x"));

    // The device secret is another one: the master password is no use, the recovery key is.
    let second = device();
    let mut s = session(&at.0, &second);
    assert_eq!(unlock(&mut s, MASTER), Err(Error::OtherDevice));
    let mut recover = |key: &str, new: &str| {
        s.answer(Request::UnlockWithRecovery { key: Secret::new(key), new_master: Secret::new(new) }).map(drop)
    };
    assert_eq!(recover(key.expose(), "short"), Err(Error::WeakMaster));
    assert_eq!(recover(&key.expose()[1..], "another master"), Err(Error::RecoveryKeyTypo));
    let wrong = recovery_to_text(&Key::random().unwrap());
    assert_eq!(recover(wrong.expose(), "another master"), Err(Error::WrongRecoveryKey));
    recover(&key.expose().to_lowercase().replace('-', " "), "another master").unwrap();
    assert_eq!(s.list("").unwrap().len(), 1);

    let mut s = session(&at.0, &second);
    unlock(&mut s, "another master").unwrap();
    // The one before doesn't work any more, with the backup neither.
    for file in ["vault", "vault.bak"] {
        let sealed = Sealed::parse(&fs::read(at.0.join(file)).unwrap()).unwrap();
        assert!(sealed.header.open_master(&master(), &second.secrets[0]).unwrap().is_none());
        assert!(sealed.header.open_master(&master(), &first.secrets[0]).unwrap().is_none());
    }
    // A new recovery key ends the old one.
    let Answer::RecoveryKey(new) = s.new_recovery_key(&Secret::new("another master")).unwrap() else { panic!() };
    let again = |s: &mut Session, key: &Secret| {
        s.answer(Request::UnlockWithRecovery { key: key.clone(), new_master: master() }).map(drop)
    };
    assert_eq!(again(&mut s, &key), Err(Error::WrongRecoveryKey));
    again(&mut s, &new).unwrap();
}

#[test]
fn typing_mistakes_in_the_recovery_key() {
    let key = Key::random().unwrap();
    let text = recovery_to_text(&key);
    assert!(recovery_from_text(&text).unwrap().same(&key));
    for i in (0..text.expose().len()).filter(|i| text.expose().as_bytes()[*i] != b'-') {
        let mut other = text.expose().as_bytes().to_vec();
        other[i] = if other[i] == b'7' { b'8' } else { b'7' };
        let other = Secret::new(String::from_utf8(other).unwrap());
        assert!(matches!(recovery_from_text(&other), Err(Error::RecoveryKeyTypo)));
    }
}

#[test]
fn change_of_the_master_password() {
    let (at, device) = (Temp::new("change"), device());
    let mut s = session(&at.0, &device);
    s.create(&master()).unwrap();
    add(&mut s, login("https://a.test", "me", "x"));
    let change = |s: &mut Session, old: &str, new: &str| {
        s.answer(Request::ChangeMaster { old: Secret::new(old), new: Secret::new(new) }).map(drop)
    };
    change(&mut s, MASTER, "the next master").unwrap();
    assert!(matches!(change(&mut s, MASTER, "one more master"), Err(Error::WrongPassword { .. })));
    std::thread::sleep(Duration::from_millis(1100));
    let mut s = session(&at.0, &device);
    assert_eq!(change(&mut s, "the next master", "one more master"), Err(Error::Locked));
    unlock(&mut s, "the next master").unwrap();
    assert_eq!(s.list("").unwrap().len(), 1);
}

/// With a checksum that fits, as somebody who changes the file on purpose would do it.
fn with_sum(mut file: Vec<u8>) -> Vec<u8> {
    let end = file.len() - 32;
    let sum = Sha256::digest(&file[..end]);
    file[end..].copy_from_slice(&sum);
    file
}

#[test]
fn every_changed_byte_is_noticed() {
    let (at, device) = (Temp::new("bytes"), device());
    let mut s = session(&at.0, &device);
    let recovery = recovery_from_text(&s.create(&master()).unwrap()).unwrap();
    add(&mut s, login("https://a.test", "me", "x"));
    let file = fs::read(at.vault()).unwrap();
    let open = |file: &[u8], by_master: bool| -> Result<Vec<Entry>, Error> {
        let sealed = Sealed::parse(file)?;
        let key = match by_master {
            true => sealed.header.open_master(&master(), &device.secrets[0])?,
            false => sealed.header.open_recovery(&recovery)?,
        };
        sealed.logins(&key.ok_or(Error::Damaged)?)
    };
    assert_eq!(open(&file, true).unwrap().len(), 1);
    assert_eq!(open(&file, false).unwrap().len(), 1);
    for i in 0..file.len() {
        for bit in [0x01, 0x20, 0x80] {
            let mut changed = file.clone();
            changed[i] ^= bit;
            assert!(Sealed::parse(&changed).is_err(), "byte {i}, by accident");
            if i < file.len() - 32 {
                let changed = with_sum(changed);
                // (Other numbers in the header may ask for much more memory: not tried with the
                // master password, which they make useless as well.)
                let heavy = Sealed::parse(&changed).is_ok_and(|s| s.header.kdf != QUICK);
                assert!(open(&changed, false).is_err(), "byte {i}, on purpose, recovery key");
                assert!(heavy || open(&changed, true).is_err(), "byte {i}, on purpose, master password");
            }
        }
    }
    for length in 0..file.len() {
        assert!(Sealed::parse(&file[..length]).is_err());
    }
}

#[test]
fn weaker_numbers_are_refused() {
    assert!(Kdf::STANDARD.fits(&Kdf::LEAST));
    for (m_kib, t, p) in [(1024, 3, 1), (256 * 1024, 1, 1), (256 * 1024, 3, 0), (u32::MAX, 3, 1), (256 * 1024, 1000, 1)] {
        assert!(!Kdf { m_kib, t, p }.fits(&Kdf::LEAST), "{m_kib} {t} {p}");
    }
}

#[test]
fn a_damaged_file_is_left_alone() {
    let (at, device) = (Temp::new("damaged"), device());
    let mut s = session(&at.0, &device);
    s.create(&master()).unwrap();
    add(&mut s, login("https://a.test", "one", "x"));
    add(&mut s, login("https://a.test", "two", "x"));
    let good = fs::read(at.vault()).unwrap();
    let mut outside = good.clone();
    outside[60] ^= 1;
    let mut inside = good.clone();
    let n = inside.len();
    inside[n - 40] ^= 1;
    for broken in [outside, with_sum(inside), good[..100].to_vec(), Vec::new()] {
        fs::write(at.vault(), &broken).unwrap();
        let mut s = session(&at.0, &device);
        assert_eq!(unlock(&mut s, MASTER), Err(Error::Damaged));
        assert_eq!(state(&s), State::Damaged);
        assert!(s.create(&master()).is_err());
        assert!(s.answer(Request::Add { login: login("https://c.test", "me", "x") }).is_err());
        assert_eq!(fs::read(at.vault()).unwrap(), broken);
        // The one before the last change is still there.
        s.answer(Request::UseBackup).unwrap();
        unlock(&mut s, MASTER).unwrap();
        assert_eq!(s.list("").unwrap().len(), 1);
        assert_eq!(s.answer(Request::UseBackup).unwrap_err(), Error::Exists);
    }
    let kept = fs::read_dir(&at.0).unwrap().filter(|f| {
        f.as_ref().unwrap().file_name().to_string_lossy().starts_with("vault.damaged-")
    });
    assert_eq!(kept.count(), 4);
    // Gone, but the backup is there: no new one in its place.
    fs::remove_file(at.vault()).unwrap();
    assert_eq!(state(&s), State::Damaged);
    assert_eq!(s.create(&master()), Err(Error::Damaged));
    // From the future.
    let mut newer = good;
    newer[7] = 2;
    fs::write(at.vault(), with_sum(newer)).unwrap();
    assert_eq!(state(&session(&at.0, &device)), State::Unsupported);
    assert_eq!(unlock(&mut s, MASTER), Err(Error::Unsupported));
}

#[test]
fn an_interrupted_write_does_no_harm() {
    let (at, device) = (Temp::new("atomic"), device());
    let mut s = session(&at.0, &device);
    s.create(&master()).unwrap();
    add(&mut s, login("https://a.test", "one", "x"));
    let before = fs::read(at.vault()).unwrap();
    // What a crash leaves behind.
    fs::write(at.0.join("vault.new"), "half a fi").unwrap();
    fs::write(at.0.join("vault.bak.new"), "half a fi").unwrap();
    let mut s = session(&at.0, &device);
    unlock(&mut s, MASTER).unwrap();
    add(&mut s, login("https://a.test", "two", "x"));
    assert_eq!(s.list("").unwrap().len(), 2);
    assert_eq!(fs::read(at.0.join("vault.bak")).unwrap(), before);
    assert!(!at.0.join("vault.new").exists() && !at.0.join("vault.bak.new").exists());
    // A write that fails changes nothing.
    let now = fs::read(at.vault()).unwrap();
    fs::create_dir_all(at.0.join("vault.new/x")).unwrap();
    assert!(s.answer(Request::Add { login: login("https://a.test", "three", "x") }).is_err());
    assert_eq!(fs::read(at.vault()).unwrap(), now);
}

#[test]
fn many_at_once_lose_nothing() {
    let (at, device) = (Temp::new("threads"), device());
    session(&at.0, &device).create(&master()).unwrap();
    let mut sessions: Vec<Session> = (0..4).map(|_| session(&at.0, &device)).collect();
    for s in &mut sessions {
        unlock(s, MASTER).unwrap();
    }
    std::thread::scope(|scope| {
        for s in &mut sessions {
            scope.spawn(|| (0..10).for_each(|_| drop(add(s, login("https://a.test", "me", "x")))));
        }
    });
    assert_eq!(sessions[0].list("").unwrap().len(), 40);
}

#[test]
fn import_and_export() {
    let at = Temp::new("import");
    let mut s = session(&at.0, &device());
    s.create(&master()).unwrap();
    let id = add(&mut s, login("https://a.test/login", "me", "old"));
    let new = vec![
        login("http://a.test/", "me", "old"),
        login("https://a.test", "me", "new"),
        login("https://a.test", "you", "new"),
        login("https://b.test", "me", "new"),
        login("https://b.test/again", "me", "new"),
        login("android://x@com.a/", "me", "new"),
    ];
    let mut import = |on_conflict| match s.answer(Request::Import { logins: new.clone(), on_conflict }) {
        Ok(Answer::Imported(done)) => done,
        other => panic!("{other:?}"),
    };
    let done = import(OnConflict::Keep);
    assert_eq!((done.added, done.same, done.conflicts.len()), (3, 2, 1));
    assert_eq!((done.conflicts[0].index, &done.conflicts[0].id), (1, &id));
    let done = import(OnConflict::Keep);
    assert_eq!((done.added, done.same, done.conflicts.len()), (0, 5, 1));
    import(OnConflict::Replace);
    assert_eq!(s.reveal(&id, Purpose::Show).unwrap().expose(), "new");
    let Answer::Details(details) = s.details(&id).unwrap() else { panic!() };
    assert_eq!(details.history[0].password.expose(), "old");
    assert_eq!(s.export(&master()).unwrap().len(), 4);
}

#[test]
fn secrets_are_not_shown() {
    let request = Request::Add { login: Login { notes: Secret::new("hidden"), ..login("https://a.test", "me", "hidden") } };
    assert!(!format!("{request:?}").contains("hidden"));
}

/// The way a program uses it, with the real numbers.
#[test]
fn without_the_service() {
    let at = Temp::new("client");
    let vault = crate::Vault::in_process(&at.0).unwrap();
    assert_eq!(vault.protection(), Protection::InProcess);
    vault.create(&master()).unwrap();
    let id = vault.add(login("https://a.test", "me", "x")).unwrap();
    drop(vault);
    let vault = crate::Vault::in_process(&at.0).unwrap();
    assert_eq!(vault.list(""), Err(Error::Locked));
    vault.unlock(&master()).unwrap();
    assert_eq!(vault.reveal(&id, Purpose::Copy).unwrap().expose(), "x");
    assert_eq!(vault.status().unwrap().state, State::Unlocked);
    // A folder that was copied without the device secret, or with a broken one.
    fs::write(at.0.join("device"), "broken").unwrap();
    let vault = crate::Vault::in_process(&at.0).unwrap();
    assert_eq!(vault.unlock(&master()), Err(Error::OtherDevice));
}

#[test]
fn an_import_loses_nothing_but_says_so() {
    let at = Temp::new("lossless");
    let mut s = session(&at.0, &device());
    s.create(&master()).unwrap();
    let id = add(&mut s, login("https://a.test", "me", "x"));
    let with = |password: &str, totp: &str, notes: &str| Login { totp: Some(Secret::new(totp)), notes: Secret::new(notes), ..login("https://a.test", "me", password) };
    let import = |s: &mut Session, new: Login, on_conflict| match s.answer(Request::Import { logins: vec![new], on_conflict }) {
        Ok(Answer::Imported(done)) => (done.added, done.same, done.conflicts.len()),
        other => panic!("{other:?}"),
    };
    // The same password, but with codes and notes: they are taken over.
    assert_eq!(import(&mut s, with("x", "CODES", "a note"), OnConflict::Keep), (0, 1, 0));
    let all = s.export(&master()).unwrap();
    assert_eq!((all.len(), all[0].totp.as_ref().unwrap().expose(), all[0].notes.expose()), (1, "CODES", "a note"));
    // Other codes are a conflict, and not "there already".
    assert_eq!(import(&mut s, with("x", "OTHER", ""), OnConflict::Keep), (0, 0, 1));
    assert_eq!(import(&mut s, with("x", "OTHER", ""), OnConflict::Both), (1, 0, 0));
    assert_eq!(import(&mut s, with("x", "OTHER", ""), OnConflict::Both), (0, 1, 0));
    // Old passwords go along when a vault is moved.
    s.answer(Request::Update { id, change: Change { password: Some(Secret::new("y")), ..Change::default() } }).unwrap();
    let all = s.export(&master()).unwrap();
    let to = Temp::new("lossless-to");
    let mut other = session(&to.0, &device());
    other.create(&master()).unwrap();
    other.answer(Request::Import { logins: all.clone(), on_conflict: OnConflict::Both }).unwrap();
    assert_eq!(other.export(&master()).unwrap(), all);
    assert!(all.iter().any(|l| l.history.iter().any(|h| h.password.expose() == "x")));
}

/// A new recovery key that can't be written everywhere isn't written anywhere.
#[test]
#[cfg(unix)]
fn a_new_key_is_written_as_a_whole_or_not_at_all() {
    let at = Temp::new("both");
    let mut s = session(&at.0, &device());
    let key = s.create(&master()).unwrap();
    let before = fs::read(at.0.join("vault")).unwrap();
    fs::create_dir(at.0.join("vault.bak.new")).unwrap(); // (in the way of the second file)
    assert!(matches!(s.new_recovery_key(&master()), Err(Error::Io(_))));
    assert_eq!(fs::read(at.0.join("vault")).unwrap(), before);
    fs::remove_dir(at.0.join("vault.bak.new")).unwrap();
    s.answer(Request::UnlockWithRecovery { key, new_master: master() }).unwrap();
}
