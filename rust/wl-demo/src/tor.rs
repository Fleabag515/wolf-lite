//! "Hide my address" in a private window: its pages go through the Tor network, so that sites
//! see an address of that network instead of yours, and your provider sees only that you use
//! it. The Tor Project's own program does the work. It is fetched from them the first time the
//! switch is used, and only exactly the file named here is accepted.
//!
//! Each such window is a process with a Tor of its own, which ends with it. The web engine and
//! WolfLite itself know no other way out (see `engine` in the shell, and wl_net::stay_here):
//! where Tor isn't running, nothing loads.

use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU16, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard};

use serde_json::{json, Value};

/// To move on to a newer one: its checksum is in sha256sums-signed-build.txt next to it. Check
/// the signature of that list (Tor Browser Developers, key EF6E 286D DA85 EA2A 4BA7  DE68 4E2C
/// 6E87 9329 8290).
const VERSION: &str = "16.0.4";

struct Package {
    system: &'static str,
    size: u64,
    sha256: &'static str,
    /// What is needed of it, the program first.
    files: &'static [&'static str],
}

const PACKAGE: Option<Package> = if cfg!(all(windows, target_arch = "x86_64")) {
    Some(Package {
        system: "windows-x86_64",
        size: 23_887_396,
        sha256: "a604c095282582fb7a466a47c945715f0ea148cbe8bbfe71a070970c702dbbd9",
        files: &["tor.exe"],
    })
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some(Package {
        system: "linux-x86_64",
        size: 33_873_831,
        sha256: "a5ac5838df392c793e98170ff86b4de01d85e9ac11a6471e5c8b6b60c83fc6c7",
        files: &["tor", "libcrypto.so.3", "libevent-2.1.so.7", "libssl.so.3"],
    })
} else {
    None
};

/// How it stands: fetching the program (in any private window), or connecting (in one that
/// goes through Tor).
#[derive(Default)]
struct State {
    busy: bool,
    percent: u64,
    ready: bool,
    error: Option<String>,
}

static STATE: Mutex<State> = Mutex::new(State { busy: false, percent: 0, ready: false, error: None });
/// The Tor of this window. None once the window closes, or before it was started.
static RUNNING: Mutex<Option<Child>> = Mutex::new(None);
/// Where it takes requests; 0 in a window that doesn't use it.
static PORT: AtomicU16 = AtomicU16::new(0);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// This window goes through Tor, on this port. Said once, before anything else happens.
pub fn use_port(port: u16) {
    PORT.store(port, Relaxed);
    wl_net::stay_here();
}

pub fn port() -> Option<u16> {
    Some(PORT.load(Relaxed)).filter(|p| *p != 0)
}

pub fn state() -> Value {
    let s = lock(&STATE);
    let mb = PACKAGE.map(|p| p.size.div_ceil(1_000_000));
    json!({ "on": port().is_some(), "can": mb.is_some(), "mb": mb, "here": is_here(), "busy": s.busy, "percent": s.percent, "ready": s.ready, "error": s.error })
}

fn home() -> PathBuf {
    crate::data_dir().join("tor")
}

fn program() -> Option<PathBuf> {
    PACKAGE.map(|p| home().join(VERSION).join(p.files[0]))
}

fn is_here() -> bool {
    program().is_some_and(|p| p.is_file())
}

/// Gets the program, if it isn't there yet.
pub fn fetch() {
    let Some(package) = PACKAGE else { return };
    {
        let mut s = lock(&STATE);
        if s.busy || port().is_some() {
            return;
        }
        *s = State { busy: !is_here(), ..Default::default() };
        if !s.busy {
            return;
        }
    }
    std::thread::spawn(move || {
        let done = download(&package);
        let mut s = lock(&STATE);
        s.busy = false;
        s.error = done.err();
    });
}

