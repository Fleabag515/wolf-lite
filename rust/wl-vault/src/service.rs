use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wl_vault::protocol::{self, Received, Request};
use wl_vault::service::*;
use wl_vault::{hide_memory, DeviceKey, Error, Protection, Vault, SOCKET};
use zeroize::Zeroizing;

/// The vaults, in a folder for each uid.
const STATE: &str = "/var/lib/litewolf-vault";
/// The secrets of this computer. Only root can open this folder.
const DEVICE: &str = "/var/lib/litewolf-vault-key";
/// Where `--prepare` (root) leaves them for the service, in memory.
const HANDED_OVER: &str = "/run/litewolf-vault/device";

/// Connections at once: of one user, and of all.
const PER_USER: usize = 8;
const IN_ALL: usize = 256;
/// Who hasn't unlocked and says nothing for this long is hung up on.
const SILENT: Duration = Duration::from_secs(120);

const USAGE: &str = "\
litewolf-vault --status     is the service there, and what about your vault?
litewolf-vault --prepare    (root, by systemd) gets the secret of this computer
litewolf-vault              (by systemd) the service
   by hand, for tests: --socket FILE --state FOLDER --device FILE [--idle SECONDS]";

pub fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["--status"] => status(),
        ["--prepare"] => prepare(Path::new(DEVICE), Path::new(HANDED_OVER)),
        ["--help" | "-h"] => {
            println!("{USAGE}");
            Ok(())
        }
        _ => options(&args).and_then(serve),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("litewolf-vault: {e}");
            ExitCode::FAILURE
        }
    }
}

fn status() -> io::Result<()> {
    let vault = Vault::connect(Path::new(SOCKET)).map_err(io::Error::other)?;
    let status = vault.status().map_err(io::Error::other)?;
    println!("{}", serde_json::to_string(&status)?);
    Ok(())
}

// ---- the secret of this computer (as root, before the service starts) ----

/// The files are `1.tpm`, `1.host` or `1.key`, by how they are kept; the highest number is the
/// one in use. Another is made if that one can't be read any more. The older ones stay: what
/// went wrong may pass (a security chip that is turned off), and then old vaults open again.
fn prepare(folder: &Path, hand_over: &Path) -> io::Result<()> {
    private_folder(folder)?;
    let mut files: Vec<(u32, String)> = Vec::new();
    for file in fs::read_dir(folder)? {
        let name = file?.file_name().to_string_lossy().into_owned();
        if let Some((number, "tpm" | "host" | "key")) = name.split_once('.') {
            files.extend(number.parse().ok().map(|n| (n, name.clone())));
        }
    }
    files.sort();
    let highest = files.last().map_or(0, |f| f.0);
    let mut secrets: Vec<(u32, String, Zeroizing<Vec<u8>>)> = Vec::new();
    for (number, name) in files {
        let at = folder.join(&name);
        let secret = match name.ends_with(".key") {
            true => fs::read(&at).ok().map(Zeroizing::new),
            false => fs::read(&at).ok().and_then(|sealed| credential(&["decrypt"], &sealed)),
        };
        match secret.filter(|s| s.len() == 32) {
            Some(secret) => secrets.push((number, name, secret)),
            None => eprintln!("litewolf-vault: the device secret {name} can't be read; its vaults need their recovery keys"),
        }
    }
    if secrets.last().map(|s| s.0) != Some(highest) || highest == 0 {
        secrets.push(new_secret(folder, highest + 1)?);
    }
    secrets.reverse();
    let kept = secrets[0].1.rsplit('.').next().unwrap_or("key");
    let mut text = Zeroizing::new(String::with_capacity(16 + 65 * secrets.len()));
    text.push_str(kept);
    for (_, _, secret) in &secrets {
        text.push('\n');
        text.push_str(&Zeroizing::new(hex(secret)));
    }
    // The folder is the service's, so nothing in it is trusted: what is there is taken away,
    // not written into or followed.
    let _ = fs::remove_file(hand_over);
    let mut file = private(&mut OpenOptions::new()).create_new(true).open(hand_over)?;
    let owner = fs::symlink_metadata(hand_over.parent().unwrap_or(Path::new("/")))?;
    std::os::unix::fs::fchown(&file, Some(owner.uid()), Some(owner.gid()))?;
    file.write_all(text.as_bytes())
}

