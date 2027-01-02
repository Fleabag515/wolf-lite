use crate::backup::{self, Saved, Trouble};
use crate::device;
use crate::protocol::{Answer, Request};
use crate::session::{Reveals, Session};
use crate::types::*;
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Where the service listens.
pub const SOCKET: &str = "/run/litewolf-vault.sock";
/// There while the .deb is installed, also if the service doesn't run.
#[cfg(target_os = "linux")]
const INSTALLED: &str = "/usr/lib/litewolf/litewolf-vault";

/// The password vault of this user. It starts locked, and is locked again when this is dropped.
/// Every call may take a moment (unlocking up to a few seconds): don't make them where the
/// window is drawn. Calls from several threads are answered one after the other.
pub struct Vault(Mutex<Backend>);

enum Backend {
    #[cfg(target_os = "linux")]
    Service(service::Connection),
    InProcess(Box<Session>),
}

/// An answer of another kind than the question's can only come from a broken service.
macro_rules! expect {
    ($answer:expr, $kind:ident) => {
        match $answer? {
            Answer::$kind(it) => Ok(it),
            _ => Err(Error::Protocol),
        }
    };
}

impl Vault {
    /// The service if it is installed, otherwise this process with its files in `folder` (one
    /// for the vault alone; it is made). If the service is installed but doesn't answer, that
    /// is an error and not a second, weaker vault.
    pub fn open(folder: &Path) -> Result<Self, Error> {
        #[cfg(target_os = "linux")]
        if Path::new(SOCKET).exists() || Path::new(INSTALLED).exists() {
            return Self::connect(Path::new(SOCKET));
        }
        Self::in_process(folder)
    }

    /// The service that listens at `socket`.
    #[cfg(target_os = "linux")]
    pub fn connect(socket: &Path) -> Result<Self, Error> {
        let mut connection = service::Connection::new(socket.to_owned());
        connection.ask(&Request::Status)?;
        Ok(Self(Mutex::new(Backend::Service(connection))))
    }

    /// Without the service, even if there is one.
    pub fn in_process(folder: &Path) -> Result<Self, Error> {
        let device = Arc::new(device::of_this_user(folder)?);
        let session = Session::new(folder.to_owned(), device, Protection::InProcess, Arc::new(Reveals::default()));
        Ok(Self(Mutex::new(Backend::InProcess(Box::new(session)))))
    }

    pub(crate) fn ask(&self, request: Request) -> Result<Answer, Error> {
        match &mut *self.0.lock().unwrap_or_else(|e| e.into_inner()) {
            #[cfg(target_os = "linux")]
            Backend::Service(connection) => connection.ask(&request),
            Backend::InProcess(session) => session.answer(request),
        }
    }

    pub fn protection(&self) -> Protection {
        match &*self.0.lock().unwrap_or_else(|e| e.into_inner()) {
            #[cfg(target_os = "linux")]
            Backend::Service(_) => Protection::Service,
            Backend::InProcess(_) => Protection::InProcess,
        }
    }

    pub fn status(&self) -> Result<Status, Error> {
        expect!(self.ask(Request::Status), Status)
    }

    /// Makes the vault and unlocks it. The answer is the recovery key.
    pub fn create(&self, master: &Secret) -> Result<Secret, Error> {
        expect!(self.ask(Request::Create { master: master.clone() }), RecoveryKey)
    }

    pub fn unlock(&self, master: &Secret) -> Result<(), Error> {
        self.ask(Request::Unlock { master: master.clone() }).map(drop)
    }

    /// For who forgot the master password, or after [`Error::OtherDevice`]. Sets a new master
    /// password and unlocks. The recovery key stays the same.
    pub fn unlock_with_recovery(&self, key: &Secret, new_master: &Secret) -> Result<(), Error> {
        self.ask(Request::UnlockWithRecovery { key: key.clone(), new_master: new_master.clone() }).map(drop)
    }

