//! What must never happen: a good backup that is lost or broken by a later one.

use super::*;
use crate::backup::{save, Saved, Trouble};

const NEWEST: &str = "litewolf-backup.wolfvault";
const PREVIOUS: &str = "litewolf-backup-previous.wolfvault";
const SECOND: &str = "litewolf-backup-2.wolfvault";

struct Here {
    _at: Temp,
    folder: Temp,
    s: Session,
    key: Secret,
}

fn here(name: &str) -> Here {
    let (at, folder) = (Temp::new(&format!("b-{name}")), Temp::new(&format!("b-{name}-folder")));
    fs::create_dir_all(&folder.0).unwrap();
    let mut s = session(&at.0, &device());
    let key = s.create(&master()).unwrap();
    s.check_recovery_key(&key).unwrap();
    Here { _at: at, folder, s, key }
}

fn another(s: &mut Session, n: usize) {
    for _ in 0..n {
        let name = format::hex(&crypto::random::<6>().unwrap());
        add(s, login(&format!("https://{name}.test"), "me", "x"));
    }
}

fn back_up(s: &mut Session, folder: &Path) -> Result<Saved, Trouble> {
    save(&mut |r| s.answer(r), folder, None, false)
}

/// How many logins are in it, with this key.
fn there(folder: &Temp, name: &str, key: &Secret) -> Option<usize> {
    open_copy(&fs::read(folder.0.join(name)).ok()?, key).map(|l| l.len()).ok()
}

fn names(folder: &Temp) -> Vec<String> {
    let mut all: Vec<String> = fs::read_dir(&folder.0).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
    all.sort();
    all
}

fn files(folder: &Temp) -> Vec<(String, Vec<u8>)> {
    names(folder).into_iter().map(|n| (n.clone(), fs::read(folder.0.join(n)).unwrap_or_default())).collect()
}

#[test]
fn the_newest_and_the_one_before() {
    let mut h = here("two");
    assert_eq!(back_up(&mut h.s, &h.folder.0), Err(Trouble::Empty));
    assert!(names(&h.folder).is_empty());
    for n in 1..5 {
        another(&mut h.s, 1);
        let saved = back_up(&mut h.s, &h.folder.0).unwrap();
        assert_eq!(saved, Saved { file: h.folder.0.join(NEWEST), hold: None, other: false });
        assert_eq!(there(&h.folder, NEWEST, &h.key), Some(n));
        assert_eq!(there(&h.folder, PREVIOUS, &h.key), (n > 1).then(|| n - 1));
    }
    assert_eq!(names(&h.folder), [PREVIOUS, NEWEST]);
    // Without a change, the one before isn't lost to the same once more, not even by hand.
    let before = files(&h.folder);
    back_up(&mut h.s, &h.folder.0).unwrap();
    assert_eq!(files(&h.folder), before);
    save(&mut |r| h.s.answer(r), &h.folder.0, None, true).unwrap();
    assert_eq!((there(&h.folder, NEWEST, &h.key), there(&h.folder, PREVIOUS, &h.key)), (Some(4), Some(3)));
    #[cfg(unix)]
    for name in names(&h.folder) {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(fs::metadata(h.folder.0.join(name)).unwrap().mode() & 0o777, 0o600);
    }
    // All are deleted: what is there stays.
    let before = files(&h.folder);
    for l in h.s.list("").unwrap() {
        h.s.answer(Request::Delete { id: l.id }).unwrap();
    }
    for by_hand in [false, true] {
        assert_eq!(save(&mut |r| h.s.answer(r), &h.folder.0, None, by_hand), Err(Trouble::Empty));
    }
    assert_eq!(files(&h.folder), before);
}

#[test]
fn a_folder_that_is_not_there_is_not_made() {
    let mut h = here("gone");
    another(&mut h.s, 1);
    let stick = h.folder.0.join("stick");
    assert_eq!(back_up(&mut h.s, &stick), Err(Trouble::NoFolder));
    assert!(!stick.exists());
    assert_eq!((kit(&mut h.s).copied, kit(&mut h.s).changes), (None, 1));
}