fn download(p: &Package) -> Result<(), String> {
    let home = home();
    std::fs::create_dir_all(&home).map_err(|e| format!("no folder for it: {e}"))?;
    // What an earlier try that was cut off left behind.
    let old = |f: &std::fs::DirEntry| f.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|t| t.as_secs() > 3600));
    for f in std::fs::read_dir(&home).into_iter().flatten().flatten().filter(old) {
        if f.file_name().to_string_lossy().starts_with("new-") {
            let _ = std::fs::remove_file(f.path()).or_else(|_| std::fs::remove_dir_all(f.path()));
        }
    }
    let file = wl_update::unique_path(&home, "new");
    let from = wl_update::Update {
        version: VERSION.into(),
        notes: String::new(),
        asset: wl_update::Asset {
            os: String::new(),
            arch: String::new(),
            url: format!("https://archive.torproject.org/tor-package-archive/torbrowser/{VERSION}/tor-expert-bundle-{}-{VERSION}.tar.gz", p.system),
            sha256: p.sha256.into(),
            size: p.size,
            sig: String::new(),
        },
    };
    let done = wl_update::download_verified(&from, &file, |n| lock(&STATE).percent = n * 100 / p.size).and_then(|()| put_in_place(&file, p, &home).map_err(|e| format!("it could not be unpacked: {e}")));
    let _ = std::fs::remove_file(&file);
    done
}

