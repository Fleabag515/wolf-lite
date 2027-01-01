//! LiteWolf updater core.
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
    "https://github.com/Fleabag515/litewolf/releases/latest/download/latest.json";
/// The same when LiteWolf was called WolfLite. GitHub leads from there to the new address once the
/// repository has its new name; until then only this one is there.
const OLD_MANIFEST_URL: &str = "https://github.com/Fleabag515/wolf-lite/releases/latest/download/latest.json";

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

/// What a release calls a LiteWolf that a .deb put where only the system may write. It is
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
    let old = (manifest_url == DEFAULT_MANIFEST_URL).then_some(OLD_MANIFEST_URL);
    let Some(body) = first_found(&[Some(manifest_url), old])? else { return Ok(None) };
    let m = parse_manifest(&body)?;
    Ok(pick(&m, product, current, kind, current_arch(), pubkey))
}

/// What is at the first of these addresses that has something.
fn first_found(urls: &[Option<&str>]) -> Result<Option<String>, String> {
    for url in urls.iter().flatten() {
        if !url_allowed(url) {
            return Err("update URL must be https".into());
        }
        let answer = wl_net::get(url)
            .timeout(std::time::Duration::from_secs(10))
            .set("User-Agent", "LiteWolf-updater")
            .call();
        match answer {
            Ok(r) => return r.into_string().map(Some).map_err(|e| format!("update check failed: {e}")),
            Err(wl_net::ureq::Error::Status(404, _)) => {}
            Err(e) => return Err(format!("update check failed: {e}")),
        }
    }
    // Nothing has been published there yet, so there is nothing newer.
    Ok(None)
}

/// Download `u` to `dest`, enforcing the signed size and SHA-256. Deletes the
/// file and errors on any mismatch. `progress` hears how many bytes are in.
pub fn download_verified(u: &Update, dest: &Path, mut progress: impl FnMut(u64)) -> Result<(), String> {
    let a = &u.asset;
    let resp = wl_net::get(&a.url)
        .timeout(std::time::Duration::from_secs(600))
        .set("User-Agent", "LiteWolf-updater")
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
            "LiteWolf can't change its own folder ({}). Download the new version from github.com/Fleabag515/litewolf/releases and install it over this one.",
            dir.display()
        )),
    }
}

/// Installs a downloaded .deb over the one LiteWolf came from. The system asks for your
/// password in a window of its own; LiteWolf never sees it.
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

/// Delete the leftover from a previous update. Only call this when no update is
/// on probation (see [`startup_check`]).
pub fn cleanup_old(current: &Path) {
    let _ = std::fs::remove_file(old_path(current));
    let _ = std::fs::remove_file(bad_path(current));
}

fn bad_path(current: &Path) -> std::path::PathBuf {
    let mut s = current.as_os_str().to_os_string();
    s.push(".bad");
    s.into()
}

const MARKER: &str = "update-pending";
/// When this many starts of a new build were counted and none has stayed up, it is rolled back:
/// this one is the start that does so, after the others have failed.
pub const MAX_UNHEALTHY_STARTS: u32 = 3;

