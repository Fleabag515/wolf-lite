//! A named pipe that only this user can open, from this computer.
//!
//! Everything waits with a time limit, which pipes only have if they are "overlapped".

use crate::Name;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::time::{Duration, Instant};
use windows::core::{Error, HSTRING, PWSTR};
use windows::Win32::Foundation::{LocalFree, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_OPERATION_ABORTED, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE, HLOCAL, WAIT_OBJECT_0, WIN32_ERROR};
use windows::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1, SE_KERNEL_OBJECT};
use windows::Win32::Security::{GetTokenInformation, TokenUser, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER};
use windows::Win32::Storage::FileSystem::{CreateFileW, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT};
use windows::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PeekNamedPipe, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT};
use windows::Win32::System::Threading::{CreateEventW, GetCurrentProcess, OpenProcessToken, WaitForSingleObject, INFINITE};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

fn is(e: &Error, code: WIN32_ERROR) -> bool {
    e.code() == code.to_hresult()
}
fn io_error(e: Error) -> io::Error {
    match e.code().0 as u32 {
        c if c >> 16 == 0x8007 => io::Error::from_raw_os_error((c & 0xFFFF) as i32),
        _ => io::Error::other(e),
    }
}
fn raw(h: &OwnedHandle) -> HANDLE {
    HANDLE(h.as_raw_handle())
}
fn owned(h: HANDLE) -> io::Result<OwnedHandle> {
    if h.is_invalid() {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(h.0) })
}
fn path(name: &Name) -> HSTRING {
    HSTRING::from(format!(r"\\.\pipe\{name}"))
}