fn new_secret(folder: &Path, number: u32) -> io::Result<(u32, String, Zeroizing<Vec<u8>>)> {
    let secret = Key::random().map_err(io::Error::other)?;
    let secret = Zeroizing::new(secret.bytes().to_vec());
    let mut best = ("key", secret.clone());
    // The security chip isn't bound to the state of the firmware (no PCRs): an update of that
    // would lock everybody out.
    for (kept, how) in [("tpm", &["--with-key=host+tpm2", "--tpm2-pcrs="][..]), ("host", &["--with-key=host"])] {
        if kept == "tpm" && !Path::new("/dev/tpmrm0").exists() {
            continue;
        }
        let sealed = credential(&[&["encrypt"], how].concat(), &secret);
        // Only if it really can be read again.
        if let Some(sealed) = sealed.filter(|s| credential(&["decrypt"], s).is_some_and(|back| *back == *secret)) {
            best = (kept, sealed);
            break;
        }
    }
    let name = format!("{number}.{}", best.0);
    let new = folder.join("new");
    let _ = fs::remove_file(&new);
    let mut file = private(&mut OpenOptions::new()).create_new(true).open(&new)?;
    file.write_all(&best.1)?;
    file.sync_all()?;
    fs::rename(&new, folder.join(&name))?;
    fs::File::open(folder)?.sync_all()?;
    eprintln!("litewolf-vault: made the device secret {name}");
    Ok((number, name, secret))
}

