//! WolfLite updater core.
//!
//! Trust model: the release manifest is fetched from a fixed URL, but nothing in
//! it is trusted until its Ed25519 signature verifies against the public key
//! compiled into the app. The signature covers product, version, os, arch, file
//! hash, size and download URL, so a tampered manifest, a swapped URL or a
//! swapped file all fail. The downloaded file must also match the signed
//! SHA-256 and size. Only strictly newer versions are offered (no downgrades).
//! The "what changed" text has a signature of its own and is dropped without it.
//!
//! Privacy: one plain GET of a static file. No identifiers, no telemetry.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::Path;

/// Ed25519 public key (hex) that release manifests must be signed with.
/// Generate a pair with `cargo run -p wl-update --example keygen`. A build made with
/// WOLFLITE_UPDATE_KEY set trusts that key instead: for testing updates, or for a fork.
pub const PUBLIC_KEY_HEX: &str = match option_env!("WOLFLITE_UPDATE_KEY") {
    Some(key) => key,
    None => "89452f67458992669de6151848268009ffe52a110cbbdd058a6c9fdee6e7a254",
};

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
    /// What changed, shown next to the Update button.
    #[serde(default)]
    pub notes: String,
    /// Hex Ed25519 signature over [`notes_message`].
    #[serde(default)]
    pub notes_sig: String,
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

/// The exact bytes that get signed for the "what changed" text.
pub fn notes_message(product: &str, version: &str, notes: &str) -> String {
    format!("wolflite-notes-v1|{product}|{version}|{notes}")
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
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, pk).verify(msg.as_bytes(), &sig).is_ok()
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
    if url.starts_with("https://") {
        return true;
    }
    let Some(rest) = url.strip_prefix("http://") else { return false };
    // plain http only for the loopback host itself: compare the whole host, not a prefix
    // (http://127.0.0.1.evil.example/ and http://127.0.0.1@evil.example/ must not pass)
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return false;
    }
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => authority.rsplit_once(':').filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit())).map(|(h, _)| h).unwrap_or(authority),
    };
    matches!(host, "127.0.0.1" | "localhost" | "::1")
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
        .map(|a| {
            let genuine = verify(pubkey, &notes_message(&m.product, &m.version, &m.notes), &m.notes_sig);
            Update { version: m.version.clone(), notes: if genuine { m.notes.clone() } else { String::new() }, asset: a.clone() }
        })
}

/// What a release calls a WolfLite that a .deb put where only the system may write. It is
/// updated with the next .deb, by the system (see [`install_deb`]).
pub const DEB: &str = "linux-deb";

/// Which of a release's files updates `binary`: the program itself for this system, which
/// takes its place, or the .deb.
pub fn kind(binary: &Path) -> &'static str {
    let by_deb = cfg!(target_os = "linux")
        && binary.starts_with("/usr")
        && ["/usr/bin/apt-get", "/usr/bin/pkexec"].iter().all(|p| Path::new(p).exists())
        && can_self_update(binary).is_err();
    if by_deb { DEB } else { current_os() }
}

/// Fetch the manifest and return a verified newer update of that `kind`, if there is one.
pub fn check(manifest_url: &str, product: &str, current: &str, kind: &str, pubkey: &str) -> Result<Option<Update>, String> {
    if !url_allowed(manifest_url) {
        return Err("update URL must be https".into());
    }
    let answer = wl_net::get(manifest_url)
        .timeout(std::time::Duration::from_secs(10))
        .set("User-Agent", "WolfLite-updater")
        .call();
    let body = match answer {
        Ok(r) => r.into_string().map_err(|e| format!("update check failed: {e}"))?,
        // Nothing has been published there yet, so there is nothing newer.
        Err(wl_net::ureq::Error::Status(404, _)) => return Ok(None),
        Err(e) => return Err(format!("update check failed: {e}")),
    };
    let m = parse_manifest(&body)?;
    Ok(pick(&m, product, current, kind, current_arch(), pubkey))
}

