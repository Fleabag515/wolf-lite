//! Starting WolfLite: from the Start menu, the dock, the taskbar's or the dock's menu (right
//! click), or by a link in another program. If it runs already, that WolfLite opens the
//! window or tab, and this one ends.
//!
//!     wolf-shell [--new-window | --private-window] [ADDRESS]

use std::io;
use std::sync::OnceLock;
use std::time::Duration;
use wl_channel::{Command, Entered, Listener, Lock, Name, Serving, Which};

use crate::port;

#[derive(Debug, Default, PartialEq)]
pub struct Asked {
    pub private: bool,
    pub url: Option<String>,
}

pub fn asked(args: &[String]) -> Asked {
    let web = |a: &&String| {
        let l = a.to_ascii_lowercase();
        (l.starts_with("http://") || l.starts_with("https://")) && !a.chars().any(|c| c.is_whitespace() || c.is_control())
    };
    // (Also if it is misspelt, or what other browsers call it: what was meant to be private must
    // not open where it is remembered.)
    let private = |a: &String| {
        let l = a.trim_start_matches('-').to_ascii_lowercase();
        a.starts_with('-') && a != "--private" && (l.starts_with("priv") || l.starts_with("incognito"))
    };
    Asked { private: args.iter().any(private), url: args.iter().find(web).cloned() }
}

/// The WolfLite of this data folder, or of the port that was asked for.
pub fn which() -> Which {
    Which::new(&wl_demo::data_dir(), port::asked_for())
}

pub enum Start {
    /// This one runs now: where its pages are served, what keeps a second one away from the same
    /// data, and its channel. That is missing if there is no place for one: a second start then
    /// says that it can't reach the first.
    Runs(port::Served, Option<(Lock, Option<Listener>)>),
    /// A WolfLite runs already and has done what this one was started for.
    HandedOver,
}

pub fn start(asked: &Asked) -> io::Result<Start> {
    let_it_come_to_the_front();
    let channel = match which().enter(&Command::Open { url: asked.url.clone(), private: asked.private }) {
        Entered::Done(_) => return Ok(Start::HandedOver),
        Entered::First(lock, l) => {
            let l = l.inspect_err(|e| eprintln!("WolfLite: no channel for other windows: {e}")).ok();
            Some((lock, l))
        }
        // Two would get in each other's way in the same data folder, and on Windows the web
        // engine refuses to start for the second.
        Entered::Unreachable(why) => {
            // (Perhaps it is only hard to reach that way. If not, that is what is wrong, and not
            // that its port is taken.)
            #[cfg(not(target_os = "linux"))]
            if let Ok(port::Claim::HandedOver) = port::claim(|p| hand_over(p, asked)) {
                return Ok(Start::HandedOver);
            }
            return if which().has_ended() { start(asked) } else { Err(io::Error::new(port::HANGS, why)) };
        }
        Entered::Unknown(why) => {
            eprintln!("WolfLite: is one running already? {why}");
            None
        }
    };
    #[cfg(target_os = "linux")]
    return Ok(if port::older::takes_over(|p| hand_over(p, asked)) { Start::HandedOver } else { Start::Runs(port::Served, channel) });
    #[cfg(not(target_os = "linux"))]
    Ok(match port::claim(|p| hand_over(p, asked))? {
        port::Claim::HandedOver => Start::HandedOver,
        port::Claim::Ours(l) => Start::Runs(l, channel),
    })
}

/// The channel this process answers on.
static OURS: OnceLock<Name> = OnceLock::new();
pub fn channel() -> Option<&'static Name> {
    OURS.get()
}
pub fn serve(name: Name, l: Listener, server: wl_demo::ServerHandle) -> Serving {
    let _ = OURS.set(name);
    l.serve(move |command| server.told(command))
}

/// What says to a private window where it was opened from, and what it takes the place of. An
/// older version only knows the ports.
pub fn channel_args(instead: bool) -> Vec<String> {
    let opener = if wl_demo::is_private() { wl_demo::opener_channel() } else { channel() };
    let instead = channel().filter(|_| instead);
    let arg = |flag: &str, name: Option<&Name>| name.map(|n| [flag.to_string(), n.to_string()]);
    [arg("--opener-channel", opener), arg("--instead-channel", instead)].into_iter().flatten().flatten().collect()
}

