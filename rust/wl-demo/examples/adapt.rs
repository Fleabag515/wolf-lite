//! What WolfLite makes of an add-on, without the browser:
//!   cargo run -p wl-demo --example adapt -- some.xpi folder
//!   cargo run -p wl-demo --example adapt -- firefox:ublock-origin folder      (from Mozilla)
//!   cargo run -p wl-demo --example adapt -- chrome:<its 32 letters> folder    (from the Chrome Web Store)
use wl_demo::addons::{adapt, store, zip};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [what, dir] = a.as_slice() else { return eprintln!("usage: adapt <package or id> <new folder>") };
    let dir = std::path::Path::new(dir);
    let package = if store::parse_id(what).is_some() { store::fetch(what).map(|p| p.zip) } else { std::fs::read(what).map_err(|e| e.to_string()) };
    match package.and_then(|z| zip::unpack(&z, dir)).and_then(|()| adapt::adapt(dir)) {
        Ok(about) => println!("{}", serde_json::to_string_pretty(&about).unwrap()),
        Err(e) => println!("can't be used: {e}"),
    }
}
