//! Which port of this computer WolfLite's own pages are served on.
//!
//! It is 8090, unless another program has that one. Then it is one of a few others, or any
//! that is free, and that port is written down (`port.json` in the data folder) and used from
//! then on, also when 8090 is free again. So the next start finds the WolfLite that runs, and
//! what the web engine keeps for WolfLite's own address is still there.
//!
//! WOLFLITE_PORT asks for one port and no other: to run a second copy next to the one in use
//! (for testing; see is_test_copy).
//!
//! On Linux there is no port: the pages come from scheme_linux.rs, nothing is ever listened
//! on, and `port.json` stays as an earlier version left it. What is here serves only to find
//! such an earlier version ([`older`]), and WOLFLITE_PORT to tell a second copy from the first.
#![cfg_attr(target_os = "linux", allow(dead_code))]

use std::io;
use std::net::TcpListener;
use std::sync::OnceLock;

const USUAL: u16 = 8090;
/// (Below the ports that systems give out by themselves.)
const OTHERS: [u16; 4] = [18090, 28090, 18091, 28091];

static OURS: OnceLock<u16> = OnceLock::new();

/// The port of this window, once `serve_on` has set it.
pub struct Port;
impl Port {
    /// (Linux: 0. No port has that number, and an earlier version that is told so finds none.)
    pub fn get(&self) -> u16 {
        if cfg!(target_os = "linux") {
            return 0;
        }
        *OURS.get().expect("the port is not chosen yet")
    }
}
impl std::fmt::Display for Port {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        self.get().fmt(f)
    }
}

/// What the address of each of WolfLite's own pages starts with, before the '/'.
pub fn own_base() -> String {
    if cfg!(target_os = "linux") { wl_demo::own::BASE.into() } else { format!("http://127.0.0.1:{Port}") }
}

/// Where this window's pages will be served.
#[cfg(not(target_os = "linux"))]
pub type Served = TcpListener;
#[cfg(target_os = "linux")]
pub struct Served;

/// For a private window: any port will do.
#[cfg(not(target_os = "linux"))]
pub fn any() -> io::Result<Served> {
    TcpListener::bind(("127.0.0.1", 0))
}
#[cfg(target_os = "linux")]
pub fn any() -> io::Result<Served> {
    Ok(Served)
}
#[cfg(not(target_os = "linux"))]
pub fn of(l: &Served) -> u16 {
    l.local_addr().map_or(0, |a| a.port())
}
#[cfg(target_os = "linux")]
pub fn of(_: &Served) -> u16 {
    0
}

type Tell = std::sync::mpsc::Sender<wl_demo::ShellCommand>;
/// Starts what is behind WolfLite's own pages.
#[cfg(not(target_os = "linux"))]
pub fn serve(l: Served, private: bool, tell: Tell, after_update: bool) -> io::Result<wl_demo::ServerHandle> {
    serve_on(&l, !private)?;
    let server = wl_demo::serve(l, Some(tell), after_update)?;
    println!("WolfLite shell: component server on 127.0.0.1:{}", server.port);
    Ok(server)
}
#[cfg(target_os = "linux")]
pub fn serve(_: Served, private: bool, tell: Tell, after_update: bool) -> io::Result<wl_demo::ServerHandle> {
    let server = wl_demo::in_process(Some(tell), after_update);
    test_http(&server, private);
    Ok(server)
}

/// FOR TESTS ONLY: `WOLFLITE_TEST_HTTP=PORT` also answers over HTTP on 127.0.0.1, by the rules
/// that hold for the port elsewhere, so that a script can drive WolfLite (a private window
/// takes any port that is free). Not by accident: only with a data folder that was named with
/// WOLFLITE_DATA_DIR, never for the one you use, and no other setting switches it on.
#[cfg(target_os = "linux")]
fn test_http(server: &wl_demo::ServerHandle, private: bool) {
    let set = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
    let Some(asked) = set("WOLFLITE_TEST_HTTP") else { return };
    let port = match asked.parse::<u16>() {
        Ok(p @ 1024..) if set("WOLFLITE_DATA_DIR").is_some() => if private { 0 } else { p },
        _ => {
            eprintln!("WolfLite: WOLFLITE_TEST_HTTP is ignored: it takes a port above 1023, and WOLFLITE_DATA_DIR has to be set too");
            return;
        }
    };
    let l = TcpListener::bind(("127.0.0.1", port)).unwrap_or_else(|e| {
        eprintln!("WolfLite: WOLFLITE_TEST_HTTP: port {port}: {e}");
        std::process::exit(1)
    });
    eprintln!("WolfLite: FOR TESTS: any program on this computer can control this WolfLite over http://127.0.0.1:{}", l.local_addr().map_or(port, |a| a.port()));
    server.listen(l);
}

