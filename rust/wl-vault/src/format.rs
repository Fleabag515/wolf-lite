//! The vault file.
//!
//! ```text
//! "WLVAULT"  version (1 byte)  length of the header (4 bytes, little endian)
//! header (JSON, readable: numbers, salts and the two wrapped copies of the vault key)
//! nonce (24 bytes)  inside (JSON, encrypted)  SHA-256 of everything before it
//! ```
//!
//! The inside is the logins, the recovery key, and when it was last checked and copied
//! ([`Inside`]). It is encrypted with the vault key, which is random. It is in the header twice:
//! wrapped by the master password together with the secret of this computer, and wrapped by the
//! recovery key. Everything before the nonce goes into the seal of the inside, so none of it
//! can be changed unnoticed. The checksum is no protection; it tells a broken disk from a
//! wrong master password.

use crate::crypto::{self, Kdf, Key, NONCE};
use crate::types::{Error, Login, OldPassword, Secret};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

pub const VERSION: u8 = 1;
const MAGIC: &[u8] = b"WLVAULT";
const START: usize = MAGIC.len() + 1 + 4;
/// The longest file that is read or written.
pub const LARGEST: usize = 32 * 1024 * 1024;

/// Bytes, as text in JSON.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hex<const N: usize>(pub [u8; N]);

impl<const N: usize> Serialize for Hex<N> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&hex(&self.0))
    }
}

impl<'de, const N: usize> Deserialize<'de> for Hex<N> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        unhex(&String::deserialize(d)?).map(Hex).ok_or_else(|| serde::de::Error::custom("not hex"))
    }
}

pub fn hex(bytes: &[u8]) -> String {
    let digit = |d: u8| char::from_digit(d as u32, 16).unwrap();
    bytes.iter().flat_map(|b| [digit(b >> 4), digit(b & 15)]).collect()
}

pub fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let text = text.as_bytes();
    if text.len() != 2 * N {
        return None;
    }
    let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut bytes = [0; N];
    for (b, two) in bytes.iter_mut().zip(text.chunks(2)) {
        *b = digit(two[0])? << 4 | digit(two[1])?;
    }
    Some(bytes)
}

/// The vault key, encrypted.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wrapped {
    nonce: Hex<NONCE>,
    key: Hex<48>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Header {
    /// Of this vault, random.
    pub id: Hex<16>,
    pub kdf: Kdf,
    pub salt: Hex<16>,
    /// Which secret of a computer the master password goes with. Says nothing about it.
    pub device: Hex<8>,
    master: Wrapped,
    recovery: Wrapped,
}

pub fn device_id(secret: &Key) -> Result<Hex<8>, Error> {
    let id = crypto::derive(b"", secret.bytes(), b"wolflite-vault device id")?;
    Ok(Hex(id.bytes()[..8].try_into().unwrap()))
}

impl Header {
    pub fn new(kdf: Kdf, master: &Secret, device: &Key, recovery: &Key, vault: &Key) -> Result<Self, Error> {
        let empty = Wrapped { nonce: Hex([0; NONCE]), key: Hex([0; 48]) };
        let mut header = Header {
            id: Hex(crypto::random()?),
            kdf,
            salt: Hex([0; 16]),
            device: Hex([0; 8]),
            master: empty.clone(),
            recovery: empty,
        };
        header.set_master(kdf, master, device, vault)?;
        header.set_recovery(recovery, vault)?;
        Ok(header)
    }

    pub fn set_master(&mut self, kdf: Kdf, master: &Secret, device: &Key, vault: &Key) -> Result<(), Error> {
        self.kdf = kdf;
        self.salt = Hex(crypto::random()?);
        self.device = device_id(device)?;
        let by = kdf.key(master, &self.salt.0, device)?;
        self.master = wrap(&by, &self.about_master(), vault)?;
        Ok(())
    }