/// Written just before relaunching into a freshly installed build. While it
/// exists the previous build is kept (as `<exe>.old`) so we can go back.
pub fn mark_pending(data_dir: &Path, from: &str, to: &str) -> std::io::Result<()> {
    forget_notes(data_dir); // (they are about another version)
    std::fs::write(data_dir.join(MARKER), format!("starts=0\nfrom={from}\nto={to}\n"))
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

/// Call this first of all in a process that starts LiteWolf. A start is counted when it is known
/// how it went ([`startup_check`]), and one that crashes before that never gets there. So while
/// an update is on probation, each start leaves a note (an empty file whose name says which
/// process it is), and [`start_is_over`] takes it away. If the process of a note is gone, that
/// start has failed, and is counted here.
///
/// `RolledBack` as in [`startup_check`], but never while another LiteWolf with a note runs or
/// starts: that one may be this very version, and well.
pub fn begin_start(data_dir: &Path, binary: &Path) -> Startup {
    let marker = data_dir.join(MARKER);
    let Ok(text) = std::fs::read_to_string(&marker) else { return Startup::Normal };
    let (mut failed, mut others) = (false, false);
    for (note, process, is_counted) in notes(data_dir) {
        if runs(&note, &process) {
            others = true;
        // (Of several starts at once, only the one that removes it counts it. And several that
        // ended together, as when the computer is switched off, are one failure.)
        } else if std::fs::remove_file(&note).is_ok() && !is_counted {
            failed = true;
        }
    }
    if failed {
        let (before, rest) = counted(&text);
        let starts = before.saturating_add(1);
        let _ = std::fs::write(&marker, format!("starts={starts}\n{rest}"));
        if starts.saturating_add(1) >= MAX_UNHEALTHY_STARTS && !others {
            return go_back(data_dir, binary);
        }
    }
    leave_note(data_dir);
    Startup::Probation
}

/// This start did not crash: another LiteWolf took over, or a message says why it can't start, or
/// it ends as usual.
pub fn start_is_over(data_dir: &Path) {
    if let Some(me) = this_process() {
        let _ = std::fs::remove_file(data_dir.join(format!("{NOTE}{me}")));
        let _ = std::fs::remove_file(data_dir.join(format!("{NOTE}{me}{COUNTED}")));
    }
}

/// Does another LiteWolf of a version on probation run, and was counted? Then it is the one to be
/// judged, and not a start that can't reach it.
pub fn another_is_judged(data_dir: &Path) -> bool {
    let me = this_process();
    notes(data_dir).iter().any(|(note, process, is_counted)| *is_counted && me.as_ref() != Some(process) && runs(note, process))
}

const NOTE: &str = "update-start-";
/// The end of a note's name once [`startup_check`] has counted that start. It then only says
/// that this LiteWolf runs.
const COUNTED: &str = ".counted";

/// Each note: the file, the process, and whether that start is counted already.
fn notes(data_dir: &Path) -> Vec<(std::path::PathBuf, String, bool)> {
    let of = |e: std::fs::DirEntry| {
        let name = e.file_name().into_string().ok()?;
        let process = name.strip_prefix(NOTE)?;
        let counted = process.strip_suffix(COUNTED);
        Some((e.path(), counted.unwrap_or(process).to_string(), counted.is_some()))
    };
    std::fs::read_dir(data_dir).into_iter().flatten().flatten().filter_map(of).collect()
}
fn forget_notes(data_dir: &Path) {
    for (note, ..) in notes(data_dir) {
        let _ = std::fs::remove_file(note);
    }
}

/// Linux: a process is its number and when it started, so another one that gets the same number
/// later is not taken for it. (No file is locked for this: not every file system can.)
#[cfg(target_os = "linux")]
fn process(pid: &str) -> Option<String> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // "7 (any name) S 1 ...": the state is the 3rd field, the time the 22nd
    let mut fields = stat.rsplit_once(')')?.1.split_whitespace();
    let ended = matches!(fields.next()?, "Z" | "X");
    let started = fields.nth(18)?;
    (!ended).then(|| format!("{pid}-{started}"))
}
#[cfg(target_os = "linux")]
fn this_process() -> Option<String> {
    process(&std::process::id().to_string())
}
#[cfg(target_os = "linux")]
fn runs(_note: &Path, it: &str) -> bool {
    process(it.split('-').next().unwrap_or("")).as_deref() == Some(it)
}
#[cfg(target_os = "linux")]
fn leave_note(data_dir: &Path) {
    if let Some(me) = this_process() {
        let _ = std::fs::File::create(data_dir.join(format!("{NOTE}{me}")));
    }
}

