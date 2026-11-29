//! CLI entry: start the component server and serve the standalone demo page.

fn main() {
    let port: u16 = std::env::args()
        .nth(1)
        .and_then(|p| p.parse().ok())
        .unwrap_or(8080);
    let server = wl_demo::spawn(port).expect("failed to bind");
    println!("WolfLite component demo — http://127.0.0.1:{}", server.port);
    println!("Components live: wl-adblock (engine thread), wl-sponsorblock (live k-anonymity client), wl-search (local index), wl-session (compressed store)");
    println!("Ctrl+C to stop.");
    loop {
        std::thread::sleep(std::time::Duration::from_secs(3600));
    }
}