    pub fn set_recovery(&mut self, recovery: &Key, vault: &Key) -> Result<(), Error> {
        self.recovery = wrap(&self.recovery_key(recovery)?, &self.about_recovery(), vault)?;
        Ok(())
    }

    /// The vault key, if the master password is right.
    pub fn open_master(&self, master: &Secret, device: &Key) -> Result<Option<Key>, Error> {
        unwrap(&self.kdf.key(master, &self.salt.0, device)?, &self.about_master(), &self.master)
    }

    pub fn open_recovery(&self, recovery: &Key) -> Result<Option<Key>, Error> {
        unwrap(&self.recovery_key(recovery)?, &self.about_recovery(), &self.recovery)
    }

    /// Do both open with the same recovery key?
    pub fn same_recovery(&self, other: &Header) -> bool {
        self.id == other.id && self.recovery == other.recovery
    }

    /// Another one for each recovery key. Says nothing about it.
    pub fn recovery_mark(&self) -> String {
        hex(&self.recovery.nonce.0[..8])
    }

    fn recovery_key(&self, recovery: &Key) -> Result<Key, Error> {
        crypto::derive(&self.id.0, recovery.bytes(), b"wolflite-vault recovery key")
    }

    fn about_master(&self) -> Vec<u8> {
        let mut about = b"wolflite-vault wrapped by master".to_vec();
        for part in [&self.id.0[..], &self.salt.0, &self.device.0] {
            about.extend_from_slice(part);
        }
        for n in [self.kdf.m_kib, self.kdf.t, self.kdf.p] {
            about.extend_from_slice(&n.to_le_bytes());
        }
        about
    }

    fn about_recovery(&self) -> Vec<u8> {
        [b"wolflite-vault wrapped by recovery", &self.id.0[..]].concat()
    }
}

fn wrap(by: &Key, about: &[u8], vault: &Key) -> Result<Wrapped, Error> {
    let nonce = crypto::random()?;
    let mut key = Vec::with_capacity(48); // (so that it isn't moved, which would leave a copy)
    key.extend_from_slice(vault.bytes());
    crypto::seal(by, &nonce, about, &mut key)?;
    Ok(Wrapped { nonce: Hex(nonce), key: Hex(key.try_into().expect("32 + 16 bytes")) })
}

fn unwrap(by: &Key, about: &[u8], wrapped: &Wrapped) -> Result<Option<Key>, Error> {
    match crypto::open(by, &wrapped.nonce.0, about, wrapped.key.0.to_vec()) {
        Some(mut key) => Key::take(&mut key).map(Some),
        None => Ok(None),
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub title: String,
    pub urls: Vec<String>,
    pub username: String,
    pub password: Secret,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub totp: Option<Secret>,
    #[serde(default)]
    pub notes: Secret,
    pub created: u64,
    pub changed: u64,
    #[serde(default)]
    pub history: Vec<OldPassword>,
}

impl Login {
    /// Is all of it in there?
    pub(crate) fn is_in(&self, e: &Entry) -> bool {
        self.username == e.username
            && self.password == e.password
            && self.urls.iter().all(|u| e.urls.contains(u))
            && self.totp.as_ref().is_none_or(|t| t.is_empty() || e.totp.as_ref() == Some(t))
            && e.notes.expose().contains(self.notes.expose())
            && self.history.iter().all(|h| e.history.contains(h))
    }
}

/// What is encrypted.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inside {
    pub logins: Vec<Entry>,
    /// The recovery key as text, so that it can be shown again.
    pub recovery: Secret,
    /// When the user last showed that they have it, in seconds since 1970.
    pub key_checked: Option<u64>,
    /// When the last copy to keep elsewhere was made, and the changes since then.
    pub copied: Option<u64>,
    pub changes: u64,
    /// Every change there ever was, a new master password or recovery key too.
    #[serde(default)]
    pub edits: u64,
    /// Random, and another one each time the vault goes on from an older state (restored from a
    /// copy, say). Two files with the same one are an earlier and a later state of one vault.
    #[serde(default)]
    pub line: String,
}