/// Elsewhere the process keeps its note locked, and the system lets go of it when the process
/// ends, however it ends.
#[cfg(not(target_os = "linux"))]
fn this_process() -> Option<String> {
    Some(std::process::id().to_string())
}
#[cfg(not(target_os = "linux"))]
fn runs(note: &Path, _it: &str) -> bool {
    // (if it can't be known, nothing is counted)
    std::fs::File::open(note).map_or(true, |f| f.try_lock().is_err())
}
#[cfg(not(target_os = "linux"))]
fn leave_note(data_dir: &Path) {
    // (locked before it has its name: without the lock it would be a failed start)
    let new = data_dir.join(format!("update-new-{}", std::process::id()));
    let Ok(f) = std::fs::File::create(&new) else { return };
    if f.try_lock().is_err() || std::fs::rename(&new, data_dir.join(format!("{NOTE}{}", std::process::id()))).is_err() {
        let _ = std::fs::remove_file(&new);
        return;
    }
    std::mem::forget(f);
}

/// Call this as soon as it is known that this process is the one that runs, or that it can't
/// start; not if another one that runs already has taken over what it was started for. Counts this start, and if the freshly installed
/// build has now failed to become healthy [`MAX_UNHEALTHY_STARTS`] times in a
/// row, puts the previous build back.
pub fn startup_check(data_dir: &Path, binary: &Path) -> Startup {
    let marker = data_dir.join(MARKER);
    let Ok(text) = std::fs::read_to_string(&marker) else { return Startup::Normal };
    let (before, rest) = counted(&text);
    let starts = before.saturating_add(1);
    if starts >= MAX_UNHEALTHY_STARTS {
        return go_back(data_dir, binary);
    }
    let _ = std::fs::write(&marker, format!("starts={starts}\n{rest}"));
    if let Some(note) = this_process().map(|me| data_dir.join(format!("{NOTE}{me}"))) {
        let _ = std::fs::rename(&note, note.with_extension(&COUNTED[1..]));
    }
    Startup::Probation
}

/// Puts the previous build back. `Normal` if there is none.
fn go_back(data_dir: &Path, binary: &Path) -> Startup {
    let marker = data_dir.join(MARKER);
    let old = old_path(binary);
    if old.is_file() {
        let bad = bad_path(binary);
        let _ = std::fs::remove_file(&bad);
        // current (bad) -> .bad, .old -> current; undo if the second step fails
        if std::fs::rename(binary, &bad).is_ok() {
            if std::fs::rename(&old, binary).is_ok() {
                let _ = std::fs::remove_file(&marker);
                forget_notes(data_dir);
                return Startup::RolledBack;
            }
            let _ = std::fs::rename(&bad, binary);
        }
    }
    // nothing to go back to: stop counting so we do not keep retrying
    let _ = std::fs::remove_file(&marker);
    forget_notes(data_dir);
    Startup::Normal
}

/// A start that [`startup_check`] has counted did not fail after all: LiteWolf was closed as
/// usual, only too early for [`confirm_healthy`]. The build stays on probation, and the starts
/// that failed before still count.
pub fn take_back_start(data_dir: &Path) {
    let marker = data_dir.join(MARKER);
    let Ok(text) = std::fs::read_to_string(&marker) else { return };
    let (starts, rest) = counted(&text);
    let _ = std::fs::write(&marker, format!("starts={}\n{rest}", starts.saturating_sub(1)));
}

/// What a marker says: how many starts, and its other lines.
fn counted(text: &str) -> (u32, String) {
    let starts = text.lines().find_map(|l| l.strip_prefix("starts=")).and_then(|v| v.trim().parse().ok()).unwrap_or(0);
    (starts, text.lines().filter(|l| !l.starts_with("starts=")).map(|l| format!("{l}\n")).collect())
}

/// The new build has proven itself: forget the probation and delete the old copy.
pub fn confirm_healthy(data_dir: &Path, binary: &Path) {
    let _ = std::fs::remove_file(data_dir.join(MARKER));
    forget_notes(data_dir);
    cleanup_old(binary);
}

