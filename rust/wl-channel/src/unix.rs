//! A Unix socket, in a folder that only this user can enter.

use crate::Name;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn me() -> u32 {
    unsafe { libc::geteuid() }
}

/// Where it may be, best first. Who looks for one tries them all: a program that wasn't started
/// from the desktop may not have been told XDG_RUNTIME_DIR.
fn folders() -> Vec<PathBuf> {
    let told = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|d| d.is_absolute());
    let usual = PathBuf::from(format!("/run/user/{}", me()));
    // (with `sudo` it can be another user's, where we should leave nothing)
    let ours = |d: &PathBuf| std::fs::metadata(d).is_ok_and(|m| m.uid() == me());
    // macOS has neither, and clears out /tmp while WolfLite runs.
    let caches = std::env::var_os("HOME").filter(|_| cfg!(target_os = "macos")).map(|h| PathBuf::from(h).join("Library/Caches"));
    let mut all: Vec<PathBuf> = told.into_iter().chain([usual]).chain(caches).filter(ours).map(|d| d.join("wolflite")).collect();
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
    let got = unsafe { libc::getpeereid(s.as_raw_fd(), &mut uid, &mut gid) };
    if got == 0 { Ok(uid) } else { Err(io::Error::last_os_error()) }
}

pub fn connect(name: &Name) -> io::Result<Stream> {
    let mut why = io::Error::from(io::ErrorKind::NotFound);
    for dir in folders().iter().filter(|d| is_ours_alone(d)) {
        match UnixStream::connect(socket(dir, name)) {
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
        self.0.set_read_timeout(Some(patience))?;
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
    pub fn open(name: &Name) -> io::Result<Listener> {
        let mut why = io::Error::from(io::ErrorKind::NotFound);
        for dir in folders() {
            let made = std::fs::DirBuilder::new().mode(0o700).create(&dir);
            if !is_ours_alone(&dir) {
                why = made.err().unwrap_or_else(|| io::ErrorKind::PermissionDenied.into());
                continue;
            }
            clean_up(&dir);
            let path = socket(&dir, name);
            // Whoever left it there has ended: we have the lock. (Of a name nobody had before
            // there is none.)
            let _ = std::fs::remove_file(&path);
            match UnixListener::bind(&path) {
                Ok(socket) => {
                    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
                    return Ok(Listener { socket, path, served: false });
                }
                Err(e) => why = e,
            }
        }
        Err(why)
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
