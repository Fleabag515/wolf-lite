//! Which port of this computer WolfLite's own pages are served on.
//!
//! It is 8090, unless another program has that one. Then it is one of a few others, or any
//! that is free, and that port is written down (`port.json` in the data folder) and used from
//! then on, also when 8090 is free again. So the next start finds the WolfLite that runs, and
//! what the web engine keeps for WolfLite's own address is still there.
//!
//! WOLFLITE_PORT asks for one port and no other: to run a second copy next to the one in use
//! (for testing; see is_test_copy).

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
    pub fn get(&self) -> u16 {
        *OURS.get().expect("the port is not chosen yet")
    }
}
impl std::fmt::Display for Port {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        self.get().fmt(f)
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
    claim_one_of(&ports(), hand_over)
}
fn claim_one_of(ports: &[u16], hand_over: impl Fn(u16) -> bool) -> io::Result<Claim> {
    let mut why = io::Error::from(io::ErrorKind::AddrInUse);
    for &port in ports {
        let bind = || TcpListener::bind(("127.0.0.1", port));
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

/// Says why WolfLite can't start, in a window too (started from a menu, nobody sees what it
/// prints), and ends it.
pub fn give_up(why: &io::Error) -> ! {
    let text = match asked_for() {
        Some(p) => format!("WolfLite can't use port {p} of this computer, which WOLFLITE_PORT asks for. Another program may be using it.\n\nClose that program, or start WolfLite without WOLFLITE_PORT.\n\n({why})"),
        None => format!("WolfLite needs a free network port on this computer to show its own pages, and could not get one.\n\nRestarting the computer may help.\n\n({why})"),
    };
    eprintln!("WolfLite can't start: {text}");
    if !crate::is_hidden() {
        show(&text);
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
    fn a_wolflite_that_runs_is_found_on_any_of_them() {
        let ((_a, a), (_b, b)) = (taken(), taken());
        assert!(matches!(claim_one_of(&[a, b, 0], |p| p == b), Ok(Claim::HandedOver)));
    }
}
