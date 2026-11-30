//! WolfLite updater core.
//!
//! Trust model: the release manifest is fetched from a fixed URL, but nothing in
//! it is trusted until its Ed25519 signature verifies against the public key
//! compiled into the app. The signature covers product, version, os, arch, file
//! hash, size and download URL, so a tampered manifest, a swapped URL or a
//! swapped file all fail. The downloaded file must also match the signed
//! SHA-256 and size. Only strictly newer versions are offered (no downgrades).
//!
//! Privacy: one plain GET of a static file. No identifiers, no telemetry.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::Path;

/// Ed25519 public key (hex) that release manifests must be signed with.
/// Generate a pair with `cargo run -p wl-update --example keygen`.
pub const PUBLIC_KEY_HEX: &str = "89452f67458992669de6151848268009ffe52a110cbbdd058a6c9fdee6e7a254";

/// Where the app looks for updates (GitHub serves the newest release's asset here).
pub const DEFAULT_MANIFEST_URL: &str =
    "https://github.com/Fleabag515/wolf-lite/releases/latest/download/latest.json";

/// Refuse absurd downloads regardless of what a manifest claims.
const MAX_DOWNLOAD: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Asset {
    pub os: String,
    pub arch: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    /// Hex Ed25519 signature over [`signing_message`].
    pub sig: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Manifest {
    pub product: String,
    pub version: String,
    #[serde(default)]
    pub notes: String,
    pub assets: Vec<Asset>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Update {
    pub version: String,
    pub notes: String,
    pub asset: Asset,
}

pub fn current_os() -> &'static str {
    if cfg!(windows) { "windows" } else if cfg!(target_os = "macos") { "macos" } else { "linux" }
}

pub fn current_arch() -> &'static str {
    if cfg!(target_arch = "aarch64") { "aarch64" } else { "x86_64" }
}

