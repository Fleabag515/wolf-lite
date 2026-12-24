//! Sign the files of a release and write its manifest (latest.json), which is what the
//! app reads to find an update. packaging/publish-update.ps1 runs this for you.
//!   cargo run -p wl-update --example sign -- --key <private-key-file> --out latest.json \
//!     --version 0.2.0 --notes "What changed" \
//!     --os windows --arch x86_64 --url https://github.com/<owner>/<repo>/releases/download/v0.2.0/WolfLite.exe --file WolfLite.exe \
//!     --os linux --arch x86_64 --url ... --file ...
//! Each --file takes the --os, --arch and --url given before it. --notes-file reads the
//! text from a file instead. Without --out the manifest is printed.
use sha2::{Digest, Sha256};
use wl_update::{hex, Asset, Manifest};

fn main() {
    let (mut key, mut out) = (None, None);
    let (mut product, mut version, mut notes) = ("wolf-shell".to_string(), String::new(), String::new());
    let (mut os, mut arch, mut url) = (String::new(), "x86_64".to_string(), String::new());
    let mut assets = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(name) = args.next() {
        let v = args.next().unwrap_or_else(|| panic!("{name} needs a value"));
        match name.as_str() {
            "--key" => key = Some(v),
            "--out" => out = Some(v),
            "--product" => product = v,
            "--version" => version = v,
            "--notes" => notes = v,
            "--notes-file" => notes = std::fs::read_to_string(&v).unwrap_or_else(|e| panic!("{v}: {e}")).trim().to_string(),
            "--os" => os = v,
            "--arch" => arch = v,
            "--url" => url = v,
            "--file" => {
                let body = std::fs::read(&v).unwrap_or_else(|e| panic!("{v}: {e}"));
                assets.push(Asset {
                    os: os.clone(), arch: arch.clone(), url: url.clone(),
                    sha256: hex(&Sha256::digest(&body)), size: body.len() as u64, sig: String::new(),
                });
            }
            _ => panic!("unknown option {name}"),
        }
    }
    assert!(!version.is_empty() && !assets.is_empty(), "--version and at least one --file are needed");

    let key = std::fs::read_to_string(key.expect("--key is needed")).expect("read the private key");
    let key: Vec<u8> = (0..key.trim().len()).step_by(2)
        .map(|i| u8::from_str_radix(&key.trim()[i..i + 2], 16).expect("the private key is not hex")).collect();
    let key = ed25519_compact::SecretKey::from_slice(&key).expect("not a private key");
    let sign = |text: String| hex(&*key.sign(text.as_bytes(), None));
    for a in &mut assets {
        a.sig = sign(wl_update::signing_message(&product, &version, a));
    }
    let notes_sig = sign(wl_update::notes_message(&product, &version, &notes));
    let m = Manifest { product, version, notes, notes_sig, assets };

    // Look at it the way the app will: a wrong key or a plain http address would make an
    // update that nobody is ever offered.
    for a in &m.assets {
        let seen = wl_update::pick(&m, "wolf-shell", "0.0.0", &a.os, &a.arch, wl_update::PUBLIC_KEY_HEX);
        assert!(
            seen.is_some_and(|u| u.asset == *a && u.notes == m.notes),
            "the app would not accept the file for {}: is this the private key that belongs to PUBLIC_KEY_HEX, and is its address https?", a.os
        );
    }
    let json = serde_json::to_string_pretty(&m).unwrap();
    match out {
        Some(p) => std::fs::write(&p, json).unwrap_or_else(|e| panic!("{p}: {e}")),
        None => println!("{json}"),
    }
}