#[test]
fn nothing_of_another_vault_is_touched() {
    let (mut a, mut b) = (here("mine"), here("theirs"));
    another(&mut a.s, 3);
    another(&mut b.s, 1);
    back_up(&mut a.s, &a.folder.0).unwrap();
    let saved = back_up(&mut b.s, &a.folder.0).unwrap();
    assert_eq!((saved.file, saved.other), (a.folder.0.join(SECOND), true));
    for _ in 0..2 {
        for s in [&mut a.s, &mut b.s] {
            another(s, 1);
            back_up(s, &a.folder.0).unwrap();
        }
    }
    assert_eq!(names(&a.folder), ["litewolf-backup-2-previous.wolfvault", SECOND, PREVIOUS, NEWEST]);
    assert_eq!((there(&a.folder, NEWEST, &a.key), there(&a.folder, PREVIOUS, &a.key)), (Some(5), Some(4)));
    assert_eq!((there(&a.folder, SECOND, &b.key), there(&a.folder, "litewolf-backup-2-previous.wolfvault", &b.key)), (Some(3), Some(2)));
}

#[test]
fn what_is_no_backup_or_a_broken_one_stays() {
    for (i, name) in [NEWEST, PREVIOUS].into_iter().enumerate() {
        let mut h = here(&format!("broken-{i}"));
        another(&mut h.s, 2);
        let mut half = h.s.copy().unwrap();
        half.truncate(half.len() / 2);
        for junk in [&b"my notes"[..], b"", &half] {
            for name in names(&h.folder) {
                fs::remove_file(h.folder.0.join(name)).unwrap();
            }
            fs::write(h.folder.0.join(name), junk).unwrap();
            assert_eq!(back_up(&mut h.s, &h.folder.0).unwrap().file, h.folder.0.join(SECOND));
            another(&mut h.s, 1);
            back_up(&mut h.s, &h.folder.0).unwrap();
            assert_eq!(fs::read(h.folder.0.join(name)).unwrap(), junk);
        }
        // Nor a folder of that name.
        fs::remove_file(h.folder.0.join(name)).unwrap();
        fs::create_dir(h.folder.0.join(name)).unwrap();
        another(&mut h.s, 1);
        assert_eq!(back_up(&mut h.s, &h.folder.0).unwrap().file, h.folder.0.join(SECOND));
    }
}

/// Another computer, with a vault restored from that file.
fn elsewhere(name: &str, file: &Path, key: &Secret) -> (Temp, Session) {
    let at = Temp::new(name);
    let mut s = session(&at.0, &device());
    restore(&mut s, &fs::read(file).unwrap(), key).unwrap();
    (at, s)
}

#[test]
fn after_a_restore_it_goes_on_in_the_same_file_only_if_nothing_is_lost() {
    let mut a = here("restored");
    another(&mut a.s, 3);
    back_up(&mut a.s, &a.folder.0).unwrap();
    another(&mut a.s, 1);
    back_up(&mut a.s, &a.folder.0).unwrap();

    // From the older of the two: the newer one has what this vault hasn't.
    let (_old, mut b) = elsewhere("b-from-old", &a.folder.0.join(PREVIOUS), &a.key);
    let newest = fs::read(a.folder.0.join(NEWEST)).unwrap();
    for _ in 0..4 {
        another(&mut b, 1); // (and more than it has)
        assert_eq!(back_up(&mut b, &a.folder.0).unwrap().file, a.folder.0.join(SECOND));
    }
    assert_eq!(fs::read(a.folder.0.join(NEWEST)).unwrap(), newest);

    // From the newest one: that goes on where it was, and no third file is made.
    let (_new, mut c) = elsewhere("b-from-new", &a.folder.0.join(NEWEST), &a.key);
    another(&mut c, 1);
    assert_eq!(back_up(&mut c, &a.folder.0).unwrap().file, a.folder.0.join(NEWEST));
    assert_eq!((there(&a.folder, NEWEST, &a.key), there(&a.folder, PREVIOUS, &a.key)), (Some(5), Some(4)));

    // The first computer is there still, and both go on with one folder: neither takes the other's.
    let theirs = fs::read(a.folder.0.join(NEWEST)).unwrap();
    another(&mut a.s, 1);
    let saved = back_up(&mut a.s, &a.folder.0).unwrap();
    assert_eq!(saved.file, a.folder.0.join("litewolf-backup-3.wolfvault"));
    assert_eq!(fs::read(a.folder.0.join(NEWEST)).unwrap(), theirs);
}

