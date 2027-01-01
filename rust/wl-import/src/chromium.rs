//! Chrome and its relatives: the "Login Data" file, each password encrypted on its own. The
//! first three letters say how: v10 and v11 on Linux, v10 and v20 on Windows.

use crate::passwords::{cbc, gcm, text, NeedsHelp, Passwords, SavedLogin, Secret};
use crate::{open_copy, webkit_to_unix, Source};
use std::collections::HashMap;
use std::path::Path;

struct Stored {
    url: String,
    username: String,
    password: Vec<u8>,
    note: Vec<u8>,
    created: i64,
    changed: i64,
}

/// What opens them, looked up only when something needs it.
enum Keys {
    Linux { from_keyring: Vec<Secret> },
    Windows { key: Option<zeroize::Zeroizing<Vec<u8>>> },
}

pub fn passwords(source: &Source, dir: &Path) -> Result<Passwords, NeedsHelp> {
    let (stored, never) = stored(dir).map_err(NeedsHelp::Other)?;
    if stored.is_empty() {
        return Err(NeedsHelp::Nothing);
    }
    let kind = |k: &[u8]| stored.iter().any(|s| s.password.starts_with(k));
    let export = || NeedsHelp::ExportFile { how: export_steps(source) };
    let keys = if cfg!(windows) {
        // v20 is tied to the browser itself, so that no other program reads them. That is
        // the browser's promise to the user, and we keep to it.
        if kind(b"v20") {
            return Err(export());
        }
        Keys::Windows { key: windows_key(dir) }
    } else if cfg!(target_os = "macos") {
        return Err(export());
    } else {
        let from_keyring = if kind(b"v11") { crate::keyring::secrets(applications(&source.id))? } else { vec![] };
        if kind(b"v11") && from_keyring.is_empty() {
            return Err(export()); // (in KDE's wallet, or the keyring was reset)
        }
        Keys::Linux { from_keyring }
    };
    let mut out = read(stored, &keys);
    if out.logins.is_empty() && out.unreadable > 0 {
        return Err(export());
    }
    out.left_out("Sites set to never save a password, left out", never);
    Ok(out)
}

fn read(stored: Vec<Stored>, keys: &Keys) -> Passwords {
    let keys = ready(keys, &stored);
    let (mut out, mut none, mut notes) = (Passwords::default(), 0, 0);
    for s in stored {
        let Some(password) = open(&s.password, &keys) else {
            out.unreadable += 1;
            continue;
        };
        if password.is_empty() {
            none += 1; // ("Sign in with …", or only the name was saved)
            continue;
        }
        let note = open(&s.note, &keys);
        notes += note.is_none() as usize;
        let login = SavedLogin {
            url: s.url,
            username: s.username,
            password,
            notes: note.unwrap_or_default(),
            created: Some(webkit_to_unix(s.created)).filter(|t| *t > 0),
            changed: Some(webkit_to_unix(s.changed)).filter(|t| *t > 0),
            ..Default::default()
        };
        // The same one can be both on this computer and in the account.
        let same = |l: &SavedLogin| l.url == login.url && l.username == login.username && l.password == login.password;
        if !out.logins.iter().any(same) {
            out.logins.push(login);
        }
    }
    out.left_out("Entries without a password left out", none);
    out.left_out("Notes that could not be read", notes);
    out.left_out("Encrypted with a key that is not on this computer", out.unreadable);
    out
}

