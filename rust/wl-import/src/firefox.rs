//! Firefox and its relatives: logins.json, or logins.db where the newer storage is switched
//! on, with the keys from key4.db (the format of Mozilla's NSS library).

use crate::passwords::{cbc, gcm, text, NeedsHelp, Passwords, SavedLogin, Secret};
use crate::open_copy;
use base64::{engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD}, Engine};
use ring::{digest, hmac, pbkdf2};
use std::{num::NonZeroU32, path::Path};
use zeroize::Zeroizing;

type Bytes = Zeroizing<Vec<u8>>;

/// How a login's name and password are stored.
enum Sealed {
    /// logins.json: each in its own piece.
    Two(String, String),
    /// logins.db: both in one.
    One(String),
}

struct Stored {
    url: String,
    sealed: Sealed,
    created: u64,
    changed: u64,
}

pub fn passwords(dir: &Path, primary: Option<&str>) -> Result<Passwords, NeedsHelp> {
    let stored = stored(dir).map_err(NeedsHelp::Other)?;
    if stored.is_empty() {
        return Err(NeedsHelp::Nothing);
    }
    let keys = keys(dir, primary)?;
    let (mut out, mut own, mut older) = (Passwords::default(), 0, 0);
    for s in stored {
        if s.url.starts_with("moz-pwmngr-fixed-") {
            older += 1;
            continue;
        }
        // (chrome://FirefoxAccounts: the keys of the user's Firefox account, not a website's)
        if s.url.starts_with("chrome:") || s.url.starts_with("moz-") {
            own += 1;
            continue;
        }
        match open(&s.sealed, &keys) {
            Some((username, password)) => out.logins.push(SavedLogin {
                url: s.url,
                username,
                password,
                created: seconds(s.created),
                changed: seconds(s.changed),
                ..Default::default()
            }),
            None => out.unreadable += 1,
        }
    }
    out.left_out("The browser's own entries left out", own);
    out.left_out("Older passwords for an address that has a newer one, left out", older);
    out.left_out("Damaged, or saved with a key that is gone", out.unreadable);
    Ok(out)
}

fn seconds(ms: u64) -> Option<u64> {
    (ms > 0).then_some(ms / 1000)
}