#[test]
fn a_vault_that_went_back_does_not_take_the_place_of_what_it_was() {
    let mut h = here("back");
    another(&mut h.s, 3);
    back_up(&mut h.s, &h.folder.0).unwrap();
    let older = fs::read(h._at.vault()).unwrap();
    another(&mut h.s, 1);
    back_up(&mut h.s, &h.folder.0).unwrap();
    let newest = fs::read(h.folder.0.join(NEWEST)).unwrap();
    fs::write(h._at.0.join("vault.bak"), older).unwrap();
    fs::remove_file(h._at.vault()).unwrap();
    h.s.answer(Request::UseBackup).unwrap();
    unlock(&mut h.s, MASTER).unwrap();
    assert_eq!(kit(&mut h.s).logins, 3);
    for _ in 0..3 {
        another(&mut h.s, 1); // (soon it has more changes than the backup)
        assert_eq!(back_up(&mut h.s, &h.folder.0).unwrap().file, h.folder.0.join(SECOND));
        assert_eq!(fs::read(h.folder.0.join(NEWEST)).unwrap(), newest);
    }
}

fn delete(s: &mut Session, n: usize) {
    for l in s.list("").unwrap().into_iter().take(n) {
        s.answer(Request::Delete { id: l.id }).unwrap();
    }
}

#[test]
fn many_fewer_logins_keep_the_good_one() {
    let mut h = here("fewer");
    another(&mut h.s, 10);
    back_up(&mut h.s, &h.folder.0).unwrap();
    delete(&mut h.s, 6);
    let mut saved = back_up(&mut h.s, &h.folder.0).unwrap();
    assert_eq!(saved.hold, Some(true));
    for _ in 0..8 {
        another(&mut h.s, 1);
        saved = save(&mut |r| h.s.answer(r), &h.folder.0, saved.hold, false).unwrap();
        assert_eq!((saved.hold, there(&h.folder, PREVIOUS, &h.key)), (Some(true), Some(10)));
    }
    assert_eq!(there(&h.folder, NEWEST, &h.key), Some(12));
    // Also if it isn't known any more that it is to be kept.
    delete(&mut h.s, 8);
    saved = save(&mut |r| h.s.answer(r), &h.folder.0, None, false).unwrap();
    assert_eq!(there(&h.folder, PREVIOUS, &h.key), Some(12), "the better of the two");
    another(&mut h.s, 1);
    assert_eq!(back_up(&mut h.s, &h.folder.0).unwrap().hold, Some(true));
    assert_eq!(saved.hold, Some(true));
    // Until the user says so.
    saved = save(&mut |r| h.s.answer(r), &h.folder.0, saved.hold, true).unwrap();
    assert_eq!(saved.hold, Some(false));
    another(&mut h.s, 1);
    saved = save(&mut |r| h.s.answer(r), &h.folder.0, saved.hold, false).unwrap();
    assert_eq!((saved.hold, there(&h.folder, PREVIOUS, &h.key)), (Some(false), Some(5)));
}

#[test]
fn a_new_recovery_key() {
    let mut h = here("key");
    another(&mut h.s, 2);
    back_up(&mut h.s, &h.folder.0).unwrap();
    let Answer::RecoveryKey(new) = h.s.new_recovery_key(&master()).unwrap() else { panic!() };
    // Nobody has shown the new one yet: one that opens with the old one stays, whatever comes.
    for n in 2..5 {
        back_up(&mut h.s, &h.folder.0).unwrap();
        assert_eq!((there(&h.folder, NEWEST, &new), there(&h.folder, PREVIOUS, &h.key)), (Some(n), Some(2)));
        another(&mut h.s, 1);
    }
    h.s.check_recovery_key(&new).unwrap();
    back_up(&mut h.s, &h.folder.0).unwrap();
    assert_eq!((there(&h.folder, NEWEST, &new), there(&h.folder, PREVIOUS, &new)), (Some(5), Some(4)));

    // Shown before there was a backup with it.
    let Answer::RecoveryKey(newer) = h.s.new_recovery_key(&master()).unwrap() else { panic!() };
    h.s.check_recovery_key(&newer).unwrap();
    back_up(&mut h.s, &h.folder.0).unwrap();
    assert_eq!((names(&h.folder), there(&h.folder, NEWEST, &newer)), (vec![NEWEST.to_owned()], Some(5)));

    // Shown after it, with no other change: the older one goes.
    let Answer::RecoveryKey(last) = h.s.new_recovery_key(&master()).unwrap() else { panic!() };
    back_up(&mut h.s, &h.folder.0).unwrap();
    assert_eq!(names(&h.folder), [PREVIOUS, NEWEST]);
    h.s.check_recovery_key(&last).unwrap();
    back_up(&mut h.s, &h.folder.0).unwrap();
    assert_eq!((names(&h.folder), there(&h.folder, NEWEST, &last)), (vec![NEWEST.to_owned()], Some(5)));
}

