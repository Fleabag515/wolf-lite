//! A private window, which is one for a whole process: so this is a program of its own, with
//! one test. What it does may change nothing in the data folder.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use wl_demo::{Request, SbState};

const VIDEO: &str = "dQw4w9WgXcQ";

fn files(dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        if e.path().is_dir() {
            files(&e.path(), out);
        } else {
            out.insert(e.path(), std::fs::read(e.path()).unwrap());
        }
    }
}

/// Answers every request with a segment of that video, and keeps what was asked.
fn listener() -> (String, Arc<Mutex<Vec<Vec<String>>>>) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("http://{}", l.local_addr().unwrap());
    let heard = Arc::new(Mutex::new(Vec::new()));
    let h = heard.clone();
    std::thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            let head: Vec<String> = BufReader::new(s.try_clone().unwrap()).lines().map_while(Result::ok).take_while(|l| !l.is_empty()).collect();
            h.lock().unwrap().push(head);
            let body = format!(r#"[{{"videoID":"{VIDEO}","segments":[{{"segment":[1.0,20.0],"category":"sponsor","actionType":"skip","UUID":"u"}}]}}]"#);
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    (at, heard)
}

#[test]
fn a_private_window_changes_nothing_in_the_data_folder() {
    let data = std::env::temp_dir().join(format!("wolflite-private-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    std::fs::create_dir_all(data.join("addons/ff-1")).unwrap();
    std::env::set_var("WOLFLITE_DATA_DIR", &data);
    for (name, text) in [
        ("settings.json", r#"{"dim_on":false,"remember_tabs":true,"sb_skip_categories":["sponsor"]}"#),
        ("history.json", r#"[{"title":"Kept","url":"https://kept.test/","ts":5}]"#),
        ("imported-history.json", r#"[{"title":"Old","url":"https://old.test/","ts":4}]"#),
        ("tabs.json", r#"{"open":[],"closed":[],"saved_at":5}"#),
        ("bookmarks.json", r#"[{"id":1,"title":"B","url":"https://b.test/","ts":3}]"#),
        ("addons.json", r#"[{"key":"ff-1","from":"firefox:x","on":true,"private_for":"1.0","engine_id":"abc","version":"1.0","name":"X"}]"#),
        ("addons/ff-1/manifest.json", r#"{"manifest_version":3,"name":"X","version":"1.0"}"#),
    ] {
        std::fs::write(data.join(name), text).unwrap();
    }

    // What a normal window sends to SponsorBlock ...
    let (at, heard) = listener();
    let sb = || Arc::new(SbState { client: wl_sponsorblock::SbClient::with_endpoint(&at), ..SbState::new() });
    sb().segments_for(VIDEO).unwrap();
    let _ = std::fs::remove_file(data.join("sb-cache.json"));
    let normal = heard.lock().unwrap().pop().unwrap();

    wl_demo::go_private(1, None);
    let (tell, told) = std::sync::mpsc::channel();
    let server = wl_demo::in_process(Some(tell), false);
    let mut before = BTreeMap::new();
    files(&data, &mut before);

    // ... is what a private one sends, and that is the beginning of a hash.
    let mine = sb();
    mine.segments_for(VIDEO).unwrap();
    mine.segments_for(VIDEO).unwrap();
    let asked = std::mem::take(&mut *heard.lock().unwrap());
    assert_eq!(asked, [normal.clone()], "the same, and only once in a window");
    let path = normal[0].split(' ').nth(1).unwrap();
    assert_eq!(path.rsplit('/').next().unwrap().split('?').next().unwrap(), wl_sponsorblock::hash_prefix(VIDEO, 4), "{path}");
    assert!(!normal.iter().any(|l| l.contains(VIDEO)));

    let ask = |path: &str, body: &str| -> serde_json::Value {
        let r = server.answer(&Request { body: body.into(), ..Request::new(path) });
        serde_json::from_slice(&r.body).unwrap_or_else(|_| panic!("{path}: {}", String::from_utf8_lossy(&r.body)))
    };
    for (path, body) in [
        ("/api/dim/set?on=1&strength=30", ""),
        ("/api/settings", r#"{"exceptions":["a.test"],"sb_skip_categories":[]}"#),
        ("/api/youtube/set", r#"{"thumb_width":200}"#),
        ("/api/theme/set?to=dark", ""),
        ("/api/popups/set?on=0", ""),
        ("/api/bookmarks/bar?on=1", ""),
        ("/api/tabs/setting/set?remember=0", ""),
        ("/api/history/clear", ""),
    ] {
        assert!(ask(path, body)["error"].is_null(), "{path}");
    }
    assert_eq!(ask("/api/dim", "")["level"], 30, "it holds for this window");
    assert!(told.try_iter().any(|c| matches!(c, wl_demo::ShellCommand::Dim { level: 30, .. })), "and its pages are told");
    for path in ["/api/import/run?id=chrome&history=1", "/api/update/apply", "/api/start-menu/set?on=0"] {
        assert_eq!(ask(path, "")["error"], "this is done in a normal window", "{path}");
    }
    assert!(ask("/api/addons/private?key=ff-1&on=0", "")["error"].is_string());
    let addons = ask("/api/addons", "");
    assert_eq!(addons["addons"].as_array().unwrap().len(), cfg!(windows) as usize, "{addons}");
    server.closing();
    std::thread::sleep(std::time::Duration::from_millis(1800)); // (what is written now and then)

    let mut after = BTreeMap::new();
    files(&data, &mut after);
    let names = |m: &BTreeMap<PathBuf, Vec<u8>>| m.keys().cloned().collect::<Vec<_>>();
    assert_eq!(names(&before), names(&after));
    assert!(before == after, "a file has other content");
    let _ = std::fs::remove_dir_all(data);
}