    pub fn lock(&self) -> Result<(), Error> {
        self.ask(Request::Lock).map(drop)
    }

    pub fn change_master(&self, old: &Secret, new: &Secret) -> Result<(), Error> {
        self.ask(Request::ChangeMaster { old: old.clone(), new: new.clone() }).map(drop)
    }

    /// Another recovery key; the one before only opens copies from before.
    pub fn new_recovery_key(&self, master: &Secret) -> Result<Secret, Error> {
        expect!(self.ask(Request::NewRecoveryKey { master: master.clone() }), RecoveryKey)
    }

    /// After [`Error::Damaged`]: puts the vault as it was before the last change in the place of
    /// the damaged file, which is kept under another name. Then it has to be unlocked.
    pub fn use_backup(&self) -> Result<(), Error> {
        self.ask(Request::UseBackup).map(drop)
    }

    /// Logins with `filter` in their title, username or addresses. An empty one: all.
    pub fn list(&self, filter: &str) -> Result<Vec<Summary>, Error> {
        expect!(self.ask(Request::List { filter: filter.to_owned() }), List)
    }

    /// Logins for the page at `origin`, the best fit first.
    pub fn for_site(&self, origin: &str) -> Result<Vec<SiteLogin>, Error> {
        expect!(self.ask(Request::ForSite { origin: origin.to_owned() }), ForSite)
    }

    /// One password. At most 30 a minute, together with [`Self::details`].
    pub fn reveal(&self, id: &str, purpose: Purpose) -> Result<Secret, Error> {
        expect!(self.ask(Request::Reveal { id: id.to_owned(), purpose }), Secret)
    }

    /// Notes, one-time code secret and old passwords.
    pub fn details(&self, id: &str) -> Result<Details, Error> {
        expect!(self.ask(Request::Details { id: id.to_owned() }), Details)
    }

    /// The answer is its id.
    pub fn add(&self, login: Login) -> Result<String, Error> {
        expect!(self.ask(Request::Add { login }), Id)
    }

    pub fn update(&self, id: &str, change: Change) -> Result<(), Error> {
        self.ask(Request::Update { id: id.to_owned(), change }).map(drop)
    }

    pub fn delete(&self, id: &str) -> Result<(), Error> {
        self.ask(Request::Delete { id: id.to_owned() }).map(drop)
    }

    /// All or none: if this fails, nothing was added.
    pub fn import(&self, logins: Vec<Login>, on_conflict: OnConflict) -> Result<Imported, Error> {
        expect!(self.ask(Request::Import { logins, on_conflict }), Imported)
    }

    /// Everything, with all passwords.
    pub fn export(&self, master: &Secret) -> Result<Vec<Login>, Error> {
        expect!(self.ask(Request::Export { master: master.clone() }), Export)
    }

    /// Does the user have what brings the passwords back?
    pub fn recovery(&self) -> Result<Recovery, Error> {
        expect!(self.ask(Request::Recovery), Recovery)
    }

    pub fn show_recovery_key(&self, master: &Secret) -> Result<Secret, Error> {
        expect!(self.ask(Request::ShowRecoveryKey { master: master.clone() }), RecoveryKey)
    }

    /// Is it the one of this vault? If so, that is remembered with the date.
    pub fn check_recovery_key(&self, key: &Secret) -> Result<bool, Error> {
        expect!(self.ask(Request::CheckRecoveryKey { key: key.clone() }), Right)
    }

    /// The vault file, encrypted as it is, to be kept elsewhere. It opens with the recovery key,
    /// or with the master password on this computer.
    pub fn copy(&self) -> Result<Vec<u8>, Error> {
        expect!(self.ask(Request::Copy), Copy).map(|c| c.0)
    }

    /// The last copy couldn't be saved anywhere, so it doesn't count.
    pub fn copy_lost(&self) -> Result<(), Error> {
        self.ask(Request::CopyLost).map(drop)
    }

