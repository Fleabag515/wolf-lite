//! These run on Linux and on Windows.

use super::*;
use serde_json::json;
use std::process::{Child, Stdio};
use std::sync::Mutex;

const SOON: Duration = Duration::from_millis(300);
const LONG: Duration = Duration::from_secs(20);

/// A data folder of its own.
struct Data(PathBuf);
impl Data {
    fn new() -> Data {
        let mut r = [0; 8];
        getrandom::getrandom(&mut r).unwrap();
        let d = std::env::temp_dir().join(format!("wolflite-channel-{}", hex(&r)));
        std::fs::create_dir_all(&d).unwrap();
        Data(d)
    }
    fn which(&self) -> Which {
        Which::new(&self.0, None)
    }
}
impl Drop for Data {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn open(url: &str) -> Command {
    Command::Open { url: Some(url.into()), private: false }
}
fn first(e: Entered) -> (Option<Lock>, Listener) {
    match e {
        Entered::First(Held { listener, lock }, missing) => (lock, listener.unwrap_or_else(|| panic!("{missing:?}"))),
        Entered::Done(v) => panic!("handed over: {v}"),
        Entered::Unreachable(why) => panic!("{why}"),
        Entered::TooLong => panic!("too long"),
    }
}
type Heard = Arc<Mutex<Vec<Command>>>;
/// Notes what it is told, and says yes.
fn serve(l: Listener) -> (Serving, Heard) {
    let heard = Heard::default();
    let h = Arc::clone(&heard);
    let s = l.serve(move |c| {
        h.lock().unwrap().push(c);
        Ok(json!({ "wolflite": "test" }))
    });
    (s, heard)
}
/// What comes back for these bytes; `None` if the connection just ends.
fn say(name: &Name, bytes: &[u8]) -> Option<Value> {
    let mut s = os::connect(name, None).unwrap();
    let _ = s.write(bytes, LONG); // (it may have heard enough before the end)
    read_line(&mut s, LONG).ok().map(|l| serde_json::from_slice(&l).unwrap())
}

#[test]
fn the_first_one_runs_and_the_next_ones_hand_over() {
    let d = Data::new();
    let which = d.which();
    assert!(which.has_ended());
    let (_lock, l) = first(which.enter(&Command::Ping));
    assert!(!which.has_ended());
    // One that comes while it still starts is answered when it is ready.
    let early = std::thread::spawn({
        let w = d.which();
        move || matches!(w.enter(&open("https://early.test/")), Entered::Done(_))
    });
    std::thread::sleep(SOON);
    let (_s, heard) = serve(l);
    assert!(early.join().unwrap());
    for i in 0..30 {
        let Entered::Done(v) = d.which().enter(&open(&format!("https://{i}.test/"))) else { panic!("{i}") };
        assert_eq!(v, json!({ "wolflite": "test" }));
    }
    let heard = heard.lock().unwrap();
    assert_eq!((heard.len(), &heard[0], &heard[30]), (31, &open("https://early.test/"), &open("https://29.test/")));
}

#[test]
fn several_at_the_same_moment_are_all_heard_once() {
    let d = Data::new();
    let (_lock, l) = first(d.which().enter(&Command::Ping));
    let (_s, heard) = serve(l);
    let name = d.which().name;
    let all: Vec<_> = (0..12)
        .map(|i| {
            let name = name.clone();
            std::thread::spawn(move || ask(&name, &open(&format!("https://{i}.test/")), LONG).unwrap())
        })
        .collect();
    all.into_iter().for_each(|t| drop(t.join().unwrap()));
    let mut urls: Vec<String> = heard.lock().unwrap().iter().map(|c| format!("{c:?}")).collect();
    urls.sort();
    urls.dedup();
    assert_eq!((urls.len(), heard.lock().unwrap().len()), (12, 12));
}

#[test]
fn another_data_folder_or_a_port_that_was_asked_for_is_another_wolflite() {
    let (a, b) = (Data::new(), Data::new());
    let all = [Which::new(&a.0, None), Which::new(&b.0, None), Which::new(&a.0, Some(8190)), Which::new(&a.0, Some(8191))];
    let mut keep = Vec::new();
    for w in &all {
        let (lock, l) = first(w.enter(&Command::Ping));
        keep.push((lock, serve(l)));
    }
    ask(&all[1].name, &open("https://b.test/"), LONG).unwrap();
    let heard: Vec<usize> = keep.iter().map(|(_, (_, h))| h.lock().unwrap().len()).collect();
    assert_eq!(heard, [0, 1, 0, 0]);
    // The same folder by another path is the same one.
    assert_eq!(Which::new(&a.0.join("."), None).name, all[0].name);
}

#[test]
fn when_one_closes_the_next_start_waits_for_that_and_runs() {
    let d = Data::new();
    let (lock, l) = first(d.which().enter(&Command::Ping));
    let (serving, heard) = serve(l);
    serving.stop();
    let w = d.which();
    let next = std::thread::spawn(move || drop(first(w.enter(&open("https://a.test/")))));
    std::thread::sleep(SOON);
    assert!(!next.is_finished(), "it still has the lock");
    drop(lock);
    next.join().unwrap();
    assert!(heard.lock().unwrap().is_empty());
}

#[test]
fn one_that_runs_and_does_not_answer_is_not_waited_for_forever() {
    let d = Data::new();
    let (_lock, l) = first(d.which().enter(&Command::Ping)); // (not served yet)
    assert!(matches!(d.which().enter_within(&open("https://a.test/"), SOON), Entered::Unreachable(_)));
    // Once it does get to it, nobody waits for that any more: it was done in another way.
    let (_s, heard) = serve(l);
    ask(&d.which().name, &Command::Ping, LONG).unwrap();
    std::thread::sleep(SOON);
    assert_eq!(*heard.lock().unwrap(), [Command::Ping]);
}

/// It takes the question, and ends without an answer after most of the time there is.
#[test]
fn when_one_ends_while_it_is_asked_the_next_runs() {
    let d = Data::new();
    let (lock, l) = first(d.which().enter(&Command::Ping)); // (not served)
    let w = d.which();
    let next = std::thread::spawn(move || drop(first(w.enter(&open("https://a.test/")))));
    std::thread::sleep(Duration::from_secs(7));
    drop(l);
    std::thread::sleep(SOON); // (the system closes one thing after the other)
    assert!(!next.is_finished());
    drop(lock);
    next.join().unwrap();
}

#[cfg(unix)]
#[test]
fn an_older_one_that_takes_less_is_not_said_to_be_silent() {
    use std::io::{Read, Write};
    let d = Data::new();
    let (_lock, l) = first(d.which().enter(&Command::Ping));
    let path = l.0.path().to_path_buf();
    std::fs::remove_file(&path).unwrap();
    let older = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let t = std::thread::spawn(move || {
        let (mut s, _) = older.accept().unwrap();
        s.read_exact(&mut [0; 64 * 1024]).unwrap();
        s.write_all(b"{\"v\":1,\"ok\":false,\"error\":\"too long\"}\n").unwrap();
    });
    // (more than the system keeps for a socket: it can't all be written)
    assert!(matches!(d.which().enter(&open(&"x".repeat(900_000))), Entered::TooLong));
    t.join().unwrap();
}

#[test]
fn only_what_is_on_the_list_is_understood() {
    let d = Data::new();
    let (_lock, l) = first(d.which().enter(&Command::Ping));
    let (_s, heard) = serve(l);
    let name = d.which().name;
    for c in ["history", "settings", "/api/history", "update-apply", "import", "answer", "Open", ""] {
        let v = say(&name, format!("{}\n", json!({ "v": 1, "cmd": c, "path": "/api/history", "url": "https://a.test/" })).as_bytes()).unwrap();
        assert_eq!((v["ok"].as_bool(), v["error"].as_str()), (Some(false), Some("no such command")), "{c}");
    }
    for line in [
        r#"{"v":1,"cmd":"bookmark","change":"clear"}"#,
        r#"{"v":1,"cmd":"open","url":["x"]}"#,
        r#"{"cmd":"open"}"#,
        r#"{"v":2,"cmd":"open"}"#,
        r#"{"v":"1","cmd":"ping"}"#,
        r#"[1]"#,
        "null",
        "",
        "GET /api/history HTTP/1.1\r",
    ] {
        assert_eq!(say(&name, format!("{line}\n").as_bytes()).unwrap()["ok"], false, "{line}");
    }
    assert!(heard.lock().unwrap().is_empty());
    assert_eq!(say(&name, b"{\"v\":1,\"cmd\":\"open\",\"new\":\"later\"}\n").unwrap()["ok"], true);
    assert_eq!(*heard.lock().unwrap(), [Command::Open { url: None, private: false }]);
}

#[test]
fn garbage_and_too_much_of_it_is_refused_and_the_next_one_is_answered() {
    let d = Data::new();
    let (_lock, l) = first(d.which().enter(&Command::Ping));
    let (_s, heard) = serve(l);
    let name = d.which().name;
    let refused = |v: Option<Value>| v.is_none_or(|v| v["ok"] == false);
    assert!(refused(say(&name, b"\xFF\xFE\x00\x01{{{\n")));
    assert!(refused(say(&name, format!("{}\n", "[".repeat(60_000)).as_bytes())));
    assert!(refused(say(&name, &vec![b'a'; LONGEST])));
    assert!(refused(say(&name, &vec![0; 4 * LONGEST])));
    assert!(refused(say(&name, format!("{}\n", json!({ "v": 1, "cmd": "open", "url": "x".repeat(LONGEST) })).as_bytes())));
    drop(os::connect(&name, None).unwrap()); // says nothing
    os::connect(&name, None).unwrap().write(b"{\"v\":1,\"cmd\":\"op", LONG).unwrap(); // and half of it
    assert!(heard.lock().unwrap().is_empty());
    assert!(matches!(ask(&name, &open(&"x".repeat(LONGEST)), LONG), Err(Failed::TooLong)));
    // Long, and allowed (more than fits in what the system keeps for a pipe).
    let long = open(&format!("https://a.test/{}", "x".repeat(1_000_000)));
    ask(&name, &long, LONG).unwrap();
    assert_eq!(*heard.lock().unwrap(), [long]);
}

#[test]
fn what_it_says_no_to_is_told_and_a_panic_stops_nothing() {
    let d = Data::new();
    let (_lock, l) = first(d.which().enter(&Command::Ping));
    let _s = l.serve(|c| match c {
        Command::Ping => panic!("(this one is on purpose)"),
        _ => Err("not here".into()),
    });
    let name = d.which().name;
    for _ in 0..AT_ONCE + 4 {
        assert!(matches!(ask(&name, &Command::Ping, LONG), Err(Failed::NotTold(_))));
    }
    // (the last of those threads may still be ending)
    std::thread::sleep(SOON);
    assert!(matches!(ask(&name, &Command::CloseReplaced, LONG), Err(Failed::Refused(e)) if e == "not here"));
}

#[test]
fn a_private_window_has_a_name_of_its_own_and_no_path_is_one() {
    let main = Data::new().which().name;
    let (a, b) = (main.of_a_private_window().unwrap(), main.of_a_private_window().unwrap());
    assert!(a != b && a != main);
    for n in [&main, &a] {
        assert_eq!(Name::parse(&n.to_string()).as_ref(), Some(n));
    }
    for bad in ["", "x", "wolflite", "wolflite-../../etc", "wolflite-a/b", "wolflite-a\\b", "wolflite-A", "https://a.test/", &format!("wolflite-{}", "a".repeat(100))] {
        assert_eq!(Name::parse(bad), None, "{bad}");
    }
    assert!(matches!(ask(&a, &Command::Ping, LONG), Err(Failed::NotTold(_))));
    let (s, heard) = serve(Listener::open(&a).unwrap());
    ask(&a, &Command::CloseReplaced, LONG).unwrap();
    assert_eq!(*heard.lock().unwrap(), [Command::CloseReplaced]);
    s.stop();
    std::thread::sleep(SOON);
    assert!(matches!(ask(&a, &Command::Ping, LONG), Err(Failed::NotTold(_))));
}

/// Not a test of its own: what the other process does in the one below.
#[test]
fn in_another_process() {
    let (Some(data), Some(say)) = (std::env::var_os("WL_TEST_DATA"), std::env::var_os("WL_TEST_SAYS")) else { return };
    match Which::new(Path::new(&data), None).enter(&open("https://other.test/")) {
        Entered::First(held, _) => {
            let _s = serve(held.until_the_end().unwrap());
            std::fs::write(say, "runs").unwrap();
            std::thread::sleep(Duration::from_secs(120));
        }
        Entered::Done(_) => std::fs::write(say, "handed over").unwrap(),
        Entered::Unreachable(why) => std::fs::write(say, why).unwrap(),
        Entered::TooLong => std::fs::write(say, "too long").unwrap(),
    }
}

/// Where the socket is kept depends on XDG_RUNTIME_DIR, and not everybody has the same one.
#[cfg(unix)]
#[test]
fn it_is_found_from_another_environment() {
    use std::os::unix::fs::PermissionsExt;
    let d = Data::new();
    let run = d.0.join("run");
    std::fs::create_dir(&run).unwrap();
    std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
    let says = d.0.join("says");
    let mut a = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "tests::in_another_process"])
        .env("WL_TEST_DATA", &d.0)
        .env("WL_TEST_SAYS", &says)
        .env("XDG_RUNTIME_DIR", &run)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let runs = (0..200).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        std::fs::read_to_string(&says).is_ok_and(|s| s == "runs")
    });
    let found = d.which().enter(&open("https://a.test/"));
    let place = d.0.join("running.socket");
    let mode = std::fs::metadata(&place).map(|m| m.permissions().mode() & 0o777).ok();
    // What is written there can't send anybody to a folder that others can enter.
    let open_to_all = d.0.join("all");
    std::fs::create_dir(&open_to_all).unwrap();
    std::fs::set_permissions(&open_to_all, std::fs::Permissions::from_mode(0o755)).unwrap();
    let name = d.which().name;
    let elsewhere = open_to_all.join(format!("{name}.sock"));
    let _l = std::os::unix::net::UnixListener::bind(&elsewhere).unwrap();
    std::fs::write(&place, elsewhere.to_str().unwrap()).unwrap();
    let sent_away = os::connect(&name, Some(&place)).is_ok();
    a.kill().unwrap();
    a.wait().unwrap();
    assert!(runs && matches!(found, Entered::Done(_)));
    assert_eq!(mode, Some(0o600));
    assert!(!sent_away);
}