/// Only a program that was just started may come to the front, and may pass that on.
fn let_it_come_to_the_front() {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};
        let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    }
}

/// Is it a WolfLite that has this port? Asked in a way that every version understands, that
/// changes nothing, and that tells another program nothing about you.
fn is_wolflite(port: u16) -> bool {
    let answer = wl_net::get(&format!("http://127.0.0.1:{port}/api/update")).timeout(Duration::from_secs(5)).call();
    let Some(a) = answer.ok().and_then(|a| a.into_string().ok()).and_then(|a| serde_json::from_str::<serde_json::Value>(&a).ok()) else { return false };
    a["current"].is_string() && ["available", "checked_at", "progress"].iter().all(|k| a.get(k).is_some())
}

/// The same for a WolfLite from before there was a channel: has the one that runs on this port do it. False if it is another program's.
fn hand_over(port: u16, asked: &Asked) -> bool {
    if !is_wolflite(port) {
        return false;
    }
    let url: String = asked.url.iter().flat_map(|u| u.bytes()).map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    let answer = wl_net::get(&format!("http://127.0.0.1:{port}/api/window/start?private={}&url={url}", asked.private as u8)).timeout(Duration::from_secs(5)).call();
    answer.ok().and_then(|a| a.into_string().ok()).is_some_and(|a| a.contains("\"wolflite\""))
}

