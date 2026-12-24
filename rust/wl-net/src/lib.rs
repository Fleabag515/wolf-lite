//! One way out for the requests WolfLite makes itself: updates, add-ons, SponsorBlock,
//! search predictions, and those between its own parts.

use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::OnceLock;
use std::time::Duration;

pub use ureq;

static STAY_HERE: AtomicBool = AtomicBool::new(false);

/// From now on nothing is asked outside this computer. For a window that hides your address:
/// its pages go through Tor, and these requests would give it away.
pub fn stay_here() {
    STAY_HERE.store(true, Relaxed);
}

/// Kept for as long as WolfLite runs, so that the next request to a server goes over the
/// connection that is open already.
pub fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        let agent = ureq::AgentBuilder::new()
            // The older kind of address first: where the newer kind (IPv6) is offered but goes
            // nowhere, every request would wait for it to time out.
            .resolver(|host: &str| {
                if STAY_HERE.load(Relaxed) && !host.starts_with("127.0.0.1:") {
                    return Err(std::io::Error::other("this window hides your address"));
                }
                let mut all: Vec<SocketAddr> = host.to_socket_addrs()?.collect();
                all.sort_by_key(SocketAddr::is_ipv6);
                Ok(all)
            })
            .timeout_connect(Duration::from_secs(8))
            .timeout_read(Duration::from_secs(30))
            .user_agent("WolfLite");
        // With Windows' own encryption, certificates that you, your company or your virus
        // scanner added to Windows count here too.
        #[cfg(windows)]
        let agent = match native_tls::TlsConnector::new() {
            Ok(c) => agent.tls_connector(std::sync::Arc::new(c)),
            Err(e) => {
                eprintln!("WolfLite: no encryption for its own requests: {e}");
                agent
            }
        };
        agent.build()
    })
}

pub fn get(url: &str) -> ureq::Request {
    agent().get(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (The only test here, because it holds for the whole process.)
    #[test]
    fn a_window_that_hides_your_address_asks_only_here() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut s, _) = l.accept().unwrap();
            let _ = s.read(&mut [0; 2048]);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi");
        });
        stay_here();
        for url in ["https://example.com/", "http://1.1.1.1/", "http://127.0.0.1.example.com/", "http://localhost/"] {
            let e = get(url).call().unwrap_err().to_string();
            assert!(e.contains("hides your address"), "{url}: {e}");
        }
        assert_eq!(get(&format!("http://127.0.0.1:{port}/")).call().unwrap().into_string().unwrap(), "hi");
    }
}