fn put_in_place(file: &Path, p: &Package, home: &Path) -> io::Result<()> {
    let new = file.with_extension("");
    std::fs::create_dir_all(&new)?;
    unpack(std::fs::File::open(file)?, p.files, |name, body| {
        let to = new.join(name);
        std::fs::write(&to, body)?;
        #[cfg(unix)]
        std::fs::set_permissions(&to, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
        Ok(())
    })?;
    // Versions that WolfLite used before.
    for f in std::fs::read_dir(home)?.flatten() {
        if f.file_name().to_string_lossy().starts_with(|c: char| c.is_ascii_digit()) {
            let _ = std::fs::remove_dir_all(f.path());
        }
    }
    std::fs::rename(&new, home.join(VERSION)).or_else(|e| {
        let _ = std::fs::remove_dir_all(&new);
        if is_here() { Ok(()) } else { Err(e) } // (another window was faster)
    })
}

/// Takes these files out of the "tor" folder of a .tar.gz.
fn unpack(packed: impl Read, files: &[&str], mut put: impl FnMut(&str, &[u8]) -> io::Result<()>) -> io::Result<()> {
    let mut tar = flate2::read::GzDecoder::new(packed);
    let (mut head, mut missing) = ([0u8; 512], files.len());
    while missing > 0 {
        tar.read_exact(&mut head)?;
        let text = |from: usize, to: usize| std::str::from_utf8(&head[from..to]).unwrap_or("").split(['\0', ' ']).next().unwrap_or("");
        let size = u64::from_str_radix(text(124, 136), 8).map_err(|_| io::Error::other("a file is missing"))?;
        let mut body = tar.by_ref().take(size.next_multiple_of(512));
        if let Some(name) = text(0, 100).strip_prefix("tor/").and_then(|n| files.iter().find(|f| **f == n)) {
            let mut bytes = Vec::new();
            body.by_ref().take(size).read_to_end(&mut bytes)?;
            if bytes.len() as u64 != size {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            put(name, &bytes)?;
            missing -= 1;
        }
        io::copy(&mut body, &mut io::sink())?;
    }
    Ok(())
}

/// Starts the Tor of this window; `own` is the folder that goes when the window closes.
pub fn start(own: PathBuf) {
    let Some(port) = port() else { return };
    {
        let mut s = lock(&STATE);
        if s.busy || s.ready {
            return;
        }
        *s = State { busy: true, ..Default::default() };
    }
    std::thread::spawn(move || {
        // What it learned about the network last time is kept: it connects in 3 seconds then
        // instead of 8. (Nothing in there says what was visited.)
        let known = home().join("data");
        let mut why = run(&known, port);
        if why == Err(TAKEN) {
            // Another window is using that. A copy will do.
            let copy = own.join("tor");
            let _ = std::fs::create_dir_all(&copy);
            for f in std::fs::read_dir(&known).into_iter().flatten().flatten() {
                let name = f.file_name();
                if name == "state" || name.to_string_lossy().starts_with("cached-") {
                    let _ = std::fs::copy(f.path(), copy.join(name));
                }
            }
            why = run(&copy, port);
        }
        *lock(&STATE) = State { error: Some(why.err().unwrap_or("Tor has stopped").into()), ..Default::default() };
    });
}

const TAKEN: &str = "taken";

/// Returns when it has ended.
fn run(data: &Path, port: u16) -> Result<(), &'static str> {
    const FAILED: &str = "Tor could not be started";
    let program = program().ok_or(FAILED)?;
    std::fs::create_dir_all(data).map_err(|_| FAILED)?;
    let none = data.join("none");
    let mut c = Command::new(&program);
    c.arg("--ignore-missing-torrc").arg("-f").arg(&none).arg("--defaults-torrc").arg(&none);
    c.args(["--ClientOnly", "1", "--AvoidDiskWrites", "1", "--Log", "notice stdout", "--SocksPort", &format!("127.0.0.1:{port}"), "--DataDirectory"]).arg(data);
    // If this window ends without a word, so does Tor.
    c.args(["__OwningControllerProcess", &std::process::id().to_string()]);
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // CREATE_NO_WINDOW
    #[cfg(unix)]
    c.env("LD_LIBRARY_PATH", program.parent().unwrap_or(Path::new("/")));
    let mut child = c.spawn().map_err(|_| FAILED)?;
    let said = child.stdout.take().ok_or(FAILED)?;
    *lock(&RUNNING) = Some(child);
    for line in BufReader::new(said).lines().map_while(Result::ok) {
        if let Some(n) = connected(&line) {
            *lock(&STATE) = State { busy: n < 100, percent: n, ready: n == 100, error: None };
        } else if line.contains("another Tor process is running") {
            stop();
            return Err(TAKEN);
        }
    }
    stop();
    Ok(())
}

/// How far it has got, in percent, if this line says so.
fn connected(line: &str) -> Option<u64> {
    line.split_once("Bootstrapped ")?.1.split_once('%')?.0.parse().ok()
}

pub fn stop() {
    if let Some(mut c) = lock(&RUNNING).take() {
        let _ = c.kill();
        let _ = c.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn tar(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        for (name, body) in files {
            let mut head = [0u8; 512];
            head[..name.len()].copy_from_slice(name.as_bytes());
            head[124..135].copy_from_slice(format!("{:011o}", body.len()).as_bytes());
            gz.write_all(&head).unwrap();
            gz.write_all(body).unwrap();
            gz.write_all(&vec![0; body.len().next_multiple_of(512) - body.len()]).unwrap();
        }
        gz.write_all(&[0; 1024]).unwrap();
        gz.finish().unwrap()
    }

    #[test]
    fn only_the_files_that_are_needed_are_taken_out() {
        let long = vec![7u8; 1300];
        let t = tar(&[("data/", b""), ("data/tor.exe", b"no"), ("tor/", b""), ("tor/pluggable_transports/tor.exe", b"no"), ("tor/../tor.exe", b"no"), ("tor/tor.exe", &long), ("tor/lib.so", b"lib")]);
        let mut got = Vec::new();
        unpack(&t[..], &["lib.so", "tor.exe"], |n, b| {
            got.push((n.to_string(), b.to_vec()));
            Ok(())
        })
        .unwrap();
        assert_eq!(got, [("tor.exe".to_string(), long), ("lib.so".to_string(), b"lib".to_vec())]);
        assert!(unpack(&t[..], &["other"], |_, _| Ok(())).is_err(), "a file that isn't there is an error");
        assert!(unpack(&t[..t.len() / 2], &["lib.so"], |_, _| Ok(())).is_err(), "so is half a package");
    }

    #[test]
    fn what_tor_says_is_understood() {
        assert_eq!(connected("Dec 24 15:53:12.000 [notice] Bootstrapped 45% (requesting_descriptors): Asking for relay descriptors"), Some(45));
        assert_eq!(connected("Dec 24 15:53:16.000 [notice] Bootstrapped 100% (done): Done"), Some(100));
        assert_eq!(connected("Dec 24 15:53:09.582 [notice] Opened Socks listener connection (ready) on 127.0.0.1:9461"), None);
    }

    #[test]
    fn a_window_without_it_says_so() {
        let s = state();
        assert_eq!((&s["on"], &s["ready"], &s["here"]), (&json!(false), &json!(false), &json!(false)));
        assert_eq!(s["can"], json!(cfg!(target_arch = "x86_64") && cfg!(any(windows, target_os = "linux"))));
    }
}
