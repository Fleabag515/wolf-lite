//! The service as a program, over its socket. As root, it runs as a uid of its own and two
//! others use it; otherwise everybody is the same one, and what needs several is left out.
#![cfg(target_os = "linux")]

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};
use wl_vault::*;

const KEEPER: u32 = 61230;
const ANNA: u32 = 61231;
const BEN: u32 = 61232;
const MASTER: &str = "made up master";

fn root() -> bool {
    unsafe { libc::geteuid() == 0 }
}

/// Does something as somebody else: this thread alone is them, so nothing else changes.
fn as_user<T: Send + 'static>(uid: u32, what: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::spawn(move || {
        if root() {
            assert_eq!(unsafe { libc::syscall(libc::SYS_setresuid, uid, uid, uid) }, 0);
        }
        what()
    })
    .join()
    .unwrap()
}

struct Service {
    at: PathBuf,
    child: Option<Child>,
}

impl Service {
    fn new(name: &str) -> Self {
        let at = PathBuf::from(format!("/tmp/wolflite-vault-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&at);
        fs::create_dir_all(at.join("home")).unwrap();
        // (where this was built may be closed to others)
        fs::copy(env!("CARGO_BIN_EXE_wolflite-vault"), at.join("program")).unwrap();
        fs::write(at.join("key"), format!("key\n{}\n", "5a".repeat(32))).unwrap();
        if root() {
            std::os::unix::fs::chown(at.join("home"), Some(KEEPER), Some(KEEPER)).unwrap();
        }
        let mut service = Self { at, child: None };
        service.start(60);
        service
    }

    fn start(&mut self, idle: u32) {
        let (socket, device) = (self.socket(), self.at.join("home/device"));
        let _ = fs::remove_file(&socket);
        fs::copy(self.at.join("key"), &device).unwrap();
        let mut command = Command::new(self.at.join("program"));
        command.arg("--socket").arg(&socket).arg("--state").arg(self.state()).arg("--device").arg(&device);
        command.args(["--idle", &idle.to_string()]);
        if root() {
            std::os::unix::fs::chown(&device, Some(KEEPER), Some(KEEPER)).unwrap();
            command.uid(KEEPER).gid(KEEPER);
        }
        // (Another test that starts a program just now may still hold the copy open for writing.)
        let mut child = command.spawn();
        while matches!(&child, Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy) {
            std::thread::sleep(Duration::from_millis(20));
            child = command.spawn();
        }
        self.child = Some(child.unwrap());
        let start = Instant::now();
        while UnixStream::connect(&socket).is_err() {
            assert!(start.elapsed() < Duration::from_secs(20), "the service doesn't start");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            child.kill().unwrap();
            child.wait().unwrap();
        }
    }

    fn socket(&self) -> PathBuf {
        self.at.join("home/socket")
    }
    fn state(&self) -> PathBuf {
        self.at.join("home/state")
    }
    fn connect(&self, uid: u32) -> Vault {
        let socket = self.socket();
        as_user(uid, move || Vault::connect(&socket).unwrap())
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.stop();
        let _ = fs::remove_dir_all(&self.at);
    }
}

fn master() -> Secret {
    Secret::new(MASTER)
}

fn login(url: &str) -> Login {
    Login { urls: vec![url.into()], username: "me".into(), password: Secret::new("made up"), ..Login::default() }
}

fn state(vault: &Vault) -> State {
    vault.status().unwrap().state
}

#[test]
fn a_connection_is_unlocked_for_itself() {
    let mut service = Service::new("connections");
    let first = service.connect(ANNA);
    assert_eq!(first.protection(), Protection::Service);
    assert_eq!(state(&first), State::None);
    let recovery = first.create(&master()).unwrap();
    let id = first.add(login("https://a.example.com")).unwrap();

    let second = service.connect(ANNA);
    assert_eq!(state(&second), State::Locked);
    assert_eq!(second.list(""), Err(Error::Locked));
    assert_eq!(second.reveal(&id, Purpose::Show), Err(Error::Locked));
    assert_eq!(second.export(&master()), Err(Error::Locked));
    assert_eq!(second.import(vec![Login { title: "x".repeat(100_000), ..Login::default() }], OnConflict::Keep), Err(Error::Locked));

    // Filling in is for the right page only, and the service looks at that itself.
    let fill = |origin: &str, other_host_ok| first.reveal(&id, Purpose::Fill { origin: origin.into(), other_host_ok });
    assert_eq!(fill("https://a.example.com", false).unwrap().expose(), "made up");
    assert_eq!(fill("https://a.example.com.evil.net", true), Err(Error::WrongSite));
    assert_eq!(fill("http://a.example.com", true), Err(Error::NotSecure));
    assert_eq!(fill("https://b.example.com", false), Err(Error::AskFirst));
    // The limit is the user's, not the connection's.
    let second = service.connect(ANNA); // (it was hung up on for a message that was too long)
    second.unlock(&master()).unwrap();
    for i in 1..30 {
        [&first, &second][i % 2].reveal(&id, Purpose::Show).unwrap();
    }
    for vault in [&first, &second] {
        assert!(matches!(vault.reveal(&id, Purpose::Show), Err(Error::TooMany { .. })));
    }

    // Whoever hangs up is locked.
    drop((first, second));
    let third = service.connect(ANNA);
    assert_eq!(state(&third), State::Locked);
    third.unlock(&master()).unwrap();

    // So is everybody when the service starts again, as after an update. Nothing is lost.
    service.stop();
    service.start(60);
    // (`third` connects again, as who asks.)
    as_user(ANNA, move || {
        assert_eq!(third.list(""), Err(Error::Locked));
        assert_eq!(state(&third), State::Locked);
        third.unlock(&master()).unwrap();
        assert_eq!(third.list("").unwrap().len(), 1);
        third.lock().unwrap();
        third.unlock_with_recovery(&recovery, &Secret::new("another master")).unwrap();
        assert_eq!(state(&third), State::Unlocked);
    });
}

/// The recovery kit, with a vault that is larger than what somebody locked may send.
#[test]
fn a_copy_goes_to_another_computer() {
    let (first, second) = (Service::new("copy-from"), Service::new("copy-to"));
    fs::write(second.at.join("key"), format!("key\n{}\n", "a5".repeat(32))).unwrap();
    let mut second = second;
    second.stop();
    second.start(60);
    let vault = first.connect(ANNA);
    let key = vault.create(&master()).unwrap();
    let long = Login { notes: Secret::new("made up ".repeat(400_000)), ..login("https://a.example.com") };
    vault.import(vec![long], OnConflict::Keep).unwrap();
    assert_eq!(vault.show_recovery_key(&master()).unwrap(), key);
    assert_eq!(vault.check_recovery_key(&key), Ok(true));
    let copy = vault.copy().unwrap();
    let now = vault.recovery().unwrap();
    assert!(now.key_checked.is_some() && now.copied.is_some() && now.changes == 0 && now.logins == 1);
    vault.lock().unwrap();
    assert_eq!(vault.copy(), Err(Error::Locked));

    let there = second.connect(ANNA);
    let wrong = there.restore(copy.clone(), &Secret::new("ABCD"), &master());
    assert_eq!(wrong, Err(Error::RecoveryKeyTypo));
    there.restore(copy.clone(), &key, &Secret::new("another master")).unwrap();
    assert_eq!(state(&there), State::Unlocked);
    assert_eq!(there.list("").unwrap().len(), 1);
    assert_eq!(there.restore(copy, &key, &master()), Err(Error::Exists));
    // Another connection is locked, with the new master password.
    let other = second.connect(ANNA);
    assert_eq!(state(&other), State::Locked);
    other.unlock(&Secret::new("another master")).unwrap();
}

#[test]
fn wrong_master_passwords_wait_after_a_restart_too() {
    let mut service = Service::new("wrong");
    service.connect(ANNA).create(&master()).unwrap();
    let wrong = Secret::new("not the master");
    for wait_seconds in [1, 2, 4] {
        std::thread::sleep(Duration::from_secs(wait_seconds / 2) + Duration::from_millis(50));
        assert_eq!(service.connect(ANNA).unlock(&wrong), Err(Error::WrongPassword { wait_seconds }));
    }
    service.stop();
    service.start(60);
    assert!(matches!(service.connect(ANNA).unlock(&master()), Err(Error::Wait { .. })));
}

#[test]
fn users_are_apart() {
    if !root() {
        return eprintln!("left out: it needs root, to be several users");
    }
    let service = Service::new("users");
    let (anna, ben) = (service.connect(ANNA), service.connect(BEN));
    anna.create(&master()).unwrap();
    let id = anna.add(login("https://a.example.com")).unwrap();
    assert_eq!(state(&ben), State::None);
    ben.create(&Secret::new("the master of ben")).unwrap();
    assert_eq!(ben.list("").unwrap(), []);
    assert_eq!(ben.reveal(&id, Purpose::Show), Err(Error::NotFound));
    assert_eq!(ben.delete(&id), Err(Error::NotFound));
    // A wrong password of one doesn't keep the other waiting.
    assert!(service.connect(BEN).unlock(&master()).is_err());
    service.connect(ANNA).unlock(&master()).unwrap();

    // Nobody but the service gets at the files or its memory, not even whose vault it is, and
    // not while it is unlocked.
    let pid = service.child.as_ref().unwrap().id();
    let state = service.state();
    let files = [
        state.clone(),
        state.join(ANNA.to_string()),
        state.join(ANNA.to_string()).join("vault"),
        PathBuf::from(format!("/proc/{pid}/mem")),
        PathBuf::from(format!("/proc/{pid}/environ")),
        PathBuf::from(format!("/proc/{pid}/maps")),
    ];
    assert!(files[2].exists());
    assert_eq!(fs::metadata(&files[1]).unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(fs::metadata(&files[2]).unwrap().permissions().mode() & 0o777, 0o600);
    for uid in [ANNA, BEN] {
        let files = files.clone();
        as_user(uid, move || {
            for file in files {
                let got = match file.ends_with("state") || file.ends_with(ANNA.to_string()) {
                    true => fs::read_dir(&file).map(drop),
                    false => fs::File::open(&file).and_then(|mut f| f.read(&mut [0; 1])).map(drop),
                };
                let error = got.expect_err(&format!("{uid} can read {file:?}"));
                assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied, "{file:?}");
            }
            let traced = unsafe { libc::ptrace(libc::PTRACE_ATTACH, pid as libc::pid_t, 0, 0) };
            assert_eq!(traced, -1);
        });
    }
}

#[test]
fn nonsense_and_too_many_connections() {
    let service = Service::new("nonsense");
    let raw = |bytes: &[u8]| {
        let mut stream = UnixStream::connect(service.socket()).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        stream.write_all(bytes).unwrap();
        let mut start = [0; 5];
        stream.read_exact(&mut start).unwrap();
        let mut text = vec![0; u32::from_le_bytes(start[1..].try_into().unwrap()) as usize];
        stream.read_exact(&mut text).unwrap();
        String::from_utf8(text).unwrap()
    };
    assert_eq!(raw(b"\x01\x02\0\0\0{}"), r#"{"Err":"protocol"}"#);
    assert_eq!(raw(b"\x09\x02\0\0\0"), r#"{"Err":"other_version"}"#);
    assert_eq!(raw(b"\x01\xff\xff\xff\xff"), r#"{"Err":"locked"}"#);
    std::thread::sleep(Duration::from_millis(100));
    let all: Vec<Vault> = (0..8).map(|_| service.connect(ANNA)).collect();
    let socket = service.socket();
    let ninth = as_user(ANNA, move || Vault::connect(&socket).map(drop));
    assert_eq!(ninth, Err(Error::NoService));
    if root() {
        assert_eq!(state(&service.connect(BEN)), State::None);
    }
    assert_eq!(state(&all[0]), State::None);
}

#[test]
fn ends_when_nobody_needs_it() {
    let mut service = Service::new("idle");
    service.stop();
    service.start(1);
    let vault = service.connect(ANNA);
    std::thread::sleep(Duration::from_millis(3000));
    let child = service.child.as_mut().unwrap();
    assert!(child.try_wait().unwrap().is_none());
    drop(vault);
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(10), "it is still there");
        std::thread::sleep(Duration::from_millis(50));
    }
    service.child = None;
    assert!(Vault::connect(Path::new("/nonexistent")).is_err());
}