/// The exact bytes that get signed for one asset.
pub fn signing_message(product: &str, version: &str, a: &Asset) -> String {
    format!(
        "wolflite-update-v1|{product}|{version}|{}|{}|{}|{}|{}",
        a.os, a.arch, a.sha256, a.size, a.url
    )
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || !s.is_ascii() {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn verify(pubkey_hex: &str, msg: &str, sig_hex: &str) -> bool {
    let (Some(pk), Some(sig)) = (unhex(pubkey_hex), unhex(sig_hex)) else { return false };
    let (Ok(pk), Ok(sig)) = (ed25519_compact::PublicKey::from_slice(&pk), ed25519_compact::Signature::from_slice(&sig))
    else {
        return false;
    };
    pk.verify(msg.as_bytes(), &sig).is_ok()
}

/// Release versions compare numerically; a pre-release (`1.2.0-beta`) sorts
/// below its release.
fn version_key(v: &str) -> (Vec<u64>, bool) {
    let (core, pre) = match v.split_once('-') {
        Some((c, _)) => (c, true),
        None => (v, false),
    };
    (core.split('.').map(|p| p.parse().unwrap_or(0)).collect(), !pre)
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    let (mut a, ra) = version_key(candidate);
    let (mut b, rb) = version_key(current);
    let n = a.len().max(b.len());
    a.resize(n, 0);
    b.resize(n, 0);
    (a, ra) > (b, rb)
}

/// https only; plain http is allowed solely for loopback (local testing).
pub fn url_allowed(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://127.0.0.1") || url.starts_with("http://localhost")
}

pub fn parse_manifest(json: &str) -> Result<Manifest, String> {
    serde_json::from_str(json).map_err(|e| format!("bad update manifest: {e}"))
}

/// The newest verified update for this platform, if any. Unsigned or badly
/// signed assets are ignored.
pub fn pick(m: &Manifest, product: &str, current: &str, os: &str, arch: &str, pubkey: &str) -> Option<Update> {
    if m.product != product || !is_newer(&m.version, current) {
        return None;
    }
    m.assets
        .iter()
        .find(|a| {
            a.os == os
                && a.arch == arch
                && url_allowed(&a.url)
                && a.size <= MAX_DOWNLOAD
                && verify(pubkey, &signing_message(&m.product, &m.version, a), &a.sig)
        })
        .map(|a| Update { version: m.version.clone(), notes: m.notes.clone(), asset: a.clone() })
}

/// Fetch the manifest and return a verified newer update, if there is one.
pub fn check(manifest_url: &str, product: &str, current: &str, pubkey: &str) -> Result<Option<Update>, String> {
    if !url_allowed(manifest_url) {
        return Err("update URL must be https".into());
    }
    let body = ureq::get(manifest_url)
        .timeout(std::time::Duration::from_secs(10))
        .set("User-Agent", "WolfLite-updater")
        .call()
        .map_err(|e| format!("update check failed: {e}"))?
        .into_string()
        .map_err(|e| format!("update check failed: {e}"))?;
    let m = parse_manifest(&body)?;
    Ok(pick(&m, product, current, current_os(), current_arch(), pubkey))
}

/// Download `u` to `dest`, enforcing the signed size and SHA-256. Deletes the
/// file and errors on any mismatch.
pub fn download_verified(u: &Update, dest: &Path) -> Result<(), String> {
    let a = &u.asset;
    let resp = ureq::get(&a.url)
        .timeout(std::time::Duration::from_secs(600))
        .set("User-Agent", "WolfLite-updater")
        .call()
        .map_err(|e| format!("download failed: {e}"))?;
    let mut reader = resp.into_reader().take(a.size + 1);
    let mut f = std::fs::File::create(dest).map_err(|e| e.to_string())?;
    let (mut h, mut total, mut buf) = (Sha256::new(), 0u64, vec![0u8; 64 * 1024]);
    let res = (|| -> Result<(), String> {
        loop {
            let n = reader.read(&mut buf).map_err(|e| format!("download failed: {e}"))?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > a.size {
                return Err("download larger than the signed size".into());
            }
            h.update(&buf[..n]);
            f.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        }
        if total != a.size {
            return Err("download shorter than the signed size".into());
        }
        if hex(&h.finalize()) != a.sha256.to_ascii_lowercase() {
            return Err("download does not match the signed checksum".into());
        }
        Ok(())
    })();
    drop(f);
    if res.is_err() {
        let _ = std::fs::remove_file(dest);
    }
    res
}

/// The file that should be replaced to update this install. Normally the
/// running exe; for an AppImage the exe lives inside a read-only mount, and the
/// real file is named by `$APPIMAGE`.
pub fn running_binary() -> std::io::Result<std::path::PathBuf> {
    if let Some(p) = std::env::var_os("APPIMAGE").filter(|v| !v.is_empty()) {
        let p = std::path::PathBuf::from(p);
        if p.is_file() {
            return Ok(p);
        }
    }
    std::env::current_exe()
}

/// Can we replace `binary` in place? False for system-wide installs (for
/// example /usr/bin from a .deb), which must be updated by the package manager.
pub fn can_self_update(binary: &Path) -> Result<(), String> {
    let dir = binary.parent().ok_or("cannot find the install folder")?;
    let probe = dir.join(format!(".wl-write-test-{}", std::process::id()));
    match std::fs::File::create(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            Ok(())
        }
        Err(_) => Err(format!(
            "WolfLite is installed in {} which you cannot write to. Update it with your package manager or reinstall.",
            dir.display()
        )),
    }
}

/// Replace the running executable with `new`. Windows lets a running exe be
/// renamed but not overwritten, so: current -> current.old, new -> current.
/// Rolls back if the copy fails. The `.old` file is removed on next start
/// ([`cleanup_old`]).
pub fn swap_exe(new: &Path, current: &Path) -> Result<(), String> {
    let old = old_path(current);
    let _ = std::fs::remove_file(&old);
    std::fs::rename(current, &old).map_err(|e| format!("cannot move the running app aside: {e}"))?;
    if let Err(e) = std::fs::copy(new, current) {
        let _ = std::fs::remove_file(current);
        let _ = std::fs::rename(&old, current);
        return Err(format!("cannot install the update: {e}"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(current, std::fs::Permissions::from_mode(0o755));
    }
    Ok(())
}

fn old_path(current: &Path) -> std::path::PathBuf {
    let mut s = current.as_os_str().to_os_string();
    s.push(".old");
    s.into()
}

/// Delete the leftover from a previous update. Call once at startup.
pub fn cleanup_old(current: &Path) {
    let _ = std::fs::remove_file(old_path(current));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    fn keypair() -> (String, ed25519_compact::KeyPair) {
        let kp = ed25519_compact::KeyPair::from_seed(ed25519_compact::Seed::new([7u8; 32]));
        (hex(&*kp.pk), kp)
    }

    fn signed(kp: &ed25519_compact::KeyPair, version: &str, url: &str, body: &[u8]) -> Manifest {
        let mut a = Asset {
            os: current_os().into(),
            arch: current_arch().into(),
            url: url.into(),
            sha256: hex(&Sha256::digest(body)),
            size: body.len() as u64,
            sig: String::new(),
        };
        a.sig = hex(&*kp.sk.sign(signing_message("wolf-shell", version, &a).as_bytes(), None));
        Manifest { product: "wolf-shell".into(), version: version.into(), notes: "n".into(), assets: vec![a] }
    }

    #[test]
    fn version_ordering() {
        assert!(is_newer("0.2.0", "0.1.9"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(is_newer("0.10.0", "0.9.0"), "numeric, not lexical");
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1.0", "0.2.0"), "never downgrade");
        assert!(!is_newer("1.0.0-beta", "1.0.0"), "pre-release is older than release");
        assert!(is_newer("1.0.0", "1.0.0-beta"));
    }

    #[test]
    fn only_https_or_loopback_urls() {
        assert!(url_allowed("https://github.com/x"));
        assert!(url_allowed("http://127.0.0.1:9000/x"));
        assert!(!url_allowed("http://example.com/x"));
        assert!(!url_allowed("ftp://example.com/x"));
    }

    #[test]
    fn valid_signature_is_offered_and_tampering_is_not() {
        let (pk, kp) = keypair();
        let m = signed(&kp, "0.2.0", "https://example.com/w.exe", b"binary");
        let (os, arch) = (current_os(), current_arch());
        assert!(pick(&m, "wolf-shell", "0.1.0", os, arch, &pk).is_some());
        // already current / older
        assert!(pick(&m, "wolf-shell", "0.2.0", os, arch, &pk).is_none());
        // wrong product
        assert!(pick(&m, "other", "0.1.0", os, arch, &pk).is_none());
        // swapped URL, hash, size, version and wrong key all fail
        let mut t = m.clone();
        t.assets[0].url = "https://evil.example/w.exe".into();
        assert!(pick(&t, "wolf-shell", "0.1.0", os, arch, &pk).is_none());
        let mut t = m.clone();
        t.assets[0].sha256 = hex(&Sha256::digest(b"other"));
        assert!(pick(&t, "wolf-shell", "0.1.0", os, arch, &pk).is_none());
        let mut t = m.clone();
        t.assets[0].size += 1;
        assert!(pick(&t, "wolf-shell", "0.1.0", os, arch, &pk).is_none());
        let mut t = m.clone();
        t.version = "9.9.9".into();
        assert!(pick(&t, "wolf-shell", "0.1.0", os, arch, &pk).is_none());
        let other = ed25519_compact::KeyPair::from_seed(ed25519_compact::Seed::new([9u8; 32]));
        assert!(pick(&m, "wolf-shell", "0.1.0", os, arch, &hex(&*other.pk)).is_none());
        // unsigned
        let mut t = m.clone();
        t.assets[0].sig.clear();
        assert!(pick(&t, "wolf-shell", "0.1.0", os, arch, &pk).is_none());
    }

    /// One-shot local HTTP server returning `body` for any request.
    fn serve(body: Vec<u8>) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming().flatten().take(4) {
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut line = String::new();
                while r.read_line(&mut line).map(|n| n > 2).unwrap_or(false) {
                    line.clear();
                }
                let mut s = s;
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = s.write_all(&body);
            }
        });
        format!("http://127.0.0.1:{port}/f")
    }

    #[test]
    fn download_enforces_size_and_checksum() {
        let (_, kp) = keypair();
        let body = b"the new binary".to_vec();
        let url = serve(body.clone());
        let m = signed(&kp, "0.2.0", &url, &body);
        let u = Update { version: "0.2.0".into(), notes: String::new(), asset: m.assets[0].clone() };
        let dest = std::env::temp_dir().join(format!("wl-update-test-{}-a", std::process::id()));
        download_verified(&u, &dest).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), body);
        let _ = std::fs::remove_file(&dest);

        // server serves different bytes than were signed -> rejected and removed
        let url2 = serve(b"tampered binary".to_vec());
        let m2 = signed(&kp, "0.2.0", &url2, &body);
        let u2 = Update { version: "0.2.0".into(), notes: String::new(), asset: m2.assets[0].clone() };
        let dest2 = std::env::temp_dir().join(format!("wl-update-test-{}-b", std::process::id()));
        assert!(download_verified(&u2, &dest2).is_err());
        assert!(!dest2.exists(), "failed download must not leave a file");
    }

    #[test]
    fn self_update_needs_a_writable_folder() {
        let dir = std::env::temp_dir().join(format!("wl-update-w-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(can_self_update(&dir.join("app")).is_ok());
        assert!(can_self_update(&dir.join("missing-dir/app")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn swap_replaces_and_rolls_back() {
        let dir = std::env::temp_dir().join(format!("wl-update-swap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (cur, new) = (dir.join("app.exe"), dir.join("new.exe"));
        std::fs::write(&cur, b"old").unwrap();
        std::fs::write(&new, b"new").unwrap();
        swap_exe(&new, &cur).unwrap();
        assert_eq!(std::fs::read(&cur).unwrap(), b"new");
        assert_eq!(std::fs::read(old_path(&cur)).unwrap(), b"old");
        cleanup_old(&cur);
        assert!(!old_path(&cur).exists());
        // missing source: the original must be restored
        std::fs::write(&cur, b"keep").unwrap();
        assert!(swap_exe(&dir.join("missing.exe"), &cur).is_err());
        assert_eq!(std::fs::read(&cur).unwrap(), b"keep");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