fn stored(dir: &Path) -> Result<Vec<Stored>, String> {
    let json = dir.join("logins.json");
    let db = dir.join("logins.db");
    let newer = std::fs::read_to_string(dir.join("prefs.js"))
        .is_ok_and(|p| p.lines().any(|l| l.starts_with(r#"user_pref("signon.storage.rust.active", true)"#)));
    if db.is_file() && (newer || !json.is_file()) {
        // M is what came from sync, L what was changed here since.
        return open_copy(&db)?.db.rows(
            "SELECT origin, secFields, timeCreated, timePasswordChanged FROM loginsL WHERE is_deleted = 0
             UNION ALL SELECT origin, secFields, timeCreated, timePasswordChanged FROM loginsM WHERE is_overridden = 0",
            None,
            |r| Some(Stored { url: r.text(0)?, sealed: Sealed::One(r.text(1)?), created: r.int(2) as u64, changed: r.int(3) as u64 }),
        );
    }
    if !json.is_file() {
        return Ok(vec![]);
    }
    let all = std::fs::read(&json).map_err(|e| format!("could not read {}: {e}", json.display()))?;
    let all: serde_json::Value = serde_json::from_slice(&all).map_err(|_| "The browser's list of passwords is damaged.")?;
    // (one that was deleted on another device stays in the list, without these)
    let one = |l: &serde_json::Value| {
        let text = |k: &str| l[k].as_str().map(str::to_string);
        Some(Stored {
            url: text("hostname")?,
            sealed: Sealed::Two(text("encryptedUsername")?, text("encryptedPassword")?),
            created: l["timeCreated"].as_u64().unwrap_or(0),
            changed: l["timePasswordChanged"].as_u64().unwrap_or(0),
        })
    };
    Ok(all["logins"].as_array().into_iter().flatten().filter_map(one).collect())
}

/// The keys in key4.db, each with its name.
fn keys(dir: &Path, primary: Option<&str>) -> Result<Vec<(Vec<u8>, Bytes)>, NeedsHelp> {
    let copy = open_copy(&dir.join("key4.db")).map_err(NeedsHelp::Other)?;
    let ask = |sql: &str| copy.db.rows(sql, None, |r| Some((r.bytes(0), r.bytes(1)))).map_err(NeedsHelp::Other);
    let check = ask("SELECT item1, item2 FROM metaData WHERE id = 'password'")?;
    let (salt, check) = check.first().ok_or(NeedsHelp::Other("The browser's file with the keys is not complete.".into()))?;
    let given = primary.unwrap_or("");
    let right = |p: &&str| with_password(check, salt, p).is_some_and(|t| t.as_slice() == b"password-check");
    let password = [given, ""].into_iter().find(right).ok_or(match given {
        "" => NeedsHelp::PrimaryPassword,
        _ => NeedsHelp::WrongPrimaryPassword,
    })?;
    let sealed = ask("SELECT a102, a11 FROM nssPrivate")?;
    Ok(sealed.into_iter().filter_map(|(name, key)| Some((name, with_password(&key, salt, password)?))).collect())
}

fn open(sealed: &Sealed, keys: &[(Vec<u8>, Bytes)]) -> Option<(String, Secret)> {
    match sealed {
        Sealed::Two(name, password) => Some((text(piece(name, keys)?)?.to_string(), text(piece(password, keys)?)?)),
        Sealed::One(both) => {
            #[derive(serde::Deserialize)]
            struct Both {
                u: String,
                p: String,
            }
            // A "compact JWE": kind, (key), nonce, data, check value.
            let parts: Vec<&str> = both.split('.').collect();
            let [kind, "", nonce, data, tag] = parts[..] else { return None };
            let plain = |s: &str| URL_SAFE_NO_PAD.decode(s).ok();
            let (nonce, data) = (plain(nonce)?, [plain(data)?, plain(tag)?].concat());
            let found = keys.iter().filter(|k| k.1.len() == 32).find_map(|k| gcm(&k.1, &nonce, kind.as_bytes(), &data))?;
            let both: Both = serde_json::from_slice(&found).ok()?;
            Some((both.u, both.p.into()))
        }
    }
}

/// One encrypted text of logins.json: (key's name, (method, start value), data).
fn piece(b64: &str, keys: &[(Vec<u8>, Bytes)]) -> Option<Bytes> {
    let raw = STANDARD.decode(b64).ok()?;
    let mut all = Der(&raw).inside(SEQ)?;
    let name = all.take(OCTETS)?;
    let mut method = all.inside(SEQ)?;
    let (kind, iv) = (method.take(OID)?, method.take(OCTETS)?);
    let data = all.take(OCTETS)?;
    let mut fit = keys.iter().filter(|k| k.0 == name);
    match kind {
        DES3_CBC => fit.find_map(|k| cbc::<des::TdesEde3>(&k.1, iv, data)),
        AES256_CBC => fit.find_map(|k| cbc::<aes::Aes256>(&k.1, iv, data)),
        _ => None,
    }
}

const OID: u8 = 6;
const OCTETS: u8 = 4;
const INT: u8 = 2;
const SEQ: u8 = 0x30;
const PBE_SHA1_DES3: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 12, 5, 1, 3];
const PBES2: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 5, 13];
const DES3_CBC: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 3, 7];
const AES256_CBC: &[u8] = &[0x60, 0x86, 0x48, 1, 0x65, 3, 4, 1, 42];