impl Inside {
    pub fn changed(&mut self, n: u64) {
        self.changes += n;
        self.edits += n;
    }

    pub fn new(recovery: &Key) -> Self {
        Self { logins: Vec::new(), recovery: crypto::recovery_to_text(recovery), key_checked: None, copied: None, changes: 0, edits: 0, line: String::new() }
    }
}

/// A file whose outside is fine. Whether its inside is, only the vault key tells.
#[derive(Debug)]
pub struct Sealed {
    pub header: Header,
    /// Everything before the nonce, as it is in the file.
    start: Vec<u8>,
    nonce: [u8; NONCE],
    inside: Vec<u8>,
}

/// What a header may ask for at least. (Tests would take minutes with the real numbers.)
const LEAST: Kdf = if cfg!(test) { Kdf { m_kib: 64, t: 1, p: 1 } } else { Kdf::LEAST };

impl Sealed {
    pub fn parse(file: &[u8]) -> Result<Self, Error> {
        if file.len() > LARGEST {
            return Err(Error::TooLarge);
        }
        if file.len() < START + NONCE + crypto::TAG + 32 || !file.starts_with(MAGIC) {
            return Err(Error::Damaged);
        }
        match file[MAGIC.len()] {
            VERSION => {}
            0 => return Err(Error::Damaged),
            _ => return Err(Error::Unsupported),
        }
        let (rest, sum) = file.split_at(file.len() - 32);
        if Sha256::digest(rest)[..] != *sum {
            return Err(Error::Damaged);
        }
        let header = u32::from_le_bytes(rest[START - 4..START].try_into().unwrap()) as usize;
        let end = START.checked_add(header).filter(|e| e + NONCE + crypto::TAG <= rest.len()).ok_or(Error::Damaged)?;
        let (start, sealed) = rest.split_at(end);
        let header: Header = serde_json::from_slice(&start[START..]).map_err(|_| Error::Damaged)?;
        if !header.kdf.fits(&LEAST) {
            return Err(Error::Damaged);
        }
        let (nonce, inside) = sealed.split_at(NONCE);
        Ok(Self { header, start: start.to_vec(), nonce: nonce.try_into().unwrap(), inside: inside.to_vec() })
    }

    pub fn inside(&self, vault: &Key) -> Result<Inside, Error> {
        let inside = crypto::open(vault, &self.nonce, &self.start, self.inside.clone()).ok_or(Error::Damaged)?;
        serde_json::from_slice(&inside).map_err(|_| Error::Damaged)
    }
}

/// The whole file.
pub fn file(header: &Header, vault: &Key, inside: &Inside) -> Result<Vec<u8>, Error> {
    let header = serde_json::to_vec(header).expect("plain data");
    let mut file = MAGIC.to_vec();
    file.push(VERSION);
    file.extend_from_slice(&(header.len() as u32).to_le_bytes());
    file.extend_from_slice(&header);
    let nonce: [u8; NONCE] = crypto::random()?;
    let mut inside = json(inside, crypto::TAG);
    crypto::seal(vault, &nonce, &file, &mut inside)?;
    file.extend_from_slice(&nonce);
    file.extend_from_slice(&inside);
    let sum = Sha256::digest(&file);
    file.extend_from_slice(&sum);
    if file.len() > LARGEST {
        return Err(Error::TooLarge);
    }
    Ok(file)
}

/// As JSON, in memory that is wiped afterwards, with room for `more` bytes. It is measured
/// first: memory that grows leaves copies behind.
pub fn json<T: Serialize>(what: &T, more: usize) -> Zeroizing<Vec<u8>> {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    serde_json::to_writer(&mut count, what).expect("plain data");
    let mut bytes = Zeroizing::new(Vec::with_capacity(count.0 + more));
    serde_json::to_writer(&mut *bytes, what).expect("plain data");
    bytes
}
