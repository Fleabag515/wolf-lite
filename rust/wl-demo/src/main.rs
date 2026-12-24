//! The local server without a window, to work on its pages in any browser: `wl-demo [PORT]`.

fn main() {
    let port: u16 = std::env::args().nth(1).and_then(|p| p.parse().ok()).unwrap_or(8080);
    let server = wl_demo::spawn(port).expect("the port is taken");
    println!("WolfLite's pages: http://127.0.0.1:{}/start (Ctrl+C to stop)", server.port);
    loop {
        std::thread::park();
    }
}