/// `systemd-creds`, from systemd 250 on. `None` if it isn't there or fails.
fn credential(how: &[&str], input: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    if unsafe { libc::geteuid() } != 0 {
        return None; // (newer ones would ask for a password)
    }
    let mut child = Command::new("timeout")
        .args(["20", "systemd-creds"])
        .args(how)
        .args(["--name=litewolf-vault-device", "-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let sent = child.stdin.take()?.write_all(input);
    let mut output = Zeroizing::new(Vec::with_capacity(64 * 1024));
    let got = child.stdout.take()?.read_to_end(&mut output);
    (child.wait().ok()?.success() && sent.is_ok() && got.is_ok()).then_some(output)
}

/// What [`prepare`] left. It is taken away at once.
fn handed_over(at: &Path) -> io::Result<Device> {
    let bad = || io::Error::other("the device secret makes no sense");
    let text = Zeroizing::new(fs::read_to_string(at)?);
    fs::remove_file(at)?;
    let mut lines = text.lines();
    let kept = match lines.next() {
        Some("tpm") => DeviceKey::Tpm,
        Some("host") => DeviceKey::Host,
        Some("key") => DeviceKey::File,
        _ => return Err(bad()),
    };
    let mut secrets = Vec::new();
    for line in lines {
        let mut secret = Zeroizing::new(unhex::<32>(line).ok_or_else(bad)?);
        secrets.push(Key::take(&mut *secret).map_err(io::Error::other)?);
    }
    if secrets.is_empty() {
        return Err(bad());
    }
    Ok(Device { kept, secrets })
}

// ---- the service ----

struct Options {
    listener: UnixListener,
    state: PathBuf,
    device: PathBuf,
    idle: Duration,
}

fn options(args: &[String]) -> io::Result<Options> {
    let usage = || io::Error::new(io::ErrorKind::InvalidInput, USAGE);
    let mut given: HashMap<&str, &str> = HashMap::new();
    for pair in args.chunks(2) {
        match pair {
            [name, value] if ["--socket", "--state", "--device", "--idle"].contains(&name.as_str()) => {
                given.insert(name, value)
            }
            _ => return Err(usage()),
        };
    }
    let listener = match given.get("--socket") {
        Some(at) => {
            let listener = UnixListener::bind(at)?;
            fs::set_permissions(at, fs::Permissions::from_mode(0o666))?;
            listener
        }
        None => {
            let is = |name: &str, value: &str| std::env::var(name).is_ok_and(|v| v == value);
            if !is("LISTEN_PID", &std::process::id().to_string()) || !is("LISTEN_FDS", "1") {
                return Err(usage());
            }
            unsafe { UnixListener::from_raw_fd(3) }
        }
    };
    Ok(Options {
        listener,
        state: given.get("--state").unwrap_or(&STATE).into(),
        device: given.get("--device").unwrap_or(&HANDED_OVER).into(),
        idle: Duration::from_secs(given.get("--idle").map_or(Ok(60), |s| s.parse()).map_err(|_| usage())?),
    })
}

/// What all connections of one user share.
#[derive(Default)]
struct User {
    connections: usize,
    reveals: Arc<Reveals>,
}

type Users = Arc<Mutex<HashMap<u32, User>>>;

fn serve(options: Options) -> io::Result<()> {
    lock_memory();
    hide_memory();
    let device = Arc::new(handed_over(&options.device)?);
    private_folder(&options.state)?;
    let users: Users = Arc::default();
    let mut busy = Instant::now();
    loop {
        let mut poll = libc::pollfd { fd: options.listener.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        if unsafe { libc::poll(&mut poll, 1, 1000) } <= 0 {
            // Nobody is connected, so nothing is unlocked: systemd starts this again when needed.
            if users.lock().unwrap().values().any(|u| u.connections > 0) {
                busy = Instant::now();
            } else if busy.elapsed() >= options.idle {
                return Ok(());
            }
            continue;
        }
        busy = Instant::now();
        let stream = match options.listener.accept() {
            Ok((stream, _)) => stream,
            Err(e) => {
                eprintln!("litewolf-vault: {e}");
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
        };
        let Ok(peer) = peer(&stream) else { continue };
        let Some(connected) = Connected::new(&users, peer.uid) else { continue };
        let session = Session::new(
            options.state.join(peer.uid.to_string()),
            device.clone(),
            Protection::Service,
            connected.reveals(),
        );
        // (If there is no thread for it, the connection is closed and that is that.)
        let _ = std::thread::Builder::new().name("connection".into()).spawn(move || {
            let _connected = connected;
            let _ = talk(stream, session, peer.pid);
        });
    }
}

/// Counts a connection, until it is dropped.
struct Connected(Users, u32);

impl Connected {
    fn new(users: &Users, uid: u32) -> Option<Self> {
        let mut all = users.lock().unwrap();
        if all.values().map(|u| u.connections).sum::<usize>() >= IN_ALL {
            return None;
        }
        let user = all.entry(uid).or_default();
        if user.connections >= PER_USER {
            return None;
        }
        user.connections += 1;
        Some(Self(users.clone(), uid))
    }
    fn reveals(&self) -> Arc<Reveals> {
        self.0.lock().unwrap()[&self.1].reveals.clone()
    }
}

impl Drop for Connected {
    fn drop(&mut self) {
        // (The user stays in the list, for the passwords they read in the last minute.)
        if let Some(user) = self.0.lock().unwrap().get_mut(&self.1) {
            user.connections -= 1;
        }
    }
}

/// One connection, to its end. The session, and with it the vault key, ends here as well.
fn talk(stream: UnixStream, mut session: Session, pid: i32) -> io::Result<()> {
    let remote = is_remote(pid, Path::new("/proc"), Path::new("/run/systemd/sessions"));
    stream.set_write_timeout(Some(Duration::from_secs(30)))?;
    loop {
        let (limit, longest) = match session.unlocked() {
            true => (None, protocol::LONGEST),
            // (Who has no vault yet, or a damaged one, may send a whole one, to restore it. That gives them nothing that
            // making a vault wouldn't.)
            false if session.may_restore() => (Some(SILENT), protocol::LONGEST),
            false => (Some(SILENT), protocol::LONGEST_LOCKED),
        };
        stream.set_read_timeout(limit)?;
        let (answer, go_on) = match protocol::receive::<Request>(&stream, longest)? {
            Received::Message(_) if remote => (Err(Error::Remote), true),
            Received::Message(request) => (session.answer(request), true),
            Received::OtherVersion => (Err(Error::OtherVersion), false),
            Received::TooLong => (Err(if session.unlocked() { Error::TooLarge } else { Error::Locked }), false),
            Received::Nonsense => (Err(Error::Protocol), true),
        };
        match protocol::send(&stream, &answer) {
            Err(e) if e.kind() == io::ErrorKind::InvalidInput => {
                protocol::send(&stream, &Err::<(), _>(Error::TooLarge))?
            }
            other => other?,
        }
        if !go_on {
            return Ok(());
        }
    }
}

/// Who connected, as the kernel says it.
fn peer(stream: &UnixStream) -> io::Result<libc::ucred> {
    let mut peer = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut size = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let got = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut peer as *mut libc::ucred).cast(),
            &mut size,
        )
    };
    if got != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(peer)
}

/// Does this process belong to a login from another computer? systemd's notes on logins say
/// so. Who wants to can get around this (a program started by the user's own systemd belongs to
/// no login), so it is a hurdle and not the protection: that is the master password.
fn is_remote(pid: i32, proc: &Path, sessions: &Path) -> bool {
    let Ok(groups) = fs::read_to_string(proc.join(pid.to_string()).join("cgroup")) else { return false };
    let session = groups.lines().flat_map(|l| l.split('/')).find_map(|part| {
        part.strip_prefix("session-")?.strip_suffix(".scope").filter(|id| id.chars().all(|c| c.is_ascii_alphanumeric()))
    });
    let Some(session) = session else { return false };
    fs::read_to_string(sessions.join(session)).is_ok_and(|notes| notes.lines().any(|l| l == "REMOTE=1"))
}

/// Nothing of this process goes to the swap file, if that is allowed for as much as needed.
fn lock_memory() {
    unsafe {
        let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        if libc::getrlimit(libc::RLIMIT_MEMLOCK, &mut limit) == 0 && limit.rlim_cur == libc::RLIM_INFINITY {
            libc::mlockall(libc::MCL_CURRENT | libc::MCL_FUTURE | libc::MCL_ONFAULT);
        }
    }
}

#[test]
fn remote_logins() {
    let at = std::env::temp_dir().join(format!("litewolf-vault-remote-{}", std::process::id()));
    let (proc, sessions) = (at.join("proc"), at.join("sessions"));
    fs::create_dir_all(&sessions).unwrap();
    for (pid, cgroup) in [
        (1, "0::/user.slice/user-1000.slice/session-3.scope\n"),
        (2, "0::/user.slice/user-1000.slice/session-c4.scope\n"),
        (3, "0::/user.slice/user-1000.slice/user@1000.service/app.slice/wolflite.scope\n"),
        (4, "0::/user.slice/session-..scope\n"),
    ] {
        fs::create_dir_all(proc.join(pid.to_string())).unwrap();
        fs::write(proc.join(pid.to_string()).join("cgroup"), cgroup).unwrap();
    }
    fs::write(sessions.join("3"), "UID=1000\nREMOTE=1\nTYPE=tty\n").unwrap();
    fs::write(sessions.join("c4"), "UID=1000\nREMOTE=0\nTYPE=x11\n").unwrap();
    let remote: Vec<bool> = (1..=5).map(|pid| is_remote(pid, &proc, &sessions)).collect();
    fs::remove_dir_all(&at).unwrap();
    assert_eq!(remote, [true, false, false, false, false]);
}

#[test]
fn device_secret_is_kept() {
    let at = std::env::temp_dir().join(format!("litewolf-vault-device-{}", std::process::id()));
    let (folder, out) = (at.join("key"), at.join("device"));
    fs::create_dir_all(&at).unwrap();
    let get = || {
        prepare(&folder, &out).unwrap();
        assert_eq!(fs::metadata(&out).unwrap().mode() & 0o777, 0o600);
        let device = handed_over(&out).unwrap();
        assert!(!out.exists());
        device.secrets.iter().map(|s| *s.bytes()).collect::<Vec<_>>()
    };
    let first = get();
    assert_eq!(first.len(), 1);
    assert_eq!(get(), first);
    // It gets lost: there is a new one, and the old file stays.
    let file = fs::read_dir(&folder).unwrap().next().unwrap().unwrap().path();
    let good = fs::read(&file).unwrap();
    fs::write(&file, "broken").unwrap();
    let second = get();
    assert!(second.len() == 1 && second != first);
    // And is back.
    fs::write(&file, good).unwrap();
    assert_eq!(get(), [second[0], first[0]]);
    fs::remove_dir_all(&at).unwrap();
}
