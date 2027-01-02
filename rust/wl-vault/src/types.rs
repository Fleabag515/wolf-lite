//! What goes in and out of the vault.

use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::fmt;
use zeroize::{Zeroize, ZeroizeOnDrop};

/// Text that is wiped from memory when it is dropped, and that `{:?}` doesn't show.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }
    /// The text itself. Keep it for as short as possible.
    pub fn expose(&self) -> &str {
        &self.0
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(…)")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// There is no vault yet.
    None,
    Locked,
    Unlocked,
    /// There is one, but the file is broken. See [`crate::Vault::use_backup`].
    Damaged,
    /// A newer LiteWolf made it.
    Unsupported,
}

/// Who keeps the vault.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protection {
    /// The service, which has a system account of its own: no other program of this user gets
    /// at the file, nor at the memory of who opens it.
    Service,
    /// This process. The file is encrypted, but every program of this user can copy it, and,
    /// where the system allows it, read the memory of this process while the vault is unlocked.
    InProcess,
}

/// How the secret of this computer is kept. A copied vault file can't be opened without it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKey {
    /// Encrypted by the computer's security chip and a key of the system.
    Tpm,
    /// Encrypted by a key of the system, which only root can read.
    Host,
    /// A file, which only root (the service) or only this user (without it) can read.
    File,
    /// Encrypted by Windows for this user.
    Dpapi,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub state: State,
    pub protection: Protection,
    pub device_key: DeviceKey,
}

/// One login with everything in it: to add, to import, and what an export gives.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Login {
    pub title: String,
    pub urls: Vec<String>,
    pub username: String,
    pub password: Secret,
    /// The secret for one-time codes (base32, or an otpauth:// address), as it was given.
    pub totp: Option<Secret>,
    pub notes: Secret,
    /// Seconds since 1970. `None` when adding means now.
    pub created: Option<u64>,
    pub changed: Option<u64>,
    /// The passwords before this one, newest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<OldPassword>,
}

/// What a list shows of a login. No secrets in it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    pub id: String,
    pub title: String,
    pub urls: Vec<String>,
    pub username: String,
    pub has_totp: bool,
    pub has_notes: bool,
    pub created: u64,
    pub changed: u64,
}

/// How well a login fits a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Match {
    /// It was saved for this very host.
    Same,
    /// It was saved for another host of the same site (`www.a.test`, `login.a.test`). Ask
    /// before it is filled in, and say both names.
    OtherHost,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteLogin {
    pub login: Summary,
    pub fits: Match,
}

/// What a password is wanted for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    /// To be filled into the page at `origin` (the address of the frame that has the field, as
    /// the engine says it, never as the page does). Refused if the login isn't for it.
    /// `other_host_ok`: the user was asked about [`Match::OtherHost`] and said yes.
    Fill { origin: String, other_host_ok: bool },
    Show,
    Copy,
}

/// The rest of a login, for the page that edits it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Details {
    pub totp: Option<Secret>,
    pub notes: Secret,
    /// The passwords before this one, newest first.
    pub history: Vec<OldPassword>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OldPassword {
    pub password: Secret,
    /// Until when it was the password, in seconds since 1970.
    pub until: u64,
}

/// What to change; `None` leaves it as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Change {
    pub title: Option<String>,
    pub urls: Option<Vec<String>>,
    pub username: Option<String>,
    pub password: Option<Secret>,
    /// An empty one takes it away.
    pub totp: Option<Secret>,
    pub notes: Option<Secret>,
}

/// How sure it is that the passwords can be brought back.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recovery {
    /// When the user last showed that they have the recovery key, in seconds since 1970.
    pub key_checked: Option<u64>,
    /// When the last encrypted copy was made, and how much was changed since then.
    pub copied: Option<u64>,
    pub changes: u64,
    pub logins: usize,
    /// Another one whenever there is something new to back up.
    pub state: String,
    /// Another one when the recovery key is new, or was shown to be there.
    pub key_state: String,
}