/// Linux: a WolfLite from before there was no port (0.4.2 and earlier).
#[cfg(target_os = "linux")]
pub mod older {
    /// Does it run, on a port it would have? `hand_over` is asked, as in [`super::claim`].
    pub fn takes_over(hand_over: impl Fn(u16) -> bool) -> bool {
        let mut ports = super::ports();
        // (it tried others only to take one that is free, and then wrote that one down)
        ports.truncate(if super::asked_for().is_some() { 1 } else { 2 });
        ports.into_iter().any(|p| is_open(p) && hand_over(p))
    }

    /// After an update: has it ended?
    pub fn has_ended() -> bool {
        !is_open(super::ports()[0])
    }

    /// Does a program of this user listen on 127.0.0.1, there? Any other isn't WolfLite, and is
    /// not even asked.
    fn is_open(port: u16) -> bool {
        use std::os::unix::fs::MetadataExt;
        let me = std::fs::metadata("/proc/self").map(|m| m.uid());
        match (std::fs::read_to_string("/proc/net/tcp"), me) {
            (Ok(all), Ok(me)) => listens(&all, port, me),
            _ => true, // (it can't be known)
        }
    }
    pub(super) fn listens(all: &str, port: u16, user: u32) -> bool {
        // "  0: 0100007F:1F9A 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000 ..."
        let here = format!("{:08X}:{port:04X}", u32::from_ne_bytes([127, 0, 0, 1]));
        all.lines().any(|l| {
            let mut f = l.split_whitespace().skip(1);
            f.next() == Some(&here) && f.nth(1) == Some("0A") && f.nth(3) == Some(&user.to_string())
        })
    }
}

#[derive(Debug)]
pub enum Claim {
    /// Taken for this WolfLite.
    Ours(TcpListener),
    /// A WolfLite runs already and has done what this one was started for.
    HandedOver,
}

pub fn asked_for() -> Option<u16> {
    std::env::var("WOLFLITE_PORT").ok().and_then(|v| v.parse().ok()).filter(|p| *p > 1023)
}
fn file() -> std::path::PathBuf {
    wl_demo::data_dir().join("port.json")
}
/// The ports to try, in this order. 0 is any that is free.
fn candidates(asked_for: Option<u16>, last_time: u16) -> Vec<u16> {
    if let Some(p) = asked_for {
        return vec![p];
    }
    let mut all: Vec<u16> = Some(last_time).filter(|p| *p > 1023).into_iter().collect();
    all.extend([USUAL].iter().chain(&OTHERS).filter(|p| **p != last_time));
    all.push(0);
    all
}
fn ports() -> Vec<u16> {
    candidates(asked_for(), wl_demo::load_json(&file()))
}

/// By now no WolfLite answers on the channel (see launch.rs), but one from before there was a
/// channel may run. `hand_over` is asked about a port that is taken: whether a WolfLite has it, and has taken
/// over what this one was started for.
pub fn claim(hand_over: impl Fn(u16) -> bool) -> io::Result<Claim> {
    claim_one_of(&ports(), |port| is_this_users(port) && hand_over(port))
}
fn claim_one_of(ports: &[u16], hand_over: impl Fn(u16) -> bool) -> io::Result<Claim> {
    let mut why = io::Error::from(io::ErrorKind::AddrInUse);
    for &port in ports {
        let bind = || if on_all_addresses(port) { Err(io::ErrorKind::AddrInUse.into()) } else { TcpListener::bind(("127.0.0.1", port)) };
        match bind() {
            Ok(l) => return Ok(Claim::Ours(l)),
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
                if hand_over(port) {
                    return Ok(Claim::HandedOver);
                }
                // (It may have been a WolfLite that was just closing.)
                if let Ok(l) = bind() {
                    return Ok(Claim::Ours(l));
                }
                eprintln!("WolfLite: another program is using port {port}");
                why = e;
            }
            // (Windows sets some ports aside, and says that you may not have them.)
            Err(e) => {
                eprintln!("WolfLite: port {port}: {e}");
                why = e;
            }
        }
    }
    Err(why)
}