/// Download `u` to `dest`, enforcing the signed size and SHA-256. Deletes the
/// file and errors on any mismatch. `progress` hears how many bytes are in.
pub fn download_verified(u: &Update, dest: &Path, mut progress: impl FnMut(u64)) -> Result<(), String> {
    let a = &u.asset;
    // (No limit for all of it here: that would take the place of the one for silence, see wl-net.)
    let since = std::time::Instant::now();
    let resp = wl_net::get(&a.url)
        .set("User-Agent", "WolfLite-updater")
        .call()
        .map_err(|e| format!("download failed: {e}"))?;
    let mut reader = resp.into_reader().take(a.size + 1);
    // create_new: fail rather than truncate or follow a file/link someone pre-created.
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dest)
        .map_err(|e| format!("cannot create the download file: {e}"))?;
    let (mut h, mut total, mut buf) = (Sha256::new(), 0u64, vec![0u8; 64 * 1024]);
    let res = (|| -> Result<(), String> {
        loop {
            let n = reader.read(&mut buf).map_err(|e| format!("download failed: {e}"))?;
            if n == 0 {
                break;
            }
            if since.elapsed().as_secs() > 1800 {
                return Err("the download takes too long. Try again later".into());
            }
            total += n as u64;
            if total > a.size {
                return Err("download larger than the signed size".into());
            }
            h.update(&buf[..n]);
            f.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            progress(total);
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

/// A fresh, unpredictable file name inside `dir` (which should be private to the
/// user, not the shared temp folder).
pub fn unique_path(dir: &Path, prefix: &str) -> std::path::PathBuf {
    let mut b = [0u8; 12];
    getrandom::getrandom(&mut b).expect("OS random source unavailable");
    dir.join(format!("{prefix}-{}.bin", hex(&b)))
}

/// The file that should be replaced to update this install. Normally the
/// running exe; for an AppImage the exe lives inside a read-only mount, and the
/// real file is named by `$APPIMAGE`.
///
/// This is the place it was started from, as found out at the first call, which has to come
/// early: once an update has put another file there, Linux names the file this process came
/// from, "...old (deleted)", which can be neither started nor updated.
pub fn running_binary() -> std::io::Result<std::path::PathBuf> {
    static FOUND: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    if let Some(p) = FOUND.get() {
        return Ok(p.clone());
    }
    find_running_binary().map(|p| FOUND.get_or_init(|| p).clone())
}
fn find_running_binary() -> std::io::Result<std::path::PathBuf> {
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
            "WolfLite can't change its own folder ({}). Download the new version from github.com/Fleabag515/wolf-lite/releases and install it over this one.",
            dir.display()
        )),
    }
}

/// Installs a downloaded .deb over the one WolfLite came from. The system asks for your
/// password in a window of its own; WolfLite never sees it.
pub fn install_deb(deb: &Path) -> Result<(), String> {
    let done = std::process::Command::new("pkexec")
        .args(["/usr/bin/apt-get", "install", "-y"])
        .arg(deb)
        .stdin(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("could not ask for your password: {e}"))?;
    match done.code() {
        Some(0) => Ok(()),
        // pkexec: the window was closed, or there was no permission
        Some(126 | 127) => Err("It needs your password to install the new version, so nothing was changed.".into()),
        _ => Err("The system could not install the new version. Close other programs that install software and try again.".into()),
    }
}

/// Replace the running executable with `new`. Windows lets a running exe be
/// renamed but not overwritten, so: current -> current.old, new -> current.
/// The new one is first written in full next to it, so that being killed (or a power cut) at
/// any moment leaves a whole program. The `.old` file is removed on next start ([`cleanup_old`]).
pub fn swap_exe(new: &Path, current: &Path) -> Result<(), String> {
    let (old, next) = (old_path(current), beside(current, ".new"));
    let put = || {
        let _ = std::fs::remove_file(&next);
        std::fs::copy(new, &next)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&next, std::fs::Permissions::from_mode(0o755))?;
        }
        std::fs::OpenOptions::new().write(true).open(&next)?.sync_all()
    };
    let done = put().map_err(|e| format!("cannot install the update: {e}")).and_then(|()| {
        let _ = std::fs::remove_file(&old);
        // (Where a file can have two names, there is a program in its place at every moment.)
        if cfg!(windows) || std::fs::hard_link(current, &old).is_err() {
            std::fs::rename(current, &old).map_err(|e| format!("cannot move the running app aside: {e}"))?;
        }
        std::fs::rename(&next, current).map_err(|e| {
            let _ = std::fs::rename(&old, current);
            format!("cannot install the update: {e}")
        })
    });
    if done.is_err() {
        let _ = std::fs::remove_file(&next);
    }
    done
}

/// Takes [`swap_exe`] back: the new program can't be started here.
pub fn undo_swap(current: &Path) -> std::io::Result<()> {
    std::fs::rename(old_path(current), current)
}

fn beside(current: &Path, end: &str) -> std::path::PathBuf {
    let mut s = current.as_os_str().to_os_string();
    s.push(end);
    s.into()
}
fn old_path(current: &Path) -> std::path::PathBuf {
    beside(current, ".old")
}