/// Linux: the dock and the app menu know WolfLite by a file and its icon. Those that install.sh
/// put into your home folder are kept up to date here, because an update only replaces the program.
#[cfg(target_os = "linux")]
pub fn refresh_menu_entry() {
    let Some(home) = std::env::var_os("HOME") else { return };
    let share = std::path::PathBuf::from(home).join(".local/share");
    let dir = share.join("applications");
    let file = dir.join("wolflite.desktop");
    let (Ok(now), Ok(exe)) = (std::fs::read_to_string(&file), wl_update::running_binary()) else { return };
    let exe = exe.to_string_lossy();
    let quoted = in_menu_entry(&exe);
    // (versions before wrote it without quotes)
    let mine = |l: &str| l.strip_prefix("Exec=").is_some_and(|e| [&*exe, &*quoted].iter().any(|x| e.strip_prefix(x).is_some_and(|r| r.is_empty() || r.starts_with(' '))));
    if !now.lines().any(mine) {
        return;
    }
    refresh_icon(&share);
    let want = menu_entry(&exe);
    if now != want && wl_demo::write_atomic(&file, want.as_bytes()).is_ok() {
        let _ = std::process::Command::new("update-desktop-database").arg(dir).stderr(std::process::Stdio::null()).spawn();
    }
}
/// The icon where install.sh puts it. If it can't be written, the old one stays.
#[cfg(any(target_os = "linux", test))]
fn refresh_icon(share: &std::path::Path) {
    let theme = share.join("icons/hicolor");
    let file = theme.join("scalable/apps/wolflite.svg");
    let want = include_bytes!("../../../docs/brand/wolflite-icon.svg");
    if std::fs::read(&file).is_ok_and(|now| now != want) && wl_demo::write_atomic(&file, want).is_ok() {
        // Desktops look for changed icons only if the theme's folder has a new date.
        let _ = std::fs::File::open(theme).and_then(|d| d.set_modified(std::time::SystemTime::now()));
    }
}
#[cfg(any(target_os = "linux", test))]
fn menu_entry(exe: &str) -> String {
    include_str!("../../../packaging/linux/wolflite.desktop").replace("\r\n", "\n").replace("Exec=wolf-shell", &format!("Exec={}", in_menu_entry(exe)))
}
/// The path of a program as it has to be written there (install.sh does the same).
#[cfg(any(target_os = "linux", test))]
fn in_menu_entry(exe: &str) -> String {
    if exe.chars().all(|c| c.is_ascii_alphanumeric() || "_/.,:=@+-".contains(c)) {
        return exe.to_string();
    }
    let mut out = String::from("\"");
    for c in exe.chars() {
        match c {
            '\\' => out += r"\\\\",
            '"' | '`' | '$' => out.extend(['\\', '\\', c]),
            '%' => out += "%%",
            c => out.push(c),
        }
    }
    out + "\""
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_wolflite_is_started_with() {
        let ask = |a: &[&str]| asked(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(ask(&["wolf-shell"]), Asked::default());
        assert_eq!(ask(&["wolf-shell", "--new-window"]), Asked::default());
        assert_eq!(ask(&["w", "--private-window", "https://a.test/?b"]), Asked { private: true, url: Some("https://a.test/?b".into()) });
        for private in ["--privat-window", "--private_window", "-private-window", "--incognito", "--Private-Window"] {
            assert!(ask(&["w", private, "https://a.test/"]).private, "{private}");
        }
        assert!(!ask(&["w", "--private", "0", "https://a.test/"]).private, "that is how WolfLite starts one itself");
        for bad in ["file:///etc/passwd", "javascript:alert(1)", "http://a.test/ --tor", "chrome-extension://abc/x.html"] {
            assert_eq!(ask(&["w", bad]).url, None, "{bad}");
        }
    }

    #[test]
    fn only_a_wolflite_is_told_what_to_open() {
        use std::io::{Read, Write};
        // Another program, which says yes to everything.
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        let heard = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let h = heard.clone();
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let mut b = [0; 4096];
                let n = s.read(&mut b).unwrap_or(0);
                h.lock().unwrap().push_str(&String::from_utf8_lossy(&b[..n]));
                let body = r#"{"wolflite":"1","ok":true}"#;
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        let ask = Asked { private: false, url: Some("https://secret.test/".into()) };
        assert!(!hand_over(port, &ask));
        let heard = heard.lock().unwrap();
        assert!(heard.contains("/api/update") && !heard.contains("secret"), "{heard}");

        let dir = std::env::temp_dir().join(format!("wolflite-shell-test-{}", std::process::id()));
        std::env::set_var("WOLFLITE_DATA_DIR", &dir);
        let server = wl_demo::serve(std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap(), None, false).unwrap();
        assert!(hand_over(server.port, &ask));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_old_menu_icon_is_replaced() {
        let share = std::env::temp_dir().join(format!("wolflite-icon-test-{}", std::process::id()));
        let apps = share.join("icons/hicolor/scalable/apps");
        let file = apps.join("wolflite.svg");
        let ours = include_bytes!("../../../docs/brand/wolflite-icon.svg");
        // Not installed by install.sh: nothing is put there.
        refresh_icon(&share);
        assert!(!share.exists());
        std::fs::create_dir_all(&apps).unwrap();
        refresh_icon(&share);
        assert!(!file.exists());

        std::fs::write(&file, "<svg>old</svg>").unwrap();
        refresh_icon(&share);
        assert_eq!(std::fs::read(&file).unwrap(), ours);
        // The right one is left alone.
        let long_ago = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(long_ago).unwrap();
        refresh_icon(&share);
        assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), long_ago);
        // One that can't be replaced (here: a folder) does no harm.
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        refresh_icon(&share);
        assert!(file.is_dir());
        let _ = std::fs::remove_dir_all(share);
    }

    #[test]
    fn the_dock_offers_new_windows() {
        let e = menu_entry("/home/me/.local/bin/wolf-shell");
        for line in ["Exec=/home/me/.local/bin/wolf-shell %u", "Exec=/home/me/.local/bin/wolf-shell --new-window", "Exec=/home/me/.local/bin/wolf-shell --private-window", "Actions=new-window;new-private-window;"] {
            assert!(e.lines().any(|l| l == line), "{line}");
        }
        assert!(menu_entry("/home/my home/wolf-shell").contains("\nExec=\"/home/my home/wolf-shell\" %u\n"));
        assert_eq!(in_menu_entry("/home/j\u{fc}rgen/wolf-shell"), "\"/home/j\u{fc}rgen/wolf-shell\""); // (as install.sh)
        assert_eq!(in_menu_entry(r"/a&b|c/$x\y%"), r#""/a&b|c/\\$x\\\\y%%""#);
    }
}
