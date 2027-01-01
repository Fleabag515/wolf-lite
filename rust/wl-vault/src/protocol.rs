//! What is said between LiteWolf and the service: each way one byte for the version, four for
//! the length (little endian), and JSON.

use crate::format::json;
use crate::types::*;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io::{self, Read, Write};
use zeroize::Zeroizing;

pub const VERSION: u8 = 1;
/// The longest message (the largest vault file as text, and some more), and the longest from
/// somebody who has a vault and hasn't unlocked it yet.
pub const LONGEST: usize = 44 * 1024 * 1024;
pub const LONGEST_LOCKED: usize = 64 * 1024;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    Status,
    Create { master: Secret },
    Unlock { master: Secret },
    UnlockWithRecovery { key: Secret, new_master: Secret },
    Lock,
    ChangeMaster { old: Secret, new: Secret },
    NewRecoveryKey { master: Secret },
    UseBackup,
    List { filter: String },
    ForSite { origin: String },
    Reveal { id: String, purpose: Purpose },
    Details { id: String },
    Add { login: Login },
    Update { id: String, change: Change },
    Delete { id: String },
    Import { logins: Vec<Login>, on_conflict: OnConflict },
    Export { master: Secret },
    Recovery,
    ShowRecoveryKey { master: Secret },
    CheckRecoveryKey { key: Secret },
    Copy,
    CopyLost,
    Compare { copy: Copy },
    Restore { copy: Copy, key: Secret, new_master: Secret },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Done,
    Status(Status),
    RecoveryKey(Secret),
    List(Vec<Summary>),
    ForSite(Vec<SiteLogin>),
    Secret(Secret),
    Details(Details),
    Id(String),
    Imported(Imported),
    Export(Vec<Login>),
    Recovery(Recovery),
    Right(bool),
    Copy(Copy),
    Compared(Compared),
}

pub fn send<T: Serialize>(mut to: impl Write, what: &T) -> io::Result<()> {
    let text = json(what, 0);
    if text.len() > LONGEST {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut start = [VERSION, 0, 0, 0, 0];
    start[1..].copy_from_slice(&(text.len() as u32).to_le_bytes());
    to.write_all(&start)?;
    to.write_all(&text)
}

pub enum Received<T> {
    Message(T),
    /// The other one speaks another version.
    OtherVersion,
    TooLong,
    Nonsense,
}

pub fn receive<T: DeserializeOwned>(mut from: impl Read, longest: usize) -> io::Result<Received<T>> {
    let mut start = [0; 5];
    from.read_exact(&mut start)?;
    if start[0] != VERSION {
        return Ok(Received::OtherVersion);
    }
    let length = u32::from_le_bytes(start[1..].try_into().unwrap()) as usize;
    if length > longest {
        return Ok(Received::TooLong);
    }
    let mut text = Zeroizing::new(vec![0; length]);
    from.read_exact(&mut text)?;
    Ok(serde_json::from_slice(&text).map_or(Received::Nonsense, Received::Message))
}
