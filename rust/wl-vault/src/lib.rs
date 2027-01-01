//! LiteWolf's passwords. docs/PASSWORDS.md says what they are protected against.
//!
//! [`Vault`] is the way in. On Linux, where the .deb is installed, it talks to the service
//! `litewolf-vault`, which runs as a system account of its own; elsewhere it does the same
//! work in this process. [`Status::protection`] says which.

mod backup;
mod client;
mod crypto;
mod device;
mod disk;
mod format;
mod generate;
#[doc(hidden)]
pub mod protocol;
mod session;
mod site;
mod types;

pub use backup::{Saved, Trouble};
pub use client::{hide_memory, Vault, SOCKET};
pub use generate::{generate, Kinds};
pub use session::{looks_like_copy, open_copy, recovery_key_in, SHORTEST_MASTER};
pub use site::{looks_like, same_site, show_host, ShownHost};
pub use types::*;

/// For the service.
#[doc(hidden)]
pub mod service {
    pub use crate::crypto::Key;
    pub use crate::disk::{private, private_folder};
    pub use crate::format::{hex, unhex};
    pub use crate::session::{Device, Reveals, Session};
}
