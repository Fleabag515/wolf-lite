//! Generate the release signing key pair.
//!   cargo run -p wl-update --example keygen -- <private-key-file>
//! Writes the PRIVATE key (hex) to the given file (refuses to overwrite it) and
//! prints the PUBLIC key to paste into wl-update's PUBLIC_KEY_HEX.
//! Keep the private key OUT of the repository and back it up: losing it means
//! shipped apps can never be updated, leaking it lets anyone push updates.
fn main() {
    let path = std::env::args().nth(1).expect("usage: keygen <private-key-file>");
    if std::path::Path::new(&path).exists() {
        eprintln!("{path} already exists; refusing to overwrite");
        std::process::exit(1);
    }
    let kp = ed25519_compact::KeyPair::generate();
    std::fs::write(&path, wl_update::hex(&kp.sk[..])).expect("write private key");
    println!("public key: {}", wl_update::hex(&*kp.pk));
    println!("private key written to {path}");
}