/// What a file is to this vault, as far as a backup must know before it takes its place.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Compared {
    /// It is of this vault, and whole.
    pub same_vault: bool,
    /// An earlier state of this vault, or the one it has now.
    pub earlier: bool,
    /// Every login in it is in this vault too, as it is there or newer.
    pub contained: bool,
    /// Nothing was changed since.
    pub up_to_date: bool,
    /// It opens with the recovery key that the vault has now.
    pub same_key: bool,
    pub logins: usize,
}

/// A vault file. Nothing in it can be read without a key.
#[derive(Clone, PartialEq, Eq)]
pub struct Copy(pub Vec<u8>);

impl fmt::Debug for Copy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Copy({} bytes)", self.0.len())
    }
}

impl Serialize for Copy {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(&base64::display::Base64Display::new(&self.0, &STANDARD))
    }
}

impl<'de> Deserialize<'de> for Copy {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        STANDARD.decode(String::deserialize(d)?).map(Copy).map_err(|_| serde::de::Error::custom("not base64"))
    }
}

/// What to do with an imported login whose site and username are there with another password.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnConflict {
    /// Keep the one in the vault, and report it.
    Keep,
    /// Take the imported one; the old password goes to the history. It is reported too.
    Replace,
    /// Add the imported one as another login, unless there is one with all that is in it.
    Both,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Imported {
    pub added: usize,
    pub same: usize,
    pub conflicts: Vec<Conflict>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conflict {
    /// The one in the vault.
    pub id: String,
    /// Where the other one was in the list that was imported.
    pub index: usize,
    pub title: String,
    pub username: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Error {
    NoVault,
    /// There is a vault already.
    Exists,
    Locked,
    /// Nobody may try again for this many seconds.
    WrongPassword { wait_seconds: u64 },
    /// Too soon after a wrong master password. This one wasn't looked at.
    Wait { seconds: u64 },
    /// It has a typing mistake in it.
    RecoveryKeyTypo,
    WrongRecoveryKey,
    /// The vault was made with another device secret: on another computer, or this one lost it.
    /// The recovery key opens it.
    OtherDevice,
    Damaged,
    Unsupported,
    /// The master password is too short.
    WeakMaster,
    NotFound,
    /// The login is not for this page.
    WrongSite,
    /// The login is for another host of the same site: ask the user first.
    AskFirst,
    /// The page is not encrypted.
    NotSecure,
    /// Too many passwords in a minute.
    TooMany { seconds: u64 },
    /// Somebody who is logged in from another computer (ssh).
    Remote,
    TooLarge,
    /// The service is installed, but doesn't answer.
    NoService,
    /// The service is of another version than this LiteWolf.
    OtherVersion,
    /// An answer that makes no sense.
    Protocol,
    /// Reading or writing failed. Never has secrets in it.
    Io(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Error::NoVault => "there is no password vault yet",
            Error::Exists => "there is a password vault already",
            Error::Locked => "the vault is locked",
            Error::WrongPassword { wait_seconds } => {
                return write!(f, "wrong master password; try again in {wait_seconds} s")
            }
            Error::Wait { seconds } => return write!(f, "wait {seconds} s before you try again"),
            Error::RecoveryKeyTypo => "the recovery key has a typing mistake in it",
            Error::WrongRecoveryKey => "this is not the recovery key of this vault",
            Error::OtherDevice => "this vault needs its recovery key: it was made on another computer, or this computer lost its own key",
            Error::Damaged => "the vault file is damaged; nothing was changed in it",
            Error::Unsupported => "a newer LiteWolf made this vault",
            Error::WeakMaster => "the master password is too short",
            Error::NotFound => "there is no such login",
            Error::WrongSite => "this login is not for this page",
            Error::AskFirst => "this login is for another address of the same site",
            Error::NotSecure => "this page is not encrypted (https)",
            Error::TooMany { seconds } => return write!(f, "too many passwords at once; wait {seconds} s"),
            Error::Remote => "the vault can't be used from a remote login",
            Error::TooLarge => "too large",
            Error::NoService => "the password service doesn't answer",
            Error::OtherVersion => "the password service is of another version; restart LiteWolf",
            Error::Protocol => "the password service gave an answer that makes no sense",
            Error::Io(what) => return write!(f, "{what}"),
        };
        f.write_str(text)
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e.to_string())
    }
}