/// Something key4.db keeps under the primary password (which may be empty).
fn with_password(sealed: &[u8], file_salt: &[u8], password: &str) -> Option<Bytes> {
    // Files whose password was set by a newer version have a longer salt and hash with it.
    let hash = match file_salt.len() {
        48 => &digest::SHA384,
        32 => &digest::SHA256,
        _ => &digest::SHA1_FOR_LEGACY_USE_ONLY,
    };
    let salted = Zeroizing::new([file_salt, password.as_bytes()].concat());
    let start = digest::digest(hash, &salted);
    let mut all = Der(sealed).inside(SEQ)?;
    let mut method = all.inside(SEQ)?;
    let (kind, mut with) = (method.take(OID)?, method.inside(SEQ)?);
    let data = all.take(OCTETS)?;
    match kind {
        PBE_SHA1_DES3 => {
            let salt = with.take(OCTETS)?;
            let mut padded = salt.to_vec();
            padded.resize(salt.len().max(20), 0);
            let sha1 = |b: &[u8]| digest::digest(&digest::SHA1_FOR_LEGACY_USE_ONLY, b);
            let key = sha1(&[start.as_ref(), salt].concat());
            let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, key.as_ref());
            let first = hmac::sign(&key, &[&padded, salt].concat());
            let middle = hmac::sign(&key, &padded);
            let second = hmac::sign(&key, &[middle.as_ref(), salt].concat());
            let both = Zeroizing::new([first.as_ref(), second.as_ref()].concat());
            cbc::<des::TdesEde3>(&both[..24], &both[32..], data)
        }
        PBES2 => {
            let mut how = with.inside(SEQ)?;
            how.take(OID)?; // (PBKDF2, the only one used)
            let mut how = how.inside(SEQ)?;
            let (salt, rounds) = (how.take(OCTETS)?, how.take(INT)?);
            // (limited, so that a made-up file can't keep us busy for hours)
            let rounds = rounds.iter().try_fold(0u32, |n, b| n.checked_mul(256)?.checked_add(*b as u32)).filter(|n| *n <= 10_000_000)?;
            let mut key = Zeroizing::new([0u8; 32]);
            pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, NonZeroU32::new(rounds)?, salt, start.as_ref(), &mut key[..]);
            let mut cipher = with.inside(SEQ)?;
            if cipher.take(OID)? != AES256_CBC {
                return None;
            }
            // The start value is these 14 bytes with their own header in front.
            let iv = [&[OCTETS, 14], cipher.take(OCTETS)?].concat();
            cbc::<aes::Aes256>(&key[..], &iv, data)
        }
        _ => None,
    }
}

/// What is left to read of some DER: kind, length, content, one after the other.
struct Der<'a>(&'a [u8]);