    /// Puts a copy into `folder`, in the place of an older one: see [`crate::backup`].
    pub fn back_up(&self, folder: &Path, hold: Option<bool>, by_hand: bool) -> Result<Saved, Trouble> {
        backup::save(&mut |r| self.ask(r), folder, hold, by_hand)
    }

    /// Makes the vault from a copy, where there is none yet or a damaged one (which is
    /// kept aside), and unlocks it. The recovery key
    /// stays the same.
    pub fn restore(&self, copy: Vec<u8>, key: &Secret, new_master: &Secret) -> Result<(), Error> {
        self.ask(Request::Restore { copy: Copy(copy), key: key.clone(), new_master: new_master.clone() }).map(drop)
    }
}

/// Keeps other programs of this user from reading the memory of this process (Linux; elsewhere
/// it does nothing). Many systems don't do that by themselves. It also means no crash dumps, and
/// that /proc/self belongs to root. What this process starts isn't hidden.
pub fn hide_memory() {
    #[cfg(target_os = "linux")]
    unsafe {
        libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0);
    }
}

#[cfg(target_os = "linux")]
mod service {
    use super::*;
    use crate::protocol::{self, Received};
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;
    use std::time::Duration;

    pub struct Connection {
        socket: PathBuf,
        stream: Option<UnixStream>,
        unlocked: bool,
    }

    impl Connection {
        pub fn new(socket: PathBuf) -> Self {
            Self { socket, stream: None, unlocked: false }
        }

        pub fn ask(&mut self, request: &Request) -> Result<Answer, Error> {
            // The service goes away when it has nothing to do, and when it is updated. What was
            // unlocked is locked then.
            let fresh = self.stream.is_none();
            let mut answer = self.try_ask(request);
            if matches!(answer, Err(Error::NoService)) && !fresh {
                let was_unlocked = std::mem::take(&mut self.unlocked);
                match request {
                    Request::Lock => return Ok(Answer::Done),
                    Request::Status | Request::Unlock { .. } => {}
                    _ if was_unlocked => return Err(Error::Locked),
                    _ => {}
                }
                // (A vault that was just made must not be asked for again: its recovery key is
                // what got lost.)
                if !matches!(request, Request::Create { .. }) {
                    answer = self.try_ask(request);
                }
            }
            match (&answer, request) {
                (Ok(_), Request::Create { .. } | Request::Unlock { .. } | Request::UnlockWithRecovery { .. } | Request::Restore { .. }) => {
                    self.unlocked = true
                }
                (Ok(_), Request::Lock) | (Err(Error::Locked), _) => self.unlocked = false,
                _ => {}
            }
            answer
        }

        fn try_ask(&mut self, request: &Request) -> Result<Answer, Error> {
            let stream = match self.stream.take() {
                Some(stream) => stream,
                None => connect(&self.socket)?,
            };
            // (If sending fails, the service may have said why before it hung up.)
            let sent = protocol::send(&stream, request);
            if matches!(&sent, Err(e) if e.kind() == std::io::ErrorKind::InvalidInput) {
                self.stream = Some(stream);
                return Err(Error::TooLarge);
            }
            match protocol::receive::<Result<Answer, Error>>(&stream, protocol::LONGEST) {
                Ok(Received::Message(answer)) => {
                    self.stream = Some(stream);
                    answer
                }
                Ok(Received::OtherVersion) => Err(Error::OtherVersion),
                Ok(_) => Err(Error::Protocol),
                Err(_) => Err(Error::NoService),
            }
        }
    }

    fn connect(socket: &Path) -> Result<UnixStream, Error> {
        // During an update it is gone for a moment.
        for _ in 0..20 {
            if let Ok(stream) = UnixStream::connect(socket) {
                let limit = Some(Duration::from_secs(60));
                if stream.set_read_timeout(limit).and(stream.set_write_timeout(limit)).is_ok() {
                    return Ok(stream);
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Err(Error::NoService)
    }
}