/// The user a handle's object belongs to, or this process runs as (S-1-5-21-...).
fn sid_text(sid: PSID) -> io::Result<String> {
    let mut text = PWSTR::null();
    unsafe {
        ConvertSidToStringSidW(sid, &mut text).map_err(io_error)?;
        let s = text.to_string();
        let _ = LocalFree(HLOCAL(text.0.cast()));
        s.map_err(io::Error::other)
    }
}
fn me() -> io::Result<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).map_err(io_error)?;
        let token = owned(token)?;
        // (u64: a TOKEN_USER has to be aligned. A user's name takes up to 68 bytes in it.)
        let mut b = [0u64; 32];
        let mut len = 0;
        GetTokenInformation(raw(&token), TokenUser, Some(b.as_mut_ptr().cast()), std::mem::size_of_val(&b) as u32, &mut len).map_err(io_error)?;
        sid_text((*b.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}
fn owner(h: &OwnedHandle) -> io::Result<String> {
    let (mut sid, mut all) = (PSID::default(), PSECURITY_DESCRIPTOR::default());
    unsafe {
        let e = GetSecurityInfo(raw(h), SE_KERNEL_OBJECT, OWNER_SECURITY_INFORMATION, Some(&mut sid), None, None, None, Some(&mut all));
        e.ok().map_err(io_error)?;
        let s = sid_text(sid);
        let _ = LocalFree(HLOCAL(all.0));
        s
    }
}

/// Runs something that may take a while, until `patience` (`None`: without end) is over.
/// What `start` hands to the system has to outlive this call.
fn wait_for(h: &OwnedHandle, patience: Option<Duration>, start: impl FnOnce(*mut OVERLAPPED) -> windows::core::Result<()>) -> io::Result<usize> {
    unsafe {
        let event = owned(CreateEventW(None, true, false, None).map_err(io_error)?)?;
        let mut o = OVERLAPPED { hEvent: raw(&event), ..Default::default() };
        let o = &raw mut o;
        match start(o) {
            Err(e) if is(&e, ERROR_IO_PENDING) => {
                let ms = patience.map_or(INFINITE, |p| p.as_millis().clamp(1, 60_000) as u32);
                if WaitForSingleObject(raw(&event), ms) != WAIT_OBJECT_0 {
                    let _ = CancelIoEx(raw(h), Some(o));
                }
            }
            Err(e) => return Err(io_error(e)),
            Ok(()) => {}
        }
        // (waits until the system has let go of `o` and the buffer, also when cancelled)
        let mut n = 0;
        match GetOverlappedResult(raw(h), o, &mut n, true) {
            Ok(()) => Ok(n as usize),
            Err(e) if is(&e, ERROR_OPERATION_ABORTED) => Err(io::ErrorKind::TimedOut.into()),
            Err(e) => Err(io_error(e)),
        }
    }
}

/// (A pipe's name is all there is to know.)
pub fn connect(name: &Name, _place: Option<&Path>) -> io::Result<Stream> {
    let since = Instant::now();
    loop {
        // (it may know who we are, and not act as us)
        let how = FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION;
        match unsafe { CreateFileW(&path(name), (GENERIC_READ | GENERIC_WRITE).0, FILE_SHARE_NONE, None, OPEN_EXISTING, how, None) } {
            Ok(h) => {
                let h = owned(h)?;
                // Anybody can make a pipe of that name while no LiteWolf runs.
                if owner(&h)? != me()? {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                return Ok(Stream(h));
            }
            // The next one to connect to is a moment away.
            Err(e) if is(&e, ERROR_PIPE_BUSY) && since.elapsed() < Duration::from_secs(1) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => return Err(io_error(e)),
        }
    }
}

pub struct Stream(OwnedHandle);
impl Stream {
    pub fn read(&mut self, into: &mut [u8], patience: Duration) -> io::Result<usize> {
        match wait_for(&self.0, Some(patience), |o| unsafe { ReadFile(raw(&self.0), Some(into), None, Some(o)) }) {
            Err(e) if e.raw_os_error() == Some(ERROR_BROKEN_PIPE.0 as i32) => Ok(0),
            done => done,
        }
    }
    pub fn write(&mut self, mut all: &[u8], patience: Duration) -> io::Result<()> {
        while !all.is_empty() {
            let n = wait_for(&self.0, Some(patience), |o| unsafe { WriteFile(raw(&self.0), Some(all), None, Some(o)) })?;
            if n == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            all = &all[n..];
        }
        Ok(())
    }
    pub fn is_gone(&self) -> bool {
        unsafe { PeekNamedPipe(raw(&self.0), None, 0, None, None, None) }.is_err()
    }
    /// What was written is lost if this end is closed before the other has read it. That one
    /// closes the pipe when it has.
    pub fn until_heard(&mut self, patience: Duration) {
        let _ = self.read(&mut [0], patience);
    }
}

pub struct Listener {
    name: Name,
    /// The one that is connected to next. There always is one, so the name stays ours.
    next: OwnedHandle,
}
impl Listener {
    /// (A name that somebody uses can't be taken.)
    pub fn open(name: &Name, _alone: bool) -> io::Result<Listener> {
        Ok(Listener { name: name.clone(), next: make(name, true)? })
    }
    pub fn write_down(&self, _place: &Path) {}
    pub fn accept(&mut self) -> io::Result<Stream> {
        let came = match wait_for(&self.next, None, |o| unsafe { ConnectNamedPipe(raw(&self.next), Some(o)) }) {
            // (before we asked)
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_CONNECTED.0 as i32) => Ok(0),
            came => came,
        };
        match make(&self.name, false) {
            Ok(next) => {
                let this = std::mem::replace(&mut self.next, next);
                came.map(|_| Stream(this))
            }
            Err(e) => {
                let _ = unsafe { DisconnectNamedPipe(raw(&self.next)) };
                Err(e)
            }
        }
    }
    pub fn closer(&mut self) -> Closer {
        Closer(self.name.clone())
    }
}

fn make(name: &Name, first: bool) -> io::Result<OwnedHandle> {
    // It belongs to this user, who may do anything with it, and nobody else may do anything.
    let sid = me()?;
    let rules = HSTRING::from(format!("O:{sid}D:P(A;;GA;;;{sid})"));
    let mut all = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(&rules, SDDL_REVISION_1, &mut all, None).map_err(io_error)?;
        let security = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: all.0, bInheritHandle: false.into() };
        let mut how = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
        if first {
            how |= FILE_FLAG_FIRST_PIPE_INSTANCE;
        }
        let kind = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
        let made = owned(CreateNamedPipeW(&path(name), how, kind, PIPE_UNLIMITED_INSTANCES, 4096, 4096, 0, Some(&security)));
        let _ = LocalFree(HLOCAL(all.0));
        made
    }
}

pub struct Closer(Name);
impl Closer {
    /// Wakes accept(), and the pipe goes with its thread.
    pub fn close(&self) {
        let _ = connect(&self.0, None);
    }
}