#[test]
fn one_that_was_killed_does_not_stop_the_next() {
    let d = Data::new();
    let start = |says: &str| -> (Child, String) {
        let file = d.0.join(says);
        let c = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::in_another_process"])
            .env("WL_TEST_DATA", &d.0)
            .env("WL_TEST_SAYS", &file)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        for _ in 0..200 {
            match std::fs::read_to_string(&file) {
                Ok(s) if !s.is_empty() => return (c, s),
                _ => std::thread::sleep(Duration::from_millis(100)),
            }
        }
        panic!("it says nothing");
    };
    let (mut a, says) = start("a");
    assert_eq!(says, "runs");
    let (mut b, says) = start("b");
    assert_eq!(says, "handed over");
    b.wait().unwrap();
    assert!(!d.which().has_ended());
    a.kill().unwrap(); // (kill -9, or TerminateProcess)
    a.wait().unwrap();
    let (_lock, l) = first(d.which().enter(&Command::Ping)); // (its socket is replaced)
    let (_s, heard) = serve(l);
    ask(&d.which().name, &Command::Ping, LONG).unwrap();
    assert_eq!(heard.lock().unwrap().len(), 1);
}

/// Directories where the sockets of that name would be: they can't be made then.
#[cfg(unix)]
struct InTheWay(Vec<PathBuf>);
#[cfg(unix)]
impl InTheWay {
    fn of(name: &Name) -> InTheWay {
        use std::os::unix::fs::DirBuilderExt;
        InTheWay(os::folders().into_iter().map(|d| {
            let _ = std::fs::DirBuilder::new().mode(0o700).create(&d);
            let there = d.join(format!("{name}.sock"));
            // (XDG_RUNTIME_DIR usually is /run/user/UID: then that folder is listed twice)
            let made = std::fs::create_dir(&there);
            assert!(there.is_dir(), "{made:?}");
            there
        }).collect())
    }
}
#[cfg(unix)]
impl Drop for InTheWay {
    fn drop(&mut self) {
        self.0.iter().for_each(|d| drop(std::fs::remove_dir(d)));
    }
}