impl<'a> Der<'a> {
    fn take(&mut self, kind: u8) -> Option<&'a [u8]> {
        let (head, mut rest) = self.0.split_at_checked(2)?;
        if head[0] != kind {
            return None;
        }
        let mut len = head[1] as usize;
        if len >= 0x80 {
            let (l, r) = rest.split_at_checked(len - 0x80).filter(|(l, _)| (1..=3).contains(&l.len()))?;
            len = l.iter().fold(0, |n, b| n << 8 | *b as usize);
            rest = r;
        }
        let (content, rest) = rest.split_at_checked(len)?;
        self.0 = rest;
        Some(content)
    }
    fn inside(&mut self, kind: u8) -> Option<Der<'a>> {
        self.take(kind).map(Der)
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::{sqlite::Db, TempDir};
    use serde_json::{json, Value};

    /// A profile with what real Firefox versions wrote (tests/real.json): three logins, one of
    /// them the browser's own.
    fn profile(real: &Value) -> TempDir {
        let t = TempDir::new().unwrap();
        let hex = |k: &str| format!("X'{}'", real[k].as_str().unwrap());
        Db::open(&t.0.join("key4.db"), true).unwrap().run(&format!(
            "CREATE TABLE metaData (id PRIMARY KEY, item1, item2); CREATE TABLE nssPrivate (id PRIMARY KEY, a11, a102);
             INSERT INTO metaData VALUES ('password', {}, {}); INSERT INTO nssPrivate VALUES (1, {}, {})",
            hex("salt"), hex("check"), hex("key"), hex("key_name")
        ));
        if let Some(rows) = real["db"].as_array() {
            let db = Db::open(&t.0.join("logins.db"), true).unwrap();
            db.run("CREATE TABLE loginsL (origin, secFields, timeCreated, timePasswordChanged, is_deleted); CREATE TABLE loginsM (origin, secFields, timeCreated, timePasswordChanged, is_overridden)");
            for r in rows {
                db.run(&format!("INSERT INTO loginsL VALUES ('{}', '{}', {}, {}, 0)", r[0].as_str().unwrap(), r[1].as_str().unwrap(), r[2], r[3]));
            }
            // Deleted here; from sync but changed here since; an old double.
            db.run("INSERT INTO loginsL VALUES ('https://gone.test', 'x', 1, 1, 1), ('moz-pwmngr-fixed-1://one.test', 'x', 1, 1, 0); INSERT INTO loginsM VALUES ('https://one.test', 'x', 1, 1, 1)");
            std::fs::write(t.0.join("prefs.js"), "user_pref(\"signon.storage.rust.active\", true);\n").unwrap();
            std::fs::write(t.0.join("logins.json"), "{\"logins\":[]}").unwrap();
        } else {
            std::fs::write(t.0.join("logins.json"), json!({ "logins": real["logins"] }).to_string()).unwrap();
        }
        t
    }

    fn real() -> Value {
        serde_json::from_str::<Value>(include_str!("../tests/real.json")).unwrap()["firefox"].take()
    }

    #[test]
    fn passwords_firefox_itself_saved_are_read() {
        for (version, r) in real().as_object().unwrap() {
            let t = profile(r);
            let primary = if version.contains("primary") {
                assert_eq!(passwords(&t.0, None).unwrap_err(), NeedsHelp::PrimaryPassword, "{version}");
                assert_eq!(passwords(&t.0, Some("open")).unwrap_err(), NeedsHelp::WrongPrimaryPassword, "{version}");
                Some("open sesame")
            } else {
                None
            };
            let p = passwords(&t.0, primary).unwrap_or_else(|e| panic!("{version}: {e:?}"));
            let all: Vec<_> = p.logins.iter().map(|l| (&l.url[..], &l.username[..], &l.password[..])).collect();
            assert_eq!(all, [
                ("https://one.test", "ann", "made-up-1 ü€"),
                ("https://two.test", "bob", "quote \" comma , and a much longer made up password 0123456789"),
            ], "{version}");
            assert_eq!(p.unreadable, 0);
            assert!(p.logins[0].created > Some(1_700_000_000) && p.logins[0].changed < Some(2_000_000_000));
            assert!(p.why[0].contains("own entries"), "{:?}", p.why);
            assert!(!format!("{p:?}").contains("made"));
        }
    }

    #[test]
    fn damaged_files_are_reported() {
        let mut r = real()["162"].take();
        let one = r["logins"][0].clone();
        let mut bad = one.clone();
        bad["encryptedPassword"] = "MEMEEPgAAAAA".into();
        r["logins"] = json!([one, bad, { "hostname": "https://deleted.test", "deleted": true }]);
        let p = passwords(&profile(&r).0, None).unwrap();
        assert_eq!((p.logins.len(), p.unreadable), (1, 1));
        let key = r["key"].as_str().unwrap().to_string();
        r["key"] = key[..key.len() - 20].into(); // (cut short)
        assert_eq!(passwords(&profile(&r).0, None).unwrap().unreadable, 2);
        r["logins"] = json!([]);
        let t = profile(&r);
        assert_eq!(passwords(&t.0, None).unwrap_err(), NeedsHelp::Nothing);
        std::fs::write(t.0.join("logins.json"), "{oops").unwrap();
        assert!(matches!(passwords(&t.0, None).unwrap_err(), NeedsHelp::Other(_)));
    }
}