/// Every saved login, and how many sites are on the "never save" list.
fn stored(dir: &Path) -> Result<(Vec<Stored>, usize), String> {
    let (mut all, mut never) = (vec![], 0);
    for file in ["Login Data", "Login Data For Account"] {
        let file = dir.join(file);
        if !file.is_file() {
            continue;
        }
        let db = open_copy(&file).map_err(|e| format!("{e}. If the browser is open, close it and try again."))?;
        let db = &db.db;
        // (older versions have no notes)
        let notes: HashMap<i64, Vec<u8>> = db.rows("SELECT parent_id, value FROM password_notes", None, |r| Some((r.int(0), r.bytes(1)))).unwrap_or_default().into_iter().collect();
        let ask = |changed: &str| {
            db.rows(
                &format!("SELECT COALESCE(NULLIF(origin_url, ''), signon_realm), username_value, password_value, date_created, {changed}, id, blacklisted_by_user FROM logins"),
                None,
                |r| {
                    let s = Stored {
                        url: r.text(0)?,
                        username: r.text(1).unwrap_or_default(),
                        password: r.bytes(2),
                        note: notes.get(&r.int(5)).cloned().unwrap_or_default(),
                        created: r.int(3),
                        changed: r.int(4),
                    };
                    Some((s, r.int(6) != 0))
                },
            )
        };
        // (and very old ones don't say when it was changed, nor number their rows)
        let rows = ask("date_password_modified").or_else(|_| ask("0"))?;
        for (s, blocked) in rows {
            if blocked { never += 1 } else { all.push(s) }
        }
    }
    Ok((all, never))
}

/// The keys, made from what was found.
struct Ready {
    v10: Vec<[u8; 16]>,
    v11: Vec<[u8; 16]>,
    windows: Option<Vec<u8>>,
}

fn ready(keys: &Keys, stored: &[Stored]) -> Ready {
    match keys {
        Keys::Windows { key } => Ready { v10: vec![], v11: vec![], windows: Some(key.as_ref().map(|k| k.to_vec()).unwrap_or_default()) },
        Keys::Linux { from_keyring } => {
            // Some versions once used an empty one by mistake.
            let mut v11: Vec<_> = from_keyring.iter().map(|s| linux_key(s)).chain([linux_key("")]).collect();
            // A wrong key can seem to fit now and then, so the one that opens the most goes first.
            v11.sort_by_cached_key(|k| std::cmp::Reverse(stored.iter().filter(|s| s.password.starts_with(b"v11") && linux_open(&s.password[3..], k).is_some()).count()));
            Ready { v10: vec![linux_key("peanuts"), linux_key("")], v11, windows: None }
        }
    }
}

fn linux_key(secret: &str) -> [u8; 16] {
    let mut key = [0; 16];
    ring::pbkdf2::derive(ring::pbkdf2::PBKDF2_HMAC_SHA1, std::num::NonZeroU32::MIN, b"saltysalt", secret.as_bytes(), &mut key);
    key
}

fn linux_open(data: &[u8], key: &[u8; 16]) -> Option<Secret> {
    text(cbc::<aes::Aes128>(key, &[b' '; 16], data)?)
}

fn open(data: &[u8], keys: &Ready) -> Option<Secret> {
    if data.is_empty() {
        return Some(Secret::default());
    }
    // (only cookies have a hash in front of the text since 2024, not these)
    match (data.get(..3).unwrap_or(data), &keys.windows) {
        (b"v10", None) => keys.v10.iter().find_map(|k| linux_open(&data[3..], k)),
        (b"v11", None) => keys.v11.iter().find_map(|k| linux_open(&data[3..], k)),
        (b"v10", Some(key)) => {
            let (nonce, data) = data[3..].split_at_checked(12)?;
            text(gcm(key, nonce, b"", data)?)
        }
        ([b'v', b'0'..=b'9', b'0'..=b'9'], _) => None,
        // From before there was a mark: Windows' own protection, or plain text on Linux.
        (_, Some(_)) => text(windows_unprotect(data)?),
        (_, None) => text(data.to_vec().into()),
    }
}

/// The key in "Local State", which Windows hands out to programs of the same user.
fn windows_key(dir: &Path) -> Option<zeroize::Zeroizing<Vec<u8>>> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let state = [Some(dir), dir.parent()].into_iter().flatten().find_map(|d| std::fs::read(d.join("Local State")).ok())?;
    let state: serde_json::Value = serde_json::from_slice(&state).ok()?;
    let key = STANDARD.decode(state["os_crypt"]["encrypted_key"].as_str()?).ok()?;
    windows_unprotect(key.strip_prefix(b"DPAPI")?)
}

#[cfg(not(windows))]
fn windows_unprotect(_: &[u8]) -> Option<zeroize::Zeroizing<Vec<u8>>> {
    None
}