/// Start `binary` detached from this process (it survives us exiting).
pub fn spawn_detached(binary: &Path, args: &[&str]) -> std::io::Result<()> {
    spawn_detached_with(binary, args, &[])
}

/// The same with something in its environment. Every user of the computer can read the command
/// line of a program, but only its own user can read that.
pub fn spawn_detached_with(binary: &Path, args: &[&str], env: &[(&str, &str)]) -> std::io::Result<()> {
    let mut cmd = std::process::Command::new(binary);
    cmd.args(args).envs(env.iter().copied());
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
    cmd.spawn().map(|_| ())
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

    #[test]
    fn the_old_address_is_asked_only_if_nothing_is_at_the_new_one() {
        let missing = || {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/latest.json", l.local_addr().unwrap());
            std::thread::spawn(move || {
                for mut s in l.incoming().flatten() {
                    let _ = s.read(&mut [0; 2048]);
                    let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                }
            });
            url
        };
        let (new, old, no) = (serve(b"new".to_vec()), serve(b"old".to_vec()), missing());
        let found = |a: &str, b: Option<&str>| first_found(&[Some(a), b]);
        assert_eq!(found(&new, Some(&old)), Ok(Some("new".into())));
        assert_eq!(found(&no, Some(&old)), Ok(Some("old".into())));
        assert_eq!(found(&no, Some(&no)), Ok(None));
        assert_eq!(found(&no, None), Ok(None));
        assert!(found("http://example.test/", Some(&old)).is_err(), "another trouble is not answered from the old one");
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
    fn closing_it_early_is_not_a_failure() {
        let (dir, exe) = rollback_sandbox("closed");
        take_back_start(&dir);
        assert!(!dir.join(MARKER).exists(), "nothing is on probation");
        mark_pending(&dir, "0.1.0", "0.2.0").unwrap();
        for _ in 0..2 * MAX_UNHEALTHY_STARTS {
            assert_eq!(startup_check(&dir, &exe), Startup::Probation);
            take_back_start(&dir);
        }
        assert_eq!(pending_version(&dir).as_deref(), Some("0.2.0"));
        assert!(old_path(&exe).is_file(), "not proven yet either");
        // starts that fail add up, also with others in between
        assert_eq!(startup_check(&dir, &exe), Startup::Probation);
        assert_eq!(startup_check(&dir, &exe), Startup::Probation);
        take_back_start(&dir);
        assert_eq!(startup_check(&dir, &exe), Startup::Probation);
        assert_eq!(startup_check(&dir, &exe), Startup::RolledBack);
        assert_eq!(std::fs::read(&exe).unwrap(), b"OLD-GOOD");
        // one that has been put back is not touched
        take_back_start(&dir);
        assert!(!dir.join(MARKER).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// As a start leaves it that crashed: its process is gone.
    fn crashed(dir: &Path, process: &str) {
        std::fs::write(dir.join(format!("{NOTE}{process}")), "").unwrap();
    }
    fn starts(dir: &Path) -> u32 {
        counted(&std::fs::read_to_string(dir.join(MARKER)).unwrap()).0
    }

    #[test]
    fn a_new_build_that_crashes_before_it_is_counted_is_rolled_back() {
        let (dir, exe) = rollback_sandbox("crash");
        assert_eq!(begin_start(&dir, &exe), Startup::Normal);
        assert!(notes(&dir).is_empty(), "nothing is on probation");
        crashed(&dir, "4000000000-0"); // of an earlier update
        mark_pending(&dir, "0.1.0", "0.2.0").unwrap();
        assert_eq!(begin_start(&dir, &exe), Startup::Probation);
        assert_eq!(starts(&dir), 0);
        start_is_over(&dir);
        crashed(&dir, "4000000001-1");
        assert_eq!(begin_start(&dir, &exe), Startup::Probation);
        assert_eq!((starts(&dir), notes(&dir).len()), (1, 1), "counted once, and only this one's note is left");
        start_is_over(&dir);
        assert!(notes(&dir).is_empty());
        assert_eq!(begin_start(&dir, &exe), Startup::Probation);
        assert_eq!(starts(&dir), 1, "a start that is over is no failure");
        start_is_over(&dir);
        crashed(&dir, "4000000002-2");
        assert_eq!(begin_start(&dir, &exe), Startup::RolledBack);
        assert_eq!(std::fs::read(&exe).unwrap(), b"OLD-GOOD");
        assert!(!dir.join(MARKER).exists() && notes(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_build_that_runs_is_not_rolled_back_by_starts_next_to_it() {
        let (dir, exe) = rollback_sandbox("beside");
        mark_pending(&dir, "0.1.0", "0.2.0").unwrap();
        // This process is the one that runs.
        assert_eq!(begin_start(&dir, &exe), Startup::Probation);
        assert_eq!(startup_check(&dir, &exe), Startup::Probation);
        assert_eq!(starts(&dir), 1);
        assert!(!another_is_judged(&dir), "only this one is");
        crashed(&dir, &format!("4000000000-1{COUNTED}"));
        assert!(!another_is_judged(&dir), "that one has ended");
        for i in 0..4 {
            assert_eq!(begin_start(&dir, &exe), Startup::Probation);
            crashed(&dir, &format!("400000000{i}-1"));
        }
        assert_eq!(std::fs::read(&exe).unwrap(), b"NEW-BUGGY");
        confirm_healthy(&dir, &exe);
        assert!(!dir.join(MARKER).exists() && notes(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_start_counts_once_and_several_that_end_together_count_as_one() {
        let (dir, exe) = rollback_sandbox("once");
        mark_pending(&dir, "0.1.0", "0.2.0").unwrap();
        // It ran, and crashed before its time was up.
        assert_eq!(startup_check(&dir, &exe), Startup::Probation);
        crashed(&dir, &format!("4000000000-1{COUNTED}"));
        assert_eq!(begin_start(&dir, &exe), Startup::Probation);
        assert_eq!((starts(&dir), notes(&dir).len()), (1, 1));
        start_is_over(&dir);
        mark_pending(&dir, "0.1.0", "0.2.0").unwrap();
        for i in 0..5 {
            crashed(&dir, &format!("400000000{i}-1"));
        }
        assert_eq!(begin_start(&dir, &exe), Startup::Probation);
        assert_eq!((starts(&dir), notes(&dir).len()), (1, 1));
        // Nothing to go back to: it is not tried again and again.
        start_is_over(&dir);
        std::fs::remove_file(old_path(&exe)).unwrap();
        crashed(&dir, "4000000007-1");
        assert_eq!(begin_start(&dir, &exe), Startup::Normal);
        assert!(!dir.join(MARKER).exists() && notes(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_process_is_told_from_a_later_one_with_its_number() {
        let me = this_process().unwrap();
        assert!(runs(Path::new(""), &me) && !runs(Path::new(""), &format!("{me}0")) && !runs(Path::new(""), ""));
        // (one that has ended, and that nobody asked about yet)
        let mut child = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        let pid = child.id().to_string();
        let it = process(&pid).unwrap();
        child.kill().unwrap();
        for _ in 0..100 {
            if process(&pid).is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(!runs(Path::new(""), &it));
        child.wait().unwrap();
        let (dir, _) = rollback_sandbox("other");
        let parent = process(&std::os::unix::process::parent_id().to_string()).unwrap();
        crashed(&dir, &parent);
        assert!(!another_is_judged(&dir), "it is only starting");
        crashed(&dir, &format!("{parent}{COUNTED}"));
        assert!(another_is_judged(&dir));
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
        cleanup_old(&cur);
        assert!(!old_path(&cur).exists());
        // missing source: the original must be restored
        std::fs::write(&cur, b"keep").unwrap();
        assert!(swap_exe(&dir.join("missing.exe"), &cur).is_err());
        assert_eq!(std::fs::read(&cur).unwrap(), b"keep");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
