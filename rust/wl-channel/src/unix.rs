//! A Unix socket, in a folder that only this user can enter.

use crate::Name;
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn me() -> u32 {
    unsafe { libc::geteuid() }
}

/// Where it may be, best first. Who looks for one tries them all: a program that wasn't started
/// from the desktop may not have been told XDG_RUNTIME_DIR.
pub(crate) fn folders() -> Vec<PathBuf> {
    let told = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|d| d.is_absolute());
    let usual = PathBuf::from(format!("/run/user/{}", me()));
    // (with `sudo` it can be another user's, where we should leave nothing)
    let ours = |d: &PathBuf| std::fs::metadata(d).is_ok_and(|m| m.uid() == me());
    let mut all: Vec<PathBuf> = told.into_iter().chain([usual]).filter(ours).map(|d| d.join("wolflite")).collect();
    all.push(format!("/tmp/wolflite-{}", me()).into());
    all
}
fn is_ours_alone(dir: &Path) -> bool {
    std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir() && m.uid() == me() && m.mode() & 0o077 == 0)
}
fn socket(dir: &Path, name: &Name) -> PathBuf {
    dir.join(format!("{name}.sock"))
}

/// The user at the other end.
#[cfg(target_os = "linux")]
fn peer(s: &UnixStream) -> io::Result<u32> {
    let mut c = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let got = unsafe { libc::getsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut c).cast(), &mut len) };
    if got == 0 { Ok(c.uid) } else { Err(io::Error::last_os_error()) }
}
#[cfg(not(target_os = "linux"))]
fn peer(s: &UnixStream) -> io::Result<u32> {
    let (mut uid, mut gid) = (0, 0);
    let got = unsafe { libc::getpeereuid(s.as_raw_fd(), &mut uid, &mut gid) };
    if got == 0 { Ok(uid) } else { Err(io::Error::last_os_error()) }
}

/// `place`: see [`Listener::write_down`]. (Only the folder counts, and it has to pass as any other.)
pub fn connect(name: &Name, place: Option<&Path>) -> io::Result<Stream> {
    let written = place.and_then(|f| std::fs::read(f).ok()).map(|p| PathBuf::from(OsString::from_vec(p)));
    let first = written.as_deref().and_then(Path::parent).map(Path::to_path_buf);
    let mut why = io::Error::from(io::ErrorKind::NotFound);
    for dir in first.into_iter().chain(folders()).filter(|d| is_ours_alone(d)) {
        match UnixStream::connect(socket(&dir, name)) {
            Ok(s) if peer(&s)? == me() => return Ok(Stream(s)),
            Ok(_) => why = io::ErrorKind::PermissionDenied.into(),
            Err(e) => why = e,
        }
    }
    Err(why)
}

pub struct Stream(UnixStream);
impl Stream {
    pub fn read(&mut self, into: &mut [u8], patience: Duration) -> io::Result<usize> {
        match self.0.set_read_timeout(Some(patience)) {
            // (macOS, once the other end has closed. What it said is still there to be read, and
            // nothing has to be waited for.)
            Err(e) if e.raw_os_error() == Some(libc::EINVAL) => {}
            set => set?,
        }
        loop {
            match self.0.read(into) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Err(io::ErrorKind::TimedOut.into()),
                done => return done,
            }
        }
    }
    pub fn write(&mut self, all: &[u8], patience: Duration) -> io::Result<()> {
        self.0.set_write_timeout(Some(patience))?;
        self.0.write_all(all)
    }
    pub fn is_gone(&self) -> bool {
        let mut b = 0u8;
        unsafe { libc::recv(self.0.as_raw_fd(), (&raw mut b).cast(), 1, libc::MSG_PEEK | libc::MSG_DONTWAIT) == 0 }
    }
    /// (What was written arrives, also when this end is closed.)
    pub fn until_heard(&mut self, _patience: Duration) {}
}

pub struct Listener {
    socket: UnixListener,
    path: PathBuf,
    served: bool,
}
impl Listener {
    /// `alone`: nobody else can be using the name. If not, and somebody does, it is `AddrInUse`.
    pub fn open(name: &Name, alone: bool) -> io::Result<Listener> {
        let mut why = io::Error::from(io::ErrorKind::NotFound);
        for dir in folders() {
            let made = std::fs::DirBuilder::new().mode(0o700).create(&dir);
            if !is_ours_alone(&dir) {
                why = made.err().unwrap_or_else(|| io::ErrorKind::PermissionDenied.into());
                continue;
            }
            clean_up(&dir);
            let path = socket(&dir, name);
            // Whoever left it there has ended: we have the lock, or nobody answers. (Of a name
            // nobody had before there is none.)
            if !alone && UnixStream::connect(&path).is_ok() {
                return Err(io::ErrorKind::AddrInUse.into());
            }
            let _ = std::fs::remove_file(&path);
            match UnixListener::bind(&path) {
                Ok(socket) => {
                    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
                    return Ok(Listener { socket, path, served: false });
                }
                // (somebody did so just now)
                Err(e) if !alone && std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_socket()) => return Err(e),
                Err(e) => why = io::Error::other(format!("{}: {e}", path.display())),
            }
        }
        Err(why)
    }
    /// Who starts WolfLite with another XDG_RUNTIME_DIR than ours, or with none, would look for
    /// the socket elsewhere: `place`, in the data folder, says where it is. (Without it they
    /// look where they would have a socket themselves.)
    pub fn write_down(&self, place: &Path) {
        let new = place.with_extension("socket-new");
        let _ = std::fs::remove_file(&new);
        let made = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&new);
        if let Err(e) = made.and_then(|mut f| f.write_all(self.path.as_os_str().as_bytes())).and_then(|_| std::fs::rename(&new, place)) {
            eprintln!("WolfLite: {}: {e}", place.display());
        }
    }
    pub fn accept(&mut self) -> io::Result<Stream> {
        let (s, _) = self.socket.accept()?;
        if peer(&s)? != me() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(Stream(s))
    }
    #[cfg(test)]
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn closer(&mut self) -> Closer {
        self.served = true;
        Closer(self.path.clone())
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        // (Once it is served, only the Closer does it: by now another may have the name.)
        if !self.served {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

pub struct Closer(PathBuf);
impl Closer {
    pub fn close(&self) {
        let _ = UnixStream::connect(&self.0); // so that accept() returns
        let _ = std::fs::remove_file(&self.0);
    }
}

/// What windows left behind that were killed: nobody listens there. (A new one is left alone:
/// it may be about to.)
fn clean_up(dir: &Path) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let old = e.metadata().is_ok_and(|m| m.file_type().is_socket() && m.modified().is_ok_and(|t| t.elapsed().is_ok_and(|t| t > Duration::from_secs(60))));
        if old && UnixStream::connect(e.path()).is_err_and(|e| e.kind() == io::ErrorKind::ConnectionRefused) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}