#[cfg(windows)]
fn windows_unprotect(data: &[u8]) -> Option<zeroize::Zeroizing<Vec<u8>>> {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    #[repr(C)]
    struct Blob {
        len: u32,
        data: *mut u8,
    }
    #[link(name = "crypt32")]
    extern "system" {
        fn CryptUnprotectData(data: *const Blob, name: *mut *mut u16, extra: *const Blob, reserved: *const c_void, prompt: *const c_void, flags: u32, out: *mut Blob) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(p: *mut c_void) -> *mut c_void;
    }
    const NO_QUESTIONS: u32 = 1;
    let blob = Blob { len: data.len().try_into().ok()?, data: data.as_ptr() as *mut u8 };
    let mut out = Blob { len: 0, data: null_mut() };
    unsafe {
        if CryptUnprotectData(&blob, null_mut(), null(), null(), null(), NO_QUESTIONS, &mut out) == 0 || out.data.is_null() {
            return None;
        }
        let found = std::slice::from_raw_parts_mut(out.data, out.len as usize);
        let copy = found.to_vec().into();
        zeroize::Zeroize::zeroize(found);
        LocalFree(out.data.cast());
        Some(copy)
    }
}

/// The names a browser's key can have in the keyring; several relatives kept the one they
/// were made from. The browser's own name comes first.
fn applications(id: &str) -> &'static [&'static str] {
    match id.split('-').next().unwrap_or(id) {
        "chrome" => &["chrome"],
        "chromium" => &["chromium"],
        "brave" => &["brave"],
        "edge" => &["microsoft-edge", "chromium", "chrome"],
        "vivaldi" => &["vivaldi", "chrome", "chromium"],
        _ => &["opera", "chromium", "chrome"],
    }
}