/// Windows: another program that listens on all addresses of this computer has the port on
/// 127.0.0.1 as well, and still it could be taken there: from then on what is meant for that
/// program would come to WolfLite. (Elsewhere the system says that it is in use.)
#[cfg(windows)]
fn on_all_addresses(port: u16) -> bool {
    use std::net::{SocketAddr, TcpStream};
    // (one that listens on IPv6 only is no trouble: nothing answers here then)
    port != 0 && listens_everywhere(port) && TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), std::time::Duration::from_millis(500)).is_ok()
}
#[cfg(not(windows))]
fn on_all_addresses(_port: u16) -> bool {
    false
}

/// Does a program listen on 0.0.0.0 or [::], there?
#[cfg(windows)]
fn listens_everywhere(port: u16) -> bool {
    use windows::Win32::NetworkManagement::IpHelper::*;
    // The system fills in a table: how many rows, and then the rows.
    fn table(fill: impl Fn(*mut u64, *mut u32) -> u32) -> Option<Vec<u64>> {
        let (mut b, mut size) = (Vec::new(), 0);
        for _ in 0..5 {
            match fill(b.as_mut_ptr(), &mut size) {
                0 => return Some(b).filter(|b| !b.is_empty()),
                122 => b = vec![0u64; size as usize / 8 + 128], // too small (and it may grow meanwhile)
                _ => return None,
            }
            size = (b.len() * 8) as u32;
        }
        None
    }
    let here = u16::to_be(port) as u32;
    let v4 = table(|b, size| unsafe { GetTcpTable(Some(b.cast()), size, false) }).is_some_and(|b| {
        let t = b.as_ptr().cast::<MIB_TCPTABLE>();
        let rows = unsafe { std::slice::from_raw_parts((&raw const (*t).table).cast::<MIB_TCPROW_LH>(), (*t).dwNumEntries as usize) };
        rows.iter().any(|r| unsafe { r.Anonymous.State } == MIB_TCP_STATE_LISTEN && r.dwLocalAddr == 0 && r.dwLocalPort & 0xFFFF == here)
    });
    v4 || table(|b, size| unsafe { GetTcp6Table(b.cast(), size, false) }).is_some_and(|b| {
        let t = b.as_ptr().cast::<MIB_TCP6TABLE>();
        let rows = unsafe { std::slice::from_raw_parts((&raw const (*t).table).cast::<MIB_TCP6ROW>(), (*t).dwNumEntries as usize) };
        rows.iter().any(|r| r.State == MIB_TCP_STATE_LISTEN && unsafe { r.LocalAddr.u.Byte } == [0; 16] && r.dwLocalPort & 0xFFFF == here)
    })
}

/// Does a program of this user listen on 127.0.0.1, there? All users of a computer share its ports,
/// and what you open is not for the WolfLite of somebody else who is signed in. If it can't be
/// known whose it is, it isn't ours.
#[cfg(windows)]
fn is_this_users(port: u16) -> bool {
    listener(port).is_some_and(|pid| match (user_of(pid), user_of(std::process::id())) {
        (Some(theirs), Some(ours)) => theirs == ours,
        _ => false,
    })
}
#[cfg(not(windows))]
fn is_this_users(_port: u16) -> bool {
    true
}

/// The process that listens on 127.0.0.1, there.
#[cfg(windows)]
fn listener(port: u16) -> Option<u32> {
    use windows::Win32::NetworkManagement::IpHelper::*;
    let (mut b, mut size) = (vec![0u32; 4096], 0);
    for _ in 0..5 {
        size = size.max((b.len() * 4) as u32);
        // (2: IPv4)
        match unsafe { GetExtendedTcpTable(Some(b.as_mut_ptr().cast()), &mut size, false, 2, TCP_TABLE_OWNER_PID_LISTENER, 0) } {
            0 => {
                let t = b.as_ptr().cast::<MIB_TCPTABLE_OWNER_PID>();
                let rows = unsafe { std::slice::from_raw_parts((&raw const (*t).table).cast::<MIB_TCPROW_OWNER_PID>(), (*t).dwNumEntries as usize) };
                let here = (u32::from_ne_bytes([127, 0, 0, 1]), u16::to_be(port) as u32);
                return rows.iter().find(|r| (r.dwLocalAddr, r.dwLocalPort & 0xFFFF) == here).map(|r| r.dwOwningPid);
            }
            122 => b = vec![0; size as usize / 4 + 1024], // too small (and it may grow meanwhile)
            _ => return None,
        }
    }
    None
}