#[cfg(unix)]
#[test]
fn one_without_a_channel_still_keeps_a_second_one_away() {
    let d = Data::new();
    let _way = InTheWay::of(&d.which().name);
    let Entered::First(held, missing) = d.which().enter(&Command::Ping) else { panic!("it does not run") };
    assert!(held.listener.is_none() && missing.unwrap().contains("no channel"));
    assert!(matches!(d.which().enter_within(&open("https://a.test/"), SOON), Entered::Unreachable(_)));
    drop(held);
    assert!(matches!(d.which().enter(&Command::Ping), Entered::First(..)));
}

#[test]
fn where_files_cannot_be_locked_it_is_found_by_its_channel() {
    let d = Data::new();
    std::fs::create_dir(d.0.join("running.lock")).unwrap(); // (it can't be opened, so not locked)
    assert!(d.which().has_ended());
    let says = d.0.join("says");
    let mut a = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "tests::in_another_process"])
        .env("WL_TEST_DATA", &d.0)
        .env("WL_TEST_SAYS", &says)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let runs = (0..200).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        std::fs::read_to_string(&says).is_ok_and(|s| s == "runs")
    });
    let (ended, found) = (d.which().has_ended(), d.which().enter(&open("https://a.test/")));
    a.kill().unwrap(); // (what it leaves behind is not taken for one that runs)
    a.wait().unwrap();
    assert!(runs && !ended && matches!(found, Entered::Done(_)));
    let (_, l) = first(d.which().enter(&Command::Ping)); // (not served: it is there, and is silent)
    assert!(matches!(d.which().enter_within(&open("https://b.test/"), SOON), Entered::Unreachable(_)));
    let (_s, heard) = serve(l);
    assert!(matches!(d.which().enter(&open("https://c.test/")), Entered::Done(_)));
    assert_eq!(heard.lock().unwrap().last(), Some(&open("https://c.test/")));
    // Once files can be locked it gets the lock as well, and is found as before.
    assert!(d.which().be_first(true).is_none());
    std::fs::remove_dir(d.0.join("running.lock")).unwrap();
    let (held, missing) = d.which().be_first(true).unwrap();
    assert!(held.has_lock() && held.listener.is_none() && missing.is_none() && !d.which().has_ended());
    assert!(matches!(d.which().enter(&open("https://d.test/")), Entered::Done(_)));
    assert_eq!(heard.lock().unwrap().last(), Some(&open("https://d.test/")));
}

