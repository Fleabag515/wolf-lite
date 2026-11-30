//! Sign one release asset and print a manifest (latest.json) to stdout.
//!   cargo run -p wl-update --example sign -- --key <private-key-file> \
//!     --product wolf-shell --version 0.2.0 --os windows --arch x86_64 \
//!     --url https://github.com/<owner>/<repo>/releases/download/v0.2.0/wolf-shell.exe \
//!     --file path/to/wolf-shell.exe [--notes "what changed"]
use sha2::{Digest, Sha256};
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let get = |k: &str| a.iter().position(|x| x == k).and_then(|i| a.get(i + 1)).cloned();
    let need = |k: &str| get(k).unwrap_or_else(|| panic!("missing {k}"));
    let key_hex = std::fs::read_to_string(need("--key")).expect("read key");
    let sk_bytes: Vec<u8> = (0..key_hex.trim().len()).step_by(2)
        .map(|i| u8::from_str_radix(&key_hex.trim()[i..i + 2], 16).expect("bad key hex")).collect();
    let sk = ed25519_compact::SecretKey::from_slice(&sk_bytes).expect("bad key");
    let body = std::fs::read(need("--file")).expect("read file");
    let (product, version) = (need("--product"), need("--version"));
    let mut asset = wl_update::Asset {
        os: need("--os"), arch: need("--arch"), url: need("--url"),
        sha256: wl_update::hex(&Sha256::digest(&body)), size: body.len() as u64, sig: String::new(),
    };
    asset.sig = wl_update::hex(&*sk.sign(wl_update::signing_message(&product, &version, &asset).as_bytes(), None));
    let m = wl_update::Manifest { product, version, notes: get("--notes").unwrap_or_default(), assets: vec![asset] };
    println!("{}", serde_json::to_string_pretty(&m).unwrap());
}