/// The user a process runs as (the bytes of their SID). `None` if we may not know, which is so
/// for those of other users, unless we are an administrator.
#[cfg(windows)]
fn user_of(pid: u32) -> Option<Vec<u8>> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Security::{GetLengthSid, GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows::Win32::System::Threading::{OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let _process = OwnedHandle::from_raw_handle(process.0);
        let mut token = HANDLE::default();
        OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
        let _token = OwnedHandle::from_raw_handle(token.0);
        // (u64: a TOKEN_USER has to be aligned. The longest one takes 84 bytes.)
        let mut b = [0u64; 32];
        GetTokenInformation(token, TokenUser, Some(b.as_mut_ptr().cast()), std::mem::size_of_val(&b) as u32, &mut 0).ok()?;
        let sid = (*b.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        Some(std::slice::from_raw_parts(sid.0.cast::<u8>(), GetLengthSid(sid) as usize).to_vec())
    }
}

/// Is the port free that this WolfLite would like best? After an update that is the one the
/// old version is about to let go of.
pub fn first_choice_is_free() -> bool {
    TcpListener::bind(("127.0.0.1", ports()[0])).is_ok()
}

/// This window's pages are served here. `keep`: and the next time as well.
pub fn serve_on(listener: &TcpListener, keep: bool) -> io::Result<()> {
    let port = listener.local_addr()?.port();
    let _ = OURS.set(port);
    if keep && asked_for().is_none() {
        let last_time: u16 = wl_demo::load_json(&file());
        if port != if last_time == 0 { USUAL } else { last_time } {
            if let Err(e) = wl_demo::write_atomic(&file(), port.to_string().as_bytes()) {
                eprintln!("WolfLite: could not write down its port: {e}");
            }
        }
    }
    Ok(())
}

/// The kind of error for: a WolfLite runs already, and does not answer.
pub const HANGS: io::ErrorKind = io::ErrorKind::ResourceBusy;

fn reason(why: &io::Error, asked_for: Option<u16>) -> String {
    match asked_for {
        _ if why.kind() == HANGS || cfg!(target_os = "linux") => format!("WolfLite is running already, but it does not answer.\n\nWait a moment and try again. If that doesn't help and you see no WolfLite window, log out and in again.\n\n({why})"),
        Some(p) => format!("WolfLite can't use port {p} of this computer, which WOLFLITE_PORT asks for. Another program may be using it.\n\nClose that program, or start WolfLite without WOLFLITE_PORT.\n\n({why})"),
        None => format!("WolfLite needs a free network port on this computer to show its own pages, and could not get one.\n\nRestarting the computer may help.\n\n({why})"),
    }
}

/// Says why WolfLite can't start, in a window too (started from a menu, nobody sees what it
/// prints), and ends it.
pub fn give_up(why: &io::Error) -> ! {
    end_with(&reason(why, asked_for()))
}

/// The same when the window can't be made, which most often is the web engine's doing.
pub fn no_window(why: &str) -> ! {
    let engine = if cfg!(windows) {
        "It shows web pages with Microsoft Edge WebView2, which may be missing or damaged. You can get it from https://go.microsoft.com/fwlink/p/?LinkId=2124703"
    } else {
        "Restarting the computer may help."
    };
    end_with(&format!("WolfLite could not open its window.\n\n{engine}\n\n({why})"))
}

fn end_with(text: &str) -> ! {
    eprintln!("WolfLite can't start: {text}");
    if !crate::is_hidden() {
        show(text);
    }
    std::process::exit(1)
}

#[cfg(target_os = "linux")]
fn show(text: &str) {
    use gtk::prelude::*;
    if gtk::init().is_err() {
        return;
    }
    let d = gtk::MessageDialog::new(None::<&gtk::Window>, gtk::DialogFlags::empty(), gtk::MessageType::Error, gtk::ButtonsType::Close, "WolfLite can't start");
    d.set_title("WolfLite can't start");
    d.set_secondary_text(Some(text));
    d.run();
}
#[cfg(windows)]
fn show(text: &str) {
    use windows::core::HSTRING;
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
    unsafe { MessageBoxW(None, &HSTRING::from(text), &HSTRING::from("WolfLite can't start"), MB_OK | MB_ICONERROR) };
}
#[cfg(not(any(windows, target_os = "linux")))]
fn show(_text: &str) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn taken() -> (TcpListener, u16) {
        let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let p = l.local_addr().unwrap().port();
        (l, p)
    }
    fn port_of(c: io::Result<Claim>) -> u16 {
        match c {
            Ok(Claim::Ours(l)) => l.local_addr().unwrap().port(),
            other => panic!("{other:?}"),
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_port_is_seen_to_be_open_without_asking() {
        let all = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
                   \x20  0: 0100007F:1F9A 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 1 1 0 100 0 0 10 0\n\
                   \x20  1: 00000000:1F9B 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 1 1 0 100 0 0 10 0\n\
                   \x20  2: 0100007F:1F9C 0100007F:9000 01 00000000:00000000 00:00000000 00000000  1000        0 1 1 0 100 0 0 10 0\n";
        if cfg!(target_endian = "little") {
            assert!(older::listens(all, 8090, 1000));
            assert!(!older::listens(all, 8090, 1001), "somebody else's");
            assert!(!older::listens(all, 8091, 1000), "not a WolfLite: that is on 127.0.0.1 only");
            assert!(!older::listens(all, 8092, 1000) && !older::listens(all, 8093, 1000));
        }
        // (and what the system really says)
        let (_l, p) = taken();
        let all = std::fs::read_to_string("/proc/net/tcp").unwrap();
        let me = std::os::unix::fs::MetadataExt::uid(&std::fs::metadata("/proc/self").unwrap());
        assert!(older::listens(&all, p, me));
    }

    #[test]
    fn the_port_of_last_time_comes_first_and_a_port_asked_for_is_the_only_one() {
        assert_eq!(candidates(None, 0), [8090, 18090, 28090, 18091, 28091, 0]);
        assert_eq!(candidates(None, 28090), [28090, 8090, 18090, 18091, 28091, 0]);
        assert_eq!(candidates(None, 40123)[..2], [40123, 8090]);
        assert_eq!(candidates(None, 80)[0], 8090);
        assert_eq!(candidates(Some(8190), 28090), [8190]);
    }

    #[test]
    fn another_program_on_the_port_is_stepped_around() {
        let ((_a, a), (_b, b)) = (taken(), taken());
        let asked = std::cell::RefCell::new(Vec::new());
        let got = port_of(claim_one_of(&[a, b, 0], |p| {
            asked.borrow_mut().push(p);
            false
        }));
        assert!(got != a && got != b);
        assert_eq!(*asked.borrow(), [a, b]);
        // ... but not if it has to be that one.
        assert_eq!(claim_one_of(&[a], |_| false).unwrap_err().kind(), io::ErrorKind::AddrInUse);
    }

    #[test]
    fn it_says_why_it_can_not_start() {
        let hangs = io::Error::new(HANGS, "timed out");
        assert!(reason(&hangs, None).contains("does not answer") && reason(&hangs, Some(8190)).contains("does not answer"));
        if cfg!(not(target_os = "linux")) {
            let taken = io::Error::from(io::ErrorKind::AddrInUse);
            assert!(reason(&taken, Some(8190)).contains("can't use port 8190") && reason(&taken, None).contains("free network port"));
        }
    }

    #[test]
    fn a_program_on_all_addresses_keeps_its_port() {
        for all in ["0.0.0.0:0", "[::]:0"] {
            let Ok(other) = TcpListener::bind(all) else { continue }; // (no IPv6 here)
            let p = other.local_addr().unwrap().port();
            #[cfg(windows)]
            assert!(listens_everywhere(p), "{all}");
            // (Rust's [::] is for IPv6 only on Windows, and then 127.0.0.1 is free)
            let free = cfg!(windows) && all.starts_with('[');
            assert_eq!(port_of(claim_one_of(&[p, 0], |_| false)) == p, free, "{all}");
        }
        #[cfg(windows)]
        assert!(!listens_everywhere(taken().1), "only on 127.0.0.1");
    }

    #[cfg(windows)]
    #[test]
    fn whose_port_it_is_can_be_told() {
        let (_l, p) = taken();
        assert_eq!(listener(p), Some(std::process::id()));
        assert!(is_this_users(p));
        // Nobody's, and what the system itself runs.
        assert!(!is_this_users(1));
        assert!(user_of(std::process::id()).is_some());
        assert_ne!(user_of(4), user_of(std::process::id()));
    }

    #[test]
    fn a_wolflite_that_runs_is_found_on_any_of_them() {
        let ((_a, a), (_b, b)) = (taken(), taken());
        assert!(matches!(claim_one_of(&[a, b, 0], |p| p == b), Ok(Claim::HandedOver)));
    }
}
