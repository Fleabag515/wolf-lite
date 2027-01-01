//! The passwords another browser has saved: what comes out, and which reader to ask.

use crate::{chromium, firefox, Profile, Source};
use std::fmt;
use zeroize::Zeroizing;

/// Text that must not show up in messages. It reads as a `&str`, prints as dots, and is
/// wiped from memory when dropped.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secret(Zeroizing<String>);

impl From<String> for Secret {
    fn from(s: String) -> Self {
        Secret(Zeroizing::new(s))
    }
}
impl From<&str> for Secret {
    fn from(s: &str) -> Self {
        s.to_string().into()
    }
}
impl std::ops::Deref for Secret {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}
impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(if self.is_empty() { "(empty)" } else { "•••" })
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SavedLogin {
    /// Usually https://…, but it can be empty, android://… or anything else the source had:
    /// check it before filling in a password there.
    pub url: String,
    /// The entry's other addresses, if it has several.
    pub more_urls: Vec<String>,
    pub username: String,
    pub password: Secret,
    pub title: String,
    pub notes: Secret,
    /// An otpauth:// address or the bare key for one-time codes.
    pub totp: Option<Secret>,
    /// Seconds since 1970.
    pub created: Option<u64>,
    pub changed: Option<u64>,
}

#[derive(Debug, Clone, Default)]
pub struct Passwords {
    pub logins: Vec<SavedLogin>,
    /// Saved passwords that are there but could not be read.
    pub unreadable: usize,
    /// What was left out and why, one plain sentence each.
    pub why: Vec<String>,
}

impl Passwords {
    pub(crate) fn left_out(&mut self, what: &str, count: usize) {
        if count > 0 {
            self.why.push(format!("{what}: {count}"));
        }
    }
}

/// Why there are no passwords yet, and so what to ask of the user.
#[derive(Debug, Clone, PartialEq)]
pub enum NeedsHelp {
    /// Firefox protects them with a primary password: ask for it and try again.
    PrimaryPassword,
    WrongPrimaryPassword,
    /// The system's keyring stayed locked (the user may have closed its question).
    KeyringLocked,
    /// The browser keeps them to itself: these steps save a file for `passwords_from_file`.
    ExportFile { how: String },
    /// It has no saved passwords.
    Nothing,
    Other(String),
}

/// The saved passwords of a profile from `scan()`, by the same names `load()` takes. This may
/// wait for the user to answer the system's question to unlock the keyring, so don't call it
/// where it holds up the window.
pub fn passwords(source: &str, profile: &str, primary_password: Option<&str>) -> Result<Passwords, NeedsHelp> {
    let missing = || NeedsHelp::Other("This browser or profile is no longer there.".into());
    let src = crate::scan().into_iter().find(|s| s.id == source).ok_or_else(missing)?;
    let prof = src.profiles.iter().find(|p| p.id == profile).ok_or_else(missing)?;
    passwords_in(&src, prof, primary_password)
}

/// The same for a source and profile already at hand.
pub fn passwords_in(source: &Source, profile: &Profile, primary_password: Option<&str>) -> Result<Passwords, NeedsHelp> {
    if source.firefox {
        firefox::passwords(&profile.dir, primary_password)
    } else {
        chromium::passwords(source, &profile.dir)
    }
}

/// Decrypt CBC blocks and take the padding off. None if they don't fit the key.
pub(crate) fn cbc<C>(key: &[u8], iv: &[u8], data: &[u8]) -> Option<Zeroizing<Vec<u8>>>
where
    C: aes::cipher::BlockCipher + aes::cipher::BlockDecryptMut + aes::cipher::KeyInit,
{
    use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
    let d = cbc::Decryptor::<C>::new_from_slices(key, iv).ok()?;
    let mut buf = Zeroizing::new(data.to_vec());
    let n = d.decrypt_padded_mut::<Pkcs7>(&mut buf).ok()?.len();
    buf.truncate(n);
    Some(buf)
}

/// Decrypt AES-256-GCM; `data` ends in its check value, so a wrong key always gives None.
pub(crate) fn gcm(key: &[u8], nonce: &[u8], also: &[u8], data: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
    let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).ok()?);
    let mut buf = Zeroizing::new(data.to_vec());
    let n = key.open_in_place(Nonce::try_assume_unique_for_key(nonce).ok()?, Aad::from(also), &mut buf).ok()?.len();
    buf.truncate(n);
    Some(buf)
}

pub(crate) fn text(bytes: Zeroizing<Vec<u8>>) -> Option<Secret> {
    std::str::from_utf8(&bytes).ok().map(Secret::from)
}