/// Another program has the lock's file open and shares it with nobody.
#[cfg(windows)]
#[test]
fn a_lock_that_another_program_holds_for_a_while_is_taken_later() {
    use std::os::windows::fs::OpenOptionsExt;
    let d = Data::new();
    let held = std::fs::OpenOptions::new().create(true).truncate(false).write(true).share_mode(0).open(d.0.join("running.lock")).unwrap();
    let Entered::First(none, missing) = d.which().enter(&Command::Ping) else { panic!("it does not run") };
    assert!(!none.has_lock() && none.listener.is_none() && missing.unwrap().contains("is one running already"));
    assert!(d.which().be_first(false).is_none());
    drop(held);
    let (both, missing) = d.which().be_first(false).unwrap();
    assert!(both.has_lock() && missing.is_none());
    let (_s, heard) = serve(both.listener.unwrap());
    assert!(matches!(d.which().enter(&open("https://a.test/")), Entered::Done(_)));
    assert_eq!(*heard.lock().unwrap(), [open("https://a.test/")]);
}

#[cfg(unix)]
#[test]
fn with_neither_lock_nor_channel_it_runs_and_says_so() {
    let d = Data::new();
    std::fs::create_dir(d.0.join("running.lock")).unwrap();
    let _way = InTheWay::of(&d.which().name);
    let Entered::First(held, missing) = d.which().enter(&Command::Ping) else { panic!("it does not run") };
    assert!(held.listener.is_none() && missing.unwrap().contains("no lock and no channel"));
}

/// (To `root` every file is open to be written to: only another user sees a difference.)
#[cfg(unix)]
#[test]
fn a_lock_that_can_only_be_read_is_still_a_lock() {
    use std::os::unix::fs::PermissionsExt;
    let d = Data::new();
    let file = d.0.join("running.lock");
    std::fs::write(&file, "").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o444)).unwrap();
    let lock = d.which().lock().unwrap();
    assert!(lock.is_some() && d.which().lock().unwrap().is_none());
}

#[cfg(unix)]
#[test]
fn nobody_else_can_get_to_the_socket() {
    use std::os::unix::fs::PermissionsExt;
    let d = Data::new();
    let (_lock, l) = first(d.which().enter(&Command::Ping));
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    let path = l.0.path().to_path_buf();
    assert_eq!((mode(&path), mode(path.parent().unwrap())), (0o600, 0o700));
    drop(l);
    assert!(!path.exists(), "nothing is left behind");
}

#[cfg(windows)]
#[test]
fn the_name_of_a_pipe_can_only_be_taken_once() {
    let name = Data::new().which().name;
    let l = Listener::open(&name).unwrap();
    assert!(Listener::open(&name).is_err());
    drop(l);
    Listener::open(&name).unwrap();
}