#[test]
fn whatever_fails_the_old_ones_stay_whole() {
    let mut h = here("fails");
    for _ in 0..2 {
        another(&mut h.s, 2);
        back_up(&mut h.s, &h.folder.0).unwrap();
    }
    another(&mut h.s, 1);
    let (before, folder) = (files(&h.folder), h.folder.0.clone());
    let good = |h: &mut Here, what: &str| {
        assert_eq!(files(&h.folder), before, "{what}");
        let now = kit(&mut h.s);
        assert!(now.copied.is_some() && now.changes == 1, "{what}: {now:?}");
    };

    // Neither of the two new files can be made.
    for name in [NEWEST, PREVIOUS] {
        let in_the_way = folder.join(format!("{name}.tmp"));
        fs::create_dir_all(in_the_way.join("x")).unwrap();
        // (Windows says "access denied" to that.)
        assert!(matches!(back_up(&mut h.s, &folder), Err(Trouble::Disk(_) | Trouble::ReadOnly)), "{name}");
        fs::remove_dir_all(in_the_way).unwrap();
        good(&mut h, name);
    }
    // The vault gives nothing.
    let none = save(&mut |r| if matches!(r, Request::Copy) { Err(Error::Locked) } else { h.s.answer(r) }, &folder, None, false);
    assert_eq!(none, Err(Trouble::Vault(Error::Locked)));
    good(&mut h, "locked");
    // The stick is pulled out in between. (Windows doesn't rename a folder with an open file in it.)
    #[cfg(unix)]
    {
        let away = folder.with_extension("away");
        let gone = save(&mut |r| { let copy = matches!(r, Request::Copy); let a = h.s.answer(r); if copy { fs::rename(&folder, &away).unwrap(); } a }, &folder, None, false);
        assert!(gone.is_err() && !folder.exists());
        fs::rename(&away, &folder).unwrap();
        let _ = fs::remove_file(folder.join(format!("{NEWEST}.tmp")));
        good(&mut h, "pulled out");
    }
    // A cloud program brings another one in between.
    let newest = folder.join(NEWEST);
    let other = save(&mut |r| { if matches!(r, Request::Copy) { fs::write(&newest, b"from elsewhere").unwrap(); } h.s.answer(r) }, &folder, None, false);
    assert!(matches!(other, Err(Trouble::Disk(_))));
    assert_eq!(fs::read(&newest).unwrap(), b"from elsewhere");
    assert_eq!(there(&h.folder, PREVIOUS, &h.key), Some(4), "the good one is still there");
    // And then it works again, over what an interrupted one left.
    fs::write(&newest, &before[1].1).unwrap();
    fs::write(folder.join(format!("{NEWEST}.tmp")), b"half").unwrap();
    back_up(&mut h.s, &folder).unwrap();
    assert_eq!((names(&h.folder), there(&h.folder, NEWEST, &h.key)), (vec![PREVIOUS.to_owned(), NEWEST.to_owned()], Some(5)));
}

/// With a disk that gets full: WL_SMALL_DISK=FOLDER, an empty one of a few hundred KB (tmpfs).
#[test]
fn a_full_disk() {
    let Some(disk) = std::env::var_os("WL_SMALL_DISK").map(PathBuf::from) else { return };
    let mut h = here("full");
    let (mut best, mut full) = (0, 0);
    for n in 1..200 {
        add(&mut h.s, Login { notes: Secret::new("n".repeat(4000)), ..login(&format!("https://a{n}.test"), "me", "x") });
        match back_up(&mut h.s, &disk) {
            Ok(_) => best = n,
            Err(e) => {
                assert_eq!(e, Trouble::Full);
                full += 1;
            }
        }
        let newest = open_copy(&fs::read(disk.join(NEWEST)).unwrap(), &h.key).unwrap();
        assert_eq!(newest.len(), best);
        if n > 1 {
            open_copy(&fs::read(disk.join(PREVIOUS)).unwrap(), &h.key).unwrap();
        }
        assert!(fs::read_dir(&disk).unwrap().count() <= 2);
    }
    assert!(best > 3 && full > 3, "{best} {full}");
}