fn export_steps(source: &Source) -> String {
    let name = &source.name;
    let place = match source.id.split('-').next().unwrap_or("") {
        "edge" => "open its menu, then Settings, then Passwords. Use the … menu there and pick Export passwords".to_string(),
        "opera" | "operagx" => "go to opera://password-manager/settings and, next to Export passwords, click Download file".into(),
        id => format!("go to {}://password-manager/settings and, next to Export passwords, click Download file", if id == "chromium" { "chrome" } else { id }),
    };
    format!("{name} doesn't let other programs read its passwords here. In {name}, {place}. Save the file, then choose it here. Delete the file afterwards: anyone who opens it can read your passwords.")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::sqlite::Db;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|b| format!("{b:02x}")).collect()
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }
    fn source(id: &str) -> Source {
        Source { id: id.into(), name: "Google Chrome".into(), firefox: false, profiles: vec![] }
    }

    /// A "Login Data" with (address, name, password, note, never save).
    fn login_data(file: &Path, rows: &[(&str, &str, &[u8], &[u8], bool)]) {
        let db = Db::open(file, true).unwrap();
        db.run("CREATE TABLE logins (origin_url VARCHAR NOT NULL, username_value VARCHAR, password_value BLOB, signon_realm VARCHAR NOT NULL,
                date_created INTEGER NOT NULL, blacklisted_by_user INTEGER NOT NULL, date_password_modified INTEGER NOT NULL DEFAULT 0, id INTEGER PRIMARY KEY AUTOINCREMENT);
                CREATE TABLE password_notes (id INTEGER PRIMARY KEY, parent_id INTEGER, key VARCHAR, value BLOB)");
        for (i, (url, name, password, note, never)) in rows.iter().enumerate() {
            db.run(&format!("INSERT INTO logins VALUES ('{url}', '{name}', X'{}', '{url}', 13443240536983016, {}, 13443240536983016, {})", hex(password), *never as u8, i + 1));
            if !note.is_empty() {
                db.run(&format!("INSERT INTO password_notes (parent_id, key, value) VALUES ({}, '', X'{}')", i + 1, hex(note)));
            }
        }
    }

    #[test]
    #[cfg(all(unix, not(target_os = "macos")))]
    fn passwords_chromium_itself_saved_are_read() {
        let t = crate::TempDir::new().unwrap();
        let real: serde_json::Value = serde_json::from_str(include_str!("../tests/real.json")).unwrap();
        let of = |kind: &str, what: &str| unhex(real["chromium"][kind][what].as_str().unwrap());
        login_data(&t.0.join("Login Data"), &[
            ("https://one.test/login", "ann", &of("v10", "one"), &of("v10", "note"), false),
            ("https://two.test/", "bob", &of("v10", "two"), b"", false),
            ("https://never.test/", "", b"", b"", true),
            ("https://with-google.test/", "cy", b"", b"", false),
            ("https://broken.test/", "dee", b"v10notsixteenbytes", b"", false),
            ("https://portal.test/", "eve", b"v12somethingelse", b"", false),
        ]);
        login_data(&t.0.join("Login Data For Account"), &[
            ("https://one.test/login", "ann", &of("v10", "one"), b"", false),
            ("https://old.test/", "flo", b"from before encryption", b"", false),
        ]);
        let p = passwords(&source("chrome"), &t.0).unwrap();
        let all: Vec<_> = p.logins.iter().map(|l| (&l.url[..], &l.username[..], &l.password[..], &l.notes[..])).collect();
        assert_eq!(all, [
            ("https://one.test/login", "ann", "made-up-1 ü€", "a note\nwith \"two\" lines"),
            ("https://two.test/", "bob", "a much longer made up password 0123456789, yes", ""),
            ("https://old.test/", "flo", "from before encryption", ""),
        ]);
        assert_eq!((p.logins[0].created, p.logins[0].changed), (Some(1_798_766_936), Some(1_798_766_936)));
        assert_eq!(p.unreadable, 2);
        assert!(p.why.iter().any(|w| w.contains("never save") && w.ends_with(": 1")), "{:?}", p.why);
        assert!(!format!("{p:?}").contains("made"), "{p:?}");

        // v11, with the key the keyring had, next to one that doesn't fit.
        let stored = |what| Stored { url: "https://one.test/".into(), username: "ann".into(), password: of("v11", what), note: of("v11", "note"), created: 0, changed: 0 };
        let found = real["chromium"]["v11"]["keyring"].as_str().unwrap();
        let p = read(vec![stored("one"), stored("two")], &Keys::Linux { from_keyring: vec!["another".into(), found.into()] });
        assert_eq!(&p.logins[0].password[..], "made-up-1 ü€");
        assert_eq!(&p.logins[1].password[..], "a much longer made up password 0123456789, yes");
        assert!(p.logins[0].notes.starts_with("a note"));
        let p = read(vec![stored("two")], &Keys::Linux { from_keyring: vec!["another".into()] });
        assert_eq!((p.logins.len(), p.unreadable), (0, 1));
    }

    #[test]
    fn windows_v10_is_opened_and_v20_is_not() {
        use ring::aead::*;
        let key = [7u8; 32];
        let seal = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &key).unwrap());
        let mut data = b"made-up-win".to_vec();
        seal.seal_in_place_append_tag(Nonce::assume_unique_for_key([9; 12]), Aad::empty(), &mut data).unwrap();
        let ready = |k: &[u8]| Ready { v10: vec![], v11: vec![], windows: Some(k.to_vec()) };
        let blob = [b"v10", &[9u8; 12][..], &data].concat();
        assert_eq!(&open(&blob, &ready(&key)).unwrap()[..], "made-up-win");
        assert!(open(&blob, &ready(&[8; 32])).is_none());
        assert!(open(&blob, &ready(&[])).is_none());
        assert!(open(&[b"v20", &blob[3..]].concat(), &ready(&key)).is_none());
        assert!(export_steps(&source("chrome")).contains("chrome://password-manager/settings"));
    }

    #[test]
    fn nothing_saved_is_said() {
        let t = crate::TempDir::new().unwrap();
        assert_eq!(passwords(&source("chrome"), &t.0).unwrap_err(), NeedsHelp::Nothing);
        login_data(&t.0.join("Login Data"), &[("https://never.test/", "", b"", b"", true)]);
        assert_eq!(passwords(&source("chrome"), &t.0).unwrap_err(), NeedsHelp::Nothing);
    }

    #[test]
    #[cfg(windows)]
    fn nonsense_is_not_unprotected() {
        assert!(windows_unprotect(b"nonsense").is_none());
    }
}