/// Delete the leftover from a previous update. Only call this when no update is
/// on probation (see [`startup_check`]).
pub fn cleanup_old(current: &Path) {
    let _ = std::fs::remove_file(old_path(current));
    let _ = std::fs::remove_file(bad_path(current));
    let _ = std::fs::remove_file(beside(current, ".new")); // (killed while it was written)
}

fn bad_path(current: &Path) -> std::path::PathBuf {
    beside(current, ".bad")
}

const MARKER: &str = "update-pending";
/// A new build that has not stayed up this many starts in a row is rolled back.
pub const MAX_UNHEALTHY_STARTS: u32 = 3;

/// Written just before relaunching into a freshly installed build. While it
/// exists the previous build is kept (as `<exe>.old`) so we can go back.
pub fn mark_pending(data_dir: &Path, from: &str, to: &str) -> std::io::Result<()> {
    write_marker(&data_dir.join(MARKER), &format!("starts=0\nfrom={from}\nto={to}\n"))
}

/// In one go: half of it would count as none, and then the previous build is deleted.
fn write_marker(marker: &Path, text: &str) -> std::io::Result<()> {
    let new = beside(marker, ".new");
    std::fs::write(&new, text)?;
    std::fs::rename(&new, marker)
}

/// There is no update on probation (any more).
pub fn forget_pending(data_dir: &Path) {
    let marker = data_dir.join(MARKER);
    let _ = std::fs::remove_file(&marker).or_else(|_| std::fs::remove_dir_all(&marker));
}

/// A build on probation was closed as it should be, before it had been up for long. That is no
/// failed start: only those in a row count.
pub fn ended_well(data_dir: &Path) {
    let marker = data_dir.join(MARKER);
    if let Ok(text) = std::fs::read_to_string(&marker) {
        let rest: String = text.lines().filter(|l| !l.starts_with("starts=")).map(|l| format!("{l}\n")).collect();
        let _ = write_marker(&marker, &format!("starts=0\n{rest}"));
    }
}

/// The version an update that is still on probation installed.
pub fn pending_version(data_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(data_dir.join(MARKER)).ok()?;
    text.lines().find_map(|l| l.strip_prefix("to=")).map(str::to_owned)
}

#[derive(Debug, PartialEq)]
pub enum Startup {
    /// No update on probation: normal start (call [`cleanup_old`]).
    Normal,
    /// First starts of a new build: keep the old copy, and call
    /// [`confirm_healthy`] once the app has been running for a while.
    Probation,
    /// The new build kept failing to start: the old build has been restored at
    /// the same path. Relaunch it and exit.
    RolledBack,
}

/// Call first thing at startup. Counts this start, and if the freshly installed
/// build has now failed to become healthy [`MAX_UNHEALTHY_STARTS`] times in a
/// row, puts the previous build back.
pub fn startup_check(data_dir: &Path, binary: &Path) -> Startup {
    let marker = data_dir.join(MARKER);
    let text = match std::fs::read(&marker) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Startup::Normal,
        // There is one, whatever it says: the previous build may still be needed.
        Err(_) => return Startup::Probation,
    };
    let starts: u32 = text
        .lines()
        .find_map(|l| l.strip_prefix("starts="))
        .and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|n| *n < MAX_UNHEALTHY_STARTS) // (else it is damaged)
        .unwrap_or(0)
        + 1;
    if starts >= MAX_UNHEALTHY_STARTS {
        let old = old_path(binary);
        if old.is_file() {
            let bad = bad_path(binary);
            let _ = std::fs::remove_file(&bad);
            // current (bad) -> .bad, .old -> current; undo if the second step fails
            if std::fs::rename(binary, &bad).is_ok() {
                if std::fs::rename(&old, binary).is_ok() {
                    let _ = std::fs::remove_file(&marker);
                    return Startup::RolledBack;
                }
                let _ = std::fs::rename(&bad, binary);
            }
        }
        // nothing to go back to: stop counting so we do not keep retrying
        let _ = std::fs::remove_file(&marker);
        return Startup::Normal;
    }
    let rest: String = text.lines().filter(|l| !l.starts_with("starts=")).map(|l| format!("{l}\n")).collect();
    let _ = write_marker(&marker, &format!("starts={starts}\n{rest}"));
    Startup::Probation
}

/// The new build has proven itself: forget the probation and delete the old copy.
pub fn confirm_healthy(data_dir: &Path, binary: &Path) {
    forget_pending(data_dir);
    cleanup_old(binary);
}

