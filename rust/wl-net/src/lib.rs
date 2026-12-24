//! One way out for the requests WolfLite makes itself: updates, add-ons, SponsorBlock,
//! search predictions, and those between its own parts.

use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::OnceLock;
use std::time::Duration;

pub use ureq;

/// Kept for as long as WolfLite runs, so that the next request to a server goes over the
/// connection that is open already.
pub fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        let agent = ureq::AgentBuilder::new()
            // The older kind of address first: where the newer kind (IPv6) is offered but goes
            // nowhere, every request would wait for it to time out.
            .resolver(|host: &str| {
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
