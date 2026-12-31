//! What the web engine of a window that goes through Tor takes for Tor: a port that WolfLite
//! holds from before the engine starts until the process ends. A request that comes in waits
//! until this window's own Tor is connected, and is then handed to it. If that has ended, or
//! never got there, the request is refused.
//!
//! Every connection the engine makes comes by here, whatever it is for: a tab, a small window, a
//! frame, a picture. So this is also where nothing goes out unencrypted, whoever asks for it.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::time::{Duration, Instant};

use super::{is_ours, lock, runs, STATE};

/// For so long a request waits for Tor to connect. (Tor itself lets one wait as long.)
const PATIENCE: Duration = Duration::from_secs(120);
/// How SOCKS says no: not allowed, and out of order.
const NOT_ALLOWED: u8 = 2;
const NOT_THERE: u8 = 1;

/// Returns its port.
pub fn open() -> io::Result<u16> {
    let door = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = door.local_addr()?.port();
    thread(move || {
        for from in door.incoming() {
            match from {
                Ok(from) => {
                    let _ = thread(move || {
                        let _ = lead(from, tor);
                    });
                }
                // (too many files are open, say)
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    })?;
    Ok(port)
}

fn thread(f: impl FnOnce() + Send + 'static) -> io::Result<()> {
    std::thread::Builder::new().stack_size(128 * 1024).spawn(f).map(|_| ())
}

/// A connection to this window's Tor, once that is ready.
fn tor() -> Option<TcpStream> {
    let since = Instant::now();
    loop {
        {
            let s = lock(&STATE);
            if s.ready {
                break;
            }
            if s.error.is_some() || since.elapsed() > PATIENCE {
                return None;
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let port = runs()?;
    let to = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), Duration::from_secs(5)).ok()?;
    // (Tor keeps its port until it ends: if it runs now, it was Tor that answered.)
    (is_ours(port) && runs() == Some(port)).then_some(to)
}

struct Wanted {
    /// As it came, for Tor.
    request: Vec<u8>,
    /// Tor encrypts all the way to these sites.
    onion: bool,
    port: u16,
}

/// The first part of SOCKS 5: where does it want to go?
fn wanted(from: &mut (impl Read + Write)) -> io::Result<Wanted> {
    let no = || io::Error::from(io::ErrorKind::InvalidData);
    let mut hello = [0; 2];
    from.read_exact(&mut hello)?;
    if hello[0] != 5 {
        return Err(no());
    }
    let mut ways = vec![0; hello[1] as usize];
    from.read_exact(&mut ways)?;
    if !ways.contains(&0) {
        return Err(no());
    }
    from.write_all(&[5, 0])?;
    let mut request = vec![0; 5];
    from.read_exact(&mut request)?;
    // (the last byte read is the first of the address: a name begins with its length)
    let rest = match request[3] {
        1 => 3,
        3 => request[4] as usize,
        4 => 15,
        _ => return Err(no()),
    };
    request.resize(5 + rest + 2, 0);
    from.read_exact(&mut request[5..])?;
    let (address, port) = request.split_at(5 + rest);
    let onion = request[3] == 3 && address[5..].to_ascii_lowercase().ends_with(b".onion");
    let port = u16::from_be_bytes([port[0], port[1]]);
    Ok(Wanted { onion, port, request })
}

fn lead(mut from: TcpStream, tor: impl FnOnce() -> Option<TcpStream>) -> io::Result<()> {
    from.set_read_timeout(Some(Duration::from_secs(30)))?;
    let w = wanted(&mut from)?;
    from.set_read_timeout(None)?;
    let refuse = |mut from: TcpStream, why| from.write_all(&[5, why, 0, 1, 0, 0, 0, 0, 0, 0]);
    if w.port == 80 && !w.onion {
        return refuse(from, NOT_ALLOWED);
    }
    let Some(mut to) = tor() else { return refuse(from, NOT_THERE) };
    to.write_all(&[5, 1, 0])?;
    let mut hello = [0; 2];
    to.read_exact(&mut hello)?;
    if hello != [5, 0] {
        return refuse(from, NOT_THERE);
    }
    to.write_all(&w.request)?;
    let _ = (from.set_nodelay(true), to.set_nodelay(true));
    let (mut back, mut answers) = (from.try_clone()?, to.try_clone()?);
    thread(move || {
        let _ = io::copy(&mut answers, &mut back);
        let _ = (back.shutdown(Shutdown::Both), answers.shutdown(Shutdown::Both));
    })?;
    // On any other port it can only be seen by how it begins whether it is encrypted.
    let mut first = [0; 1];
    if !w.onion {
        let begins = from.read(&mut first)?;
        if begins == 0 || first[0] != TLS {
            let _ = (from.shutdown(Shutdown::Both), to.shutdown(Shutdown::Both));
            return Ok(());
        }
        to.write_all(&first)?;
    }
    let _ = io::copy(&mut from, &mut to);
    let _ = to.shutdown(Shutdown::Write);
    Ok(())
}

/// What an encrypted connection begins with (a "handshake").
const TLS: u8 = 22;

#[cfg(test)]
mod tests {
    use super::*;

    /// Asks for `host` on `port` and sends `say`. What Tor's side got of it, and the answer of SOCKS.
    fn ask(host: &str, port: u16, say: &'static [u8], there: bool) -> (Vec<u8>, u8) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let (door, at) = (TcpListener::bind("127.0.0.1:0").unwrap(), l.local_addr().unwrap());
        let to = door.local_addr().unwrap();
        std::thread::spawn(move || lead(door.accept().unwrap().0, move || there.then(|| TcpStream::connect(at).unwrap())));
        let site = std::thread::spawn(move || {
            let mut got = Vec::new();
            if there {
                let (mut s, _) = l.accept().unwrap();
                let w = wanted(&mut s).unwrap();
                assert_eq!(w.port, port);
                s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
                s.read_to_end(&mut got).unwrap();
            }
            got
        });
        let mut c = TcpStream::connect(to).unwrap();
        c.write_all(&[5, 1, 0]).unwrap();
        c.read_exact(&mut [0; 2]).unwrap();
        c.write_all(&[&[5, 1, 0, 3, host.len() as u8], host.as_bytes(), &port.to_be_bytes()].concat()).unwrap();
        let mut answer = [0; 10];
        c.read_exact(&mut answer).unwrap();
        let _ = c.write_all(say);
        let _ = c.shutdown(Shutdown::Write);
        (site.join().unwrap(), answer[1])
    }

    #[test]
    fn only_what_is_encrypted_gets_to_tor() {
        assert_eq!(ask("a.test", 443, b"\x16\x03\x01...", true), (b"\x16\x03\x01...".to_vec(), 0));
        assert_eq!(ask("a.test", 8080, b"GET / HTTP/1.1\r\n", true), (vec![], 0), "it is let go of before anything is said");
        assert_eq!(ask("x.ONION", 80, b"GET / HTTP/1.1\r\n", true), (b"GET / HTTP/1.1\r\n".to_vec(), 0));
    }

    #[test]
    fn what_may_not_go_out_is_refused() {
        assert_eq!(ask("a.test", 80, b"", false).1, NOT_ALLOWED);
        assert_eq!(ask("x.onion.a.test", 80, b"", false).1, NOT_ALLOWED);
        assert_eq!(ask("a.test", 443, b"", false).1, NOT_THERE, "without Tor");
        assert_eq!(ask("x.onion", 80, b"", false).1, NOT_THERE);
    }
}