/// Start `binary` detached from this process (it survives us exiting).
pub fn spawn_detached(binary: &Path, args: &[&str]) -> std::io::Result<()> {
    let mut child = spawn(binary, args)?;
    // (one that nobody waits for stays among the processes after it has ended, and looks alive)
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// The same for a build that was just installed. An error if it ends at once and says that it
/// failed, as one does for which the system lacks something. Takes a moment.
pub fn spawn_new_build(binary: &Path, args: &[&str]) -> Result<(), String> {
    let mut child = spawn(binary, args).map_err(|e| e.to_string())?;
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        match child.try_wait() {
            Ok(None) => {}
            Ok(Some(how)) if !how.success() => return Err(how.to_string()),
            _ => return Ok(()),
        }
    }
    std::thread::spawn(move || child.wait());
    Ok(())
}

fn spawn(binary: &Path, args: &[&str]) -> std::io::Result<std::process::Child> {
    let mut cmd = std::process::Command::new(binary);
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0000_0008 | 0x0000_0200); // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.spawn()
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
        let notes_sig = hex(&*kp.sk.sign(notes_message("wolf-shell", version, "Faster | nicer").as_bytes(), None));
        Manifest { product: "wolf-shell".into(), version: version.into(), notes: "Faster | nicer".into(), notes_sig, assets: vec![a] }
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
        // prefix and userinfo tricks must not pass as loopback
        assert!(!url_allowed("http://127.0.0.1.evil.example/x"));
        assert!(!url_allowed("http://localhost.evil.example/x"));
        assert!(!url_allowed("http://127.0.0.1@evil.example/x"));
        assert!(!url_allowed("http://127.0.0.1:80@evil.example/x"));
        assert!(url_allowed("http://localhost:9000/x"));
        assert!(url_allowed("http://[::1]:9000/x"));
        assert!(!url_allowed("ftp://example.com/x"));
    }

    #[test]
    fn valid_signature_is_offered_and_tampering_is_not() {
        let (pk, kp) = keypair();
        let m = signed(&kp, "0.2.0", "https://example.com/w.exe", b"binary");
        let (os, arch) = (current_os(), current_arch());
        assert_eq!(pick(&m, "wolf-shell", "0.1.0", os, arch, &pk).unwrap().notes, "Faster | nicer");
        // someone else's text is not shown; the update itself is still good
        let mut t = m.clone();
        t.notes = "Call this number".into();
        assert_eq!(pick(&t, "wolf-shell", "0.1.0", os, arch, &pk).unwrap().notes, "");
        // a manifest from before the text was signed
        let old: Manifest = serde_json::from_str(&serde_json::to_string(&m).unwrap().replace("notes_sig", "other")).unwrap();
        assert_eq!(pick(&old, "wolf-shell", "0.1.0", os, arch, &pk).unwrap().notes, "");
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
        let mut seen = 0;
        download_verified(&u, &dest, |n| seen = n).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), body);
        assert_eq!(seen, body.len() as u64, "progress reaches the end");
        let _ = std::fs::remove_file(&dest);

        // server serves different bytes than were signed -> rejected and removed
        let url2 = serve(b"tampered binary".to_vec());
        let m2 = signed(&kp, "0.2.0", &url2, &body);
        let u2 = Update { version: "0.2.0".into(), notes: String::new(), asset: m2.assets[0].clone() };
        let dest2 = std::env::temp_dir().join(format!("wl-update-test-{}-b", std::process::id()));
        assert!(download_verified(&u2, &dest2, |_| {}).is_err());
        assert!(!dest2.exists(), "failed download must not leave a file");
    }

    fn rollback_sandbox(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("wl-update-rb-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("app.exe");
        std::fs::write(&exe, b"NEW-BUGGY").unwrap();
        std::fs::write(old_path(&exe), b"OLD-GOOD").unwrap();
        (dir, exe)
    }

    #[test]
    fn a_new_build_that_keeps_failing_is_rolled_back() {
        let (dir, exe) = rollback_sandbox("fail");
        assert_eq!(pending_version(&dir), None);
        mark_pending(&dir, "0.1.0", "0.2.0").unwrap();
        // first starts are on probation and keep the old copy
        assert_eq!(startup_check(&dir, &exe), Startup::Probation);
        assert_eq!(pending_version(&dir).as_deref(), Some("0.2.0"));
        assert_eq!(startup_check(&dir, &exe), Startup::Probation);
        assert!(old_path(&exe).is_file(), "old build kept while on probation");
        // third failed start: the old build is put back
        assert_eq!(startup_check(&dir, &exe), Startup::RolledBack);
        assert_eq!(std::fs::read(&exe).unwrap(), b"OLD-GOOD");
        assert_eq!(std::fs::read(bad_path(&exe)).unwrap(), b"NEW-BUGGY");
        assert!(!dir.join(MARKER).exists());
        // next start is normal and tidies up
        assert_eq!(startup_check(&dir, &exe), Startup::Normal);
        cleanup_old(&exe);
        assert!(!bad_path(&exe).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_healthy_new_build_clears_probation_and_the_old_copy() {
        let (dir, exe) = rollback_sandbox("ok");
        mark_pending(&dir, "0.1.0", "0.2.0").unwrap();
        assert_eq!(startup_check(&dir, &exe), Startup::Probation);
        confirm_healthy(&dir, &exe);
        assert!(!old_path(&exe).exists() && !dir.join(MARKER).exists());
        assert_eq!(std::fs::read(&exe).unwrap(), b"NEW-BUGGY", "the new build stays");
        assert_eq!(startup_check(&dir, &exe), Startup::Normal);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn closing_a_new_build_early_is_no_failure_and_a_marker_that_cannot_be_read_is_one() {
        let (dir, exe) = rollback_sandbox("early");
        mark_pending(&dir, "0.1.0", "0.2.0").unwrap();
        for _ in 0..5 {
            assert_eq!(startup_check(&dir, &exe), Startup::Probation);
            ended_well(&dir);
        }
        assert_eq!(pending_version(&dir).as_deref(), Some("0.2.0"));
        // Two failures, one good end, and it counts from the start again.
        startup_check(&dir, &exe);
        startup_check(&dir, &exe);
        ended_well(&dir);
        assert_eq!(startup_check(&dir, &exe), Startup::Probation);
        std::fs::write(dir.join(MARKER), [0xff, 0xfe, 0]).unwrap();
        assert_eq!(startup_check(&dir, &exe), Startup::Probation);
        std::fs::remove_file(dir.join(MARKER)).unwrap();
        std::fs::create_dir(dir.join(MARKER)).unwrap();
        assert_eq!(startup_check(&dir, &exe), Startup::Probation);
        assert!(old_path(&exe).is_file());
        confirm_healthy(&dir, &exe);
        assert_eq!(startup_check(&dir, &exe), Startup::Normal);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_new_build_that_ends_at_once_is_noticed() {
        let sh = Path::new("/bin/sh");
        assert!(spawn_new_build(sh, &["-c", "exit 127"]).is_err());
        assert!(spawn_new_build(sh, &["-c", "exit 0"]).is_ok());
        assert!(spawn_new_build(sh, &["-c", "sleep 2; exit 1"]).is_ok());
        assert!(spawn_new_build(Path::new("/nonexistent"), &[]).is_err());
    }

    #[test]
    fn rollback_with_nothing_to_restore_gives_up_cleanly() {
        let (dir, exe) = rollback_sandbox("none");
        std::fs::remove_file(old_path(&exe)).unwrap();
        mark_pending(&dir, "0.1.0", "0.2.0").unwrap();
        startup_check(&dir, &exe);
        startup_check(&dir, &exe);
        assert_eq!(startup_check(&dir, &exe), Startup::Normal);
        assert_eq!(std::fs::read(&exe).unwrap(), b"NEW-BUGGY");
        assert!(!dir.join(MARKER).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn downloads_never_overwrite_or_follow_an_existing_file() {
        let (_, kp) = keypair();
        let body = b"payload".to_vec();
        let url = serve(body.clone());
        let m = signed(&kp, "0.2.0", &url, &body);
        let u = Update { version: "0.2.0".into(), notes: String::new(), asset: m.assets[0].clone() };
        let dir = std::env::temp_dir().join(format!("wl-update-excl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let victim = dir.join("victim.txt");
        std::fs::write(&victim, b"precious").unwrap();
        assert!(download_verified(&u, &victim, |_| {}).is_err(), "must refuse an existing target");
        assert_eq!(std::fs::read(&victim).unwrap(), b"precious", "target untouched");
        // names are unpredictable and unique
        assert_ne!(unique_path(&dir, "u"), unique_path(&dir, "u"));
        let _ = std::fs::remove_dir_all(&dir);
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
        undo_swap(&cur).unwrap();
        assert_eq!(std::fs::read(&cur).unwrap(), b"old");
        swap_exe(&new, &cur).unwrap();
        cleanup_old(&cur);
        assert!(!old_path(&cur).exists());
        // missing source: the original must be restored
        std::fs::write(&cur, b"keep").unwrap();
        assert!(swap_exe(&dir.join("missing.exe"), &cur).is_err());
        assert_eq!(std::fs::read(&cur).unwrap(), b"keep");
        assert!(!beside(&cur, ".new").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
